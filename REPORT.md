# #1254: answering under every possible symbol set (interim: a blocker)

Branch `claude/answers-under-every-symbol-set-1254` is pushed empty, at `origin/main` `9dddaa8`. No code yet.

## The blocker for points 3 and 4

**I can't measure the open-source projects from this session.** Their sources are on GitHub, and this session may read no repository but `WoofWare/borzoi`. That includes the pinned corpus, which is the owner's own repositories. The other-authors report doesn't say how it got them, and its branch holds only `REPORT.md`.

Two ways forward, and either works for me:
- **You run the count** (below) where the projects are restored, and send me the JSON lines. That answers point 3.
- **You push the projects' sources to a branch of `WoofWare/borzoi`**, such as `claude/cloud-notes/1254-corpus`: only `*.fs`, `*.fsi`, `*.fsproj`, `*.props`, `*.targets`, `global.json`, `NuGet.config` and `paket.*` files, at the revisions the other-authors run used. I can restore offline only from the devshell's package cache, so I could count names and run single-file parses, but not restore them. Point 4 (answers compared with the real symbols) needs restored projects, so it needs one of us with the packages.

**The count script** is `count/count_unknown_names.py` on this report branch. Run it as `nix develop --command python3 count_unknown_names.py PROJECT.fsproj ... > counts.jsonl`. It only evaluates (`-getItem`/`-getProperty`), and writes nothing. For each project and target framework it lists the names that `#if`/`#elif` lines read, sorted into defined, unknown (borzoi's `may_add` rule), and plainly undefined, with `worlds = 2^unknown` and whether `OtherFlags` may define symbols. It reads the `#if` lines inside skipped regions too, so its counts are upper bounds. I checked it on a fixture with two frameworks and a nested `#if`.

## Point 1: is the argument sound?

In progress: a fresh subagent is attacking the argument. The next report has it.

## Point 3: the cost

Waiting on the counts above. The next report gives the cost model, which uses them.
