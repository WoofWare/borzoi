# Report: #1180, "a discarded inner build says why"

- Branch: `claude/discarded-inner-build-says-why-1180`
- Commit: `95934c4922ee84cd7dfc0fa936fcd55a8724d231`, the only commit on top of `origin/main` at `1460b3c5` (`main` has since gained `7e422d8e`, which touches only `crates/print` and `crates/cst`'s tests; the branch merges with it cleanly, and I did not rebase)
- Ported from: `5dd3a6fa3` on `claude/night/lsp-served-build`
- Result: ported, and every check run passes. Three things need a reviewer's eye: see the next section.

## For the reviewer

1. **I changed the sentence, so Codex has not reviewed its final wording.** The original said "I could not read which target framework its build runs under". It now goes on "from its `TargetFramework` and `TargetFrameworks` properties", because the brief asks for words a user can act on. A unit test pins that `TargetFrameworks` is named.
2. **The message names the properties, not the expression that defeated us.** For `<TargetFrameworks>$([System.String]::Copy('$(T)'))</TargetFrameworks>` it points at the property but does not quote the expression. It also gives two alternatives ("could not read ..., or its evaluation under the one I chose failed"), because `ProjectEvaluation` does not carry which one happened. `ServedBuild::Discarded` does hold `tfm_unknown`, so a follow-up could separate them; that would widen this change, so I left it. The comment in `select_target_framework` says the second alternative should not be reachable.
3. **The case that is not covered is wider than on the night branch.** See "What was left out".

## Conflicts, and what the commit relied on

One textual conflict, in `crates/lsp/src/project_deferral/tests.rs`: the new property `a_discard_leads_with_its_reason` landed beside a doc comment that the night branch had reworded. I kept `main`'s comment and test as they are and put the new property before them.

`project_deferral.rs` merged without a conflict but could not have compiled. It matched on `CompileUnknown::InnerBuildDiscarded` and a `compile` field of `ProjectEvaluation`, which come from an earlier night commit, `3d5181d8` ("the Compile list is served as a verdict", #1121). `main` does not have it: there the Compile list is still a list beside the flag `items_uncertain`.

Adaptations:

- `outer_build_cause` reads the two verdicts `main` has, defines and references, and not the Compile one.
- The tests set `items_uncertain` as `workspace::discarded_inner_build` does, in place of the night branch's `compile_doubt`.
- The property's "hidden" condition is "defines doubted and references `Uncertain`", without the Compile term.
- Comments that described three verdicts describe two.

## What was left out

- **The Compile verdict (#1121).** Consequence: where the evaluator itself doubts both the defines and the reference list (`Uncertain`), the message states only the evaluator's own causes and not the discard, even if the evaluator was sure of the Compile items. On the night branch that last case was covered. In the two project shapes I found that reach this state (an import that is missing, and one whose path we cannot resolve) the message already names that import, which is the root cause. A shape with no recorded structural cause could still say "no specific cause was recorded" for its references; I did not find one, but did not search exhaustively. `a_discard_hidden_by_the_evaluator_s_own_doubt_is_not_stated` pins the behaviour.
- **`crates/lsp/proptest-regressions/project_deferral/tests.txt`.** Its one seed replays the night branch's generator, which has a different shape from `main`'s, so here it would replay an unrelated case.

Kept from the original commit: the `TreatAsLocalProperty` message had lost its line continuations, so it printed long runs of spaces; that is fixed.

## No decision about whether we answer changes

- Outside tests, the diff touches comments, the body of `outer_build_cause`, and nothing else. That function returns text, and its only callers are the two places in `deferrals` that fill in a clause's causes, each inside a branch already taken.
- `evaluation_declines_project_fold` and the whole `impl ProjectEvaluation` (`drops_reference_edges`, `kept_references`, `may_lack_reference_edges`) are byte-identical to `main`'s (compared with `diff`).
- `served_verdicts_decide_as_the_flags_did`, which checks every combination of verdicts and served builds, is unmodified and passes. No existing test line was removed.
- With the product change undone, only the three tests about wording fail; every test of a decision passes both ways.
- One effect follows from the new text: the server resends a message when its text changes, so the toast can be sent again where its cause moves to or from this sentence.

## Messages seen on real evaluations

From a temporary test (deleted, never committed) that evaluated small project files without an SDK:

| Project | Message's cause |
|---|---|
| `TargetFrameworks` from a property function | the new sentence, for both clauses |
| `TargetFrameworks` declared, `TargetFramework` written under an undecidable condition | the new sentence, for both clauses |
| the first, plus an unreadable `DefineConstants` | the new sentence first, then the define's own cause |
| `TargetFrameworks` from a missing import | the import, by path (as before) |
| `TargetFrameworks` after an import whose path we cannot resolve | the import, by its expression (as before) |
| `TreatAsLocalProperty="TargetFramework"` | its own wording, without the runs of spaces |
| `TargetFrameworks` from an undefined property; plain multi-targeting | no message (as before) |

## Commands and results

All through `nix develop --command`, except `project-load.sh`, which enters the devshell itself. `S` stands for `setpriv --bounding-set=-dac_override,-dac_read_search`. Clippy and rustdoc used their own target directories so they could run beside the tests.

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | pass |
| `S cargo test -p borzoi --lib` | 1145 passed, 2 ignored |
| `S cargo test -p borzoi --lib project_deferral` | 42 passed |
| `S cargo test -p borzoi --test all --` with the groups below | 49 passed |
| `S cargo test -p borzoi --test all` | 763 passed, 28 ignored |
| `S cargo test -p borzoi --doc`, and `--bins` | pass (one doctest; no tests in the binary) |
| `S cargo test -p borzoi-corpus-diff` (depends on `borzoi`) | pass |
| `bash tools/ci/project-load.sh` | pass: every project loads, manifest unmoved |

Groups: `project_deferral_e2e`, `hover_served_exhaustive`, `references_served_target_exhaustive`, `served_precedence_abutting_grid`, `served_precedence_table`, `served_reference_grid`, `csharp_sidecar::multi_tfm`, and `sdk_project_fold_e2e`. No top-level group's name mentions `target_framework` or `hover_type`; the last two were added because `tfm` is in a submodule's name and in test names.

No manifest moved, and none was regenerated.

Failures: no check failed. One `rustfmt` call on a scratch copy of `workspace.rs` failed because the copy had no sibling modules; `cargo fmt --check` on the tree is the real check. The commit was pushed before these checks finished, and did not need amending.

## Mutations

Each was run with `S cargo test -p borzoi --lib -- project_deferral workspace::` and then reverted.

| Mutation | Caught by |
|---|---|
| The whole product change undone (the new arm never taken) | `a_discarded_inner_build_says_why_without_treat_as_local_property`, `properties::a_discard_leads_with_its_reason`, `workspace::tests::an_unknown_plural_serves_no_outer_build_facts` (210 others pass) |
| The new arm ignores the defines verdict | `properties::a_discard_leads_with_its_reason` |
| The new arm ignores the references verdict | `properties::a_discard_leads_with_its_reason` |

The restored line continuations in the `TreatAsLocalProperty` text have no test of their own.

## Not checked

- The ignored `lsp` sweeps (`tools/ci/corpus-sweeps.sh lsp`) and the steps of `project-corpus-gate.sh` other than `project-load`.
- The tests of crates that do not depend on `borzoi` (clippy did cover the whole workspace).
- Anything on macOS.
- The recorded Codex review, which is left to the coordinator.
