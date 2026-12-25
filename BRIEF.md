# Rules for porting an overnight borzoi change

Your own brief names each ticket, its commit, the branch that commit is on, and the new branch's name. Where it gives several tickets, do them one after another, each on its own branch cut from `origin/main` and each with its own report.

## How to work

1. `git fetch origin main <source branch>`, then make a new branch from `origin/main` with the name given above. Push it empty straight away, so that I can see you started.
2. `git cherry-pick <commit>`. Resolve conflicts by understanding what `main` now does, not by picking a side. Keep the change to its one claim: port it, and don't widen it, tidy around it or fix other things. If `main` already does what the change does, or its approach no longer fits, stop and say so in the report rather than inventing a new design.
3. Read `AGENTS.md` at the root and in each crate you touch, and follow them, with the exceptions below.
4. Check it. Run everything through `nix develop --command …`. You are root, so run tests as `nix develop --command setpriv --bounding-set=-dac_override,-dac_read_search cargo test …`; without `setpriv`, tests that make a file unreadable fail. Run:
   - `cargo fmt --check`;
   - the unit tests of every crate you touch, and the integration-test groups the change touches (`--test all <group>::`);
   - `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
   - for `borzoi-cst`, `borzoi-assembly`, `borzoi-msbuild` and `borzoi-sema`, if touched: `cargo clippy -p <crate> --lib -- -D warnings` without extra features;
   - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p <each touched crate>`;
   - the extra checks named above, if any.
   Then show that the change's own tests really test it: undo the product change, see them fail, and put it back.
5. If an exact manifest moves, find out why each line moved before regenerating it, and explain it in the report. Never weaken, skip or delete a test to get a pass. A manifest that differs only because this is Linux and not macOS must be reported, not regenerated.
6. End with exactly one commit on top of `origin/main`. Write its message fresh: what was wrong, what changes, in plain words, with no log of the runs. End it with `Co-Authored-By: Claude <the model you run as, such as Opus 5.6> <noreply@anthropic.com>`, and no `Claude-Session` line. Push it to the branch.
7. Then push a second branch, `claude/cloud-report/<ticket>`, holding one added file, `REPORT.md`: the commit's hash; each conflict and how you resolved it; every command you ran and its result, failures included; which mutation you tried and which test caught it; what you did not check; and anything a reviewer should look at. Report failures plainly. That branch is never merged.

Don't: open a pull request; run `codex` or `tools/ci/codex-review.sh` (I do the review); comment on, close or edit issues; edit `.github/workflows`; push to any branch other than your own new branches and their reports; or start other sessions. If you are blocked, push the report branch saying why, and stop.

The reviewed commit was right for the `main` of 22 December. Ask whether its argument still holds on today's `main`: in the first batch, one commit applied almost cleanly but had become wrong, because a restriction it relied on had since been lifted. Say in the report what you checked.
