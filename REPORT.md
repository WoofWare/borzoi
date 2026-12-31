# #1474: give an empty references list only when the name appears nowhere else

**Commit:** `1393898c3` on `claude/empty-references-by-name-1474`, one commit on `origin/main` (`a8db99dea`).

**Where this round started:** `20c9a263a`, pushed when work paused. It held review round 4's two fixes, the `#load` refusal from the first search, and the work count. This round rebases it, rewrites its text, adds two more refusals that a second search for wrong answers called for, and checks everything again. The next review is round 5.

This change restarts `claude/empty-references-means-none-1474`, which had three review rounds; this branch has had four. The credit lines for both models are kept.

## Rebase

`origin/main` moved 136 commits. Three conflicts, all in doc comments that `main` had rewritten in plain English (`references.rs` module docs, `manifest.rs`, a comment in `corpus-diff/src/lib.rs`). In each I kept `main`'s wording and added only what this change needs, in the same style. No code conflicted.

**Has anybody else fixed it?** No. Nothing in `git log origin/main` since the pause mentions #1474 or empty reference lists, and no open pull request does.

## Review round 4's findings (done before the pause)

1. **The grids read locations loosely.** Both grids kept only a location's file name, and turned positions into offsets with a function that moves a column past a line's end back onto the line. Now one shared check, `common::located`, rejects a location whose URI isn't one of the project's documents, or whose position doesn't survive the round trip. The by-name grid, the damage grid and `references_served_target_exhaustive` all use it.
   - A unit test covers it: another directory, and a column past the line's end.
   - Two mutations of the handler: answering with the right file name in another directory, and adding 100 to every end column. Each fails both grids.
2. **`name_premise` was quadratic** on a flat module. It now indexes each file's identifiers in one walk.

## The search for wrong answers

### The first search, before the pause

An independent subagent got the code, the four review verdicts and the claim, but not my reasoning. It found:
- **A wrong `[]`:** a script in the project loads a file with `#load` that isn't a Compile item; fsc compiles it, and the search never read it. I fixed this then with a text check for `#load`.
- **Gaps in `name_premise`:** it dropped empty uses (fixed: an empty use now counts as an exception), and it skips uses whose declaration range differs from the resolver's (see "Not fixed" below).

### The second search, this round

A fresh subagent got the code and the issue, and nothing else. It ran its programs through the real handler and confirmed each with a real `dotnet build`.

1. **`#load` can be spelled another way.** F# reads `# load` and `` #``load`` `` as `#load`, and the text check missed both, giving a wrong `[]`. **Fixed by refusing more, not by a better pattern:** we give no empty list when any Compile item is a script (`.fsx` or `.fsscript`), whatever it holds. `#load` is an error outside scripts (fsc says FS0076; I checked with the SDK's fsc). New reason: `ScriptInProject { file }`.
2. **A multi-target project.** With `<TargetFrameworks>net8.0;net10.0</TargetFrameworks>`, a file compiled only for `net10.0` was never searched, because we analyse one framework's build. **Fixed by refusing:** we give no empty list when the build might target more than one framework, or when we can't tell. That uses a new `Workspace::may_build_several_frameworks`, built on `declared_tfms` and the existing "untrusted" flags. New reason: `SeveralFrameworks`.
3. **Not fixed: files a build target adds.** A `<Target>` that adds a `Compile` item before `CoreCompile` (as code generators do) puts a file into the build that our evaluation doesn't list. We can't see inside targets. The F# SDK itself adds a generated file this way, so refusing whenever a target adds one would refuse everywhere. This gap affects every handler, not only this rule. The claim now says it holds for the Compile items MSBuild evaluates.
4. **Not fixed: an item conditioned on `Configuration == Release`.** A default build is Debug, so this is arguable; it is the same gap as 3 in a weaker form.
5. **Tests that would stay green with a broken property:**
   - Every FCS-backed test gives FCS our own file list, so a wrong Compile set can't show up there. The two new unit tests cover the cases found (scripts, several frameworks) without FCS.
   - The `#load` tests only wrote `#load`. They now also write `# load`, `` #``load`` `` and no directive at all.
   - The by-name grid only asks at the declaration. That stays as it is.
   - `name_premise` skips uses whose FCS declaration range differs from the resolver's. That stays too. The project differential (`corpus-diff`'s main comparison) already fails when the resolver and FCS disagree about a use's declaration.

## Mutations this round, each restored from a saved copy

| Mutation | Caught by |
|---|---|
| no script clause | `a_project_with_a_script_refuses_an_empty_list` |
| no frameworks clause | `a_project_with_several_frameworks_refuses_an_empty_list` |
| a location in another directory | both grids |
| a column past its line's end | both grids |

Before the pause, the `#load` clause's mutation failed both its unit test and the damage grid's `#load` cell.

## Plain writing

I rewrote, following the new note:
- the commit message, now titled as an instruction;
- the four refusal messages users see;
- the docs of the reasons;
- `written_only_at_declaration` and `written_elsewhere`;
- `name_premise.rs`;
- both grids' module docs;
- the handler's test docs.

One test name was out of date and is renamed: `an_empty_list_walks_only_the_files_that_hold_the_name` is now `an_empty_list_searches_every_file_and_finds_the_name_once`, since the search no longer walks tokens. The grids' inline comments inside test bodies are mostly unchanged.

## Checks

On `73095e49e` (on `97e0ca74c`):

All pass:
- `cargo fmt --check`;
- workspace clippy;
- `cargo doc -D warnings -p borzoi -p borzoi-corpus-diff`;
- CI's lint step;
- `cargo test -p borzoi`: 1,264 lib tests and 843 integration tests;
- `cargo test -p borzoi-corpus-diff --features surface-reference -- --include-ignored …`: 106 + 75;
- `corpus-sweeps.sh lsp`;
- the exact corpus gate: 0 divergences.

Then `main` moved by three commits, and I rebased onto `a8db99dea`. On the result, `1393898c3`, workspace clippy and `cargo test -p borzoi` (1,267 + 845) pass again.

`cst` and `sema` aren't touched, so I didn't run their tests. I didn't run codex or `tools/ci/codex-review.sh`, as the brief says.

## Measured over the pinned corpus

Asked at every symbol's declaration with the measurement module from earlier rounds (kept out of the commit; `measure-r7.tsv` beside this report):
- **69 of the 381 unused symbols** get an empty list, 18%. Before this change it was 227.
- **52 of the 134 unused module-level functions** get one.
- **No used symbol** ever gets one.

The two new refusals cost nothing here: the six projects each build one framework and have no scripts. The other 243 unused symbols refuse because the name appears elsewhere. (The module's tally shows them as "refused otherwise" only because it matches the old wording of that message.)

Round 3 measured three rules for where a match counts:

| Rule | Of the 80 empty lists | Module-level functions |
|---|---|---|
| (a) no word edges: any match counts | 69 | 52 |
| (b) look at the character after the name | 77 | 60 |
| (c) look at the characters on both sides | 80 | 60 |

(a) is kept, as the simplest that keeps at least 55; both other rules needed fixes in review.

## Not checked, or not claimed

- Files a build target adds, and items for a configuration we don't evaluate (above).
- Uses in other projects (#175).
- The search was asked to break this commit; it found no other wrong `[]` (its list of dead ends: identifier normalisation, unreadable files, `CompileBefore`/`CompileAfter`, a `#load` split across lines, names the compiler calls without writing them, `written_elsewhere` on overlapping and multi-byte text, cursors in loaded or signature files).
