# F#'s own name tables, printed: report

**Stands on `origin/main` at `118bc97ea`.** Branch `claude/name-table-oracle`, one commit, `3fc4662aad7f8288dcf5e799d68bec24d7339587`. Tests and `fcs-dump` only: nothing in the product changes. First handed over on 31 December 2026, rebased on 1 January 2027.

**What the rebase changed.** #2578 and I had split the same function of `fcs-dump` for the same reason, so I joined the two. `name-tables-batch` takes `assemblyName` too now (#2533). It refuses `symbolNumbers`, as the other operations do. A new test of `main` about friend libraries failed at first, as it goes through a list of oracles that this one is in, and didn't give it its two fields. It does now.

**Checks on this base**, for this branch alone: `cargo fmt --check`, clippy on sema and the harness, and the 10 tests of the oracle, the model and the hostile inputs' table pass. So do clippy on the whole workspace, corpus-diff's tests, its `fcs_dump_boundary` sweep, and the 36 tests in lsp that this touches. The rest is left to CI: I didn't run sema's full suite again. Figures further down are from before the rebase.

## Which parts are worth landing by themselves?

**None of the seven, as they stand.** I'd land a small new test instead, and keep the stack on its branches until the product reads the model.

There's a misunderstanding behind the question, and it's my fault for not being plainer: **nothing in the stack compares F#'s tables with our own answers.** Parts 2 to 7 compare them with a *copy* of F#'s rules. The product isn't in it.

| Part | Lines added | What it checks on `main` today | Needed by a later part |
|---|---|---|---|
| 1. `oracle`: print F#'s tables | 1,688 | Nothing of ours. Its tests show that the tables are F#'s. | By all |
| 2. `module`: the copy | 2,355 | Nothing of ours | By all after it |
| 3. `projects`: the copy over random projects | 491 | Nothing of ours. But its generator (404 lines) doesn't need the copy, and did find a bug of ours; see below. | By 4, 6 |
| 4. `paths`: how F# reads a path | 1,439 | Nothing of ours | By 6, 7 |
| 5. `libraries`: the copy from our reader | 1,310 | Our assembly reader, in part. It needed `[<AutoOpen>]` from the signature before #2542 did. Since then `main` has tests of its own for that, and for the entities. | By 7 |
| 6. `locals`: names inside expressions | 867 | Nothing of ours | By 7 |
| 7. `programs`: project and libraries together | 1,130 | Nothing of ours, though its programs did show the two bugs below when I gave them to the product | No |

**Where I disagree with your guess:** the oracle doesn't pay for itself. It reads the compiler's internals by reflection, so each new FCS may stop it, and no test on `main` would use it.

### What a comparison with our own answers would be worth

I tried it with a throwaway test. At each place whose tables F# gave, it put each name in turn into the source and asked `resolve_project` what it is.

| | Right | Declined | Wrong |
|---|---|---|---|
| 279 random projects, as an expression | 2,281 | 2,619 | 4, each after an `open` that F# rejects and we follow |
| The same, as a pattern | 2,140 | 1,331 | **15, all one bug** |
| 137 small programs of parts 2 to 7, as an expression | 364 | 300 | 1, the known #2191 |
| The same, as a pattern | 52 | 27 | 2, the bug of the random projects |
| 401 of F#'s own small files, as an expression | 2,568 | 1,109 | 0 |
| The same, as a pattern | 348 | 88 | 0 |

- I left out the names that mean nothing to F#, where we said nothing either, and those that a pattern newly declares, where we agree.
- For the names of libraries I only checked that both sides have a library's.
- The test reported 15 more. I looked at each, and they're its own mistakes: names put in a query's operator, `#if COMPILED`, and lowercase constants, which a pattern never means.

**The bug is real, and `main` has it.** In a `let rec` group F# adds the first binding last, so for a case that two of them share the first one counts. We take the last. F#'s ordinary record of the use says so too:

```fsharp
module M
let rec (|Z|X|) q = if q = 0 then Z else X
and (|Z|X|Y|) q = if q = 0 then Z else if q = 1 then X else Y
let f q = match q with Z -> 0 | _ -> 1 // F#: the Z of line 2. We say line 3.
```

With two plain `let`s the last counts, and we're right. I found no issue for it.

### What I'd land

**The names in scope as patterns, over random projects.** That's #1946, which is open: `name_env_grid` on `main` asks about every name as an expression and as a type, and not as a pattern. The new bug was only there. It takes the generator of part 3 without the copy, and a comparison of perhaps 150 lines.

**It doesn't need the oracle.** `uses-project-batch` can say what each probe means, at the price of a few more checks by F# for each project. The tables only save those checks. They become necessary for asking about *every* word at many places of real files, as in the last two rows, and those found nothing.

So: the oracle should land with the first test on `main` that can't do without it, and the copy when the product reads it. I haven't written the test that I recommend. If you agree, I'd do it next, with the fix for the bug.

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
