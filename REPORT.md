# F#'s name environment, copied for a project's own files: report

31 December 2026. Branch `claude/name-table-module`, one commit, on top of `claude/name-table-oracle`: `46c167ddffaf6fa78c7e08daea61d61ba5d3fa12`. Tests only: nothing in the product changes, and nothing in it can call this.

**Moved.** The branch is now based on `main` at `648a77b90`. Its change is line for line what it was as `32edd3a56`. Alone on the new base, it passes fmt, clippy on sema and the harness, and the tests of the model, the oracle and the hostile inputs' table. The other checks below ran before the move; the last branch's report has the full ones for the stack.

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
