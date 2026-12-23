# Working through a stack of borzoi tickets overnight

You are one of several sessions working tonight, 22 to 23 December 2026. Each has its own stack of tickets and its own branch. Take no new ticket after 07:30 GMT on the 23rd, and have everything pushed by 07:45. Nobody will answer questions before 08:00 GMT, so when something isn't covered here, choose the safer option, write down what you chose, and carry on.

Nothing lands on main tonight. Your branch will be turned into one pull request per ticket over the following days, from the bottom of the stack upwards. That is why each ticket is one commit that stands on its own.

`AGENTS.md`, `CLAUDE.md` and the `AGENTS.md` of each crate you touch apply, with three exceptions for tonight:

- don't run codex reviews: those happen when each ticket lands;
- don't open pull requests;
- don't run the whole workspace's tests or the corpus gate. Run what "Finishing a ticket" lists.

## Setting up

The instructions are on the branch `claude/night-plan`, which the repository starts on. They aren't on the branch you will work on, so copy them out first:

    cp -r night ~/night
    git fetch --depth=2 origin claude/night-plan
    git switch -c claude/night/<your stack> FETCH_HEAD~1

`FETCH_HEAD~1` is main plus the four pull requests that were in its merge queue. Every stack starts there. Never commit the `night` folder to your branch.

**Push the branch at once, while it is still empty**: `git push -u origin HEAD`. That is how the coordinator sees that you have started.

If `claude/night/<your stack>`, or that name with a suffix, is already on origin, look at its last push. Under 90 minutes old, another session is on it: say so and stop. Older, that session has ended: fetch its branch and carry on from its last commit.

## Each ticket

Work in the stack's order. It puts the tickets others depend on, and the most valuable ones, first.

1. **Show the problem is real.** Read the issue and the code. Write the first test and watch it fail, for the reason the ticket gives. If it passes, or fails for another reason, the ticket is wrong: skip it (see below). Don't go looking for something else to fix in its place.
2. **Fix it inside the claim.** The claim names a closed set of inputs. Outside that set borzoi declines to answer, and declining is always a correct answer. If the claim turns out too wide to prove, narrow it and say so in the commit. Never widen it.
3. **Finish it** (next section), commit, and push.
4. **Get it reviewed.** Start a subagent that hasn't seen your reasoning. Give it the issue, the claim and the commit, and ask it to find an input where the new code answers wrongly, a test that would pass without the fix, and a caller you missed. Fix what is real by amending the commit. If a finding is only answered by making the claim bigger, make the claim smaller instead. Two rounds at most.

**Skipping.** Record a skipped ticket with an empty commit, so that the reason stays with the branch:
`git commit --allow-empty -m "skipped <issue>: <what you found>"`

**Getting stuck.** After two approaches have failed, or about 90 minutes on one ticket, stop. Push what you have to `<your branch>-parked-<issue>`, return your branch to its last finished commit, record the skip with the reason, and take the next ticket.

## This machine

- 4 cores, 16 GB of memory, about 50 GB of free disk, running as root. Nix is installed; everything goes through `nix develop --command …` from the repository. The first call takes about 80 seconds and later ones about 2.
- Building one crate's tests takes about 35 seconds once its dependencies are built, and about 7 seconds after a small edit. Use filtered runs while you work: `cargo test -p <crate> --test all <group>::`.
- The full suites of `borzoi-cst`, `borzoi-sema`, `borzoi-msbuild` and `borzoi` (the LSP) take 17 to 35 minutes each. Run them in the background with the output and exit code going to files, one at a time, and get on with reading the next ticket meanwhile.
- **Run every `cargo test` without root's file permissions**, or tests that make a file unreadable fail:
  `nix develop --command setpriv --bounding-set=-dac_override,-dac_read_search cargo test …`
  With that, all of borzoi-msbuild's unit tests pass here.
- **Never delete anything outside the repository, your home folder and `/tmp`.** Such a command waits for an approval, and nobody is there to give it, so your session would hang for the rest of the night. It has happened tonight: running tests as root can leave a stray `/a.fs` or `/b.fs`, and then two tests in borzoi-msbuild's `path_fixup_expansion_diff` refuse to run. Leave the file, name those two tests in the commit as not run here, and carry on.
- The F# compiler's source is at `$BORZOI_CORPUS`, which `nix develop` sets.
- The clone is shallow. If you need history, run `git fetch --unshallow origin main` first.
- Commits made here are signed and GitHub accepts the signature, so commit normally.

## Finishing a ticket

- `cargo fmt`, and `cargo clippy` on the crates you touched, tests included.
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items` on them.
- The tests of every crate the ticket lists under "suites".
- A mutation check on any new guard: take the guard out, confirm that a test fails, and put it back.
- If a manifest moves, read every moved line. When all of them are intended, regenerate it with `BORZOI_UPDATE_MANIFESTS=1` and say in the commit what moved and why.
- A new generator needs its row in `crates/oracle-harness/src/hostile/boundaries.tsv`.

Judge each step by its exit code. A test that fails on the commit you started from as well is not yours: name it in the commit and move on.

## The commit

- One ticket, one commit. Title: `<crate>: <what is now true> (#<issue>)`.
- Body: the claim and its inputs; what we answered before and what the reference tool answers; what the claim leaves out; which test groups you ran and their results. Say plainly if something wasn't run.
- Comments in the code describe the code as it is now, not what changed.
- Leave `.github/workflows` alone.
- Push after every ticket. This machine may be reclaimed, and whatever isn't pushed is lost.

## How the code is written here

- Most code is a pure function from values to values. Effects sit at the edges.
- Put an invariant in a type where you can, and in an assertion where you can't. If two fields can't both be set, they are one enum.
- Return errors as values. Say "I can't tell" with `borzoi_verdict`'s types, never with `None` or `false`.
- Add no abstraction for a use that doesn't exist yet. Deleting code is better than guarding it.
- Prefer the change that removes a kind of mistake over the change that handles one instance.

## Tests

- Prefer a property or a differential against the real tool (FCS, MSBuild, NuGet) to a hand-written example. Add to an existing harness where one fits.
- A new harness, generator or classifier is its own commit, before the change it grades, and it pins what we answer today.
- No tests that compare wall-clock times. Count work instead.

## Your last message

List every ticket as done, narrowed, skipped or parked, each with its commit and one line of explanation. Then list anything you noticed that deserves an issue. Don't file it yourself.
