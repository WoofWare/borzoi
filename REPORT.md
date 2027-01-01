# The copied name environment, started from the libraries: report

**Stands on `claude/name-table-paths` (`2ede3dee0`).** Branch `claude/name-table-libraries`, one commit, `ed38f9ab8a92ee90ca1dacba70d55b6d001a038b`. Tests only: nothing in the product changes. First handed over on 31 December 2026, rebased on 1 January 2027.

**What the rebase changed.** #2542 landed: the reader takes `[<AutoOpen>]` and `[<RequireQualifiedAccess>]` from the signature. So one of my seven causes for a mark is gone, with my own way round it, and the tests agree with F# without them.

**Checks on this base**, for this branch alone: `cargo fmt --check`, clippy on sema and the harness, and the 21 tests of the oracle, the model and the hostile inputs' table pass. The rest is left to CI: I didn't run sema's full suite again. Figures further down are from before the rebase.

## In short

- The model now starts from a project's references, as F# does. What it says it knows is what F# has: for the 493 names that a first file starts with, after some `open`s, and after each `open` of twelve fixture libraries.
- Every fact that our reader doesn't give is a mark with a cause, and the test pins what each cause costs. As the facts land, the numbers go down and the test says so.
- **One fact matters far more than the others: whether a library's signature hides what a type is.** Without it, nearly nothing in an expression is known.
- **This branch has a bug that the next but one fixes.** A project that starts from its libraries loses `[<Literal>]`, `[<Struct>]` and the like, as the walk over a project then takes them for types that say nothing. No test here puts the two together. `claude/name-table-programs` does.

## What each missing fact costs

How many of the 3,451 pairs of a table and a name aren't known at the start of a file, where the marks of that cause are the only ones:

| Cause | Pairs | What's missing |
|---|---|---|
| `HiddenCases` | 984 | A public union without cases: its representation may be private, and then F# has its cases in the tables; or the signature hides it, and then it has none. |
| `OnlyInSignature` | 490 | A type or module that only the F# signature has. The reader lists its name, and not what it is. Nearly all are FSharp.Core's array types, which nobody names. |
| `HiddenRepresentation` | 70 | A class or record that the signature may hide. F# then takes it for neither, so it has no constructor and no labels. |
| `Abbreviation` | 20 | What an abbreviation stands for. The reader has the path; I don't follow it yet. |
| `NotRead` | 7 | What the reader leaves out and says so. |
| `Internal` | 0 | Whether a library shows our project its internals. FSharp.Core shows its own to nobody here. |

The first and third are one fact. The 984 come from a single union, `AsyncReturn`, which FSharp.Core's signature hides. Leaving that mark out makes nothing wrong, and the test holds the model to that too.

## How it reads them

`name_env/library.rs` builds F#'s tree for each assembly from what `borzoi-assembly` gives. For an F# library it goes by the signature: what that doesn't list isn't there, and the types are in its order. The oracle now also says which references F# imported, in F#'s order.

It doesn't follow the members of library types, so a path into one is a mark. A type that opens itself is one too.

## Mistakes that the tests found on the way

Each was a wrong answer of the model, and is fixed:

- F# files a generic type under its full name too (``List`1``).
- It invented two names: a compiled type that the signature doesn't list, and the label of a record that the signature hides.
- Two types of one name were in the reader's order and not the signature's.
- A `[<Literal>]` of type `decimal` isn't a constant in the metadata, but may stand in a pattern.
- A measure counts as a class.

**The fixture test was hollow at first.** It passed while nearly everything in the fixtures was behind a mark. It now fails unless three quarters of the pairs are known, and the last three of these mistakes came from that.

I put 41 faults into it one at a time. The tests catch 40. The other leaves out the mark for a record's labels where only the code has `[<RequireQualifiedAccess>]`. Another mark covers the same names today, so it will only show once that one goes, and the code says so. Seven of the 41 got past the tests at first, because one unknown type in my fixture hid all that was declared beside it. I ran only the new faults again after changing the fixture for that.

## What the tester found

A fresh tester, who had only the code, found seven faults: names that the model had wrong, or lacked without a mark. Three showed in published libraries. No library made it panic.

| What went wrong | Now |
|---|---|
| `[<AutoOpen>]` in the code but not in the signature (Fantomas.FCS) | Fixed: the reader has the signature's |
| `[<RequireQualifiedAccess>]`, the same | Marked at first; right since #2542, as the reader has the signature's now |
| `InternalsVisibleTo` was ignored | Marked, wherever a library has the attribute |
| Types whose names need backticks: only generic ones are filed with them | Fixed |
| Two functions with one `[<CompiledName>]` (FsCheck), or a literal with one | Marked: the reader gives the compiled name |
| An active pattern that a class binds with `let`, and that a member uses (Argu) | Marked |
| A library with several F# signatures, or none | Marked |

- **The active pattern is wrong in a project's own files too**, and so in the three branches before this one. The fix is here and not there, so as not to change what you may be reading.
- **The comparison is sharper now.** Each fixture is held to F# on its own, one `open` at a time, and must have three quarters of its names known (but for one that opens a class for every file). Before, one type of FSharp.Core that isn't known could hide such gaps. `tests/fixtures/name_env_library` has a case for each fault, and the two `name_env_unsigned` libraries have no signature.
- I ran the tester's 35 libraries through it again, and 12 published packages, FSharp.Compiler.Service among them. Nothing differs. Those runs aren't in the tests, and Argu wasn't among the packages.

## Checks

On the old `7a88b3f47`:

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy on the whole workspace, docs of sema and the harness | clean |
| sema's full suite, for this branch and the three below it | 374 and 1,950 pass |
| sema's sweeps | pass |
| `borzoi-oracle-harness` and `borzoi-corpus-diff` | pass |
| the `fcs_dump_boundary` sweep, as the oracle's answer has a new field, `References` | 2 pass |

- The three new tests take about 40 seconds.
- I didn't run lsp's tests or the whole-project gate again. The product's code is unchanged.
- On the new base, this branch alone passes fmt, clippy on sema and the harness, and the tests of the model, the oracle and the hostile inputs' table. The last branch's report has the full checks for the stack, all but sema's sweeps.

## Not done

- The members of library types, so a path into one is a mark.
- What an abbreviation of a library stands for.
- Type providers, and old versions of FSharp.Core.

## Worth an issue

These are facts that the reader could give, and each would take marks away:

1. Whether a signature hides what a type is. This is by far the most useful.
2. Which projects a library shows its internals to.
3. (Done by #2542: the signature's `[<RequireQualifiedAccess>]`.)
4. That a function's own name wasn't found. Two functions with one compiled name come out under that name, with nothing to say so. **The product may show that name where F# has another**; I haven't checked.
