# How right is borzoi on F# code by other people? (first version: ten projects)

Work in progress: more projects are running. This is `main` at `9dddaa8`, on Linux, with the devshell's .NET SDK 10.0.401. Nothing in the product changes.

## The main points so far

1. **Five of these ten projects are refused as things stand** (Falco, Giraffe, Argu, Expecto, FsCheck): one file asks about a framework symbol, as in `#if NET8_0_OR_GREATER`, and we don't know whether it is defined. Each file is then read alone, so no name from another file or from a library is answered. (An earlier version of this report said "no answers at all". That was wrong: names declared in the same file can still be answered.) I'm measuring what is left. FParsec is refused as well, because its `OtherFlags` is `/nooptimizationdata`: we only recognise switches written with a dash (#2463).
2. Once told those symbols, we answer about 60% of the names that aren't definitions, and 26 of about 62,500 answers are wrong. The 26 have three causes, below; two have issues.
3. Our parser rejects two files of FSharpPlus that F# accepts, for one reason, below.

## Counts for #1254

`counts.jsonl` holds the output of `count_unknown_names.py` over all 840 projects of the 43 repositories that I cloned (807 evaluate; the other 33 are broken on purpose, as test data, or import a file that isn't there). 71 projects, in 23 of the repositories, read a name that we can't decide. Of those 71, 40 read one such name, 16 read two, 8 three, 5 four and 2 five.

I changed the script in one place, and pushed my copy beside the counts: it took `TRACE` as known because MSBuild lists it, but borzoi leaves `TRACE` undecided unless the project writes it (I asked borzoi, with a small program). It moves one project. For the five projects where I also have borzoi's own list, the two agree.

I moved each repository's `global.json` out of the way first, so everything is evaluated by SDK 10.0.401.

## Figures

"Right", "wrong" and "no answer" are the comparator's, over the names that FCS reports, without the definitions. "How run" says what I had to do to get any figures: `as is`; `symbols` means the server refuses the project today, and I gave it the symbols that MSBuild gives fsc; `flags` means that I emptied `OtherFlags`.

| project | how run | names | right | wrong | no answer | right |
|---|---|---|---|---|---|---|
| Falco | symbols | 3746 | 1884 | 0 | 1862 | 50.3% |
| Oxpecker | as is | 7015 | 4069 | 0 | 2946 | 58.0% |
| Unquote | as is | 6122 | 3778 | 3 | 2341 | 61.7% |
| FsCheck | symbols | 14326 | 8606 | 13 (4 are the comparator's) | 5707 | 60.1% |
| Argu | symbols | 7701 | 4978 | 0 | 2723 | 64.6% |
| FSharpx.Collections | as is | 17601 | 11291 | 2 | 6308 | 64.1% |
| Giraffe | symbols | 6200 | 4474 | 0 | 1726 | 72.2% |
| Expecto | symbols | 11842 | 7074 | 8 | 4760 | 59.7% |
| Hedgehog | as is | 14126 | 8402 | 0 | 5724 | 59.5% |
| FParsec | flags | 15575 | 7932 | 0 | 7643 | 50.9% |

## Wrong answers

**`open FSharp.Core` is ignored (#2212).** Seven in Expecto. We say `LogLevel.Error`; F# says `Result.Error`. With `open Microsoft.FSharp.Core` we're right.

```fsharp
module A
type Level = | Warn | Error
module M =
    open FSharp.Core
    let f (x: Result<int, string>) : Result<int, string> =
        match x with
        | Ok y -> Ok y
        | Error e -> Error e
```

**An extension's overload is missed (#2114).** Nine in FsCheck, three in Unquote. F# picks the overload in `FSharpReflectionExtensions`, we name the type's own.

```fsharp
module A
open System
open Microsoft.FSharp.Reflection
let isRecord (ty: Type) = FSharpType.IsRecord(ty, true)
```

**A type from an `open` hides an auto-opened module that has the member.** One in Expecto. We say `Array` is `System.Array`; F# says it is the module that has `twice`. #61 and #2142 are close; I haven't found one that is exactly this.

```fsharp
namespace N
[<AutoOpen>]
module Helpers =
    module Array =
        let twice (a: int array) = Array.append a a
namespace N
open System
module M =
    let g (a: int array) = Array.twice a
```

FSharpx.Collections has two more that I haven't reduced yet.

**Not our mistakes:** FCS names the constructor of `System.Nullable` `System..ctor`, and that of a type in another F# library `.ctor`, and the comparator doesn't allow for either.

**Debatable:** in `make::s0`, a request at the first `:` answers for `make`, which ends there. F# reports `::` at that place.

## Code that F# accepts and our parser doesn't

A constraint after a return type annotation on the body is read as a static optimization. Two files of FSharpPlus, and I found no issue for it.

```fsharp
module A
let inline biggest (source: 'T list) = List.max source : 'T when 'T : comparison
```
