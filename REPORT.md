# 1474d: find-references refuses with a reason, never null or `[]` for an unidentified name

Branch `claude/references-refuse-with-a-reason-1474d`: **`15e40dd`**, one commit on 1474c's PR head `acee5be` (#2187), on 1474r as merged (`f73b2e6`, #2184). It is review round 1's `2a1c8b0` with the three findings addressed, and your credit lines kept.

**Rebuilt** on the rebuilt 1474c, replacing `74fc822`. It starts from the overnight commits' fallback-era port (`15c17e5`, `0042673` + `4d1d903` squashed), so the single-file fallback is kept here too.

## Review round 1

### P2: `PossibleLabel` said the analyzer can't tell (`references.rs:115`)

The sentence now puts the limitation on find-references: "Find-references can't tell whether … : it decides what is applied more coarsely than hover and go-to-definition do. This doesn't mean it has no uses." The variant's doc says the same.

I asked the same question of every other message, with the table over every cursor (`references_refusals`), which now also asks **go-to-definition** at every cursor.
- **Fixture.** It gains the reviewer's case: `let f (b: bool) = b`, `let x = true`, `let r = f (x = true)`.
- **New assertion.** Wherever references refuses with a sentence saying that nothing is known there, hover does not describe a symbol and definition finds nothing. Those sentences are no name, no text, undecided defines, not analysed, and hover's own explanation.
- **Result.** It holds at every cursor of the seven situations. So of D's messages, only `PossibleLabel`'s could contradict hover and definition, and it was the one reworded.
- **The reviewer's cursor.** `x` in `f (x = true)` is pinned. In no project and in the project that does not evaluate, hover describes it, definition finds it, and references refuses it as a possible label. In the served projects it is listed.
- **The check catches a planted contradiction.** Answering that cursor `NoName` instead of `PossibleLabel` fails the new assertion: "NoProject, Refusals.fs at 223: Answers { hover: Describes, definition: true, with_declaration: Refused("no name"), … }".
- **Not reached.** `NotAnalysed` is reached by no cursor of the table, so its sentence is checked only by reading. A file that doesn't parse gives hover nothing either.

### P2: a refusal without the declaration could hide a lost list (`handlers_references_diff.rs:425`)

New check. Wherever the answer with the declaration lists a use besides the declaration, the answer without it must be `Ok` and exactly those uses. A miss is collected and asserted empty, and a floor asserts that some target is checked at all.

**A planted refusal fails it.** In `handle_watched`, I refused every non-empty list asked without the declaration (`NoName`):
- with the new check, the test fails at `alpha` (6 uses besides the declaration), `x`, `a`, and more;
- with only the new check reverted, the same planted handler **passes**, which confirms the finding.

### P3: an empty answer was counted as a location (`handlers_references_corpus_diff.rs:439`)

An empty list asked with the declaration now goes to its own `Tally::empty_answers`, not to `divergences`.
- The sweep prints and writes the empty answers (`empty_answers.txt`), and fails on any.
- They are not in `returned_locations` or the corroboration rate.
- The published metrics are unchanged. The namespace manifest doesn't move, and `mismatches.divergences` no longer counts them.
- `summary_json_contract_is_versioned_and_preserves_denominators` now gives the tally an empty answer, and expects the same `returned` (10) and rate as before.

I **could not run** that sweep, because the F# compiler corpus is not in this container (`BORZOI_CORPUS`, `../fsharp`). So the fail-on-any is checked by reading only.

### Manifest

`references_refusals.txt` gains the rows of the three new fixture lines in each situation, and the whole-file and end-of-file rows change extent. No earlier row changes its classes. The 117 moves below are against 1474c, as before.

## Which cursors now get an error

The server answers `RequestFailed` (-32803), with a message saying why, at every cursor where find-references identifies no symbol. Before this commit, the server sent `[]` at those cursors (or `null` for a missing document):

| Where | Reason | Message |
|---|---|---|
| a name hover explains: deferred, unresolved or unrecorded, in a project file, a file alone or a signature file | hover's | `Find-references can't tell which symbol this is, so it doesn't know its uses. This doesn't mean it has none.`, a blank line, then hover's reason and note without its heading |
| no identifier, and no symbol recorded there (whitespace, punctuation, a keyword) | `NoName` | `There is no identifier at this position, and the analyzer recorded no symbol here.` |
| the document isn't open, or a path-equal buffer shadows it | `NoText` | `The document isn't open, or a document opened earlier names the same file with different text.` (was `null`) |
| the file's `#if` symbols are undecided | `UndecidedDefines` | `This file's `#if` directives read a symbol the build may or may not define, so the analyzer doesn't know which code is compiled.` |
| the parse fails, or the file is no implementation | `NotAnalysed` | `The analyzer couldn't analyse this file.` |
| the left of `name = value` that 1474r's label filter leaves out | `PossibleLabel` (1474c's) | `Find-references can't tell whether this is a named argument's label, which names a parameter of what is applied, or the left of an equality, which uses the value of that name: it decides what is applied more coarsely than hover and go-to-definition do. This doesn't mean it has no uses.` |

