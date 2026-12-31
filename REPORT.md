# How right is borzoi on F# code by other people? (sixth version)

**New in this version:** the #1254 prototype's run (its own section), and three new wrong answers that it turned up: 8, 9 and 10.

**Withdrawn: wrong answer 7 (#2472). It was my mistake, and SDK 11 projects are not affected.** With the real FSharp.Core 11.0.101 from nuget.org, borzoi gets both programs right (13 library names right, none wrong). My package folder held a copy of 11.0.101 with no DLL in it: one of my first scripts restored into it from the devshell's offline source. So borzoi had no FSharp.Core at all in B2R2, and F#'s compiler used its own. I should have looked at the package before I blamed its version. Only B2R2 was affected. I've measured it again with the real package: 69% right, and those 28 wrong answers are gone.

**The packages are sound now, checked against the builds.** For each of the 23 projects, and FsToolkit.ErrorHandling, I compared the DLLs that borzoi read with those that the real build hands fsc (`ReferencePathWithRefAssemblies`): the same set, by file name, in every one. The one difference is FParsec's own C# project, which our helper compiles itself under another file name. What is left of #2472 is much smaller: see 7 below.

**Correction for #2465:** web applications have two obstacles, not one. The second version said that applying the SDK's `Remove` would bring them back. It wouldn't: see point 1.

This is `main` at `9dddaa8`, on Linux, with .NET SDK 10.0.401. 23 projects have figures, over 522,000 names. Nothing in the product changes.

## What matters most

1. **Every ASP.NET Core application is refused, for two reasons that both have to go (#2465).** `<Project Sdk="Microsoft.NET.Sdk.Web">` with two files is enough. 22 of the 24 web, Razor and Blazor projects that name their files are refused, on SDK 8 and SDK 10.
   - The SDK says `<Compile Remove="wwwroot\**" />` (`Sdk.StaticWebAssets.StaticAssets.ProjectSystem.props`, line 48). We don't apply that, and give up on the project.
   - Without that line (`EnableDefaultContentItems=false`), the project is read, but **still no library name is answered**. `Microsoft.NET.Sdk.Publish.targets`, line 195, gives every `ProjectReference` a default: `<GlobalPropertiesToRemove>%(GlobalPropertiesToRemove);WebPublishProfileFile</GlobalPropertiesToRemove>`. We then distrust the whole reference list, say "no specific cause was recorded", and answer nothing from any library. Adding just that `ItemDefinitionGroup` to a plain project takes it from 5 library names answered of 6 to none, though it has no project reference. The Worker SDK imports the same file, so it loses its library names too.
2. **A framework symbol in one file refuses the project (#1254).** Library names go from answered to none; names of the same project fall by about a third, because each file is read alone.
3. **When we do read a project, 1 answer in 6,700 is wrong, but we answer only half the names:** 49%, against 68% on our own corpus (#1783). Four causes that need no new inference cost over 145,000 of the 268,000: #1981, #2466, #2467, and members whose type is written down (#2471).
   - **The most serious wrong answer is in ordinary code:** `Result.map` goes to FSharp.Core's function where the project's own auto-opened module defines it (4 below).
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
| B2R2.MiddleEnd.BinGraph | as is | 9508 | 6558 | 4 | 2946 | 69% |
| Argu | symbols | 7701 | 4978 | 0 | 2723 | 65% |
| FSharpx.Collections | as is | 17601 | 11291 | 2 | 6308 | 64% |
| Unquote | as is | 6122 | 3778 | 3 | 2341 | 62% |
| FsCheck | symbols | 14326 | 8606 | 9 | 5711 | 60% |
| Expecto | symbols | 11840 | 7073 | 8 | 4759 | 60% |
| Hedgehog | as is | 14126 | 8402 | 0 | 5724 | 59% |
| MathNet.Numerics.FSharp | package | 6321 | 3730 | 0 | 2591 | 59% |
| Oxpecker | as is | 7015 | 4069 | 0 | 2946 | 58% |
| Dapper.FSharp | as is | 19683 | 11258 | 0 | 8425 | 57% |
| Deedle | odd byte replaced | 50766 | 25858 | 2 | 24906 | 51% |
| FParsec | flags | 15575 | 7932 | 0 | 7643 | 51% |
| Fantomas.Core | `obj/` moved back | 37145 | 18650 | 1 | 18494 | 50% |
| Falco | symbols | 3746 | 1884 | 0 | 1862 | 50% |
| DiffSharp.Core | as is | 41561 | 19104 | 0 | 22457 | 46% |
| Suave | as is | 44492 | 20617 | 0 | 23875 | 46% |
| FSharpLint.Core | as is | 29412 | 12270 | 3 | 17139 | 42% |
| Paket.Core | as is | 70352 | 25681 | 0 | 44671 | 37% |
| FSharpPlus | symbols | 66895 | 23709 | 0 | 43186 | 35% |
| Donald | as is | 1507 | 532 | 0 | 975 | 35% |
| FSharp.Control.TaskSeq | as is | 8147 | 2321 | 0 | 5826 | 28% |
| **all** | | **521857** | **254963** | **38** | **266856** | **49%** |

Not comparable: Hopac, TypeShape (a C# project reference), FsYacc.Core (generated sources). Not built: FAKE's process library, FsPickler, Chiron, Legivel, Farkle (each fails under SDK 10).

## Wrong answers

| | what goes wrong | uses | where | issue |
|---|---|---|---|---|
| 1 | a type parameter named again in an override or an interface's member | 14 | Prime, B2R2, FSharpx.Collections, FSharpLint | the comparator will accept ours |
| 2 | an extension's overload is missed | 12 | FsCheck, Unquote | #2114 |
| 3 | `open FSharp.Core` is ignored | 7 | Expecto | #2212 |
| 4 | the project's own auto-opened `module Array` or `Result` loses to the library's | 1, and 93 in FsToolkit.ErrorHandling (not one of the 23): 43 uses of `map`, `mapError` and `bind`, and 50 of `Result` | Expecto | #2473 |
| 5a | an active pattern whose body is `function` | 2 | FSharpLint, Deedle | #2156 |
| 5b | an active pattern from an opened or auto-opened module: its argument is taken for a new name | 2 | Deedle, Fantomas | #1989 for a module that opens itself; the forms with a written `open` or a signature file are more |
| 6 | a hover shows `'a` where the argument's type isn't known | 1 | FSharpLint | #2470 |
| 8 | a library's module takes the name of its type | 84, not in the 23 | FSharp.Data's tests | none found; #2206 is near |
| 9 | the project's module wins over a library's that is opened later | 8, not in the 23 | FsCheck's tests | none found; #1778 is near |
| 10 | an internal of a library that makes the project its friend | 5, not in the 23 | FsCheck's tests | #999 |
| 7 | **withdrawn** as I first put it; what is left: `List` and `Array` mean .NET's types when the references hold no FSharp.Core | none in a sound project | | #2472 |

**1. F# moves the type parameter.**
```fsharp
type A<'K>() =
    interface System.IEquatable<'K> with
        member _.Equals(a: 'K) = false      // F# says this 'K is declared here; we say on the first line
```
- F#'s rule is `CheckPatterns.fs`, line 119, `TcSimplePat`: where a parameter is annotated with a bare `'K` and its expected type is already a type variable, F# calls `typedTp.SetIdent(untypedIdent)`, "Ensure the untyped typar name sticks". The expected type is known only for an override or an interface's member, from the slot. `SetIdent` gives that copy of the class's `'K` the annotation's place as well as its name.
- My grid agrees: it happens for interface members and for overrides of a base class. It doesn't for an ordinary member, `'K list`, a return type, or an annotation in the body. With two parameters `a: 'K, b: 'K`, both are placed at the second.
- It is the same type parameter to the compiler, so our answer is the useful one. FCS's place is a side effect.

**4** (checked again with sound packages and FsToolkit's real symbols: the same 93; and the small program is wrong with FSharp.Core 6.0.4, 10.1.401 and 11.0.102 alike). **The project's own `Array` (or `List`, or `Seq`) in an auto-opened module.**
```fsharp
[<AutoOpen>]
module Helpers =
    module Array =
        let twice (a: int array) = Array.append a a
let g (a: int array) = Array.twice a        // F#: Helpers.Array. We say FSharp.Core's Array.
```
- After `open System` we say the type `System.Array` instead. Here `twice` is answered rightly, and only `Array` is wrong.
- **If the library has a function of that name too, the function is wrong as well.** With this in the project, `Result.map` in every later file of namespace `N` goes to FSharp.Core's:
  ```fsharp
  [<AutoOpen>]
  module N.Shims
  module Result =
      let map (f: int -> int) (x: int) = f x
  ```
- F#'s rule is `NameResolution.fs`, `ResolveExprLongIdentPrim`, line 3635: `moduleSearch ad () +++ tyconSearch ad +++ envSearch`. It tries every module of the name that is in scope, newest first, and takes the first one that has the rest of the path. Only then does it try types. So the newest `Array` that has `twice` wins.

**6. A property with a generic .NET type, given to a generic function.**
```fsharp
let all (e: System.AggregateException) = Seq.toList e.InnerExceptions
let use1 = all                              // hover says AggregateException -> list<'a>; F# says list<exn>
```
- Also `Seq.tryLast` of an `IList<T>` property, and `Seq.toList` of an `IEnumerable<string>` property. An array, a string, a `List<int>` parameter or a method's result is fine (shown rightly, or not shown).
- F# unifies `seq<'T>` with the property's type, so `'T` is solved. We don't know the property's type, leave `'T` open, and then generalise it. A variable that meets an argument of unknown type mustn't be generalised: the type has to be withheld.

**7. No FSharp.Core among the references.** A project can be compiled so, because fsc then uses its own copy. We don't know that, find no `List` module, and take the name for .NET's `List`, though we should give no answer:
```fsharp
open System.Collections.Generic
let f (acc: int list) = acc |> List.toArray     // we say System.Collections.Generic.List
```

**8. A library's module takes the name of a type** (84 names in FSharp.Data's tests). The library has a type and a module of one name. We say the module and F# says the type, in two cases:
```fsharp
// the library
namespace L
type D = { X: int }
type U = | P | Q of int
[<AutoOpen>]
module Ext =
    type D with static member Parse (s: string) = { X = s.Length }
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module D = let x (d: D) = d.X
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module U = let z (u: U) = u
// the project, after `open L`
let a = D.Parse "x"         // D is the type: only it has Parse, as an extension
let b = U.P.ToString()      // U is the type. `U.P` alone is right.
```
- We give no answer for `Parse` or `P`, so only the first name is wrong. The real code is `HtmlDocument.Parse html` and `JsonValue.Null.InnerText()`.
- F#'s rule is the one in 4: a module counts only if it has the rest of the path. #2206 is the same mistake by another route. I found no issue for these two.

**9. The order of two `open`s is ignored when the project and a library both have the module** (8 names in FsCheck's tests). This names the wrong function in ordinary code:
```fsharp
module Other.A
open T                      // the project's own namespace, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We say the project's.
```
- It's the same without `open T`, in a file that is itself in the namespace `T`. With the `open`s the other way round we're right. Near #1778; I found no issue for it.

**10. A static member of a library's internal type or an internal static member,** where the library names the project in `InternalsVisibleTo`: `Random.Next2 3` goes to `System.Random`, and `Result.Both` to FSharp.Core's `Result`. This is #999.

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

```fsharp
// 5b, in one file. We take `missing` in the pattern for a new name.
module Helpers =
    let (|OneOf|_|) (set: string list) (str: string) = if List.contains str set then Some () else None
open Helpers
let g (missing: string list) (text: string) = match text with OneOf missing -> 1 | _ -> 2
// 5b, with a signature file. The .fsi has `val (|Ends|): size: int -> range: int -> int * int`; a later file has:
open Lib.R
let f (length: int) range = match range with Ends length (a, b) -> a + b
```

Not our mistakes: FCS calls `Nullable`'s constructor `System..ctor`, and the comparator doesn't allow for it (4 in FsCheck, already taken out above). Debatable: in `make::s0`, a request at the first `:` answers for `make`, which ends there.

## Names with no answer

268,000 names over 23 projects, each given one cause by its recorded reason and its place in the file:

| cause | names | share | issue |
|---|---|---|---|
| after `open` of one of the project's own modules (`List.map`, `string`, `int`) | 77,000 | 29% | #1981 |
| a member of a value | 39,000 | 15% | split below |
| anything inside a member of `type T with`, even a local `let` | 36,000 | 13% | #2466 |
| an unqualified name or operator, nearly all after `open` of a module with a signature file | 22,000 | 8% | #2467 |
| a type parameter (16,000 of them in FSharpPlus) | 21,000 | 8% | #1783 |
| a namespace, module or type before a dot | 12,000 | 5% | #1783 |
| a name in an `open`, `namespace` or `module` line | 8,700 | 3% | |
| a name inside a signature file | 8,500 | 3% | #1783 |
| a record field's label | 6,000 | 2% | #1783, #802 |
| in a type whose custom operations aren't known | 4,400 | 2% | |
| `&&` and `||`, **everywhere** | 2,500 | 1% | #2469 |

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
| **in a member of a type**: inference doesn't enter those bodies | 14,500 | 37% | 4,000 |
| a library's member, in code that inference walks (an overload, or the value's type isn't known) | 8,600 | 22% | 2,900 |
| **a member of one of the project's own types**, even `r.N` of a record | 8,200 | 21% | 4,500 |
| in a loop | 2,400 | 6% | 420 |
| in an `if` without `else` | 1,800 | 4% | 600 |
| in a record `{ … }` | 970 | 2% | 370 |
| in a computation expression | 970 | 2% | 190 |
| in `try` | 870 | 2% | 220 |
| in a list or array `[ … ]` | 510 | 1% | 210 |
| in `lazy`, `function` or an interpolated string | 490 | 1% | 120 |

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
| a function's parameter, type written | 9,400 | 24% |
| `let x =` a call | 7,800 | 20% |
| an expression, `f().X` or `xs.[i]` | 3,100 | 8% |
| a lambda's parameter | 3,000 | 8% |
| bound in a `match` case | 3,000 | 7% |
| a member's parameter, type written | 2,800 | 7% |
| a function's parameter, no type written | 2,000 | 5% |
| `let x =` a name or path; an `if`; a `match`; `new` | 3,000 | 8% |
| `let x =` a block with its own `let` | 1,200 | 3% |
| a `for … in` variable | 750 | 2% |
| a class's constructor parameter, type written | 700 | 2% |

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

`counts.jsonl` holds the output of `count_unknown_names.py` (my copy is beside it) over 840 projects: 807 evaluate, 71 read a name that we can't decide, in 23 repositories; at most 5 names each. I changed the script in one place: borzoi leaves `TRACE` undecided unless the project writes it, which moves one project.

## The #1254 prototype

**Reading a project once for every way its undecided symbols could go keeps 98.5% of the right answers, and never gives a wrong one that the real symbols wouldn't.** I ran `claude/answers-under-every-symbol-set-1254`, with `BORZOI_WORLDS_LIMIT=32`, over the 71 projects that read an undecided name. 32 could be measured, in 15 repositories.

| over the 32 projects | names |
|---|---|
| right with the real symbols | 131,458 |
| right in every world | 129,438 (98.5%) |
| lost | 2,020 |
| no answer even with the real symbols | 114,072 |
| wrong with the real symbols | 256 |
| wrong in every world | 251, all of them among the 256 |
| right in every world, but not with the real symbols | 0 |

**Today:** each of these projects is refused, so no library name is answered, and about a third of the own names are lost too. I have the server's own answers for five of them only: the table under "What a user gets today". I didn't measure the server for the other 27.

**Why the 2,020 are lost.** There are two reasons, and both come from the code itself:
- **1,847 are inside an `#if`**, so some world skips them. Most are in two projects: FsToolkit (about 900) and Elmish.Tests (280).
- **173 are outside it but use a name that an `#if` declares.** For 138 of them, some world has no declaration at all: FSharpPlus defines `nullArgCheck` in one branch only. For the other 35, each branch has its own declaration, so the worlds give different places. An answer that lists both places would keep those.
- **None are lost to an impossible world.** Five projects have some, such as `NET7_0_OR_GREATER` without `NET5_0_OR_GREATER`: 18 of FsToolkit's 32 are possible. Leaving them out saves time and memory, but not one name.
- **None are lost to the limit.** No project has more than 5 names, so 32 worlds always do.

**Two projects lose much more than the others:** Elmish.Tests keeps 77.5% and FsToolkit 88.6%. The next lowest is Fake.Core.Xml, at 94.8%.

**Cost.** Loading one world takes 0.5 s in the middle case and 5 s at most (FsCheck.Test, 18 s for its 4). FsToolkit's 32 took 16 s. Memory grows by 290 MB a world in the middle case and 1 GB at most (FSharpLint's tests). The prototype keeps every world and all its answers, so a server should need less. The machine was running other builds at the time, so take the times as upper bounds.

**The 251 that are wrong in every world** are wrong with the real symbols too, so none is the prototype's doing. By cause:

| names | cause |
|---|---|
| 117 | 4: the project's own auto-opened `Result`, `Task`, `Observable` or `Array` (#2473): FsToolkit 88, its IcedTasks library 13, AsyncSeq 15, Expecto 1 |
| 84 | 8, new: FSharp.Data's tests |
| 27 | debatable: in `row?Name`, a request at the `?` answers for `row`, which ends there |
| 8 | 9, new: FsCheck's tests |
| 7 | 3: `open FSharp.Core` (#2212): Expecto |
| 5 | an internal type of a library that names the project in `InternalsVisibleTo` (#999): FsCheck's tests |
| 2 | 5b: an active pattern's argument (#1989): FSharp.Data |
| 1 | not ours: FCS calls a struct's constructor `System.Threading.Tasks..ctor`, as it does for `Nullable` |

**39 projects weren't measured.** 18 have errors in FCS, which I did not trace. 7 aren't restored. 7 are refused for another reason, such as `OtherFlags`. In 5, MSBuild or FCS fails. In Fantomas.Core.Tests the prototype finds no undecided name. FSharp.Data.DesignTime hit my limit of 1,500 s with no output; I don't know whether the prototype or FCS was at fault.

**How:** `worlds.jsonl` is the prototype's output, one line a project, with every lost name (I raised its limit of 30, and had it print the wrong ones). `lost.py` sorts them. A world counts as possible if `X_OR_GREATER` goes with every lower version, only one of `NET`, `NETSTANDARD` and `NETFRAMEWORK` is set, and `FABLE_COMPILER_PYTHON` comes with `FABLE_COMPILER`. I ran everything twice, with the same counts. The causes of the 251 are by name and by the small programs, not proved one by one.

## The method

Everything is on `claude/other-authors-study` (not for merging). `study/README.md` says how to repeat it, `study/projects.tsv` has each project's pin and what it needs, `study/small/` has the small programs. In short:
- **Right, wrong, no answer:** `borzoi-corpus-diff` over each project, with F#'s uses from `fcs-dump`. `study/compare.sh run ROOT`, then `table`. Two runs of one build gave the same figures.
- **Causes:** `study/table.py` reads the manifest: the recorded reason first, and for `type T with`, the lines of its members. The rows for #2467 and "after `open`" are inferred from the reason, not proved name by name.
- **Today against with symbols:** a second server without help is asked to hover on the same names, a sample of one in seven.
- **Why a project is refused:** the released server's own message, for each of the 840 project files.
- **Parser:** the `fcs_divergence` sweep over every `.fs` and `.fsi` file of the repositories, without Fable's copy of the F# compiler. Half of the files are Fantomas's small test cases.
- **After a fix lands:** put the study's commit on top of it, `run`, `table`, and compare. For #1254, set `ASIS=1`.

**Changed in the projects:** `global.json` moved away (they run on SDK 10); B2R2 targets net10 instead of net11; Fantomas's artifacts layout off; Deedle's odd byte replaced; MathNet's C# project replaced by its package.

**Not checked:** hover, go-to-definition and find-references on Suave, Fantomas and B2R2 (the harness needs too much memory for Suave, and I ran the other two by name only); on Paket, DiffSharp, Prime, Deedle, FSharpPlus and FSharpLint they ran on the plain text only, without the harness's second copy that has non-ASCII text; Windows and macOS; other SDKs, but for the web SDK. No subagent has looked at this: nothing in the product changed.

## What I'd fix first

1. Both web obstacles together (#2465): every ASP.NET Core application comes back.
2. #1254, for a tenth of the projects.
3. #1981: 77,000 names, the most of any cause.
4. #2466, 36,000, and #2467, up to 22,000.
5. Wrong answers 4 (#2473) and 9: they name the wrong function in ordinary code.
6. #2471: up to 23,000 names, 8,500 of them with the type written down.
7. Small and cheap: #2468, #2463, #2212, #2469.
