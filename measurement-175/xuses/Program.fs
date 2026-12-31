module P
open System.IO
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Symbols
let checker = FSharpChecker.Create(keepAllBackgroundSymbolUses = true)
let place (r: FSharp.Compiler.Text.range) = sprintf "%s:%d:%d" (Path.GetFileName r.FileName) r.StartLine r.StartColumn
let logical (s: FSharpSymbol) = match s with :? FSharpMemberOrFunctionOrValue as m -> (try m.LogicalName with _ -> s.DisplayName) | _ -> s.DisplayName
let run (refs: string list) (dir: string) (libSrc: string list) (appSrc: string list) (dll: string option) =
    let opts name srcs extra projs : FSharpProjectOptions =
        { ProjectFileName = Path.Combine(dir, name + ".fsproj"); ProjectId = None; SourceFiles = Array.ofList srcs
          OtherOptions = [| yield "-o:" + Path.Combine(dir, name + ".dll"); yield "--target:library"; yield "--noframework"; yield "--langversion:10.0"; yield "--simpleresolution"
                            for r in refs do yield "-r:" + r
                            yield! extra |]
          ReferencedProjects = Array.ofList projs; IsIncompleteTypeCheckEnvironment = false; UseScriptResolutionRules = false
          LoadTime = System.DateTime.UtcNow; UnresolvedReferences = None; OriginalLoadReferences = []; Stamp = None }
    let lib = opts "Lib" libSrc [||] []
    let app =
        match dll with
        | Some d -> opts "App" appSrc [| "-r:" + d |] []
        | None -> let o = Path.Combine(dir, "Lib.dll") in opts "App" appSrc [| "-r:" + o |] [ FSharpReferencedProject.FSharpReference(o, lib) ]
    let l = checker.ParseAndCheckProject lib |> Async.RunSynchronously
    let a = checker.ParseAndCheckProject app |> Async.RunSynchronously
    for r in [ l; a ] do for d in r.Diagnostics do if d.Severity = FSharp.Compiler.Diagnostics.FSharpDiagnosticSeverity.Error then printfn "ERROR %s" d.Message
    let appUses = a.GetAllUsesOfAllSymbols()
    let defs = l.GetAllUsesOfAllSymbols() |> Array.filter (fun u -> u.IsFromDefinition) |> Array.distinctBy (fun u -> u.Range, logical u.Symbol, u.Symbol.GetType())
    let mutable same, differ, total = 0, 0, 0
    for d in defs do
        match d.Symbol with
        | :? FSharpGenericParameter | :? FSharpParameter -> ()
        | :? FSharpEntity as e when e.IsNamespace -> ()
        | s ->
            let fs = a.GetUsesOfSymbol s |> Array.map (fun u -> place u.Range) |> Array.distinct |> Array.sort
            // the proposed key: a declaring place in common (signature's or implementation's) and the same name and kind
            let places (x: FSharpSymbol) = [ x.DeclarationLocation; x.SignatureLocation; x.ImplementationLocation ] |> List.choose id |> List.map string |> set
            let kind (x: FSharpSymbol) = x.GetType().Name
            let ours =
                appUses |> Array.filter (fun u -> kind u.Symbol = kind s && logical u.Symbol = logical s && not (Set.isEmpty (Set.intersect (places u.Symbol) (places s))))
                |> Array.map (fun u -> place u.Range) |> Array.distinct |> Array.sort
            total <- total + fs.Length
            if fs = ours then same <- same + 1
            else
                differ <- differ + 1
                printfn "  differs: %s %s at %s\n     F#   %A\n     key  %A" (kind s) (logical s) (place d.Range) fs ours
    printfn "%s %s: %d symbols the same, %d differ; F# finds %d uses in App" (Path.GetFileName dir) (if dll.IsSome then "through the DLL" else "from source") same differ total
[<EntryPoint>]
let main argv =
    let refs = File.ReadAllLines argv.[0] |> List.ofArray
    for dir, libs in [ argv.[1], [ "Sig.fsi"; "Sig.fs"; "Plain.fs" ]; argv.[2], [ "L.fs" ] ] do
        let l = libs |> List.map (fun f -> Path.Combine(dir, "lib", f))
        let a = [ Path.Combine(dir, "app", "Use.fs") ]
        run refs dir l a None
        run refs dir l a (Some(Path.Combine(dir, "out", "Lib.dll")))
    0
