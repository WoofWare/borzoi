# type-args: no answer for a function after a wrong number of type arguments

Branch `claude/wrong-number-of-type-arguments`, one commit on `d6fdcd59b`: `f36bfb470f19eaa4c76830696ba23e4f25345959`. Part of #2589.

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

**On hold until 6 January, and not ready for review: the full checks haven't run.**

- The new tests, the reviewer's programs and its sweep passed on this change, on an earlier `main`. After that I changed one
  expression for Clippy (`.len()` for a count) and rebased, and haven't compiled it since.
- The project gate's `resolution` step passed just before that change, and its manifest didn't move.
- Strict rustdoc was clean. Clippy had that one complaint. `borzoi-sema`'s whole suite hasn't run.
