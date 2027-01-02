# type-args: no answer for a function after a wrong number of type arguments

Branch `claude/wrong-number-of-type-arguments`, one commit on `42082c836`: `621068cdb79fe549bed987a300b59b98254f07b3`. Part of #2589.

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
  number isn't its own, there is no answer.
- **If the list isn't closed, or has a syntax error in it, nothing is withheld,** and the answer is `main`'s.
- **No answer is lost where F# finds the name.** Nothing else changes: the arguments after it, the modules in
  front, and the types are as on `main`.

**What it leaves:** a type parameter that is a unit of measure isn't in the metadata. So if a unit is in the
function's type, it still has an answer after more type arguments than the metadata shows, or after just as
many. The test pins those, five functions.

## The findings of round 2

1. **Your condition, as you wrote it:** the list is closed and has no error inside it. I tried two weaker ones first, and F# refuted
   both. "Closed" alone loses `one< , #>`, and "every argument is there" loses `one< int , #>`.

   **Held by a test over every list of up to three pieces** (`int`, `,`, `*`, `->`, `;`, `#` and six others) after functions with
   one, two and three type parameters: 5,655 programs, each a file of its own. No answer is lost where F# finds the function.
   - **It showed a wrong count that neither of us had seen.** In `two< int List<int> ;>` our parser makes two type applications, one on top of
     the other, and the second one's arguments counted against `two`. Only a list right after the name counts now.
     No right answer was lost by it: F# finds nothing in the eight programs that showed it.
   - "Closed" isn't needed for F#'s sake: without it, no right answer was lost in any list, and a few hundred more wrong names
     would go. I kept it, since after an early stop we don't know what we counted, and the test holds it at a `;`.
   - **How it knows of an error:** resolution may only read the tree, as some of the server's handlers don't have the parser's
     errors, and `resolution_ignores_the_recovery_reading` holds that. So it parses the one type application again by
     itself, and only when an answer is about to be withheld.
   - **What it costs:** after a gap (`two<,,>`) F# finds nothing and borzoi names the function again, as on `main`. Before, I
     counted the gaps.
2. **The names without an answer are written down:** `System.Math.Sign` alone. Every other name must have one wherever F#
   does.

## The findings of round 1

1. **The metric manifest** has the 14 new paths, all of the new cause `type_argument_count`, and no other line moved. My checks
   never ran `borzoi-corpus-diff`'s own tests. They do now.
2. **Resolution doesn't read the census any more.** `withheld_functions` is a set of its own, filled where the answer is
   taken back, and `callee_kind` reads that. Without it, the test of the arguments fails.

## What the fresh reviewer found

It compared 12,600 uses, and found three faults. All are fixed, and each has a test:

1. `two<int,>`, as while typing, lost its answer, because the gap wasn't counted. (Now nothing is withheld after a gap.)
2. `nameof<int, int>` lost its answer.
3. In `f<int> (flag = true)`, `flag` and `=` lost theirs: without the function, it was read as a named argument.

On the fixed code I ran its programs again, and its sweep over every module function of FSharp.Core (11,563 uses).
No answer is lost, and 2,795 are withheld, each where F# finds nothing.

## How I know

- `type_argument_count_diff` holds 31 functions and methods of a library and ten of other libraries to F#, by path and
  after an `open`, the lists with errors, lists that aren't the name's own, and the arguments.
- I undid each condition of the rule, this round's three included, and each fails a test.

## Checks

On this commit, on the newest `main`:

- `cargo fmt --check` and Clippy on the workspace: clean.
- `borzoi-sema`'s 390 library tests and the four new ones, and `borzoi-corpus-diff`'s 110 library tests: pass.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move. So none of its projects
  loses an answer.

On the same change three commits of `main` earlier: all of `borzoi-sema` (382 and 1,977), `borzoi-corpus-diff` and
`borzoi-oracle-harness`, strict rustdoc for the workspace, and Clippy and rustdoc for `sema` without features.

**Not repeated after round 1:** the fresh reviewer's programs and its sweep of FSharp.Core.

**Left to CI:** the rest of `borzoi-sema` on the newest `main`, `borzoi`, the sweeps, and the gate's other steps.
