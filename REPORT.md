# How right is borzoi on F# code by other people? (third version)

**Correction for #2465:** web applications have two obstacles, not one. The second version said that applying the SDK's `Remove` would bring them back. It wouldn't: see point 1.

This is `main` at `9dddaa8`, on Linux, with .NET SDK 10.0.401. 18 projects have figures; the rest are running. Nothing in the product changes.

## What matters most

1. **Every ASP.NET Core application is refused, for two reasons that both have to go (#2465).** `<Project Sdk="Microsoft.NET.Sdk.Web">` with two files is enough. 22 of the 24 web, Razor and Blazor projects that name their files are refused, on SDK 8 and SDK 10.
   - The SDK says `<Compile Remove="wwwroot\**" />` (`Sdk.StaticWebAssets.StaticAssets.ProjectSystem.props`, line 48). We don't apply that, and give up on the project.
   - Without that line (`EnableDefaultContentItems=false`), the project is read, but **still no library name is answered**. `Microsoft.NET.Sdk.Publish.targets`, line 195, gives every `ProjectReference` a default: `<GlobalPropertiesToRemove>%(GlobalPropertiesToRemove);WebPublishProfileFile</GlobalPropertiesToRemove>`. We then distrust the whole reference list, say "no specific cause was recorded", and answer nothing from any library. Adding just that `ItemDefinitionGroup` to a plain project takes it from 5 library names answered of 6 to none, though it has no project reference. The Worker SDK imports the same file, so it loses its library names too.
2. **A framework symbol in one file refuses the project (#1254).** Library names go from answered to none; names of the same project fall by about a third, because each file is read alone.
3. **When we do read a project, we are almost never wrong, but answer only half its names:** 51%, against 68% on our own corpus (#1783). Two causes that our corpus doesn't show cost the most, and I found no issue for either: nothing inside a member of `type T with` is answered, and opening a module that has a signature file loses even `|>` and `Some` for the rest of that file.
4. **The parser is in very good shape.** Of 12,541 files, 12,471 give F#'s tree, none gives a different tree, and 31 are rejected that F# accepts, for about 12 reasons.
5. **No crash or hang.** The slowest request took 4.9 s, on a busy machine; memory stayed at 310 MB over 1,600 requests on Suave.

## What a user gets today

I asked the server about each of the 840 project files in the 43 repositories (most aren't restored, which doesn't affect these reasons except where I say). 43 name no source file that exists.

| why the project is refused | projects | repositories | issue |
|---|---|---|---|
| a file reads a symbol that the SDK may define | 62 | 23 | #1254 |
| `Remove="wwwroot\**"` in the web SDK | 22 | 5 | #2465 |
| an old-style project, which imports `$(MSBuildExtensionsPath)` or `$(FSharpTargetsPath)` | 22 | 4 | |
| a condition on `$(EnableDefaultItems)` | 12, all tiny | 1 | |
| a Compile item isn't there: made by a build, or downloaded | 10 | 6 | |
| `OtherFlags` holds a switch we don't recognise | 6 | 2 | #2463 for the slash |
| `$(IntermediateOutputPath)`: a project that uses FsLex or FsYacc | 3 | 2 | #1028 |
| a condition on `IsTargetFrameworkCompatible` | 1 (IcedTasks) | 1 | |
| a file isn't UTF-8 | 1 (Deedle) | 1 | #2468 |

What refusal costs, measured on the same sample of names with and without it (the last column applies that share to all the names we'd get right):

| project | library names: with symbols → today | own names: with symbols → today | names lost |
|---|---|---|---|
| Giraffe | 221 → 0 of 338 | 325 → 207 of 399 | about 2,800 |
| Falco | 76 → 0 of 212 | 191 → 141 of 252 | about 900 |
| Argu | 230 → 0 of 335 | 405 → 350 of 568 | about 2,200 |
| Expecto | 264 → 0 of 529 | 708 → 476 of 946 | about 3,600 |
| FsCheck | 411 → 0 of 653 | 737 → 468 of 1,107 | about 5,100 |

Reasons that don't refuse the project, but lose its references:
- **A C# project reference isn't read (#2279)**, and then no library name is answered at all, `List.map` included: MathNet's F# part falls from 154 to 0 of 383. FParsec, Hopac and TypeShape have one too.
- **`UseArtifactsOutput`** moves `obj/`, and we look only beside the project. Fantomas sets it. No issue found (#1611 is near).
- **`<Reference>` with a `<HintPath>`** isn't read, and we don't say so. No issue found.

**Deedle:** one byte of a comment (a dash in Windows-1252) makes a file "unreadable", and that refuses the project. F# reads it.

## Figures

"How run": `as is`, or what I had to supply. `symbols`: the symbols MSBuild gives fsc. `flags`: `OtherFlags` emptied. `package`: the C# project replaced by its package.

| project | how run | names | right | wrong | no answer | right |
|---|---|---|---|---|---|---|
| Giraffe | symbols | 6200 | 4474 | 0 | 1726 | 72% |
| Prime (Nu game engine) | as is | 31816 | 22188 | 6 | 9622 | 70% |
| Argu | symbols | 7701 | 4978 | 0 | 2723 | 65% |
| FSharpx.Collections | as is | 17601 | 11291 | 2 | 6308 | 64% |
| Unquote | as is | 6122 | 3778 | 3 | 2341 | 62% |
| FsCheck | symbols | 14326 | 8606 | 9 | 5711 | 60% |
| Expecto | symbols | 11840 | 7073 | 8 | 4759 | 60% |
| Hedgehog | as is | 14126 | 8402 | 0 | 5724 | 59% |
| MathNet.Numerics.FSharp | package | 6321 | 3730 | 0 | 2591 | 59% |
| Oxpecker | as is | 7015 | 4069 | 0 | 2946 | 58% |
| Dapper.FSharp | as is | 19683 | 11258 | 0 | 8425 | 57% |
| FParsec | flags | 15575 | 7932 | 0 | 7643 | 51% |
| Falco | symbols | 3746 | 1884 | 0 | 1862 | 50% |
| DiffSharp.Core | as is | 41561 | 19104 | 0 | 22457 | 46% |
| FSharpLint.Core | as is | 29412 | 12270 | 3 | 17139 | 42% |
| Paket.Core | as is | 70352 | 25681 | 0 | 44671 | 37% |
| Donald | as is | 1507 | 532 | 0 | 975 | 35% |
| FSharp.Control.TaskSeq | as is | 8147 | 2321 | 0 | 5826 | 28% |

Not comparable: Hopac, TypeShape (a C# project reference), FsYacc.Core (generated sources). Not built: FAKE's process library, FsPickler, Chiron, Legivel, Farkle (each fails under SDK 10).

## Wrong answers

| what goes wrong | uses | where | issue |
|---|---|---|---|
| a type parameter named again in an interface's member | 10 | Prime, FSharpx.Collections, FSharpLint | none found; #1857 is near |
| an extension's overload is missed | 12 | FsCheck, Unquote | #2114 |
| `open FSharp.Core` is ignored | 7 | Expecto | #2212 |
| the project's own auto-opened `module Array` loses to the library's | 1 | Expecto | none found; #2142 is near |
| an active pattern whose body is `function` | 1 | FSharpLint | #2156 |
| a hover shows `'a` where the type isn't known | 1 | FSharpLint | none found |

```fsharp
// 1. F# places the second 'K at itself, we at the type's. Ours is arguably more useful.
type M<'K>() =
    interface System.Collections.Generic.IEqualityComparer<'K> with
        member _.Equals(a: 'K, b: 'K) = false
        member _.GetHashCode(a: 'K) = 0
// 2.
let isRecord (ty: System.Type) = Microsoft.FSharp.Reflection.FSharpType.IsRecord(ty, true)
// 3. We say Level.Error.
type Level = | Warn | Error
module M =
    open FSharp.Core
    let f x = match x with Ok y -> Ok y | Error e -> Error e
// 4. We say FSharp.Core's Array (or System.Array after `open System`).
[<AutoOpen>]
module Helpers =
    module Array =
        let twice (a: int array) = Array.append a a
let g (a: int array) = Array.twice a
// 5. We take `count` for a new name.
let (|MoreThan|_|) name most = function
    | (n, xs) when List.length xs > most && n = name -> Some ()
    | _ -> None
let check name count call = match call with MoreThan name count -> true | _ -> false
// 6. Hovering a later use of `all` shows AggregateException -> list<'a>.
let all (e: System.AggregateException) = Seq.toList e.InnerExceptions
```

Not our mistakes: FCS calls `Nullable`'s constructor `System..ctor`, and the comparator doesn't allow for it (4 in FsCheck, already taken out above). Debatable: in `make::s0`, a request at the first `:` answers for `make`, which ends there.

## Names with no answer

156,000 names over these projects, each given one cause by its recorded reason and its place in the file:

| cause | names | share | issue |
|---|---|---|---|
| after `open` of one of the project's own modules (`List.map`, `string`, `int`) | 42,000 | 27% | #1981 |
| a member of a value, which needs the value's type | 27,000 | 17% | #794, #795, #801 |
| **anything inside a member of `type T with`, even a local `let`** | 21,000 | 13% | none found; #67 is about naming them |
| **an unqualified name or operator, mostly after `open` of a module with a signature file** | 15,000 | 10% | none found |
| a namespace, module or type before a dot | 8,500 | 5% | #1783 |
| a type parameter | 6,300 | 4% | #1783 |
| a name in an `open`, `namespace` or `module` line | 6,200 | 4% | |
| a name inside a signature file | 5,900 | 4% | #1783 |
| a record field's label | 4,400 | 3% | #1783, #802 |

- The signature file row is tested on Paket: without `Logging.fsi`, 32,586 names are answered instead of 25,681. In projects with no signature file, about 3,000 names of that row have a cause I haven't found.
- DiffSharp has 14,000 of the 21,000 names in extensions, but 15 projects have some.

```fsharp
type Tensor with                       // nothing below is answered, int and x included
    member t.Plain(a: int) =
        let x = a
        defaultArg (Some x) 0
```

## Code that F# accepts and our parser doesn't

Each is reduced, and F#'s parser accepts each. The files come from FSharpPlus, B2R2, Fable, Unquote, Equinox and WebSharper; those marked F are among Fantomas's test cases.

```fsharp
let f x = g x : 'T when 'T : comparison                 // #2462
let x = (f none<int>: int option)                       // `>:`
let f a b = AST.(mod) a b
let (<@@ @@>) x = x
let x = {| f 1 with Age = 41 |}                         // F
[<DllImport("x")>] extern int f(byte[] | null value)    // F
let x = { new IDisposable                               // F
          interface Meh with member x.Blur = () }
#help  List.map                                         // F
type T() =                                              // F; #2162
    [<DllImport("x")>] extern int F(int x)
type B() =
    member this.X = 1
     member this.Y = 2                                  // further right than X; the same for `module`
type Rrrr = {
    Q : int }                                           // `}` exactly under `{`
    with member x.P = 1
```

`Some 64<bit>` as a pattern makes the parser's own consistency check panic. Users don't get that check, but the literal is missing from the pattern's view.

## Counts for #1254

`counts.jsonl` holds the output of `count_unknown_names.py` (my copy is beside it) over 840 projects: 807 evaluate, 71 read a name that we can't decide, in 23 repositories; at most 5 names each. I changed the script in one place: borzoi leaves `TRACE` undecided unless the project writes it, which moves one project. The prototype's run is next.

## What I'd fix first

1. Both web obstacles together (#2465): every ASP.NET Core application comes back.
2. #1254, for a tenth of the projects.
3. #1981: 42,000 names, the most of any cause.
4. Members of `type T with`: 21,000 names, and locals and parameters need nothing new.
5. `open` of a module with a signature file: up to 15,000.
6. Small and cheap: a file that isn't UTF-8, #2463, #2212.
