# #108, part 1: count a library's pattern's parameters by its type

Branch `claude/library-active-patterns-108`, one commit on `7ffdad0`: `a76f9bfc9f604599b9369045891bf3d065851850`.

This is the split that you asked for. Patterns that a library opens itself are out
of it, and are on `claude/self-opened-active-patterns-108`, on top of this one.

## What it claims

- **The count goes by the type.** `let (|Above|_|) (p: int) = above p` writes one
  argument and takes two. In `Above limit x`, borzoi declared a new `limit`;
  F# reads the outer value.
- **Where a later `open` may hide the pattern, the names under it get no answer.**
  They were read as new names. This was in round 1 too, with no finding.

The count is `MethodLike::arguments_taken`: the argument groups in the F#
signature, plus one for each function type that the compiled method returns.

## The findings

- **`FSharpFunc` must be FSharp.Core's.** Fixed. The count now asks which assembly
  the type is from, and a reference with no assembly is the declaring one's own
  type, which covers FSharp.Core's references to itself. An assembly called
  FSharp.Core without its public key token gives no count. `sema` had that check
  already, so I moved it to `AssemblyIdentity::is_fsharp_core` and both use it.
  The library that the test builds now has a record of that full name.
- **The test compares declaration by declaration.** Fixed. It matches module,
  compiled name and F# name, and lists whatever stays unmatched. The generated
  library has two functions with one compiled name that take 1 and 2 arguments,
  and the test expects exactly those rows to be unmatched.

**#2171 will change that list.** This branch's reader gives such functions no F#
name. Whichever lands second must take the three rows out of
`the_reader_counts_what_each_pattern_takes`.

## The 99 libraries again

21,369 counts agree, each matched to its own declaration. None is wrong, and no
matched declaration lacks a count. FSharp.Core has none unmatched. 57 rows weren't
compared:

- 41 are functions that share a compiled name (Expecto, ExtCore, FsCheck,
  FSharpx.Collections): #2171.
- 16 are values that the reader doesn't have as public methods: 13 constants in
  Expecto and ExtCore, one in FParsec (`NoErrorMessages`, a field), and one in each
  of FSharp.Compiler.Service and Fantomas.FCS. The ones I looked at are recorded as
  unread, or are fields, or are internal in the metadata. None is a pattern.

The figure in my first report, 22,382, counted differently: it had internal
modules too, which F# doesn't list. 15 libraries can't be read by F# without
references I didn't have, as before.

## How else I know

`library_active_patterns_diff` crosses the ways to define a pattern with seven ways
to reach it, in a `match` and in a module-level `let`: 5,142 names, none wrong but
the two below.

Undoing each part fails the tests: the count (680 names), the assembly check, and
the hidden patterns (268 names).

## Known wrong, pinned in the test

borzoi can't decline a value that a module exports (`Resolver::prepare_binding`),
so a module's own `let` with a head that it can't settle is still wrong. The
smallest program that I have, for you to file:

```fsharp
namespace Lib
[<assembly: AutoOpen("Lib.Patterns")>]
do ()
module Patterns =
    let (|Add|) (p: int) (n: int) = n + p
```

```fsharp
module Use
let limit = 3
module M =
    let (Add limit r) = 5
    let copy = limit
```

I compiled and ran it. F# gives `copy = 3` and `r = 8`, and says that `M.limit`
isn't defined: `limit` in the pattern is the outer value. borzoi declares a new
`M.limit` and sends `copy` to it. I haven't run borzoi on this exact text. The test
on part 2's branch pins the same shape, and this branch's pins it with an `open`
that may hide the pattern.

It was wrong before this branch too.

## What it doesn't claim

- A project's own patterns still go by what they write (#2156).
- A dotted head (`Patterns.Above limit x`) still gets no answer.
- Patterns that a library opens itself are as wrong here as on `main`.

## Checks

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without
  features) and strict rustdoc: clean. Clippy ran before the last amendment, which
  changed one link in a comment.
- `borzoi-assembly`: all pass (596 library, 500 others, 7 doctests).
- `borzoi-sema`: all pass (374 library, 1,932 others, 4 doctests).
- The whole-project gate's first step (`resolution`): passes, and its manifest
  doesn't move. The `KeyValue` lines of round 1 aren't in this part.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's other steps.
  They passed on round 1's version where I ran them, and none has run on this one.

## Not checked

- No subagent has reviewed this version. One reviewed the first.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.
