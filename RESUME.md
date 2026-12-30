# Picking the work up again (30 December 2026)

The pause is over. Your message names **one item**. Do that one, push it with its report, and stop. Don't go on to the next thing on your old list: I'll send it when this one has been reviewed.

`BRIEF.md` still applies. What's new:

1. **`main` has moved a lot.** About a hundred pull requests changed tests and documentation comments. Rebase onto the newest `origin/main` first. Where a conflict is only about wording, keep `main`'s wording, unless your change makes it untrue. Read `CLAUDE.md` and `AGENTS.md` again.
2. **Check that nobody else has fixed it.** Look at `git log origin/main` since you stopped, and at the open pull requests.
3. **Write plainly.** This covers comments, test names, messages the user sees, documents, commit messages and pull request text:
   - Use ordinary conversational English, and choose words that can only be read one way. Not "a file the walk doubts", but "a file that we can't resolve".
   - Say who does what: "we can't tell which build MSBuild chose", not "the chosen build is undecided of".
   - Put the main point first, and asides in brackets or in a sentence of their own.
   - Don't give abstract things wishes or opinions, and don't try to sound profound.
   - Commit titles are instructions: "Report FS1171 for a directive ended by a lone carriage return (#2106)".
   - Rewrite your branch's existing text this way too, not only new text.
   A good example is `git log -1 45a65cef4`.
4. **Before you hand over, search for wrong answers.** Start one subagent that gets the code and the issue, but not your reasoning, and ask it to break the change. Say in the report what it tried and found.
5. Use subagents sparingly otherwise. The quota is shared.

One commit on top of `origin/main`, then `claude/cloud-report/<name>` with `REPORT.md` rewritten for this round. Push the report last: I watch for it.
