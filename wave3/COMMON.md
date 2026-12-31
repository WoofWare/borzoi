# Rules for every session of this wave (31 December 2026)

You're one of about twenty cloud sessions that work on borzoi for its owner. A coordinating session on the owner's machine reads your reports, has Codex review each branch, and opens the pull requests. Your own file under `wave3/` says what to do.

**First:** read `CLAUDE.md`, the root `AGENTS.md`, the `AGENTS.md` of each crate you touch, and each issue in your list with its comments (`gh issue view N -R WoofWare/borzoi --comments`). Check that nobody has fixed it since: `git log origin/main`, open pull requests, and branches with the issue's number. A branch `claude/night/*` or `claude/parked-*` may hold an earlier attempt: read it for its tests and ideas, but don't trust it.

**One claim per branch.**
- Cut each branch from the newest `origin/main`, with the name your file gives, and push it empty at once so that I can see you've started.
- Do the items in order. When one is finished, push its report and go straight on to the next: don't wait for me. If I send you review findings, finish what you're in the middle of, then do those before anything new.
- If an issue turns out to be much larger than it looks, or to be several problems, do the smallest part that is worth merging, say what is left, and go on.
- If it's already fixed, or not real, say so in a report, with the evidence, and go on.

**What counts:**
- F#'s compiler (or MSBuild, or NuGet) is the only judge. Never decide from memory what it does: run it.
- A wrong answer is always a bug, and contrived input counts. No answer is acceptable, but needless lost answers are a cost: measure it.
- The parser has to accept what F# accepts, with the same tree, and reject what F# rejects. In code that F# rejects, a different error or a lost declaration may be recorded in a manifest instead of being fixed.
- Prefer a rule taken from F#'s own source to a list of cases. If your fix needs a third special case, stop and look for the rule.
- Write the failing test first, see it fail, then fix it. Prefer a test that crosses the relevant dimensions, each cell compared with F#, over single examples. Keep it to about a minute in the normal suite.

**Before you report:**
- Undo the change and see the new tests fail; undo each separate part of it too.
- Give one fresh subagent the code and the issue, but not your reasoning, and ask it to break the change. Fix what it finds, or list it.
- Before you push for a review, run only this: `cargo fmt --check`; `cargo clippy --workspace --all-targets --all-features -- -D warnings`; the featureless `cargo clippy -p CRATE --lib -- -D warnings` for cst, assembly, msbuild and sema; strict rustdoc for the crates you changed; the tests of the crate that you changed; your undo checks; and any corpus sweep whose manifest your change moves, since that manifest belongs in the commit. CI runs everything else on the pull request (the other crates' suites, the other sweeps, the whole-project gate). Don't hold a report back for those: list them as "left to CI". One or two heavy jobs at a time, as more than that has filled memory and disks. If a long run finds something later, push the fix and say so in the report.
- Run everything else through `nix develop --command`, and tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, because you're root. Put long runs in the background with their output in a file. Run independent checks side by side, but no two test runs that build in the same target folder at once. Watch the disk (about 50 GB) and the memory (16 GB).
- If an exact manifest moves, explain every kind of line that moved before you regenerate it. Never loosen or skip a test to get a pass.

**Never run a command that needs somebody to approve it: nobody is watching.** Two sessions lost hours to that. In particular, delete files only by their full literal path: never `rm -rf *`, and no `rm` with a variable or a wildcard in the path.

**Writing.** Comments, test names, messages, documents and commit messages are for people. Use plain, conversational English, say who does what, and put the main point first. Commit titles are instructions ("Read a comment inside an operator's name (#1860)"). Comments describe the code as it is, not its history. Keep commit messages short: the bug with an example, what we do now, what it doesn't cover.

**Handing over.** One commit on top of the newest `origin/main`, ending with the `Co-Authored-By` line that your session was given, and no `Claude-Session` line. Push it. Then push `claude/cloud-report/NAME` (NAME as your file says) with one file, `REPORT.md`, and push it last, because I watch for it. Keep the report under about 150 lines: the commit; what it claims and doesn't; how you know (figures, what was compared with F#); what the subagent tried and found; the checks with their results, failures included; what you didn't check; and any follow-up worth an issue. Say plainly what failed or was skipped.

**Don't:** open pull requests; run `codex` or `tools/ci/codex-review.sh`; open, close, comment on or edit issues; edit `.github/workflows`; push to anybody else's branch; or start other sessions.
