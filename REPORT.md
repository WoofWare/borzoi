# 1474c: the references handler returns why it has no list

Branch `claude/references-say-why-1474c`, one commit on 1474r (`claude/equality-arguments-of-bare-functions-1474r`): **`3442fb1`**, on 1474r `0a8ae7b` (your copy of my `cdb9818`, same tree, round-3-reviewed), on `origin/main` `8b90ee6`.

**Rebuilt** on 1474r, replacing `ff11061`, which sat on the narrowed 1474b. The claim is unchanged: **the server sends exactly what it sent before**. Only the handler's type changes, from `Option<Vec<Location>>` to `Result<Vec<Location>, UsesUnknown>`.

## Review round 1: what changed

Starting point: `refs/reviews/claude/references-say-why-1474c/1`'s parent, `5e7b0a3` (my `233fa41` with your credit line, kept). One commit, amended: **`3442fb1`**.

### P2: the reason parsed and resolved the file again (`references.rs:655`)

- **Hover's helper is split.** `hover::single_file_unavailable_reason` is now a wrapper: it parses and resolves, then calls `single_file_unavailable_reason_in`. The new function classifies over a tree and a resolution the caller already has. Only for a signature buffer the implementation grammar does not explain does it parse again, under the signature grammar, as hover did. Hover still calls the wrapper.
- **References reuses its own work.** `single_file_references` calls `_in` with the parse and resolution it made.
- **The project's reason short-circuits.** `single_file_references` now takes the project's reason. Where one is given, every refusal uses it and the single-file reason is never computed. Before, `handle_watched` replaced the reason after it had been computed.
- **One counted helper.** A file alone is resolved through a new `handlers::resolve_alone`, which hover's wrapper uses too. Each call is one `single_file.resolve` span, so resolutions can be counted.

**Held by counting** (lib tests in `references.rs`; parse lookups are the parse memo's `parsed + reused` for the request's generation):

| Test | Requests | This commit (resolutions, parse lookups) | `5e7b0a3`'s reason path |
|---|---|---|---|
| `a_file_alone_is_parsed_and_resolved_once_per_request` | `file:` URI no project owns, and `untitled:Alone.fs`; at a space, an unbound name and a bound name | (1, 1) each, as 1474r's single-file path took | (2, 2) at the first declined cursor |
| `a_signature_file_alone_is_parsed_again_only_under_its_own_grammar` | an `.fsi` alone, at `val f`'s name | (1, 2): the second lookup is the signature grammar's | (2, 3) |

The right-hand column comes from this commit's code with `5e7b0a3`'s reason closure put back, calling hover's wrapper, which re-parses and re-resolves. That is `5e7b0a3`'s behaviour, with the counting span present. Both tests fail there.

Under the `untitled:` URI a re-parse is real (the memo keys by path), so it is the case where the duplicate cost most. Both URIs now take one lookup.

### P3: the record sorted the locations (`references_served_target_exhaustive.rs:645`)

`response` no longer sorts: a list is written in the order the server sends it.
- I rewrote the record from 1474r's handler (`0a8ae7b`, in the main checkout, with the same block reading 1474r's `Option<Vec<Location>>`), **twice, in two processes**.
- The two runs are byte-identical, and identical to the previous, sorted record. So the server already sends every list in a fixed order, source order (`handlers_references::references_are_listed_in_source_order`), and the order does not vary between runs.
- The committed file is unchanged. The test now fails on a change of order.

### Checks on `3442fb1`

All through `nix develop`, tests under `setpriv`, in a clean tree:

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | **pass** |
| `cargo test -p borzoi` | **pass**: 1192 unit, 780 integration (29 ignored), 1 + 3 other |
| `cargo test -p borzoi-corpus-diff` | **pass** |
| `bash tools/ci/corpus-sweeps.sh lsp` | **pass** |

Mutations, each restored afterwards:
- `references_result` sends `null` for `NoName`: `references_beside_hover_at_every_cursor_of_every_situation` and `the_server_sends_what_it_sent_before_at_every_cursor` fail.
- The project reason `Symbol(...)` becomes `NoName`: `references_beside_hover_at_every_cursor_of_every_situation` and `references_serve_the_served_target_at_every_cursor` fail.

`origin/main` has since moved to `192bb83`. C stays on 1474r's reviewed `0a8ae7b`, as you asked.

## What it holds

The overnight commit `a8277bd`, as first ported (`4aa489b`, which kept the single-file fallback), plus:
- **`UsesUnknown::PossibleLabel`** (new). On 1474r, the label filter still drops the left of `name = value` under a head it cannot prove a function. A cursor there was answered `[]`, and now has a reason of its own. Hover gives no reason there: the resolver did record the name.
  - The server sends `[]` for it, as for every reason but `NoText`.
  - It is pinned by `handlers_references::a_label_the_resolver_records_under_a_dotted_head_is_a_possible_label`, which uses `M.g (x = true)` in a project file.
