module Oracle
// One JSON request per stdin line:
//   {"id":..., "files":[{"name":"A.fs","text":"..."}], "refs":["x.dll"], "env":[{"file":"A.fs","line":3}], "compile":"out.dll"?}
// One JSON line back: uses (file, line, col, end, declFile, declLine, kind, name, def, open, pattern, type), errors, env tables.
open System
open System.IO
open System.Text.Json
open System.Reflection
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Symbols
open FSharp.Compiler.Text

let checker = FSharpChecker.Create(keepAssemblyContents = false, projectCacheSize = 3)
let refDir = Environment.GetEnvironmentVariable "NR_REFPACK"
let fsCore = Environment.GetEnvironmentVariable "NR_FSCORE"
let baseRefs = [| for p in Directory.GetFiles(refDir, "*.dll") |> Array.sort -> "-r:" + p
                  yield "-r:" + fsCore |]
let flags = BindingFlags.Instance ||| BindingFlags.Static ||| BindingFlags.Public ||| BindingFlags.NonPublic
let prop (o: obj) (name: string) =
    let rec go (t: Type) =
        if isNull t then failwithf "no property %s on %s" name (o.GetType().FullName)
        else
            let p = t.GetProperty(name, flags)
            if not (isNull p) then p.GetValue o
            else
                let f = t.GetField(name, flags)
                if not (isNull f) then f.GetValue o else go t.BaseType
    go (o.GetType())
let tryProp o n = try Some (prop o n) with _ -> None

/// A table of the environment, as key -> rendered entries, newest first.
let seqOf (o: obj) = (o :?> System.Collections.IEnumerable) |> Seq.cast<obj>
let renderRange (o: obj) =
    // `range` has FileName, StartLine
    let r = o :?> range
    sprintf "%s:%d" (Path.GetFileName r.FileName) r.StartLine
let renderEntity (e: obj) =
    // EntityRef -> Deref : Entity -> Range, LogicalName, IsModuleOrNamespace
    let d = prop e "Deref"
    let nm = string (prop d "LogicalName")
    let rg = renderRange (prop d "Range")
    let asm =
        match tryProp e "nlr" with
        | Some n when not (isNull n) -> (match tryProp n "Ccu" with Some c when not (isNull c) -> string (prop c "AssemblyName") | _ -> "")
        | _ -> ""
    if asm <> "" && asm <> "Probe" then sprintf "%s@%s" nm asm else sprintf "%s@%s" nm rg
let renderVal (v: obj) =
    let d = prop v "Deref"
    sprintf "%s@%s" (string (prop d "LogicalName")) (renderRange (prop d "Range"))
let rec renderItem (i: obj) =
    let t = i.GetType().Name
    match t with
    | "Value" -> "val " + renderVal (prop i "Item")
    | "UnionCase" ->
        let uci = prop i "Item1"
        let ucref = prop uci "UnionCaseRef"
        sprintf "case %s of %s" (string (prop ucref "CaseName")) (renderEntity (prop ucref "TyconRef"))
    | "ExnCase" -> "exn " + renderEntity (prop i "Item")
    | "ActivePatternCase" ->
        let ap = prop i "Item"
        sprintf "ap %O of %s" (match tryProp ap "caseIndex" with Some i -> i | None -> prop ap "Item3") (renderVal (match tryProp ap "activePatternVal" with Some v -> v | None -> prop ap "Item2"))
    | "UnqualifiedType" -> "types " + (seqOf (prop i "Item") |> Seq.map renderEntity |> String.concat ",")
    | _ -> t.ToLowerInvariant()

let envTables (nenv: obj) (names: Set<string>) =
    let table (name: string) (f: obj -> string[]) =
        let t =
            match prop nenv name with
            | :? System.Collections.IEnumerable as t -> box t
            | m -> prop m "contents"
        [| for kv in seqOf t do
             let k = prop kv "Key"
             let ks = match k with :? string as s -> s | k -> sprintf "%O`%O" (match tryProp k "nm" with Some x -> x | None -> match tryProp k "Item1" with Some x -> x | None -> box (k.GetType().GetFields(flags) |> Array.map string |> String.concat ";")) (match tryProp k "arity" with Some x -> x | None -> match tryProp k "Item2" with Some x -> x | None -> box "?")
             let bare = ks.Split('`').[0]
             if names.IsEmpty || names.Contains bare then yield {| Key = ks; Items = f (prop kv "Value") |} |]
        |> Array.sortBy (fun r -> r.Key)
    let many f (o: obj) = seqOf o |> Seq.map f |> Seq.toArray
    let one f (o: obj) = [| f o |]
    {| Unqualified = table "eUnqualifiedItems" (one renderItem)
       Pattern = table "ePatItems" (one renderItem)
       Modules = table "eModulesAndNamespaces" (many renderEntity)
       RootModules = table "eFullyQualifiedModulesAndNamespaces" (many renderEntity)
       Types = table "eTyconsByAccessNames" (many renderEntity)
       TypesByArity = table "eTyconsByDemangledNameAndArity" (one renderEntity)
       Fields = table "eFieldLabels" (many (fun f -> renderEntity (prop f "TyconRef"))) |}

