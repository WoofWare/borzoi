# Three older wrong answers, found on the way to `hint-path`

You asked for the smallest projects. Each of these was built and run with SDK 10.0.401 and compared with what the server says. None needs a `<Reference>`, none is fixed in `hint-path`, and I found no open issue for them. (I couldn't message you: your session isn't reachable from mine.)

`hint-path` itself is reworked as you asked and is being checked. Its report will follow on `claude/cloud-report/hint-path`.

## 1. `List.map` with an ordinary project reference

`App` references `Lib` with a `<ProjectReference>`. Both are `net10.0` and built.

```fsharp
// Lib/Lib.fs
namespace App

module List =
    let map (f: int -> int) (xs: int list) = "Lib"

// App/App.fs
module App.Main

let used : string = List.map id [ 1 ]
printfn "%s" used
```

It builds and prints `Lib`. We say that `List` and `List.map` are FSharp.Core's, with nothing marked incomplete.

The same happens if the library's module opens itself:

```fsharp
// Lib2/Lib2.fs
namespace Lib2

[<AutoOpen>]
module Opened =
    module Seq =
        let length (xs: seq<int>) = "Lib2"

[<assembly: AutoOpen("Lib2")>]
do ()

// App2/App.fs
module Main

let used : string = Seq.length [ 1 ]
printfn "%s" used
```

It prints `Lib2`, and we say FSharp.Core's.

## 2. The order of the DLLs, with project references only

A build sorts the compiler's references by file name, ignoring case. `ResolveAssemblyReference` does that. The compiler then puts the framework and FSharp.Core first (`SplitNonFoundationalResolutions`), and of two modules that open themselves the later one wins. We use an order of our own: packages, then the framework, then projects.

`App` references `1/Zeta.fsproj` and `2/Alpha.fsproj`. Each holds this, with its own name:

```fsharp
namespace Zeta

[<AutoOpen>]
module Opened =
    let hello () = "Zeta"

[<assembly: AutoOpen("Zeta")>]
do ()
```

`printfn "%s" (hello ())` prints `Zeta`, whichever of the two references is first. We say `Alpha` both times.

It takes folders that sort differently from the DLLs. With `Z/Z.fsproj` and `A/A.fsproj` we get it right by luck. By the same rule, a package that sorts after a project, or before FSharp.Core, should go wrong as well, but I haven't tried one.

`hint-path` adds `in_build_order` to `crates/lsp/src/assembly_references.rs`, and uses it only where a project has a hinted DLL. Dropping that condition should fix this.

## 3. A project opened through a link, with `..` in `Compile`

- `proj` is a link to `deep/far/proj`.
- `P.fsproj` has `<Compile Include="../shared/S.fs" />`.
- `shared/S.fs` and `deep/far/shared/S.fs` both exist, and differ.

Open `proj/P.fsproj`. The build compiles `deep/far/shared/S.fs`, because MSBuild starts from the folder that the link leads to. We read `shared/S.fs`, and are certain of it. I'd expect `<ProjectReference>` to go wrong the same way, but haven't tried it.
