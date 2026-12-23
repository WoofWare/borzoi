# Build the landing train for tooling

Stack `train-tooling`. Branch: `claude/night/train-tooling`, cut from the night's base, as `night/brief.md` describes.

Tonight's sessions each worked on a branch of their own. The maintainer will land the work one ticket at a time, so he needs all of an area's tickets in **one line of commits, in order, with every conflict already resolved and each commit building**. That is what you are making. Write no new features.

The stacks, in the order to take them:

1. `tooling-fcsdump-currencies`: `claude/night/tooling-fcsdump-currencies`
2. `tooling-fcsdump-answers`: `claude/night/tooling-fcsdump-answers`
3. `tooling-spawn-deadlines`: `claude/night/tooling-spawn-deadlines`
4. `tooling-ci-guards`: `claude/night/tooling-ci-guards`
5. `tooling-harness-hostile`: `claude/night/tooling-harness-hostile`
6. `tooling-corpusdiff-grading`: `claude/night/tooling-corpusdiff-grading`

For each stack:

1. **Choose the branch.** If `claude/night/fix-<stack>` is on origin and its newest commit is titled `done: …`, use it: it is the same stack with review fixes folded in. Otherwise use the branch listed. If a fix branch exists but isn't done, leave that stack until the end and look again then.
2. **Cherry-pick its commits in order.** Leave out the empty ones titled `skipped …` or `done: …`, and any commit whose title is already on the train.
3. **Resolve conflicts so that both tickets still hold.** Read both commits' messages first. For a generated manifest, take either side and regenerate it with `BORZOI_UPDATE_MANIFESTS=1`, then read what moved. For `boundaries.tsv`, `tests/all/main.rs` and other lists, keep both lines in sorted order. If you can't see how both can hold, leave the later commit off the train and note it.
4. **Check that it builds:** `cargo check --workspace --all-targets`. Two commits can merge without a conflict and still not compile. Fold a repair into the commit that needs it.
5. **Push after every stack**, so that the train is useful wherever you stop.

When all the stacks are on it, run the suites of borzoi-oracle-harness, borzoi-spawn and borzoi-corpus-diff, and repair what the combination broke, in the commit that broke it. A test that fails on a single stack's own branch too isn't yours: name it.

You have until 07:45 GMT. Stop at the last stack that builds. Then push one empty commit titled `done: train tooling`. In its body, list the stacks on the train, any left off and why, each conflict you had to think about and how you resolved it, and the suites you ran with their results.
