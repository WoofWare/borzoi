# #1254 step 3: find the symbol sets from the texts, under a limit

Branch: `claude/find-the-symbol-sets-1254`, one commit (60fc0245) on
`origin/main` 648a77b9, amended from your 63c97587. Ready for round 7.
This is the independent review's design (`claude/cloud-notes-1254`,
`VERDICT.md`). It replaces the closure search and its counted budget from
rounds 1 to 3 with a limit decided from the texts before any file is parsed.
I started from the review's sketch, checked it, and split it so that step 3
carries the scan, the rule and the group of sets, and step 4 the requests.

## What it does

- **The scan** (`borzoi_cst::directives::names_in_conditions`, with
  `Condition::names`): every name that a line spelt as an `#if` or `#elif`
  mentions. That includes such lines in skipped regions, in strings and in
  comments, so the scan can find too many names, but not too few.
- **The rule** (`semantic::symbol_sets::symbol_sets`): a project whose own
  defines are known is tried if its files mention at most 5 undecided names,
  and 2ᵏ sets × n files is at most 1,024, or 4n where that's more. The rule
  reads only the evaluation and the texts, so no cache, earlier request or
  order can change it.
- **The verdict comes with the refusal.** `FoldRefusal::UndecidedSymbols`
  now carries `sets: Option<Box<SymbolSetsVerdict>>`, one of `Tried`,
  `TooMany` or `TooDear`. It's worked out when the project's own fold refuses.
- **One group of sets per project.** A fold under the served set drops
  every other set's folds except those its verdict tries
  (`keep_only_sets`). Each file keeps at most 33 parses in the memo and in
  the fold's per-file cache, oldest use out first.
- Nothing serves the sets yet; step 4 does. The message's wording is step 4's
  too, since nothing answers over the sets here.

Gone, compared with round 3: the closure search, `Effort` and its counting
at the parser, the starting names, the fold clock and least-recently-used
list, and the verdict carried over from one refusal to the next.

## The limit: 1,024 or 2,048?

Using the counts of the 807 open-source projects (`files` and `worlds`, each
project's worst framework), of the 71 that have an undecided name:

| limit | refused |
|---|---|
| 512 | 7 |
| 1,024 | 3 |
| 2,048 | 2 |
| 4,096 | 1 |

At 1,024 the refused ones are two copies of the F# compiler in Fable (8 sets
over 330 files, and 32 over 424) and Fantomas.FCS (16 over 96). 2,048 would
add only Fantomas.FCS, and would double the worst case: every file reading
every name. At 1,024 that worst case takes 5–6 s for definition plus hover by
the review's measurement, and about 17 s with my larger files. So I kept
1,024. The plan says so.

## Tests, each with an undo check

- `the_scan_finds_every_name_a_parse_reads` (from the sketch): random lines
  include open strings and comments, directives inside them, odd spacing,
  lone CRs and bad conditions. Every name a parse looks up, under any
  symbols, must be one the scan found. Undo check: a scan that skips `#elif`
  fails it, and so does the generated test below.
- `the_bound_is_on_files_read`: a table of names × files at the edges.
  5 names at 32/33 files, 4 at 64/65, 3 at 128/129, 2 at 300 (allowed by 4n),
  1 at 1,000, and 6 names (too many). Undo check: with `>=` in place of `>`
  it fails.
- `a_renamed_symbol_drops_its_sets_folds`: twenty names typed one after
  another; the project holds only the last one's 2 sets' parses, folds and
  previous folds. Undo check: without `keep_only_sets` it fails.
- `the_real_symbols_parse_as_one_found_set_does` (the generated test from
  round 1, kept): 256 projects with nested `#if`/`#elif`/`#else`. Under the
  set that agrees with a random real symbol set, every file parses the same
  as under the real symbols. Reached: none 3, tried 141, a name read only
  under another set 60, too many 112, `#elif` 207.
- `a_file_holds_at_most_its_bound_of_parses` (the memo).

## Codex round 6

Two findings, neither a wrong answer, both fixed in 60fc0245.

1. **The bound of 33 parses is per cache, not per file.** Each project's own
   fold keeps the parse it read, so a file that 34 projects link under
   different defines has 34 parses alive, as on main. I corrected the claim
   rather than the code: the comment on `MOST_VARIANTS`, the plan and the
   commit now say that the sets of one project add at most 32 parses of a file
   to the caches, and that each project's own fold keeps its own besides.
2. **`keep_only_sets` went through six maps on every served fold.** A set,
   `projects_with_sets`, now records each project that may hold folds under
   another set. It is recorded in `parses_in`, where every such fold starts,
   and cleared when a sweep keeps no sets. `keep_only_sets` returns at once
   for a project not in it. Test: `a_project_without_sets_drops_none_and_looks_at_none`.
   Refolding a project with no undecided names, beside one with folds under
   its sets, looks through nothing; refolding the other looks through once.
   Undo check: without the early return, the test fails.

Passed on 60fc0245: `cargo fmt --check`, workspace Clippy, strict rustdoc for
`borzoi`, the `symbol_sets` and `parses` unit tests (20), and the undo check.

## Codex round 4

Nothing wrong with the rule or its answers. Three findings, about cost and
coverage, each now fixed:

1. **The scan didn't check the request's `Watch`.** It now checks it before
   each file (`symbol_sets` takes the `Watch`; `undecided_symbols` and
   `build_parses` pass it on). Test: `a_scan_stops_at_its_checkpoint_and_scans_a_text_once`
   cancels the request at each checkpoint in turn, through a `tracing`
   subscriber on `inbox.checkpoint`. The scan stops there, having scanned
   exactly the files before it. Undo check: without the checkpoint it fails.
2. **Unchanged files were scanned again on each request.** Each file's names
   are now kept beside the text they came from (`ScannedNames`, one entry per
   file, replaced when its text changes), and reused while the VFS gives the
   same text. Test: `a_second_request_scans_no_unchanged_file` scans 2 files,
   then 0 on a repeat, then 1 after an edit. Undo check: without the reuse,
   both tests fail.
3. **The coverage count** now compares the names the first set read with
   those any set read: 50 projects of 256 had a name read only under another
   set.

## Checks

- Passed on c8fffe5d: `cargo fmt --check`; `cargo clippy --workspace
  --all-targets --all-features -D warnings`; featureless Clippy for
  `borzoi-cst`; strict rustdoc for `borzoi`; the `symbol_sets` tests and the
  undo checks above. On d21f3bf1, also strict rustdoc for `borzoi-cst`, and
  the `parses` and `project_deferral` unit tests.
- Passed on c8fffe5d, the full gate: the whole of `cargo test -p borzoi`,
  `-p borzoi-cst` and `-p borzoi-oracle-harness` (1,377 and 1,272 tests in the
  two largest binaries), and the `lsp` sweeps. A first run was stopped when the
  disk filled up, from two targets building at once; the second ran alone.

## Process

Rounds 2 and 3 chained to the previous round's fix, which the repository's
rules say calls for an independent design review. You asked for one, and
this is its outcome.
