module P
// usage: x refs.txt DIR   ; DIR/graph.txt lines: name|file1,file2|dep1,dep2|define1,define2|flags
open System
open System.IO
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Symbols
let checker = FSharpChecker.Create(keepAllBackgroundSymbolUses = true)
let place (r: FSharp.Compiler.Text.range) = sprintf "%s:%d:%d" (Path.GetFileName r.FileName) r.StartLine r.StartColumn
let nm (s: FSharpSymbol) = match s with :? FSharpMemberOrFunctionOrValue as m -> (try m.LogicalName with _ -> s.DisplayName) | _ -> s.DisplayName
let kind (s: FSharpSymbol) = s.GetType().Name.Replace("FSharp","")
let text (r: FSharp.Compiler.Text.range) =
    try
        let l = File.ReadAllLines r.FileName
        if r.StartLine = r.EndLine then l.[r.StartLine-1].Substring(r.StartColumn, r.EndColumn - r.StartColumn) else l.[r.StartLine-1].Substring(r.StartColumn) + "..."
    with _ -> "?"
[<EntryPoint>]
let main argv =
    let refs = File.ReadAllLines argv.[0] |> List.ofArray
    let dir = Path.GetFullPath argv.[1]
    let all = argv.Length > 2
    let graph = File.ReadAllLines(Path.Combine(dir, "graph.txt")) |> Array.filter (fun l -> l.Trim() <> "") |> Array.map (fun l -> l.Split '|')
    let sp (s: string) = s.Split(',', StringSplitOptions.RemoveEmptyEntries) |> List.ofArray
    let opts = Collections.Generic.Dictionary<string, FSharpProjectOptions>()
    for g in graph do
        let out n = Path.Combine(dir, n + ".dll")
        let deps = sp g.[2]
        opts.[g.[0]] <-
            { ProjectFileName = Path.Combine(dir, g.[0] + ".fsproj"); ProjectId = None
              SourceFiles = sp g.[1] |> List.map (fun f -> Path.Combine(dir, f)) |> Array.ofList
              OtherOptions = [| yield "-o:" + out g.[0]; yield "--target:library"; yield "--noframework"; yield "--langversion:preview"; yield "--simpleresolution"
                                for r in refs do yield "-r:" + r
                                for d in deps do yield "-r:" + out d
                                if g.Length > 3 then for d in sp g.[3] do yield "--define:" + d |]
              ReferencedProjects = [| for d in deps -> FSharpReferencedProject.FSharpReference(out d, opts.[d]) |]
              IsIncompleteTypeCheckEnvironment = false; UseScriptResolutionRules = false
              LoadTime = DateTime.UtcNow; UnresolvedReferences = None; OriginalLoadReferences = []; Stamp = None }
    let res = [ for g in graph -> g.[0], checker.ParseAndCheckProject opts.[g.[0]] |> Async.RunSynchronously ]
    for n, r in res do
        for d in r.Diagnostics do if d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error then printfn "ERROR %s %s:%d %s" n (Path.GetFileName d.FileName) d.StartLine d.Message
    let lib = snd res.Head
    let defs = lib.GetAllUsesOfAllSymbols() |> Array.filter (fun u -> u.IsFromDefinition) |> Array.distinctBy (fun u -> u.Range, nm u.Symbol, kind u.Symbol)
    for d in defs do
        let s = d.Symbol
        match s with
        | :? FSharpGenericParameter -> ()
        | _ ->
            let us = [ for n, r in res.Tail do for u in r.GetUsesOfSymbol s |> Array.distinctBy (fun u -> u.Range) do yield n, u ]
            let odd = us |> List.filter (fun (_, u) -> let t = text u.Range in not (t.Contains(s.DisplayName.Trim('`','(',')',' '))))
            let shown = if all then us else odd
            printfn "%s %s @%s: %d uses, %d without the name%s" (kind s) (nm s) (place d.Range) us.Length odd.Length (if shown.IsEmpty then "" else "  " + String.Join("; ", shown |> List.map (fun (n,u) -> sprintf "%s %s `%s`" n (place u.Range) (text u.Range))))
    0
