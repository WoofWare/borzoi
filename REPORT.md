# #1254 step 4: definition and hover over every symbol set

Branch: `claude/definition-over-symbol-sets-1254`, one commit (21062620) on
step 3 (`claude/find-the-symbol-sets-1254`, d21f3bf1), which is on step 1. It
goes back to Codex as it is.

Rebuilt on the review's design (`claude/cloud-notes-1254`). The search,
`Effort` and the counted budget are gone; step 3's rule decides which
projects are tried.

## What it does

- **One loop** (`handlers/symbol_sets.rs`) folds the project under each set
  that its refusal says to try. It records each set's definition at the
  cursor, and its hover where hover asks. Definition and hover read their
  answers off the same record.
- **One env per request.** The first set's fold gets the env, and every other
  set uses it (`RequestEnv`), so a slow or failing restore happens once. A
  set's fold starts from another set's earlier fold against the same env (the
  lowest set's, so not by hash order).
- **Definition** answers where every set gives the same location.
- **Hover** decides from definition. If every set finds the same
  declaration, it gives the sets' common hover; if their hovers differ, it
  says what it shows depends on the build's `#if` symbols, and never "No
  definition available". If no set has a definition (a literal, say), it
  gives a hover every set gives. Otherwise the sets find different
  declarations, and it gives nothing, which settles the subagent's third
  finding. The "depends" hover's range is a set's hover's range, or none at
  all; `identifier_range` is gone.
- **The message** says whether the sets are tried, worked out with the
  refusal, so it's right before any request. When they're tried, it says what
  still falls back to single-file analysis: find-references, completion,
  document and workspace symbols, semantic tokens and diagnostics.

## Tests

- **A server that was edited, interrupted or asked twice equals a fresh
  one** (`symbol_sets_states`, new). This is the review's list of
  contradictions. Two files take turns through a pool of texts: no name, one
  name, two, a type that depends on a name, an `&&` chain, and 6 names (too
  many). Steps are random: edits, a definition and a hover stopped at their
  first checkpoint, every position asked twice. After each step, the
  message, and definition and hover at every identifier, must equal a fresh
  server's. Reached: 26 edits, 15 interruptions, 18 repeated asks, and 50
  comparisons where the sets answered. Undo check: carrying an old verdict
  over to the next refusal (round 3's code) fails it.
- **Against a server told the real symbols** (`symbol_sets_answers`): 108
  answers over sets, all the reference's, 388 declined, 1 "depends" hover,
  accepted only where the 8 told servers give different hovers.
- **Against FCS under the real symbols** (`symbol_sets_fcs`): of 254 uses
  FCS declares in the project, 107 answered over sets, 100 of them in another
  file. Each must be FCS's declaration, whole range included.
- **The message's wording** (`the_message_says_whether_the_symbol_sets_are_tried`),
  rewritten because the sketch deleted it.
- **One pinned cost test** (`symbol_sets_counts`).

## Checks

- Passed on 21062620: `cargo fmt --check`; `cargo clippy --workspace
  --all-targets --all-features -D warnings`; strict rustdoc for `borzoi`; the
  tests above; the `project_deferral`, `symbol_sets`, `file_folds` and
  `parses` unit tests. Clippy's findings from round 3 are fixed: the two
  eight-argument functions now take a `FoldKey`, the verdict is boxed, the
  private doc link is plain text, and the one-armed `match` is an `if let`.
- Running: the whole of `cargo test -p borzoi`, `-p borzoi-corpus-diff` and
  `-p borzoi-oracle-harness`, and the `lsp` sweeps. I'll add the results.
- Left to CI: `tools/ci/project-corpus-gate.sh`. **Step 4b**, next after
  these reviews, makes the whole-project gate grade such projects; until then
  CI grades this only on generated projects.

## Not covered

- A failing restore: the env is shared uncached across the sets of one
  request. There's no test, since that needs a real `dotnet restore` that
  fails.
- `[<Conditional>]` (#2485): sema gives no type for such a call, so no answer
  depends on it.