Nothing else changes. A cursor whose symbol is identified gets its list exactly as before, an empty one included (asked without the declaration, for a target used nowhere else). Whether that empty list is true is the next change's claim.

## No cursor that got a non-empty list gets an error

`references_served_target_exhaustive::the_server_lists_where_it_listed_before` asks every cursor of every fixture of the served-target table, in both declaration modes. It compares what the server sends (`server::references_result`) with `tests/manifests/references_served_target_responses.txt`, 1474c's record of what it sent before this commit:
- **every list sent before is sent again, the same;**
- **only a request answered `[]` or `null` may now get an error;**
- every recorded cursor is asked.

Of the 3294 requests, **2294 that were answered `[]` are now refused**: 716 with hover's reason and 1578 with `NoName`. Every other request gets the same answer as before. No list became an error.

`references_refusals.txt` holds the same for its own table, which covers no project, a project with no .NET root, one that does not evaluate, a signature file, undecided `#if` symbols, an unopened document and a shadowed buffer. It moves 117 lines, all from `[]` or `null` and none from a list:

| Moved from | Moved to | Lines | Which |
|---|---|---|---|
| `[]` | refused with hover's reason | 30 | Exactly the lines beside `hover: explains` |
| `[]` | refused: no name | 84 | 76 beside a silent hover, 8 beside a type-only hover |
| `null` | refused: no text | 2 | The unopened and the shadowed document |
| `[]` | refused: undecided defines | 1 | |

## A refusal costs no more work than the empty list did

This commit adds no analysis. It changes what the server sends for an answer the handler already has: `references_result` maps `Err(why)` to `why.refusal()`, a sentence, or hover's explanation already computed in the `DefinitionUnavailable`.

1474c's count tests run on this commit unchanged, and they ask exactly the cursors this commit now refuses: a file alone at a space (`NoName`) and at an unbound name (hover's reason), under a `file:` and an `untitled:` URI, and an `.fsi` at `val f`. Each takes one single-file resolution and one parse lookup per request (two lookups for the `.fsi`, the second under the signature grammar). That is the same as the request that answered `[]` before 1474c.

On the project path, the reasons are read from the folds the request already holds (`classify` over the fold), as in 1474c.

## Conflicts and second claims

- Onto 1474c's round 1: `references_served_target_exhaustive`'s `response` keeps 1474c's sent order (no sort) and this commit's error reasons.
- `server.rs`, against 1474c's `references_result`: it now returns `Result<&[Location], String>`, the list or the error's message, and `references_response` sends it as a result or as `RequestFailed`.
- `PossibleLabel`'s sentence is new to this commit, because the reason is 1474c's. It is pinned in `server.rs`'s `references_refuse_every_reason` and named in `references_refusals`' own reasons. The table now reaches it (`x` in `f (x = true)`).
- `crates/corpus-diff/src/handler_diff.rs`: `xml_doc_sig: None` in the `ProjectUse` of `an_empty_references_answer_is_wrong`, a field `main` added in #1831.
- No second claim: the single-file fallback is untouched (#1601), as is everything 1474c and 1474r decide.

## Commands run (all through `nix develop`, tests under `setpriv`)

On `15e40dd`, in a worktree, clean tree:

| Command | Result |
|---|---|
| `cargo fmt --check` | **pass** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **pass** |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-corpus-diff` | **pass** |
| `cargo test -p borzoi` | **pass**: 1195 unit, 786 integration (29 ignored), 1 + 3 other |
| `cargo test -p borzoi-corpus-diff` | **pass**: 105 + 47 (30 ignored) |
| `bash tools/ci/corpus-sweeps.sh lsp` | **pass**, all 5 steps |

`origin/main` is `f73b2e6` (1474r merged), the base of 1474c's PR head: nothing to rebase onto.

## Mutation

In `server.rs` `references_result`, `NoName` is sent as `[]` again:

`cargo test -p borzoi --no-fail-fast -- references` gives three failures:
- `server::tests::references_refuse_every_reason`;
- `references_refusals::a_blank_and_an_unopened_document_are_refused`;
- `references_refusals::references_beside_hover_at_every_cursor_of_every_situation`.

Restored afterwards.

## What I did not check

- The whole-project gate (`tools/ci/project-corpus-gate.sh`) was not run.
- The ignored references corpus sweep (`handlers_references_corpus_diff`) is not in `corpus-sweeps.sh lsp`, so it was not run.

## Doubts, for the reviewer

- A parser panic in a file whose defines are partly unknown is answered `UndecidedDefines`, not `NotAnalysed`, because `parse_buffer` declines both the same way. `parser_panic_sweep` holds parser panics to none.
- The `Symbol` refusal's text is hover's explanation without its heading, so a change to hover's wording moves the error's text. `references_refusals` pins which kind of reason refuses a row, not the sentence.
