# #1254 step 3: find the symbol sets

Branch: `claude/find-the-symbol-sets-1254`, one commit (b9e1aa0a) on step 1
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
- **Too dear** (`TooDear`, with the names found and the parses done): the
  request has parsed more than 4 times the project's files, plus 32. The
  request owns the count (`Effort`) and hands it to every set's fold
  (step 4), which counts resolutions and inferences in it too. Step 4's report says why. A set parses again every file that reads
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

## Codex round 2

The search itself was right. All three findings were about dropping old
sets: a refused search left parses behind, so did an interrupted one, and a
drop could take away a parse another project still used. As you asked, the
drop is gone, and the caches are bounded by size instead:

- **Folds:** a project keeps those of the served set and at most 32 others
  (`MOST_SETS`, the most one search can find). Past that, the set used
  longest ago goes, with its parses, resolution, inference, previous fold
  and refusal (`SemanticState::use_fold`).
- **Parses:** each file keeps at most 33 variants (`MOST_VARIANTS`), in the
  memo and in the per-file fold cache alike, across projects and language
  versions. Past that, the one used longest ago goes.

So memory is bounded however a search ends and whoever shares a file, and
an evicted entry costs only a parse or a fold.

**The bound must not be smaller than the work.** A search starts from the
names the last search found. Without that, a repeat search would touch its
earlier rounds' sets first, and those would push the last round's 32 out,
to be folded again. If a starting name is no longer read under any set, the
search starts again from none, so the sets still halve when an edit removes
the last read of a name.

**The parse count now belongs to the request** (step 4's round 2). It
counts parses as they happen (`Effort`). Before, it counted the distinct
parses the sets hold. So a project past the budget does at most 4n + 32
parses per request. What it parsed stays cached within the bounds, and a
later request can finish where it stopped and then answer.

Tests, each with an undo check:

- `twenty_names_stay_within_the_bounds` types twenty names one after
  another, with searches ending each way: found, too many, too dear and
  interrupted (a search stopped at its first checkpoint; the bound is
  enforced wherever an entry is inserted, so where a search stops can't
  matter). Every fold cache stays within 32 sets per project, and both parse
  caches within 33 per file. It fails without the fold bound or the per-file
  bound. Without the memo's bound it fails too, as does
  `a_file_holds_at_most_its_bound_of_parses`.
- `a_repeated_search_parses_nothing` runs a search that finds 32 sets, and
  repeats it. The repeat parses nothing and folds none of the 32 again (their
  parses are the same build). Its file reads its names through one `&&`
  chain, so each round finds one more name. Without the seeded start, the
  sets are folded again. Nesting doesn't work for this: the preprocessor
  evaluates the conditions of `#if`s inside an inactive region too.
- `removing_the_last_read_of_a_name_halves_the_sets` goes from 4 sets to 2.
  Without the restart it stays at 4.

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

- On b9e1aa0a: the `symbol_sets` and `parses::` unit tests pass (14), and
  the undo checks above fail as they should. The full gate is running:
  formatting, Clippy, rustdoc, `cargo test -p borzoi` and
  `-p borzoi-oracle-harness`, and the `lsp` sweeps. I'll say here when it
  finishes.
- Before round 1 (674adfdb), every one of those passed, and no sweep
  manifest moved.
- The new generator has a row in `crates/oracle-harness/src/hostile/boundaries.tsv`.
- Left to CI: `tools/ci/project-corpus-gate.sh`.
