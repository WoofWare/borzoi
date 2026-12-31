# How right is borzoi on F# code by other people?

This branch is a study. **Don't merge it**: it holds a patched comparison runner and the scripts behind the report on `claude/cloud-report/other-authors`.

- `projects.tsv`: the 25 projects, each at its pin, with what it needs to be compared.
- `compare.sh`: `setup` clones and builds them, `run` compares names with F# (about 20 s a project), `table` prints the figures. Its header has the commands.
- `table.py`: gives each unanswered name one cause, and says why a value's type isn't known.
- `worlds.py`: summarises the output of #1254's prototype, one folder per project with its `out.jsonl` and `cost.txt`.
- `small/`: the small programs that show each wrong answer, each rejected file and the main causes.

To see what a fix wins: put this branch's commit on top of the fix, build, then `run` and `table`, and compare with the report's figures. Two runs of one build give the same figures.

What the patch changes, all of it switched by an environment variable:
- `BORZOI_STUDY_DEFINES` gives the server the build's symbols, for a project that it refuses today. Set `ASIS=1` in `compare.sh` to leave it as it is: do that to check a fix of #1254.
- `BORZOI_STUDY_DUMP` writes the manifest even if answers are wrong.
- `BORZOI_STUDY_MEMBERS` says how each value whose member is used was bound, and where.
- `BORZOI_STUDY_TODAY` asks an unhelped server the same questions again.
- `fcs-dump`: `FCS_STUDY_SWITCHES` adds switches (nullness, the assembly's name), and `FCS_STUDY_ALLOW_LINE` lets through a comment that looks like a `#line` (I checked those by eye: all are comments).