let kindOf (s: FSharpSymbol) =
    match s with
    | :? FSharpEntity as e ->
        if e.IsNamespace then "ns" elif e.IsFSharpModule then "mod" elif e.IsFSharpExceptionDeclaration then "exnty" else "type"
    | :? FSharpUnionCase -> "case"
    | :? FSharpActivePatternCase -> "ap"
    | :? FSharpField as f -> "field"
    | :? FSharpMemberOrFunctionOrValue as m ->
        if m.IsConstructor then "ctor" elif m.IsMember then "member" else "val"
    | :? FSharpGenericParameter -> "typar"
    | :? FSharpParameter -> "param"
    | _ -> "other"


// ---- the references as trees, in import order, from FCS's public view
let safe d f = try f () with _ -> d
let hasAttr (n: string) (attrs: System.Collections.Generic.IList<FSharpAttribute>) =
    safe false (fun () -> attrs |> Seq.exists (fun a -> safe false (fun () -> a.AttributeType.LogicalName = n)))
let rec constructible (e: FSharpEntity) =
    safe false (fun () ->
        if e.IsFSharpAbbreviation then (let t = e.AbbreviatedType in t.HasTypeDefinition && constructible t.TypeDefinition)
        elif e.IsMeasure then false
        else e.IsClass || e.IsValueType || e.IsDelegate || e.IsEnum)
type Node =
    { K: string; N: string; Ar: int; Id: string; Auto: bool; Rqa: bool; Cases: string[]; Ctor: bool; Ents: Node[]
      Vals: {| N: string; Lit: bool; Ap: string[]; Id: string |}[]; Fields: string[]; Statics: string[] }
let loc (d: range) = sprintf "%s:%d" (Path.GetFileName d.FileName) d.StartLine
let rec node (asm: string) (e: FSharpEntity) : Node =
    let isMod = e.IsFSharpModule || e.IsNamespace
    let ln = e.LogicalName
    let ar = match ln.LastIndexOf '`' with -1 -> 0 | i -> (match Int32.TryParse(ln.Substring(i + 1)) with | true, n -> n | _ -> 0)
    let bare = match ln.LastIndexOf '`' with -1 -> ln | i -> ln.Substring(0, i)
    let fs = safe false (fun () -> e.IsFSharp)
    { K = (if e.IsNamespace then "ns" elif e.IsFSharpModule then "module" elif e.IsFSharpExceptionDeclaration then "exn" else "type")
      N = (if isMod then e.DisplayName else bare); Ar = ar; Id = ln + "@" + asm
      Auto = fs && hasAttr "AutoOpenAttribute" e.Attributes; Rqa = fs && hasAttr "RequireQualifiedAccessAttribute" e.Attributes
      Cases = (if fs && e.IsFSharpUnion then safe [||] (fun () -> [| for c in e.UnionCases -> c.Name |]) else [||])
      Ctor = not isMod && not e.IsFSharpExceptionDeclaration && constructible e
      Fields = (if fs && e.IsFSharpRecord then safe [||] (fun () -> [| for f in e.FSharpFields do if not f.IsStatic then yield f.Name |]) else [||])
      Statics = [||]
      Ents = (if isMod then [| for x in e.NestedEntities do if safe true (fun () -> x.IsNamespace || x.Accessibility.IsPublic) then yield node asm x |] else [||])
      Vals = (if e.IsFSharpModule then
                [| for v in safe (ResizeArray() :> System.Collections.Generic.IList<_>) (fun () -> e.MembersFunctionsAndValues) do
                     if not v.IsMember && v.Accessibility.IsPublic && not v.IsCompilerGenerated then
                         let ln = v.LogicalName
                         let ap = if ln.StartsWith "|" && ln.Length > 1 && ln.EndsWith "|" && ln <> "||" && ln <> "|||" then ln.Split([|'|'|], StringSplitOptions.RemoveEmptyEntries) |> Array.filter (fun x -> x <> "_") else [||]
                         yield {| N = ln; Lit = v.LiteralValue.IsSome; Ap = ap; Id = loc v.DeclarationLocation |} |]
              else [||]) }
