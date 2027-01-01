# #2207: units of measure among a type's parameters

Branch `claude/measure-parameters-2207`, commit `d7b9f25b6`, one commit on `origin/main` `870379e66`.

**Where it stands (1 January, paused until the quota resets):** all five findings of Codex's round 1 are fixed and pushed as `7de8ca1af`, on top of `a53d8f3e6` (`agrees` as it was before its own round 1), so it needs a rebase. Lints pass and so does the extended grid (4 tests). I undid 22 of the 26 parts, and a test failed each time. Still to do: the other four parts, the full assembly and sema tests, the corpora with the line on the cost in real code, and this report. **The rest of this report is about the older `d7b9f25b6`.**

## In short

- The reader now counts the units among each type's parameters, from the F# signature. `Entity::fsharp_parameter_count()` is F#'s number, or `None` if we can't tell.
- In an expression (`Vector ()`, `Vector.Zero`), the resolver goes by that number and F#'s order: the fewest parameters first, units included, then the latest type. The issue's example now gives F#'s answer.
- In a type annotation, F# leaves the units out of the number. So `x : Vector<m>` goes to the type whose metadata has no parameters, which is what `main` did.
- Where F# may go on to another type of the name, we give no answer. That silences some right answers (figures below).

## The rule, from F#'s source

F# counts in two ways:

- **In an annotation** it looks the type up by the number in its logical name. `ComputeTyconName` leaves units out of that, except for an abbreviation. If no type has the number, F# takes the newest of the name.
- **In an expression** it tries every type of the name, with the fewest parameters first, units included, and the latest first among equals (`CheckForTypeLegitimacyAndMultipleGenericTypeAmbiguities`).

## What it doesn't cover

- Two references that declare one namespace and have a type of the name in each, with different numbers.
- A newer interface that lacks the member, and a newer enum against an older module. F# goes on to the older one, and we name the newer. `main` has both.
- What a comment on the issue describes: a type whose name in the metadata ends in a number that doesn't match its parameters.

## Merging

Small conflicts with #2201 (`model.rs`, `exprs.rs`, the tests' `common/mod.rs`, `.gitignore`) and with #1945 (`type_arities_named` in `assembly_env.rs`, `common/mod.rs`, `.gitignore`), which I've both rebased onto the same `main`. In `type_arities_named`, keep both: #1945's filter, and this branch's number. Entities built by the other two need the new `Entity::extensions` field.

## How I know

- **New test, `type_parameter_count_grid`** (about 40 s), against F#:
  - two library types of one name, crossed by their parameters, kind and order: 3,094 answers right over 704 files, none wrong.
  - the newer type without the member, and an extension of that name on a base type, an interface, `obj` or an unrelated type: no wrong answer over 21 files, and the unrelated one keeps its answer.
  - a type of the project against a library's: 138 right over 105 files, none wrong.
  - The reader's number for each type in the fixture.
- **The reader over real libraries:** the number was F#'s for 9,129 of 9,828 names in 21 DLLs. The others are declarations that the reader doesn't list at all.
- **Before the change,** an early version of the grid had 26 wrong answers.
- **Each part undone on its own:**

| What I undid | Wrong or lost answers: library types, the project's types, extensions |
|---|---|
| The reader counts no units | 144, 12, 0, and the reader's test |
| The reader doesn't know the number | the reader's test, and both tests of `library_type_and_module_grid` |
| `V.Lf` goes by the latest type alone | 118, 16, 18 |
| Extensions on another type don't count | 43, 0, 18 |
| The same, on a later type with as many parameters | 15, 0, 6 |
| An extension may be on any type | 0, 0, 3 |
| The reader doesn't say which type an extension is on | 0, 0, 3 |
| An extension on a base type is ignored | 0, 0, 9 |
| On an interface | 0, 0, 6 |
| On `obj` | 0, 0, 3 |
| A module counts as a type with an extension | both tests of `library_type_and_module_grid` |
| `V.Lf` ignores the project's types | 0, 16, 0 |
| A constructor call goes by the annotation's type | 32, 4, 0 |
| It ignores a later type with as many | 8, 0, 0 |
| It ignores the project's types | 0, 4, 0 |
| A union with a unit never passes the name on | 54, 0, 0 |
| It always does | 12, 0, 0 |
| The project's own units count in annotations | 0, 6, 0 |

One more part, the order of two types in one namespace, changed nothing that anyone could see: where both have the member, `main` declines on purpose. I took it out, and kept the test cases for such pairs.

## What the subagent tried and found

One fresh subagent wrote about 26,000 programs. It found no wrong answer that was new, but four kinds that `main` had and I'd left:

1. A type of the project with fewer parameters than the library's.
2. A type of the project with a unit, used with type arguments.
3. A union or record with a unit, whose members we can't list, passed over for an older type.
4. An extension on another type of the name.

All four are fixed. My first fix for the fourth was too blunt: an extension of the member's name anywhere silenced the answer. The full sema suite caught that (`companion_head_diff` lost 48 right answers, with none wrong). So the reader now says which type each extension is on (`Entity::extensions`), and the resolver looks for it on the type, its base types, its interfaces and `obj`, as F# does.

I ran all of its programs again on `main` at `780c3559c` and on this change as it stood there (`420972ccb`):

| Of about 46,000 graded uses | |
|---|---|
| Wrong on `main`, no answer now | 1,500 |
| Right on `main`, no answer now | 1,201 |
| Wrong on both | 82 |
| New wrong answers | 0 |

Another 34 types that `main` infers rightly are gone too, because each follows from a name in the second row or from a type of the file's own that we now decline.

The subagent's libraries are packed with types of one name, so that loss is far above what real code has. One of its sets uses only the BCL's own types, and is closer to real code: 2,699 answers stay right and 28 are lost, all in code that F# rejects.

The 82, all the same on `main`: 49 are a newer interface that lacks the member; about 10 are two references with one namespace; about 11 are the right static field, written differently by F# (`ImmutableList<'a>.Empty`), so not really wrong. The rest are single cases, mostly a private member or a delegate in code that F# rejects.

## Checks

The last rebase brought in `main`'s #2546 and #2544 without a conflict. "Before it" means this same change on `70531a8b5`.

| Check | Where | Result |
|---|---|---|
| `cargo fmt --check`, clippy on the workspace, featureless clippy (assembly, sema), strict rustdoc | the files I hand over | pass |
| Sema tests | the files I hand over | 377 + 1,953 pass |
| `project-corpus-gate.sh` | the files I hand over | all 8 steps pass, no manifest moved |
| Assembly tests | before the last rebase | 595 + 503 pass |
| LSP tests | before the last rebase | 1,274 + 833 pass |
| `corpus-sweeps.sh sema lsp` | before the last rebase | all 13 pass, no manifest moved |
| The breakages above, and the subagent's programs | `420972ccb`, on `780c3559c` | as above |

- `main` has since gained #2552, a parser change. It merges cleanly, but I haven't run the two together.
- After the last check I changed only the commit message.
- The test suites ran in the `gate` profile (optimised, with debug assertions), not the default one.

## Worth an issue

- An extension that the project itself declares still counts by its name alone, whatever type it's on. That costs answers, but gives no wrong ones.
- The first two points under "What it doesn't cover".
