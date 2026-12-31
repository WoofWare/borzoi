# 2502-oracle, restarted as the verdict says

**Commit:** `d20ac3d4c` on `claude/evaluated-assembly-name-2502`. It's one commit on `origin/main` `9c524b022`. It restarts `claude/parked-fcs-dump-assembly-name-2502`, which took 3 Codex rounds; this is round 1.

## What it claims

FCS is told the project's **evaluated** assembly name:
- `$(TargetName)`, which defaults to `$(AssemblyName)`, or the project file's stem where neither is set;
- none (the project is skipped) where `parsed.target_name` is unknown or the inner build was discarded.

The comment on `Workspace::assembly_name_for_project` and the commit message both say the rest: this is the evaluation's name, and a build that renames its output later isn't claimed. That covers a `TargetExt`, an `--out` in `OtherFlags`, a target replacing `@(IntermediateAssembly)`, and a response file.

**Gone**, as the verdict says:
- the scan of the files;
- the checks of `TargetExt` and `OtherFlags`;
- the two tests of renamed and skipped projects.

`workspace.rs` is now +20 lines.

**Kept:**
- the `assemblyName` field in `fcs-dump` (and `BORZOI_FCS_ASSEMBLY_NAME`), with its tests: the hostile-name census, and the wire census with the field;
- `friend_assembly.rs`;
- the XML-doc case in `project_check_records` (a friend's internal module is seen under `App`, and not under FCS's default name);
- the comparison of the name with real builds in `served_compilation`.

**New:**
- **A pinned renaming build.** The served-compilation table has a fixture with `<TargetExt>.Plugin.dll</TargetExt>`, whose expected difference is `AssemblyName { served: "P", built: "P.Plugin" }`, with its reason. So the limit is written where it's tested: if the loader ever named it `P.Plugin`, or the build stopped renaming, the table would fail.
- **The hand-run test prints its name.** `resolve_real_project_diff` prints "FCS is told the assembly is … (the evaluated TargetName; a build that renames its output later isn't claimed)".

## Checks on the final tree (before the rebase onto `9c524b022`, which was clean)

All pass:
- `cargo fmt --check`;
- workspace clippy `-D warnings`, and `cargo clippy -p borzoi --lib`;
- strict rustdoc for `borzoi` and `borzoi-corpus-diff`;
- `cargo test -p borzoi-corpus-diff --features surface-reference`: 105, 48 and 6, plus the ignored wire census;
- `cargo test -p borzoi`: 1,265 and 828.

**Left to CI:** the whole-project gate's other steps.

I didn't rerun `resolution` for this commit. The name it gives the six projects is the same as the parked branch's, under which their manifest didn't move.

## The measurement and the pawprint question

These are in their own reports:
- `2502-cost`: the verdict's rule costs 831 of 47,844 answers on the corpus and about 10% on the two friend projects. It's waiting for your decision.
- `pawprint-268`: the 268 differences are the harness matching files by name.

I'm stopping here.
