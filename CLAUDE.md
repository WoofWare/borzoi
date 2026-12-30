@AGENTS.md

After completing a change and committing it to a branch and doing all the usual pre-push flow, please also get a review from a GPT model with `bash tools/ci/codex-review.sh run` (this will take several minutes).
It runs `codex review` on the branch's commits since its merge base with `origin`'s `main`, prints the verdict and its findings, keeps the full transcript in a local file whose path it prints, and records the round on `origin` at `refs/reviews/<branch>/<n>`.
CI's `codex-review` job fails a pull request whose change no recorded round reviewed, so don't call `codex review` directly: a round which is not recorded does not count.
Review the final head before pushing it, and review again after any change to it (a rebase which the change survives without conflict keeps its review; `bash tools/ci/codex-review.sh check` says whether the current head is covered).
Leave the checkout alone while the review runs: codex reads the working tree, so a round after which the tree or HEAD differs is printed but not recorded. A change made and undone during the round is not detected.
Codex's content filter sometimes cuts a review off ("flagged for possible cybersecurity risk"): the script then records an interruption and exits 3. That is not a verdict, so run it once more. If the same change is cut off a second time, stop, and tell the user.
Only if the user then says that this particular change may go without the review, record that with `bash tools/ci/codex-review.sh waive --reason "..."`, whose one-line reason says that the user agreed and why, and which CI shows as a warning. The agreement covers that change as it stands: not a later edit to it, nor any other change. Never waive a review because it is slow, or because you disagree with its findings; never reword or split a change to get it past the filter; and never write a record by hand. A waived change has had no codex review, so ask the user before you queue it to merge.
If you think its findings should be addressed, address them and repeat, but be aware of whether you're entering a doom loop: after each review which has substantive comments, ask yourself whether the review or the sequence of reviews is indicating something wrong with the overall approach, and whether you need to step back.
Additionally ask yourself whether you should have some *systematic* (e.g. exhaustive, property-based, or fuzzing) testing or structural change in place which would have avoided needing to apply intelligence to find the problem.
Your own answer to these questions is anchored on your current framing, so don't rely on it alone. Stop and ask for an independent design review (one that hasn't seen your reasoning) when any of these holds:
- round 5, or any later round, has a real defect;
- two rounds in a row have findings that chain to the previous round's fix;
- you are about to propose a structural redesign mid-review.

A finding which is only about documentation, or only about how comprehensive the tests are, is not a real defect unless it identifies a bug.
If a round finds nothing else, it's fine to go past round 5: address the findings and review again.

The request goes to the coordinator if you were spawned by one, otherwise to the user. Give the reviewer the code and the review logs rather than your conclusion, and send nothing more to codex until it reports.

When the trigger is a real defect at round 5 or later and the independent design review names a narrower claim, act on its answer without waiting for the user. A codex round's own advice to narrow is not that answer.
Park the branch, file what the narrower claim leaves out as issues, and start again from `origin`'s `main` at round 1.
The narrower claim must delete or decline something: an independent review that answers with a different list or a different design in place of the current one still goes to the user, as does one that finds nothing narrower.
A piece of work restarts once. If the restarted change has a real defect at round 5 or later, stop and ask the user.
Say in the pull request's description that the change is a restart, which branch it restarts, and how many rounds each took.

The review compares the current branch against `main`, so the script refuses to run on `main` itself — if you accidentally commit to `main` directly, create a branch from the current HEAD, reset `main` to its parent (`git reset --hard HEAD~1`), switch back to the branch, and then rerun the review.

# Subagents

Don't hand back a final result or call `SubagentHandback` while required check results are still pending.

# Long-running work

The tests take a long time, especially on a loaded machine.
Expect at least 15mins for a test run, and use the background-task mechanism for external conditions which don't have a native notification.
Keep background tasks silent until meaningful state changes, so e.g. do not emit periodic "still waiting" messages.

When a tool promises a completion notification, rely on the notification: do independent work if available, otherwise yield to the harness until the notification arrives.
Don't issue `sleep`, foreground `until`/`while` loops, log reads, repeated status checks etc just to keep waiting, and don't create another task that waits for an already-tracked background task.
If a command times out and the tool says it moved into the background, retain its task ID and await the notification; don't relaunch the command or a waiter.

Inspect intermediate output only when it enables a concrete next action, the user requests progress, or you have evidence of a problem; don't do so simply because time has passed.
