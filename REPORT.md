# #108, part 1: count a library's pattern's parameters by its type

Branch `claude/library-active-patterns-108`, one commit on `066dfe0`: `bff774b0e11cb5fa77ab6eed8220cda8ed779e0d`.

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
   (the first two) on a module around it, and so does a signature that we couldn't
   read. The grid has seven attributes, harmless ones too, and one that only the
   signature file has.
3. **The number of arguments.** `LibraryPattern::split` is
   `TcPatLongIdentActivePatternCase`: a partial pattern that returns `bool` takes
   exactly its parameters, one that returns a `unit option` may leave out the result,
   any other needs both, and one that always matches may be given fewer, but not
   more. Any other number gives no answer. For a result of a type parameter, F# may
   let a use leave it out. I don't claim that.

The sweep lists a DLL that we can't read as a failure now. There are none.

## How I know

`library_active_patterns_diff`: 6,945 names, none wrong but the two below. It crosses
the definitions with seven ways to reach them, one argument too few and too many, five
kinds of pattern with seven attributes, and shared compiled names.

Over 99 F# libraries, 21,369 counts agree, each matched to its own declaration, and
none is wrong. 57 rows weren't compared: 41 are functions that share a compiled name
(#2171), and 16 are values that the reader doesn't have as public methods. All 648
public patterns in those packages have a signature that we can read, so none is lost to
that condition.

Undoing each part fails the tests: the shared name (3 names), the attributes (29), a
module's attributes (3), too many arguments of a pattern that always matches (12), of
one that returns `bool` (4), of any other (520) and of one with several cases (3), the
left-out `unit` (324), and the hidden patterns (954).

## Known wrong, pinned in the test

A module's own `let` with a head that borzoi can't settle still declares its
arguments, as you're filing. Two names in the test.

## What it doesn't claim

- A project's own patterns still go by what they write (#2156).
- A dotted head (`Patterns.Above limit x`) still gets no answer.
- Patterns that a library opens itself are as wrong here as on `main`.
- A name that is applied inside an argument, as in `Above (Foo 3) x`, is still read as a
  pattern (#2168).

## For whoever merges

**#2171 changes what this branch's test expects.** It gives functions that share a
compiled name their F# names, so five rows of
`the_reader_counts_what_each_pattern_takes` change. Whichever lands second must
update them. I'll do it when I rebase #2171.

## Checks

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without
  features) and strict rustdoc: clean.
- `borzoi-assembly`: all pass (596 library, 500 others, 7 doctests).
- `borzoi-sema`: the 374 library tests and the 90 others with "active pattern" in their
  names pass. **Not finished:** the rest of the suite. I'll run it next and update this
  report.
- The whole-project gate's first step (`resolution`): passes, and its manifest doesn't
  move.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's other steps.

## Not checked

- No subagent has reviewed this version. One reviewed the first.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.
