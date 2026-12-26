# 1474d: find-references refuses with a reason, never null or `[]` for an unidentified name

Branch `claude/references-refuse-with-a-reason-1474d`, one commit on 1474c (`ff11061`, on 1474b `c6e2a06`, on `origin/main` `a6b183f`): **`74fc8224c12508234b26f25bb3b74baee5cc5244`**.

**Base:** 1474b has since been restarted as 1474r (`claude/equality-arguments-of-bare-functions-1474r`), which keeps main's label filter and no longer removes the single-file fallback. 1474c will be rebased onto 1474r, and this commit after it, once 1474r is in review. The results below are for this commit as it stands, on the old 1474b.

## What it holds

The overnight commits `0042673` and `4d1d903`, squashed into one commit.
- `0042673`: refuse where hover explains.
- `4d1d903`: refuse with the handler's own reasons, never null.

The server answers RequestFailed (-32803) with a reason wherever no symbol is identified. The message is new. It states the claim, gives two examples, explains the manifest move line by line, and lists the tests.

## Conflicts

- `0042673` applied cleanly.
- `4d1d903` conflicted in `crates/corpus-diff/src/handler_diff.rs` only. Its new test `an_empty_references_answer_is_wrong` builds a `ProjectUse`, and `main` gave that struct an `xml_doc_sig` field in #1831 (`f8bce5c`) after the overnight commit was written. The resolution adds `xml_doc_sig: None`. Otherwise the diff to that file matches the overnight commits line for line.
- When C was rebased onto the narrowed 1474b, D applied without conflict. Its message lost a paragraph saying a cursor the folds serve nothing at still falls back to the single-file analysis (#1601). That fallback is gone in served implementation files from 1474b on.

## Is its argument still true on today's `main`?

Yes. On `main` (and on 1474c, which changes no answer) the server sends `[]` at a cursor with no identified symbol, and null for a document it doesn't have. A client reads both as "no uses". `references_refusals.txt` on 1474c pins those answers, and this commit moves them to refusals.

## Manifest

`references_refusals.txt` moves 117 lines, all in both declaration modes together, and no key changes. I counted this earlier on this port, and the check run below confirms the manifest still matches:

| Moved from | Moved to | Lines | Which |
|---|---|---|---|
| `[]` | refused with hover's reason | 30 | Exactly the lines beside `hover: explains` |
| `[]` | refused: no name | 84 | 76 beside a silent hover, 8 beside a type-only hover |
| `null` | refused: no text | 2 | The unopened and the shadowed document |
| `[]` | refused: undecided defines | 1 | |

## Commands run (all through `nix develop`, tests under `setpriv`)

On `74fc822` (main checkout, clean tree):

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-corpus-diff` | **pass** |
| `cargo test -p borzoi` | **pass**: 1181 unit, 775 integration (28 ignored), 1 + 3 other |
| `cargo test -p borzoi-corpus-diff` | **pass**: 105 + 45 (29 ignored) |
| `bash tools/ci/corpus-sweeps.sh lsp` | **pass**, all 5 steps |

## Mutation

In `server.rs` `references_response`, `NoName` answers `[]` again, as before this commit:

`cargo test -p borzoi --no-fail-fast -- references` gives three failures:
- `server::tests::references_refuse_every_reason` (lib);
- `references_refusals::a_blank_and_an_unopened_document_are_refused`;
- `references_refusals::references_beside_hover_at_every_cursor_of_every_situation` (the manifest's 84 `refused: no name` lines).

Restored afterwards.

## What I did not check

- The whole-project gate (`tools/ci/project-corpus-gate.sh`) was not run. The corpus-diff crate's tests were, including `an_empty_references_answer_is_wrong`.
- The ignored references corpus sweep (`handlers_references_corpus_diff`) is not in `corpus-sweeps.sh lsp`, so it was not run. It now counts an empty list asked with the declaration as a divergence.

## Doubts, for the reviewer

- A parser panic in a file whose defines are partly unknown is answered UndecidedDefines, not NotAnalysed, because `parse_buffer` declines both the same way. The message says so. `parser_panic_sweep` holds parser panics to none.
- A refusal's text for `Symbol` is hover's explanation without its heading, so a change to hover's wording moves references' error text. `references_refusals` pins which kind of reason refuses a row, never the sentence.
- An empty list asked without the declaration still means nothing certain here. 1474 (the next commit) makes it mean "searched, none".