- **`server::references_result`** (new, public): the result the server sends for an answer. `references_response` now calls it, so a test can hold the server's result without a connection.
- **The property you asked for.** `references_served_target_exhaustive::the_server_sends_what_it_sent_before_at_every_cursor` asks every cursor of every fixture of the served-target table, in both declaration modes, and compares the server's result with `tests/manifests/references_served_target_responses.txt`.
  - That file is the record of 1474r's results (403 runs of consecutive cursors answered alike). I wrote it on 1474r (`b6d1d2b`) with the same test, whose `response` read 1474r's `Option<Vec<Location>>` directly (`BORZOI_RECORD_REFERENCES_RESPONSES=1`).
  - The test asserts the lines are equal.
  - 1474r's round-1 amend changed no answer, as its report shows on the equality grid. This test passing on the amended base confirms it on this table too.
- **The pinned manifest:** `references_refusals.txt` is unchanged.

The single-file fallback is **kept** in a served implementation file: a cursor the folds serve nothing at is answered by the single-file analysis, and gets the project's reason only where that finds nothing too. The exhaustive test still counts the cursors where the fallback lists, and asserts zero.

## What came from the narrowed 1474b, and is gone

`ff11061` relied on the narrowed 1474b (`c6e2a06`), which removed that fallback. Its `project_references` answered an unserved cursor with the project's reason, and its lib test `a_cursor_the_project_declines_is_not_answered_alone` pinned that. Both came from the narrowing and are not in this commit. The fallback's removal stays with #1601.

## Conflicts

1. `hover.rs`, with `main`'s #1600: the same resolution as `4aa489b`. `classify(…).map(|u| u.in_env(None))` keeps `IncompleteAssemblies` → `OpenedOverUnread` for a file analysed alone. `handlers_references::an_orphans_own_name_after_an_open_has_no_references` asserts `Err(Symbol(OpenedOverUnread, SingleFile))`.
2. `references.rs`, with 1474r's label filter:
   - The single-file label check returns `unknown(kind, PossibleLabel)`. The project path returns `Answer(Err(PossibleLabel))`.
   - `ReferencesAnswer` keeps 1474r's `label_cost` field. Every answer C builds sets it, the error answers to zero.
   - The cost test asserts `is_ok_and(non-empty)` where it asserted `is_some_and`.
3. `server.rs`: `references_response` lists `PossibleLabel` with the reasons sent as `[]`, through `references_result`.

## Is its argument still true on today's `main`?

Yes. On `main` and on 1474r the handler returns `Option<Vec<Location>>`, so no caller can tell "no uses" from "no idea".

## Commands run (all through `nix develop`, tests under `setpriv`)

On `ef3989d` (C on 1474r `cdb9818`), main checkout, clean tree. `233fa41` is that commit moved onto `0a8ae7b`, which has `cdb9818`'s tree, so its tree is `ef3989d`'s (`git diff` empty):

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | **pass** |
| `cargo test -p borzoi` | **pass**: 1190 unit, 780 integration (29 ignored), 1 + 3 other |
| `cargo test -p borzoi-corpus-diff` | **pass**: 104 + 47 (30 ignored) |
| `bash tools/ci/corpus-sweeps.sh lsp` | **pass**, all 5 steps |

Earlier runs of this commit (`c519603` on 1474r `b6d1d2b`, and `9862759` on 1474r `9202d2c`) passed the same set, with the same mutations caught.

`origin/main` moved to `cb6e90a` (#2177, msbuild tests only) after these runs. C stays on 1474r's reviewed `0a8ae7b`, as you asked, so it is not rebased onto it.

## Mutations

| Mutation | `cargo test -p borzoi --no-fail-fast -- references` |
|---|---|
| `references_result` sends `null` for `NoName` as for `NoText` | **Fails**: `the_server_sends_what_it_sent_before_at_every_cursor` (the record), and `references_refusals::references_beside_hover_at_every_cursor_of_every_situation` (the manifest) |
| The project path's reason is never hover's (`Symbol(…)` → `NoName`) | **Fails**: `references_served_target_exhaustive::references_serve_the_served_target_at_every_cursor` and `references_refusals::references_beside_hover_at_every_cursor_of_every_situation` |

## What I did not check

- The whole-project gate was not run. The server's answers do not change here.
- The single-file path's `PossibleLabel` (a dotted head the single-file resolver proves) has no test of its own. In a file analysed alone, the resolver did not record `M.g (x = true)`'s label, so hover's reason answers there instead.

## Doubts, for the reviewer

- `UsesUnknown::Symbol` carries hover's `DefinitionUnavailable`, so references' reason text is tied to hover's wording. `references_refusals` checks the two agree at every cursor.
- The record holds the fixtures' results as of 1474r. The doc of its constant says to rewrite it only from that commit's handler.