let mutable counter = 0
let handle (line: string) =
    let doc = JsonDocument.Parse line
    let root = doc.RootElement
    let id = root.GetProperty("id").ToString()
    let dir = Path.Combine(Environment.GetEnvironmentVariable "NR_TMP", sprintf "p%d" (System.Threading.Interlocked.Increment &counter))
    Directory.CreateDirectory dir |> ignore
    let files =
        [| for f in root.GetProperty("files").EnumerateArray() do
             let p = Path.Combine(dir, f.GetProperty("name").GetString())
             File.WriteAllText(p, f.GetProperty("text").GetString())
             yield p |]
    let refs =
        match root.TryGetProperty "refs" with
        | true, r -> [| for x in r.EnumerateArray() -> "-r:" + x.GetString() |]
        | _ -> [||]
    let asm = match root.TryGetProperty "asm" with | true, a -> a.GetString() | _ -> "Probe"
    let args = Array.concat [ [| "--noframework"; "--targetprofile:netcore"; "--nowarn:3370"; "--warn:3"; "-o:" + Path.Combine(dir, asm + ".dll"); "--target:library" |]; baseRefs; refs ]
    match root.TryGetProperty "compile" with
    | true, c ->
        let out = c.GetString()
        let diags, exn =
            checker.Compile(Array.concat [ [| "fsc.exe"; "--noframework"; "--targetprofile:netcore"; "-o:" + out; "--target:library"; "--nointerfacedata-" |] |> Array.filter (fun a -> a <> "--nointerfacedata-"); baseRefs; refs; files ])
            |> Async.RunSynchronously
        JsonSerializer.Serialize {| Id = id; Errors = [| for d in diags do if d.Severity.IsError then yield sprintf "%s:%d FS%04d %s" (Path.GetFileName d.FileName) d.StartLine d.ErrorNumber d.Message |] |}
    | _ ->
    let opts =
        { ProjectFileName = Path.Combine(dir, asm + ".fsproj"); ProjectId = None; SourceFiles = files; OtherOptions = args
          ReferencedProjects = [||]; IsIncompleteTypeCheckEnvironment = false; UseScriptResolutionRules = false
          LoadTime = DateTime(2020,1,1); UnresolvedReferences = None; OriginalLoadReferences = []; Stamp = None }
    let res = checker.ParseAndCheckProject opts |> Async.RunSynchronously
    let uses =
        [| for u in res.GetAllUsesOfAllSymbols() do
             let r = u.Range
             let d = u.Symbol.DeclarationLocation
             let df, dl, dc = match d with Some d -> Path.GetFileName d.FileName, d.StartLine, d.StartColumn | None -> "", 0, 0
             let asmName = try u.Symbol.Assembly.SimpleName with _ -> ""
             let full = if asmName = asm then "" else (try u.Symbol.FullName with _ -> "?")
             yield {| F = Path.GetFileName r.FileName; L = r.StartLine; C = r.StartColumn; E = r.EndColumn; DF = df; DL = dl; DC = dc
                      K = kindOf u.Symbol; N = u.Symbol.DisplayName; A = asmName; Full = full; Def = u.IsFromDefinition; Open = u.IsFromOpenStatement |} |]
    let errs = [| for d in res.Diagnostics do if d.Severity.IsError then yield {| F = Path.GetFileName d.FileName; L = d.StartLine; Code = d.ErrorNumber; M = d.Message |} |]
    let envs =
        match root.TryGetProperty "env" with
        | true, e ->
            let names = [ for x in root.GetProperty("names").EnumerateArray() -> x.GetString() ] |> Set.ofList
            [| for q in e.EnumerateArray() do
                 let fn = q.GetProperty("file").GetString()
                 let ln = q.GetProperty("line").GetInt32()
                 let path = files |> Array.find (fun p -> Path.GetFileName p = fn)
                 let _, fr = checker.GetBackgroundCheckResultsForFileInProject(path, opts) |> Async.RunSynchronously
                 let details = prop (prop fr "details") "Value"
                 let scope = if details.GetType().Name.StartsWith "Tuple" then prop details "Item1" else details
                 let res = prop scope "ScopeResolutions"
                 let hit =
                     seqOf (prop res "CapturedNameResolutions")
                     |> Seq.filter (fun c -> let r = prop c "Range" :?> range in r.StartLine = ln && Path.GetFileName r.FileName = fn)
                     |> Seq.tryLast
                 match hit with
                 | Some c -> yield {| File = fn; Line = ln; Tables = box (envTables (prop c "NameResolutionEnv") names) |}
                 | None -> yield {| File = fn; Line = ln; Tables = box "none" |} |] |> box
        | _ -> null
    (try Directory.Delete(dir, true) with _ -> ())
    let tree =
        match root.TryGetProperty "tree" with
        | true, _ ->
            [| for a in res.ProjectContext.GetReferencedAssemblies() do
                 // the root holds namespaces' types flat: rebuild the nesting from the entities' own namespaces
                 yield {| Name = a.SimpleName; File = Option.defaultValue "" a.FileName
                          AutoOpens = [| for x in a.Contents.Attributes do if safe false (fun () -> x.AttributeType.LogicalName = "AutoOpenAttribute") then yield! [| for (_, v) in x.ConstructorArguments -> string v |] |]
                          Roots = [| for e in a.Contents.Entities do if e.IsNamespace || safe false (fun () -> e.Accessibility.IsPublic) then yield {| Ns = (match e.Namespace with Some n -> n | None -> ""); E = node a.SimpleName e |} |] |} |] |> box
        | _ -> null
    JsonSerializer.Serialize({| Id = id; Uses = uses; Errors = errs; Envs = envs; Tree = tree |}, JsonSerializerOptions(MaxDepth = 256))

[<EntryPoint>]
let main _ =
    let mutable line = Console.In.ReadLine()
    while not (isNull line) do
        let out = try handle line with e -> JsonSerializer.Serialize {| Id = "?"; Fail = e.ToString() |}
        Console.Out.WriteLine out
        Console.Out.Flush()
        line <- Console.In.ReadLine()
    0
