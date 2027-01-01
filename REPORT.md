# The copied name environment, where project and libraries meet; and is it time to switch? Report

**Stands on `claude/name-table-locals` (`a066f70d8`).** Branch `claude/name-table-programs`, one commit, `604178a9c8bdb2ebf5d313562b4f28a9e725b96e`. Tests only: nothing in the product changes. First handed over on 31 December 2026, rebased on 1 January 2027.

**What the rebase changed.** An attribute's type is found in one place now, with or without the libraries. An own type `Literal` no longer counts as F#'s attribute in either.

**I ran F#'s 4,137 small files again**, with the comparison that Codex asked for. The same 17 differ as below.

**Checks on this base**, for this branch alone: `cargo fmt --check`, clippy on sema and the harness, and the 24 tests of the oracle, the model and the hostile inputs' table pass. So do clippy on the whole workspace, clippy on sema without features, and the docs. `main` has two commits more by now (`a8aefb162`): merged with those, the stack's tests pass too. The rest is left to CI: I didn't run sema's full suite again. Figures further down are from before the rebase.

## In short

- **It isn't time to switch answers over.** Two fresh testers, with 35 minutes each, found eleven new kinds of wrong answer in programs that F# accepts.
- The model is now held to F# where a project and its libraries meet, over 87 small programs that were written to break a model of this kind. That was a hole: I had tested the two apart, and together they were wrong.
- After fixing what the testers found, I ran 4,137 small files of F#'s own tests and sources through it, each alone. 3,641 could be compared, and 1,879 of them have no errors. Six of those differ on this version. Five aren't the model's: for the label of an anonymous record F# records a lookup where the label was declared. The sixth uses `unitVar0`, a name that F# makes up.

## What the two testers found

They worked alone, and knew of neither each other nor the old kinds. "Both" means that each found it.

| Kind, in programs that F# accepts | Found by | Now |
|---|---|---|
| A parameter with an attribute: `f ([<InlineIfLambda>] g: int -> int) (x: int)` | both | fixed |
| An operator as a parameter or in a pattern: `let apply (+) a b = a + b` | both | fixed |
| The attributes of what is returned: `let f x : [<A>] int = x` | both | fixed |
| A record with another's fields: `{ ...r }` | both | marked |
| A path into a library's type: `Math.PI` "led nowhere" | one | marked |
| A tuple in two pairs of parentheses, or a unit in a tuple | one | fixed |
| Two parameters of one name with a capital: `k (Some X) X` | one | fixed |
| `X<int>()`, with an `X` that has no parameters | one | not fixed: the question that the model is asked has no place for the arguments, and says so |
| Measures count among the parameters of an abbreviation, and of nothing else | other | fixed |
| A measure under another name of its attribute | other | marked |
| Names that F# makes up, `_arg1` and `unitVar0`, if a program uses them | other | not fixed |

Both also saw that `#if COMPILED` differed. That was my comparison, not the model.

**In programs that F# rejects** they found nine more. Those that need no types are right or marked now: two declarations of one name, a value directly in a namespace, a label that isn't there, an abbreviation with the wrong number of arguments.

**The rest will stay.** On some errors F# leaves out a whole declaration, or a whole file, and whether it does depends on its type checking: `let (|P|_|) x = if x > 0 then x else 0`, `[<Literal>] let C = a + 1`. The model says that the name is there. So it will sometimes be wrong while somebody types, unless a file with errors counts as not known. That is for you to decide.

## What I take from it

- **Real code found many of them.** Attributes on parameters were in FSharp.Core's own source and in WoofWare.Incremental, and those of a return type and the record spreads in F#'s tests.
- **So a sweep over real files should come before the next testers.** Mine took about ten minutes for the 4,137 files. It found two more differences that no tester had, one of them made by my own fix. I'd add it as an ignored test. I haven't, as it needs a place in CI, which is yours to say.
- The random functions now make the forms of parameters that were missing, and 743 projects agree.

## How much is known

Being right is easy for a model that says it doesn't know. In those files 2 of 9 entries that were asked for are known. Nearly all of the rest is one mark, for forms that aren't followed: members, `open type`, computation expressions, recursive modules and object expressions. **Members come first**, if the model is to be of use.

## Checks

All on this branch, which has the whole stack:

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy on the whole workspace, docs of sema and the harness | clean |
| sema's full suite | 377 and 1,960 pass |
| `borzoi-oracle-harness` and `borzoi-corpus-diff`, with its sweep `fcs_dump_boundary` | pass |
| 61 faults in this branch and the one before | see below |

- The tests catch 59. The other two: attributes of another library with the name of one of F#'s, for which I have no library, and an attribute found through a module that isn't known in full. 42 of the 61 ran before the testers' fixes, and I haven't run those again.
- The new test takes about 20 seconds.
- The stack is based on `main` at `648a77b90`. `main` has two commits more by now (`26fa99d03`): on a merge with those, clippy on sema is clean and the model's tests pass. I didn't run the rest there.
- The faults and the 4,137 files ran on the same change before it moved to this `main`.
- I didn't run lsp's tests, sema's sweeps or the whole-project gate: no code of the product has changed. The sweeps passed on the libraries' branch, before the move.
- 11 files with errors differ too. I put them down to the declarations that F# leaves out, from their errors, and didn't look into each.
- 496 files couldn't be compared, nearly all because our parser reports errors in them. Many are tests of errors. I didn't check whether some are bugs of our parser.
- Signature files of a project aren't followed. 24 of the old testers' programs have one, and I haven't run those.

## What I'd do next

1. The sweep over real files, as a test.
2. The members of types, a project's own and a library's.
3. Signature files.
4. Then two more fresh testers.
