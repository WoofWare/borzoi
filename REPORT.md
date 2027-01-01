# F#'s name environment, copied for a project's own files: report

**Stands on `claude/name-table-oracle` (`3fc4662aa`).** Branch `claude/name-table-module`, one commit, `97c06100aab6936bc5e216b713f0bdc54acdc30e`. Tests only: nothing in the product changes. First handed over on 31 December 2026, rebased on 1 January 2027.

**Codex round 1, and what I did with each finding:**

| Finding | Now |
|---|---|
| 1. The receiver of a member in an object expression | Fixed: nothing is known in such a member |
| 2. `let (private X) = 1` | Fixed: the word may stand before the pattern |
| 3. An own `type Literal`, `AutoOpen` or `Struct` | Fixed: FSharp.Core's `XAttribute` comes before any own `X` |
| 4. `unknown > 0` is met by any mark | Each hidden form pins every line, table and name where F# has something else than the model knows of, so where a mark is needed. All 30 had such a place, so none had passed by luck. |
| 5. The table of type parameters | Not covered, and the code says so. It names every table of F#'s now, so that a new one can't be forgotten. |
| 6. Numbers of type arguments from 0 to 2 | All that either side has |

**The comparison has a test of its own now**, `the_comparison_sees_each_table`: thirteen changes of one entry each, and it has to name every one. I undid it in four ways, and it noticed each.

**Over real files it shows nothing new.** I ran the complete comparison at the top of the stack over F#'s own 4,137 small files. The same 17 differ as before, which the last report explains: six in code without errors. Five of those are only F#'s way of recording a label, and one uses a name that F# makes up. At the top of the stack your findings 1 and 3 were right already, and 2 doesn't occur in those files. So the small programs find such things, and real files hardly do.

**I'd stop reviewing this part and those after it** until you've decided about them. The oracle's report says why.

**Checks on this base**, for this branch alone: `cargo fmt --check`, clippy on sema and the harness, and the 13 tests of the oracle, the model and the hostile inputs' table pass. The rest is left to CI: I didn't run sema's full suite again. Figures further down are from before the rebase.

**Known to be wrong here, and fixed further up the stack.** An active pattern that a class binds for itself (`claude/name-table-libraries`); and, in `claude/name-table-programs`, measures among an abbreviation's parameters, operators by their spelling, exceptions that open themselves, and two declarations of one name.

## In short

- borzoi-sema's tests now have a model of F#'s name environment. For any place in a project's files it says what each of F#'s name tables has for a name, or that it can't know.
- For 45 small programs, everything it says it knows is what F#'s own tables have, at every name that F# looked up. The next branch does the same for random projects.
- A tester who hadn't seen my reasoning found five kinds of wrong entry and a stack overflow in the first version. They're fixed, and nearly all of their programs are tests here.

## What it is

It's in `crates/sema/tests/all/name_env/`, in the test binary, so the product can't reach it.

- **One list.** The environment is the list of what was added to it, newest first, and every table is read out of that list. Each addition is one of F#'s functions, and says beside it which.
- **A walk** goes through the files in F#'s order: namespaces and their parts, modules, `open`, module abbreviations, types and `and` groups, exceptions, values and active patterns, `[<AutoOpen>]`, `private`.
- **Marks.** What the walk doesn't follow leaves a mark in its place. A mark says why, which kinds of entry it may hide, and the one name it may hide if that's known. A table stops at the first mark that may hide the name.

### What it marks and doesn't follow

- `rec` modules and namespaces, `open type`, tuple and other compound patterns at the top level, measures, `extern`, exceptions with another name, types that open themselves.
- An abbreviation of something on a path (`type X = N.Y`), and attributes that may be F#'s under another name.
- Inside expressions: the names that a pattern or loop may bind, and everything in a computation expression.
- Everything inside a type's members.
- Every name that a library may have, since none is read here. The tests promise that their five names are in no library.

**Signature files aren't followed and leave no mark.** Neither are they read: `walk_project` takes implementation files only, and its header says so.

## How I know

- **15 programs that it follows in full**: all tables agree, and nothing is unknown at the end.
- **30 programs with a form that it marks**: in each one that form gives a name a newer meaning than the one the model knows of, so a missing mark would be a wrong answer.
- **27 faults put into the walk, one at a time**, are all caught, each by the program that is about it. Three weren't at first and got programs of their own. The list has most of the changes that the tester got past my first tests.

I had to do that fault run twice. The first time one of the tests was already failing, so every fault looked caught. The script now refuses to start unless the tests pass, and that failure was a real mistake: at the types of an active pattern's parameters, its cases are in scope already.

## What the tester found

About 150 programs in 22 minutes. Wrong entries with no mark, on programs that F# accepts:

1. An attribute by another name (`type AO = AutoOpenAttribute`) was ignored.
2. The project's own attribute reached by a path (`[<Q.AutoOpen>]`) was taken for FSharp.Core's.
3. `[<Struct>] type X = Y` with no type `Y` is a struct with a case, and has a constructor.
4. After `let rec … and …` the first is the newest, not the last.
5. An exception's members had the environment from before it.

Also: `type X = Y and Y = X` overflowed the stack; types and attributes in `let rec` are read before the names are there; so are constraints after the type's name is; locals and custom operations weren't marked; ``` ``global`` ``` was taken for the keyword. All fixed. It found nothing in accessibility, namespaces in many parts, chains of abbreviations or opens through abbreviations.

Left as they are: a second type of one name in a file, which F# rejects; and `#if COMPILED`, since the tests parse without F#'s symbols.

## Size

2,080 lines, over your 1,500. About 1,500 are the model, 270 the comparison, and the rest are programs. I found no cut that leaves each part with a test. Read it in this order: `declared.rs`, `environment.rs`, `walk.rs`, `name_env_tables.rs`.

## Checks

On this commit alone: `cargo fmt --check`, clippy for sema and oracle-harness with `-D warnings`, strict docs for sema, the harness's own `hostile` tests, and all `name_env` and `name_tables` tests pass.

I didn't run the rest of the sema suite again for this branch. It adds tests and changes none of the code or helpers that the others use.

## Not checked

- Signature files, scripts, and F#'s parallel checking of files.
- Records with `{ ...Other }` against F#; they are marked.
