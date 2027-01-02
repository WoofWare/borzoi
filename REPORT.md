# type-args: no answer for a function after a wrong number of type arguments

Branch `claude/wrong-number-of-type-arguments`, one commit on `500201656`: `7e018ed0db86fb00138a5ead89b8d2a12abad930`. Part of #2589.

## It isn't "functions and methods alike"

You wrote that the change can't cost a right answer, since F# rejects each such program. **F# does reject them, but
it often finds the name all the same,** and then withholding costs a right answer. I held each kind to F#, with
none to four type arguments:

| the name | a wrong number of type arguments | F# at the name |
|---|---|---|
| a function of an F# module, with type parameters | FS0687 | **finds nothing** |
| a function or value of a module, without type parameters | FS0717 | finds it |
| a method or a property, F#'s or .NET's | FS0502 and others, or none | finds it |
| FSharp.Core's `nameof` | another error | finds it |

So the change covers the first row only. Codex's `makeOne<int, string> 1` is in it.

## What it claims

- Where type arguments are written at a function of a library's module, that function has type parameters, and the
  number isn't its own, there is no answer. `f<int,>` counts as two, as in F#.
- **No answer is lost where F# finds the name.** Nothing else changes: the arguments after it, the modules in
  front, and the types are as on `main`.

**What it leaves:** a type parameter that is a unit of measure isn't in the metadata. So if a unit is in the
function's type, it still has an answer after more type arguments than the metadata shows, or after just as
many. The test pins those, five functions.

## The findings of round 1

1. **The metric manifest** has the 14 new paths, all of the new cause `type_argument_count`, and no other line moved. My checks
   never ran `borzoi-corpus-diff`'s own tests. They do now.
2. **Resolution doesn't read the census any more.** `withheld_functions` is a set of its own, filled where the answer is
   taken back, and `callee_kind` reads that. Without it, the test of the arguments fails.

## What the fresh reviewer found

It compared 12,600 uses, and found three faults. All are fixed, and each has a test:

1. `two<int,>`, as while typing, lost its answer, because the gap wasn't counted.
2. `nameof<int, int>` lost its answer.
3. In `f<int> (flag = true)`, `flag` and `=` lost theirs: without the function, it was read as a named argument.

On the fixed code I ran its programs again, and its sweep over every module function of FSharp.Core (11,563 uses).
No answer is lost, and 2,795 are withheld, each where F# finds nothing.

## How I know

- `type_argument_count_diff` holds 31 functions and methods of a library and ten of other libraries to F#, by path and
  after an `open`, and the gaps, and the arguments.
- I undid each condition of the rule, and each fails the test.

## Checks

On this commit (`main` has one more since, #2618, in the generator, and it merges cleanly):

- `cargo fmt --check` and Clippy on the workspace, strict rustdoc for the workspace, and Clippy and rustdoc for `sema`
  without features: clean.
- All of `borzoi-sema` (382 and 1,976), `borzoi-corpus-diff` (110 and 50) and `borzoi-oracle-harness`: pass.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move. So none of its projects
  loses an answer.

**Not repeated after this round's fixes:** the fresh reviewer's programs and its sweep of FSharp.Core.

**Left to CI:** `borzoi`, the sweeps, and the gate's other steps.
