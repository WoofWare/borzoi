# #1254 step 4: definition and hover over every symbol set

Branch: `claude/definition-over-symbol-sets-1254`, one commit (55c6faff) on
step 3 (`claude/find-the-symbol-sets-1254`, c8fffe5d), which is on main.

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

## Codex round 4

No wrong definition, and nothing about the budget, the caches or the order.
Five findings:

1. **No hover at all isn't a disagreement.** The "depends" hover is given
   only where two sets' hovers differ. Where every set finds the definition
   but none has a hover, hover answers nothing over the sets. The decision is
   now a method of the shared record (`SetAnswers::hover_decision`), and
   `hover_is_decided_from_the_definition` checks each of its seven cases
   directly. Undo check: without the change, it fails.
2. **A cursor in code a set skips.** The loop now checks, before reading
   either answer, that the cursor isn't in an `INACTIVECODE` token under any
   set; if it is, neither definition nor hover answers over the sets.
   `a_cursor_in_code_one_set_skips_is_not_answered` pins the reviewer's
   shape: each set reads one of two `, n` lines of a tuple. **But it passes
   without the check too.** In every shape I tried, the sets already disagree
   there. So I have no input the check changes, and this fix has no undo
   check yet. I've asked the subagent hunt below to look for one.
3. **The message promised too much.** The `Tried` sentence now says the
   answers come "where all N ways the build may define … agree, and the whole
   project can be read under each". That stays true whatever else a set's
   fold meets. Of those other refusals, the evaluation can see one: a
   language version in doubt. The verdict now records it (`version_doubted`,
   from `ParseInputs::guessed_from`), and the sentence adds that a file which
   reads differently at another language version prevents it. The wording
   test checks both sentences.
4. **Files scanned twice in a request.** `locate_file_over_symbol_sets` now
   reads the refusal the request's own fold just recorded, rather than
   folding again, so a request scans once. Step 3's kept names make a warm
   request scan none.
5. **The interruption test cancelled too early.** It now cancels at a
   generated checkpoint of the request itself (1..16), through a `tracing`
   subscriber, and asserts that a request stops there if it reaches that
   checkpoint, and finishes if it doesn't. The subscriber counts only
   checkpoints a notification can stop: `inbox.checkpoint` now carries
   `watched`. Without that, a cancellation landing on a checkpoint of work
   run under `Watch::unwatched()` let the request finish, which is how the
   first try at this failed. 8 requests stopped at their checkpoint over the
   run.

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

## The hunt for wrong answers

As you asked, a fresh subagent is driving the server: generated small
projects with `#if` around commas, `open`, whole and twin modules, types,
cases, parameters and so on; the cursor on every character; each answer
compared with servers told every possible assignment. It has the diff and the
round 4 findings, but not my reasoning. I'll add what it finds here.

## Checks

- Passed on 55c6faff: `cargo fmt --check`; `cargo clippy --workspace
  --all-targets --all-features -D warnings`; strict rustdoc for `borzoi`; the
  `symbol_sets_*` integration tests (5); and the `project_deferral`,
  `symbol_sets`, `file_folds`, `parses` and `handlers::symbol_sets` unit
  tests (65).
- To run after the hunt: the whole of `cargo test -p borzoi`,
  `-p borzoi-corpus-diff` and `-p borzoi-oracle-harness`, and the `lsp`
  sweeps.
- Left to CI: `tools/ci/project-corpus-gate.sh`. **Step 4b**, next after
  these reviews, makes the whole-project gate grade such projects; until then
  CI grades this only on generated projects.

## Not covered

- A failing restore: the env is shared uncached across the sets of one
  request. There's no test, since that needs a real `dotnet restore` that
  fails.
- `[<Conditional>]` (#2485): sema gives no type for such a call, so no answer
  depends on it.
