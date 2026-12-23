# Build the landing train for lsp

Stack `train-lsp`. Branch: `claude/night/train-lsp`, cut from the night's base, as `night/brief.md` describes.

Tonight's sessions each worked on a branch of their own. The maintainer will land the work one ticket at a time, so he needs all of an area's tickets in **one line of commits, in order, with every conflict already resolved and each commit building**. That is what you are making. Write no new features.

The stacks, in the order to take them:

1. `lsp-never-restored`: `claude/night/lsp-never-restored`
2. `lsp-confirmed-values`: `claude/night/lsp-confirmed-values`
3. `lsp-parse-inputs`: `claude/night/lsp-parse-inputs-h74zc2`
4. `lsp-sdk-ask`: `claude/night/lsp-sdk-ask`
5. `lsp-project-refs`: `claude/night/lsp-project-refs`
6. `lsp-served-frameworks`: `claude/night/lsp-served-frameworks`
7. `verdict-inventory`: `claude/night/verdict-inventory`
8. `lsp-sdk-pick`: `claude/night/lsp-sdk-pick`
9. `lsp-hover-reasons`: `claude/night/lsp-hover-reasons`
10. `lsp-session-tests`: `claude/night/lsp-session-tests`
11. `lsp-served-build`: `claude/night/lsp-served-build`
12. `lsp-references-reason`: `claude/night/lsp-references-reason`
13. `lsp-stale-libraries`: `claude/night/lsp-stale-libraries-fo0oz1`

For each stack:

1. **Choose the branch.** If `claude/night/fix-<stack>` is on origin and its newest commit is titled `done: …`, use it: it is the same stack with review fixes folded in. Otherwise use the branch listed. If a fix branch exists but isn't done, leave that stack until the end and look again then.
2. **Cherry-pick its commits in order.** Leave out the empty ones titled `skipped …` or `done: …`, and any commit whose title is already on the train.
3. **Resolve conflicts so that both tickets still hold.** Read both commits' messages first. For a generated manifest, take either side and regenerate it with `BORZOI_UPDATE_MANIFESTS=1`, then read what moved. For `boundaries.tsv`, `tests/all/main.rs` and other lists, keep both lines in sorted order. If you can't see how both can hold, leave the later commit off the train and note it.
4. **Check that it builds:** `cargo check --workspace --all-targets`. Two commits can merge without a conflict and still not compile. Fold a repair into the commit that needs it.
5. **Push after every stack**, so that the train is useful wherever you stop.

When all the stacks are on it, run the suites of borzoi (the LSP), and repair what the combination broke, in the commit that broke it. A test that fails on a single stack's own branch too isn't yours: name it.

You have until 07:45 GMT. Stop at the last stack that builds. Then push one empty commit titled `done: train lsp`. In its body, list the stacks on the train, any left off and why, each conflict you had to think about and how you resolved it, and the suites you ran with their results.
