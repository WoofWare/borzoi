# #1254 step 3: find the symbol sets

Branch: `claude/find-the-symbol-sets-1254`, one commit (6ce5314f) on step 1
(`claude/folds-by-symbols-1254`, 5ad9a25a). It needs step 1 first.

## What it does

`SemanticState::symbol_sets` (`crates/lsp/src/semantic/symbol_sets.rs`) finds
the undecided `#if` names that any of a project's parses reads. It starts
with no names. It parses the project under every set of values for the
names found so far, adds any name that a refused parse reads, and repeats
until every set parses. Then it returns every set of values for those
names. Each set's parses stay cached under its `FoldKey`. Nothing calls it
yet; step 4 does.

## The claim, and the test that holds it

Under each set, every file's parse reads only names that the set or the
evaluation decides. So the real build's symbols agree with one set on every
name that any set's parse reads, and each file parses the same under both.

`the_real_symbols_parse_as_one_found_set_does` generates projects of up to 3
files (256 cases, fixed seed). Their files nest `#if`, `#elif` (where the
language version has it, and a nested `#if` under `#else` where it doesn't)
and `#else`. The conditions combine `!`, `&&` and `||` over three kinds of
name: one the project defines, one no build defines, and six the build may
add. Each case also picks a random real value for each name. The test
checks two things:

- Under every set found, every name every parse reads is decided.
- Under the set that agrees with the real symbols, each file has the same
  tree, errors and names read as a fresh parse under the real symbols.

The generator must reach each kind of case. Over the 256 cases it reached
these:

| case | count |
|---|---|
| no undecided name | 3 |
| names found | 145 |
| a name found only in a later round | 53 |
| too many names | 105 |
| too many parses | 3 |
| files with `#elif` | 207 |

Undo check: stopping the closure after its first round fails the generated
test and two of the fixed ones.

## Where it stops

- **Can't close the names** (`Refused`, with the refusal it met). This
  covers four cases: a Compile item that can't be read; a parse that recorded
  nothing; any refusal of the fold that isn't about symbols; and a project
  whose own defines are unknown. That last case includes a target outside
  the SDK that writes `DefineConstants`, so it covers a target that takes a
  name away. A target-added Compile item is refused today only as the fold
  refuses it, through `items_uncertain`.
- **Too many** (`TooMany`): more than 5 names.
- **Too dear** (`TooDear`, with the names found and the parses counted):
  the sets found so far hold more than 4 parses per file, plus 32. Step 4's report says why. A set parses again every file that reads
  a name it changes, so counting the sets doesn't bound the cost.

## Codex round 1

Nothing against the claim. Three findings, all addressed:

1. **The budget refused projects that fit.** It predicted 2ᵏ parses from the
   union of the names a file had read. Now it counts the parses the sets
   found actually hold: one per file and set of values of the names that
   file read. Two sets share a parse exactly where they agree on those
   names (`parses_alike`). The count doesn't depend on what the memo already
   held, so a repeat request can't start a fresh budget. Two files that each
   read 5 names in one `||` now fit (6 parses each). Two that read them in
   separate directives are refused (`too_many_parses_are_too_dear`).
2. **Old sets were never dropped.** When a search ends, the folds of every
   set of the project other than the served one and those of the search's
   last round are dropped. So are the parses only they used, from the
   per-file cache and the memo (`ParseMemo::forget`). The last round is kept
   so that a repeat request finds it cached.
   `a_search_drops_the_sets_it_no_longer_finds` types twenty names one after
   another and then holds 2 sets' parses, 1 fold, 1 refusal, and 2 parses of
   the file in each cache. Undo check: without the drop it holds 40.
3. **The comparison zipped.** The generated test now first asserts that the
   parsed paths are the generated ones, in order.

## The adversarial subagent

I gave a fresh subagent the code and the issue, but not my reasoning. It
found no counterexample to the claim. It probed `#if` inside strings,
comments and interpolations; orphan and doubled directives; BOMs; CRLF and
lone CR line endings; odd whitespace; `#line`; `.fsi` and `.fsx` files;
`#elif` at F# 10; the 5- and 6-name limits; and edits between calls on one
state. Each was checked against every real assignment of up to 9 names.

It raised two minor points:

1. A project with unknown defines got `TooMany` instead of `Refused` when a
   file read more than 5 names. Fixed: such a project is refused at once
   (`unknown_defines_refuse` now reads 6 names).
2. Folds under sets other than the served one can owe extra semantic-token
   refreshes. They only cost requests, and nothing calls those folds until
   step 4. Left as it is.

## Checks

- On 6ce5314f, after round 1: the `symbol_sets` and `parses::` unit tests pass, and the undo checks above fail as they should. The full gate is running again: formatting, Clippy, rustdoc, `cargo test -p borzoi` and `-p borzoi-oracle-harness`, and the `lsp` sweeps. I'll say here when it finishes.
- Before round 1 (674adfdb), every one of those passed, and no sweep manifest moved.
- The new generator has a row in `crates/oracle-harness/src/hostile/boundaries.tsv`.
- Left to CI: `tools/ci/project-corpus-gate.sh`.
