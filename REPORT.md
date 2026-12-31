# F#'s own name tables, printed: report

31 December 2026. Branch `claude/name-table-oracle`, one commit on `origin/main`: `0338299752778f5ebecfcd4ec8c77a64a336f990`. It touches tests and `fcs-dump` only. Nothing in the product changes.

**Moved.** The branch is now based on `main` at `648a77b90`. Its change is line for line what it was as `6a25ade38`. Alone on the new base, it passes fmt, clippy on sema and the harness, and the tests of the model, the oracle and the hostile inputs' table. The other checks below ran before the move; the last branch's report has the full ones for the stack.


## In short

- `fcs-dump name-tables-batch` prints the tables that F# looks names up in, as they were at each name that F# looked up in a project. For each name in scope it says what F# has for it, newest first.
- What it prints is held to things that F# says another way: its record of each use, its completion list, and one program written out in full.
- A tester who hadn't seen my reasoning found three real faults in the first version and a dozen faults that my tests let through. All are fixed, and the tests now fail for each fault that I replayed.

## What it prints

F# keeps its names in one environment (`NameResolutionEnv`). The op prints ten of its tables:

| Table | What a name has there |
|---|---|
| names in expressions, names in patterns | one entry: a value, a case, an exception, types with a constructor, or what `open type` brought in |
| modules and namespaces; the same after `global.` | a list, newest first |
| types; the same after `global.` | a list, newest first |
| types by name and number of parameters; the same after `global.` | one type |
| record labels | a list of records |
| type parameters | one |

An entry says where it's declared: a file and a position, or an assembly and a path. A request has to say how much it wants: `names` and `usesPerFile` are a list and a number, or `"all"`. All tables at all lookups is a great deal of text, so neither may be left out.

### What it leaves out

- **Six fields of the environment**, each named with its reason in `nameTablesLeftOut`: how types are printed, two maps of type arguments that come with some entries, two tables of extension members, and the operators of opened types. The op stops with an error if F#'s environment has a field that is neither printed nor in that list.
- **Places where F# records nothing.** There are no tables at a name that F# found nothing for, at a name being declared (also one that a pattern turned out to declare), or at an active pattern's case in that pattern's own body.
- Overloads: a method that `open type` brought in is listed once for each overload, by what declares it, and not by its signature.

The extension-member tables matter for paths that end in a member. I left them for when the model reads members.

## How I know that it's F#'s

Ten tests, 20 to 40 seconds on this loaded machine, most of it the one start of the oracle.

- **Each use**: over two programs that use every kind of entry, what F#'s public API records for a name is what the table for that position has. There are 19 pairs of table and kind of entry, in a closed list.
- **It can fail**: with the tables of another place, the comparison fails for the names that were opened or declared later.
- **Completeness**: every one of the 574 names that F#'s completion lists at the end of a program is in a table there.
- **Order**: lists are newest first, and a table with one entry has the newest.
- **In full**: for 19 names in one program, everything printed is written out in the test. I read each line off F#'s rules.
- **Every lookup**: for one small program, the list of its lookups is written out, those at one place more than once included.

I put 24 faults into the op one at a time, and each made a test fail. Most of the ones that got past my first tests are among them. Two I didn't replay as such: dropping the lookups of implemented members, and dropping repeated ones. The written-out list of lookups is there for those.

## What the tester found

A fresh agent with the code and the issue, but not my reasoning, spent 27 minutes on it. It also ran the op over 1,486 F# files from the compiler's own source and tests.

1. **An ordinary program broke the decoder.** F# makes an unnamed type parameter for a member that implements a generic one, and gives it no place. It is now printed as declared nowhere. Of the 1,486 files, one hit this.
2. **A file with more than 46,341 lookups was refused**: an `Int32` overflowed where the op spreads its samples.
3. **Extension members from `open type` were shown as the type's own.** They are now shown by the module that declares them, one for each overload.
4. **A dozen faults that the tests let through.** The program written out in full, the exact places of the samples and stricter comparisons came from that.
5. **Comments that were wrong**, mostly about which names have no tables. Fixed.

It found nothing wrong in signature files, `rec`, fragments, `open type` of all kinds, active patterns, SRTP, measures, object expressions, names in backticks, CRLF, a BOM, non-ASCII names, repeated and edited projects, and paths with `..` or links.

### Things about F#'s tables that a model has to know

- A name whose modules are all private to elsewhere keeps an empty list.
- A namespace inside its own file is only that fragment; later files see it merged.
- In a `rec` module, the same module is listed twice.
- A record for the last name of a path covers the whole path.

## Found by the checks

corpus-diff's boundary sweep (`fcs_dump_boundary`, one of its ignored tests) leaves out each field of a request and expects a refusal. My first version answered without `names` or `usesPerFile`, with everything. That's why both are required now.

## A better cut

I kept your cut for this piece, and split the next ones further. Each branch is one commit on the one before it, so they go in this order:

1. `claude/name-table-oracle`: this.
2. `claude/name-table-module`: the model of the tables for a project's own files, with small programs. About 2,000 lines, 1,500 of them the model; I found no cut that leaves each part with its tests.
3. `claude/name-table-projects`: the same over random projects.
4. `claude/name-table-paths`: how F# reads a path of names in them.
5. `claude/name-table-libraries`: the libraries (your piece 3).

**The model lives in borzoi-sema's test binary** (`crates/sema/tests/all/name_env/`). The product can't reach that at all, so it needs no crate, no feature and no new entry in CI.

## Checks

All on this commit, unless it says otherwise:

- `cargo fmt --check`, workspace clippy with `-D warnings`, featureless clippy for cst, assembly, msbuild and sema, and strict docs for sema, corpus-diff and lsp: clean.
- oracle-harness, corpus-diff: pass. The sema and lsp groups of `corpus-sweeps.sh`: every step passes. corpus-diff's ignored boundary sweep passed on the same change just before it moved to this `main`.
- **The full sema and lsp suites ran on the same change before it moved to the newest `main`**, and before `names` and `usesPerFile` were required. lsp passed (1,262 and 824 tests). sema had 1,936 passes and three failures, which were my doing: I rebuilt the test binary while it ran, and those three start copies of it. They pass alone. After the later edit I ran the tests that it touches, in sema, lsp and corpus-diff, and they pass.
- I didn't run `project-corpus-gate.sh`, since nothing that the server answers can change.

## Not checked

- Type providers, and referenced assemblies other than the SDK's and FSharp.Core.
- That the FCS package behaves as the source I read, beyond what the tests compare. The package is 43.13.101 and the source is the revision that `flake.nix` pins.

## Worth an issue

Nothing new. #1113 stays open: nothing compares the product's own answers with these tables yet.
