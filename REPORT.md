# How right is borzoi on F# code by other people? (fourth version)

**Correction for #2465:** web applications have two obstacles, not one. The second version said that applying the SDK's `Remove` would bring them back. It wouldn't: see point 1.

This is `main` at `9dddaa8`, on Linux, with .NET SDK 10.0.401. 19 projects have figures; four more are running. Nothing in the product changes.

## What matters most

1. **Every ASP.NET Core application is refused, for two reasons that both have to go (#2465).** `<Project Sdk="Microsoft.NET.Sdk.Web">` with two files is enough. 22 of the 24 web, Razor and Blazor projects that name their files are refused, on SDK 8 and SDK 10.
   - The SDK says `<Compile Remove="wwwroot\**" />` (`Sdk.StaticWebAssets.StaticAssets.ProjectSystem.props`, line 48). We don't apply that, and give up on the project.
   - Without that line (`EnableDefaultContentItems=false`), the project is read, but **still no library name is answered**. `Microsoft.NET.Sdk.Publish.targets`, line 195, gives every `ProjectReference` a default: `<GlobalPropertiesToRemove>%(GlobalPropertiesToRemove);WebPublishProfileFile</GlobalPropertiesToRemove>`. We then distrust the whole reference list, say "no specific cause was recorded", and answer nothing from any library. Adding just that `ItemDefinitionGroup` to a plain project takes it from 5 library names answered of 6 to none, though it has no project reference. The Worker SDK imports the same file, so it loses its library names too.
2. **A framework symbol in one file refuses the project (#1254).** Library names go from answered to none; names of the same project fall by about a third, because each file is read alone.
3. **When we do read a project, we are almost never wrong, but answer only half its names:** 50%, against 68% on our own corpus (#1783). Four causes that need no new inference cost over 100,000 of the 177,000: #1981, #2466, #2467, and members whose type is written down.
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
| Suave | as is | 44492 | 20617 | 0 | 23875 | 46% |
| Paket.Core | as is | 70352 | 25681 | 0 | 44671 | 37% |
| Donald | as is | 1507 | 532 | 0 | 975 | 35% |
| FSharp.Control.TaskSeq | as is | 8147 | 2321 | 0 | 5826 | 28% |

Not comparable: Hopac, TypeShape (a C# project reference), FsYacc.Core (generated sources). Not built: FAKE's process library, FsPickler, Chiron, Legivel, Farkle (each fails under SDK 10).

## Wrong answers

| | what goes wrong | uses | where | issue |
|---|---|---|---|---|
| 1 | a type parameter named again in an override or an interface's member | 10 | Prime, FSharpx.Collections, FSharpLint | none; I'd change the comparator, not the answer |
| 2 | an extension's overload is missed | 12 | FsCheck, Unquote | #2114 |
| 3 | `open FSharp.Core` is ignored | 7 | Expecto | #2212 |
| 4 | the project's own auto-opened `module Array` loses to the library's | 1 | Expecto | none found; #2142 is near |
| 5 | an active pattern whose body is `function` | 1 | FSharpLint | #2156 |
| 6 | a hover shows `'a` where the argument's type isn't known | 1 | FSharpLint | none found |

**1. F# moves the type parameter.**
```fsharp
type A<'K>() =
    interface System.IEquatable<'K> with
        member _.Equals(a: 'K) = false      // F# says this 'K is declared here; we say on the first line
```
- F#'s rule is `CheckPatterns.fs`, line 119, `TcSimplePat`: where a parameter is annotated with a bare `'K` and its expected type is already a type variable, F# calls `typedTp.SetIdent(untypedIdent)`, "Ensure the untyped typar name sticks". The expected type is known only for an override or an interface's member, from the slot. `SetIdent` gives that copy of the class's `'K` the annotation's place as well as its name.
- My grid agrees: it happens for interface members and for overrides of a base class. It doesn't for an ordinary member, `'K list`, a return type, or an annotation in the body. With two parameters `a: 'K, b: 'K`, both are placed at the second.
- It is the same type parameter to the compiler, so our answer is the useful one. FCS's place is a side effect.

**4. The project's own `Array` (or `List`, or `Seq`) in an auto-opened module.**
```fsharp
[<AutoOpen>]
module Helpers =
    module Array =
        let twice (a: int array) = Array.append a a
let g (a: int array) = Array.twice a        // F#: Helpers.Array. We say FSharp.Core's Array.
```
- After `open System` we say the type `System.Array` instead. `twice` itself is answered rightly; only `Array` is wrong.
- F#'s rule is `NameResolution.fs`, `ResolveExprLongIdentPrim`, line 3635: `moduleSearch ad () +++ tyconSearch ad +++ envSearch`. It tries every module of the name that is in scope, newest first, and takes the first one that has the rest of the path. Only then does it try types. So the newest `Array` that has `twice` wins.

**6. A property with a generic .NET type, given to a generic function.**
```fsharp
let all (e: System.AggregateException) = Seq.toList e.InnerExceptions
let use1 = all                              // hover says AggregateException -> list<'a>; F# says list<exn>
```
- Also `Seq.tryLast` of an `IList<T>` property, and `Seq.toList` of an `IEnumerable<string>` property. An array, a string, a `List<int>` parameter or a method's result is fine (shown rightly, or not shown).
- F# unifies `seq<'T>` with the property's type, so `'T` is solved. We don't know the property's type, leave `'T` open, and then generalise it. A variable that meets an argument of unknown type mustn't be generalised: the type has to be withheld.

The programs for 2, 3 and 5:
```fsharp
let isRecord (ty: System.Type) = Microsoft.FSharp.Reflection.FSharpType.IsRecord(ty, true)   // 2
type Level = | Warn | Error                                                                    // 3: we say Level.Error
module M =
    open FSharp.Core
    let f x = match x with Ok y -> Ok y | Error e -> Error e
let (|MoreThan|_|) name most = function                                                        // 5: we take `count` for a new name
    | (n, xs) when List.length xs > most && n = name -> Some ()
    | _ -> None
let check name count call = match call with MoreThan name count -> true | _ -> false
```

Not our mistakes: FCS calls `Nullable`'s constructor `System..ctor`, and the comparator doesn't allow for it (4 in FsCheck, already taken out above). Debatable: in `make::s0`, a request at the first `:` answers for `make`, which ends there.

## Names with no answer

177,000 names over 19 projects, each given one cause by its recorded reason and its place in the file:

| cause | names | share | issue |
|---|---|---|---|
| after `open` of one of the project's own modules (`List.map`, `string`, `int`) | 52,000 | 29% | #1981 |
| a member of a value | 29,000 | 17% | split below |
| anything inside a member of `type T with`, even a local `let` | 21,000 | 12% | #2466 |
| an unqualified name or operator, nearly all after `open` of a module with a signature file | 17,000 | 10% | #2467 |
| a namespace, module or type before a dot | 9,100 | 5% | #1783 |
| a name inside a signature file | 7,000 | 4% | #1783 |
| a name in an `open`, `namespace` or `module` line | 6,800 | 4% | |
| a type parameter | 6,400 | 4% | #1783 |
| a record field's label | 5,100 | 3% | #1783, #802 |
| in a type whose custom operations aren't known | 4,100 | 2% | |
| `&&` and `||`, **everywhere** | 1,900 | 1% | none found |

Paket shows what #2467 is worth: without `Logging.fsi`, 32,586 names are answered instead of 25,681.

### The unqualified names that I hadn't traced

There were about 1,500, not 3,000 (B2R2 was in that count by mistake: I had compared it before it was built). They are scattered, not whole files:
- **A generic class made without `new` is never answered:** `HashSet<string>()`, `List<int>()`, `ResizeArray<string>()`, `Dictionary<int, int>()`. `StringBuilder()`, `Uri("…")` and `new …` are fine. Most of about 640 names.
- **`&&` and `||` are never answered**, in any file: `let f a b = a && b` is enough. They have the row above now.
- The rest (about 500) are a capitalised name before a dot, as in `Matrix<'T>.Build`, and `|>`, `+` and `*` in a few files. I haven't found one rule for those.

### Members of a value, by why the type isn't known

**A third of these need no inference: the type is written at the parameter** (`ctx: HttpContext`, then `ctx.Response`). What stops us is where the use is, or whose member it is. Each use has one row, the first that fits:

| where the use is | names | share | of these, type written at the parameter |
|---|---|---|---|
| **in a member of a type**: inference doesn't enter those bodies | 11,000 | 37% | 2,800 |
| a library's member, in code that inference walks (an overload, or the value's type isn't known) | 6,800 | 23% | 2,200 |
| **a member of one of the project's own types**, even `r.N` of a record | 5,500 | 18% | 2,600 |
| in a loop | 1,600 | 5% | 270 |
| in an `if` without `else` | 1,500 | 5% | 540 |
| in a computation expression | 890 | 3% | 170 |
| in a record `{ … }` | 870 | 3% | 320 |
| in `try` | 780 | 3% | 210 |
| in a list or array `[ … ]` | 370 | 1% | 160 |
| in `lazy`, `function` or an interpolated string | 350 | 1% | 100 |

```fsharp
type R = { N : int }
let a (r: R) = r.N                                     // not answered: the project's own type
type C() = member _.M(s: string) = s.Length            // not answered: a member's body
let b (s: string) = [ s.Length ]                       // not answered; the same for task { }, try, if without else
let c (s: string) = s.Length                           // answered
```

The same names by how the value is bound, for when those rows are done:

| the value is | names | share |
|---|---|---|
| a function's parameter, type written | 6,500 | 22% |
| `let x =` a call | 6,000 | 20% |
| a lambda's parameter | 2,500 | 8% |
| bound in a `match` case | 2,400 | 8% |
| an expression, `f().X` or `xs.[i]` | 2,200 | 7% |
| a member's parameter, type written | 2,100 | 7% |
| a function's parameter, no type written | 1,400 | 5% |
| `let x =` a block with its own `let` | 950 | 3% |
| a `for … in` variable | 640 | 2% |
| `let x =` a name or path; an `if`; a `match`; `new` | 2,100 | 7% |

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

## The method

Everything is on `claude/other-authors-study` (not for merging). `study/README.md` says how to repeat it, `study/projects.tsv` has each project's pin and what it needs, `study/small/` has the small programs. In short:
- **Right, wrong, no answer:** `borzoi-corpus-diff` over each project, with F#'s uses from `fcs-dump`. `study/compare.sh run ROOT`, then `table`. Two runs of one build gave the same figures.
- **Causes:** `study/table.py` reads the manifest: the recorded reason first, and for `type T with`, the lines of its members. The rows for #2467 and "after `open`" are inferred from the reason, not proved name by name.
- **Today against with symbols:** a second server without help is asked to hover on the same names, a sample of one in seven.
- **Why a project is refused:** the released server's own message, for each of the 840 project files.
- **Parser:** the `fcs_divergence` sweep over every `.fs` and `.fsi` file of the repositories, without Fable's copy of the F# compiler. Half of the files are Fantomas's small test cases.
- **After a fix lands:** put the study's commit on top of it, `run`, `table`, and compare. For #1254, set `ASIS=1`.

**Changed in the projects:** `global.json` moved away (they run on SDK 10); B2R2 targets net10 instead of net11; Fantomas's artifacts layout off; Deedle's odd byte replaced; MathNet's C# project replaced by its package.

**Not checked:** find-references and hover on Paket, Suave, DiffSharp and the other large ones only on the unedited text (the harness's second copy, with non-ASCII text, doesn't fit in memory there); Windows and macOS; other SDKs, but for the web SDK. No subagent has looked at this: nothing in the product changed.

## What I'd fix first

1. Both web obstacles together (#2465): every ASP.NET Core application comes back.
2. #1254, for a tenth of the projects.
3. #1981: 52,000 names, the most of any cause.
4. #2466, 21,000, and #2467, up to 17,000.
5. Members of the project's own types, and inference in members' bodies: up to 16,000 names together, 5,400 of them with the type written down.
6. Small and cheap: #2468, #2463, #2212, `&&` and `||`, `HashSet<string>()`.
