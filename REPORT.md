# #108, part 1: count a library's pattern's parameters by its type

Branch `claude/library-active-patterns-108`, one commit on `ee4d067`: `5880370334981a8145b957e7726493c9734c20c0`.

Patterns that a library opens itself are part 2, on a branch of their own.

## What it claims

- **The count goes by the type.** `let (|Above|_|) (p: int) = above p` writes one
  argument and takes two. In `Above limit x`, borzoi declared a new `limit`;
  F# reads the outer value.
- **The names under a library's pattern get no answer where F# may not get as far as
  splitting the arguments,** or where a later `open` may hide the pattern.

## The findings of round 2

A library's pattern has a type of its own now, `LibraryPattern`, apart from the
project's, whose count is a guess. A project's own patterns are untouched.

1. **Its F# name must be known.** If another function of the module shares the
   compiled name, nothing is split.
2. **Attributes.** You asked for a list of harmless ones. The reader doesn't keep
   attributes that it has no field for, so it can't give that list. F#'s own rule is
   closed, though. `CheckValAttributes` reads four attributes and only two can be
   errors: `Obsolete(_, true)` and `CompilerMessage(IsError = true)`. `TcVal` adds
   `RequiresExplicitTypeArguments`. Those three stop the split, on the pattern or
   (the first two) on a module around it, and so does a signature that we couldn't read.
3. **The number of arguments.** `LibraryPattern::split` is
   `TcPatLongIdentActivePatternCase`: a partial pattern that returns `bool` takes
   exactly its parameters, one that returns a `unit option` may leave out the result,
   any other needs both, and one that always matches may be given fewer, but not
   more. Any other number gives no answer. For a result of a type parameter, F# may
   let a use leave it out. I don't claim that.

The sweep lists a DLL that we can't read as a failure now. There are none.

## What the subagent found

A fresh subagent attacked the version with your three conditions, with about 14,000 names in
14 libraries. It found two kinds of wrong answer that `main` doesn't give. Both are fixed and
in the grid, and so is a third that `main` has too.

- **A pattern that is a value, with `[<Obsolete(_, true)>]`.** The compiler puts the attribute
  on the property, and we read the getter. It now comes from the F# signature, where F# reads
  it (`ReadValFacts::obsolete`). That also settles an attribute that only the
  implementation has: F# accepts the use, and so do we.
- **A module's own `let` under a head that has no answer now,** as in `let (Same f r) = 1`.
  `f` became a new value of the module. #1847 has since landed and settles this for every such
  head, so the branch needs nothing of its own for it.
- **A parameter that isn't an expression,** such as `(a :: b)` or `_`: F# drops the whole
  clause (FS0723). `converts_to_expression` is F#'s own short list.

I replayed all its programs on the fix: 1,374 names that `main` gets wrong are right or without
an answer, 79 more get a right one, and none is wrong that wasn't. (One differs in a program that
doesn't type-check.)

**What it costs:** 228 of those names lose a right answer. They are contrived: a pattern whose
result is a type parameter (`Same f r`, `Fail1 a`), one that shares its compiled name with a
function, and one in an `[<AutoOpen>]` module marked `Obsolete(_, true)`. Also the names under a
project's own pattern where a library's has the same name and takes a parameter.

## How I know

`library_active_patterns_diff`: 8,107 names, none wrong. It crosses
the definitions with seven ways to reach them, one argument too few and too many, seven
kinds of pattern with seven attributes, 21 kinds of argument, and shared compiled names.

Over 99 F# libraries, 21,369 counts agree, each matched to its own declaration, and
none is wrong. 57 rows weren't compared: 41 are functions that share a compiled name
(#2171), and 16 are values that the reader doesn't have as public methods.

Undoing each part fails the tests. For the new ones: the attribute's source (6 names), the
argument (25), `voption` (9), the attributes of the modules around (3), the shared name (3),
and a pattern that may be hidden (298).

## What changed since `3449b9b`

`main` got #1989 and #1847, which touch the same code.

- Nothing is known to be wrong any more: the two names that the test pinned are right with #1847.
- Where a later `open` may hide the pattern, #1989 declines each argument but the last. This
  branch now declines the last one only if the pattern may take it as a parameter. Declining them
  all lost right answers, which a test of #1989's caught.

## What it doesn't claim

- A project's own patterns still go by what they write (#2156).
- A dotted head (`Patterns.Above limit x`) still gets no answer.
- Patterns that a library opens itself are as wrong here as on `main`.
- A name that is applied inside an argument, as in `Above (Foo 3) x`, is still read as a
  pattern (#2168).
- **Two patterns of one shape that share a compiled name** have no F# name in the reader, so
  `a` in `SA a x` is still read as new, as on `main`. #2171 gives them names.

## Older wrong answers that the subagent found

It ran them on `main` too. Each is worth an issue:

- `let! Tot b y = …` without parentheses in a computation expression: `b` is read as new, and
  F# reads the outer value.
- `module PA = Lib.P`, then `open PA`: in `Above a x`, `a` is read as new.
- A parameter called `(|Above|_|)`: borzoi takes the project's opened `Above` instead.
- In a `module rec`, a project's own pattern used before its definition has its parameter read
  as new.

## For whoever merges

**#2171 changes what this branch's test expects.** It gives functions that share a
compiled name their F# names, so five rows of
`the_reader_counts_what_each_pattern_takes` change. Whichever lands second must
update them. I'll do it when I rebase #2171.

## Checks

**This commit's checks are running, so please wait for them before a review.** So far, the 198
tests of `borzoi-sema` with "pattern" in their names pass. `3449b9b`, on an older `main`, passed
everything below:

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc, the `borzoi-assembly` and `borzoi-sema` suites, the sweep over packages, and
  the project gate's first step (`resolution`).
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`, the
  `sema` and `lsp` sweeps, and the gate's other steps.

## Not checked

- The subagent reviewed the version before its own findings were fixed, and nobody has since.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.
