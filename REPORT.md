# 2502-oracle, round 3: Codex round 2's findings

**Commit:** `8bc7fe02c` on `claude/fcs-dump-assembly-name-2502` (replaces `65dae5eef`).

The accessor's comment now says what it promises: the name the evaluation gives, and none where a sign says the build may name the assembly otherwise.

1. **A replaced `@(IntermediateAssembly)` (P1): fixed, in your small form.**
   - The evaluation's read set (`ParsedProject::read_set`) lists every file it read.
   - Each one read as text and outside the .NET install (the project, `Directory.Build.*`, packages' `.props`/`.targets`) is read again.
   - If it mentions `IntermediateAssembly` in any case, other than as `@(IntermediateAssembly…)`, there's no name.
   - A new fixture builds for real: `Directory.Build.targets` with a target that removes `@(IntermediateAssembly)` and includes `$(IntermediateOutputPath)Friend.dll`. fsc's `-o:` names `Friend`, and the loader skips the project.
   - Undo check: with the scan off, that fixture fails.
   - A unit test covers the item, `Remove`, a task's `ItemName`, and the allowed references.
2. **A discarded inner build (P2): fixed.** No name when `inner_build_discarded` is set, before any property is read.
3. **The XML-doc check (P3): fixed.** A new case in `project_check_records`:
   - F# compiles a library with `InternalsVisibleTo("App")` and an `internal` module.
   - Both oracles check `module A` using it. With `assemblyName: "App"` there's no error; untold (FCS then names it `A`) there is one.
   - Undo check: `xmldoc-batch` ignoring the name fails it.

**Nothing is skipped:**
- **The six corpus projects:** `resolution` gives 6 comparable, 0 skipped and 0 divergences, and `project_corpus.txt` is rewritten unchanged.
- **The friend projects**, built outside the corpus cache against nuget.org, and checked with `resolve_real_project_diff`, which panics where there's no name:
  - `WoofWare.Expect.Test`: named. 169 in-project matches, 324 assembly matches, 0 divergences.
  - `WoofWare.PawPrint.Test`: named. 20,576 and 30,600 matches.
    - It has 270 divergences. Run without the name, it has 268, plus FCS errors in 124 places, because its tests use the library's internals.
    - The sample shows only FCS naming a declaration at `Assembly.fs:701..701` where we name an entity of the library. That's present without the name too, and I haven't looked into it. The 2 extra ones with the name are presumably friend internals, which `2502` is for.
  - `WoofWare.Incremental.Test`: doesn't build here. Its library fails with FS0842 under this SDK, so it isn't measured.

**Checks**, all passing:
- `cargo fmt --check` and workspace clippy;
- strict rustdoc for `borzoi` (two private links fixed);
- `cargo test -p borzoi-corpus-diff --features surface-reference`: 105, 50 and 6;
- `cargo test -p borzoi`: 1,267 and 825. That run was before the clippy and doc fixes, which touched only a test's `canonicalize` call and two doc links; `project_check_records::` passes again after them;
- `project-corpus-gate.sh resolution`.

---

# 2502-oracle, round 2: Codex round 1's findings

**Commit:** `65dae5eef` on `claude/fcs-dump-assembly-name-2502` (replaces `e419c20b9`).

## Finding 2 (`OtherFlags`): fixed

An argument of `OtherFlags` now counts if, with every quote taken out, it starts with `-o`, `--out`, `/o`, `/out` or `@`.
- Case matters, so `-O` passes.
- `-optimize` counts too, which costs only a name.

A new unit test covers both directions. The old check fails it on `"--out":Friend.dll` and on `-O`.

## Finding 1 (`compiled_assembly_name`): not done, because it would skip the whole corpus

I tried it: `Workspace::assembly_name_for_project` called `compiled_assembly_name`, with the evaluation's environment, its globals (the served TFM seeded), the default item files and the assets file's packages and content files. What it says:

| Project | Verdict |
|---|---|
| All 6 projects of the pinned corpus | `Unknown(BuildCode)` (a file outside the SDK defines a target) |
| The issue's `App`, which has a `ProjectReference` to `Lib` | `Unknown(ItemType("projectreference"))` |
| A plain SDK fixture with `DefineConstants=$(DefineConstants);MINE` | `Unknown(Expansion(..))` |
| The `TargetExt` fixture | `Unknown(Property("targetext"))` |
| An SDK-less fixture | `Unknown(HiddenContent("no SDK resolved"))` |

Skipping where it gives no name skips all 6 corpus projects: the `resolution` step says "6 skipped, 100.00%". It would also skip every test project that references its library, which is exactly the friend case, and the issue's program among them. Its domain is the one its own grader covers, and real projects fall outside it.

So the branch keeps `$(TargetName)` with the `TargetExt` and `OtherFlags` conditions. The served-compilation fixtures hold that name to fsc's own `-o:`.

What it doesn't catch: a target that replaces `@(IntermediateAssembly)` at build time. The evaluation can't see one. `compiled_assembly_name` catches it only by refusing any project whose files define a target, which is every corpus project.

**This one is your call.** The options:
- (a) Keep this as it is.
- (b) Skip a project whose own files (outside the SDK) define a target that names `IntermediateAssembly`. This needs the evaluator to expose the targets' text; it doesn't today.
- (c) Widen `compiled_assembly_name`'s domain to `ProjectReference` and to targets defined in `Directory.Build.*`, with its grader.

## Real friend test projects for `2502` (asked)

The corpus's repositories hold three. None is among the six projects the corpus checks:
- `WoofWare.Expect.Test`: `WoofWare.Expect` says `InternalsVisibleTo("WoofWare.Expect.Test")`;
- `WoofWare.Incremental.Test`: from `WoofWare.Incremental`;
- `WoofWare.PawPrint.Test`: from `WoofWare.PawPrint` and `WoofWare.PawPrint.App`. PawPrint's tests even test friend assemblies (`TestFriendAssemblies.fs`).

I'll measure `2502`'s cost on them.

## Checks for this round

All pass:
- fmt, and workspace clippy;
- `cargo clippy -p borzoi --lib`;
- strict rustdoc for `borzoi`;
- `cargo test -p borzoi-corpus-diff --features surface-reference`: 105, 49 and 6;
- the new unit test.

I didn't rerun the full `cargo test -p borzoi`, because only that private function and its test changed.

---

# 2502-oracle: tell FCS the project's assembly name

**Commit:** `e419c20b9` on `claude/fcs-dump-assembly-name-2502`. It's one commit on `origin/main` `ba7d25dde`.

## What it claims

`fcs-dump`'s project checks now name the checked assembly as the build does. A library's `InternalsVisibleTo` then counts for F# in our comparisons.

- `uses-project-batch` and `xmldoc-batch` take an `assemblyName` field. The one-shot `uses-project` takes `BORZOI_FCS_ASSEMBLY_NAME`. `fcs-dump` passes it to F# as `-o:<dir>/<name>.dll`, which is where fsc takes the name from (`DecideNames`, CompilerConfig.fs). It refuses a name with a control character, `/` or `\`, and any name that doesn't come back from that file name.
- `Workspace::assembly_name_for_project` gives the name the build gives: `$(TargetName)` (which defaults to `$(AssemblyName)`). It does so only where `TargetExt` is `.dll`, `.exe` or unset, and `OtherFlags` holds no `-o`, `--out` or `@`. Otherwise it gives `None`.
- These send that name:
  - the whole-project comparison (`UsesProjectOracle`, so the `resolution` gate);
  - `resolve_real_project_diff`;
  - the XML-doc corpus check.
- A project whose name the loader can't be sure of is skipped, as `load assembly-name-uncertain`.

It doesn't claim to fix our wrong answer. That's the next branch (`2502`).

## How I know

- **The issue's program, built for real** (`friend_assembly.rs`):
  - It builds through MSBuild, loads through the server's path, and FCS checks it through `uses_project`.
  - The comparison now has exactly one assembly divergence, at `C1`: F# says `B.Whole.C1`, and we say `A.Early.C1`.
  - The app's source is `Program.fs`. With `App.fs`, FCS's default name would happen to be `App`, and the test would pass without the change. My first undo check caught that.
- **The name against a real build** (`served_compilation_diff`):
  - The compared compilation has a fifth dimension: the assembly name, read from fsc's own `-o:`.
  - New fixtures cover an `AssemblyName` and a `TargetName` that differs from it.
  - A `TargetExt` of `.Plugin.dll` makes fsc name the assembly `P.Plugin`, and the loader now skips that project.
- **Every name we send is the one F# checks under** (`project_check_records`, new census `project_check_assembly_names=value+name`):
  - Every hostile value and file-name spelling is tried, as an assembly name, against both oracles.
  - Each name is either refused by both, or is the `Assembly` of every one of the project's own uses.
  - Refused: control characters, `/`, `\`, padded and blank values, and some dot names. Everything else is named as sent.
- **The wire census** (`fcs_dump_wire`): its good requests now hold `assemblyName`. Leaving the field out keeps the answer, since the default is the last file's stem. It passes, and its manifest is unchanged.

**Undo checks**, each separately; every one fails as it should:
- Dropping the field from corpus-diff's request: the friend test fails ("we bind `C1` wrongly: []").
- `fcs-dump` ignoring the name: the friend test fails.
- The loader using the project-file stem: two served-compilation fixtures fail with `AssemblyName { served, built }`.
- The loader ignoring `TargetExt`: the skip test fails.

## Does any line of `project_corpus.txt` move?

No. I ran `project-corpus-gate.sh resolution` with `BORZOI_UPDATE_MANIFESTS=1`, twice:
- 6 projects, all comparable, none skipped;
- 0 divergences;
- 15,176 entries, written back identical.

No project in the pinned corpus is a friend of a library it references, so nothing there had a wrong answer hidden. The `xml-doc-source` step also passes, and its manifest (`xml_doc_source_projects.txt`) doesn't move.

## The subagent

It got the diff and the issue. It found two things, both fixed in this commit:
1. **`TargetExt` was ignored.** It built the issue's program with `InternalsVisibleTo("App.Plugin")` and `<TargetExt>.Plugin.dll</TargetExt>`:
   - F# binds the internal case;
   - we told FCS `App`, and both sides agreed on the wrong answer.

   The name now needs `TargetExt` to be `.dll`, `.exe` or unset, and there's a fixture for it. It also noted that an `--out:` in `OtherFlags` changes the name (that build then fails), so `OtherFlags` with an output switch or `@` is declined too.
2. **The XML-doc corpus check sent no name.** It does now.

What held up, against real builds:
- `AssemblyName` or `TargetName` set in `Directory.Build.targets`, a `Foo.dll` name, escaped and `;` names, and a multi-targeting TFM-gated name: we give the real build's name in each.
- No name reaches `-o:` as anything but one path.
- The name FCS reports for the project's own symbols is the one `AddNonLocalCcu` matches `InternalsVisibleTo` against, so the census's check is sound.

## Checks

On the final tree (before rebasing onto `ba7d25dde`, which rebased cleanly), all of these pass:
- `cargo fmt --check`;
- workspace clippy `-D warnings`;
- featureless clippy for cst, assembly, msbuild and sema;
- strict rustdoc for `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-corpus-diff --features surface-reference`: 105, 49 and 6 passed, plus the new ignored wire census;
- `cargo test -p borzoi`: 1,263 and 824 passed, in the first full run.
  - The second full run had 1 failure in lsp and 7 in corpus-diff. All came from fixtures with no SDK, whose `TargetExt` is unset and which I had refused.
  - I fixed that (unset counts as the default), then reran corpus-diff's suite, `xml_doc_source_diff::project::` and `project_check_records::`. All pass.
- `project-corpus-gate.sh resolution xml-doc-source`: both pass, and no manifest moves.

**Left to CI:** the other corpus-gate steps, the other crates' suites, and a full `cargo test -p borzoi` after the last fix.

## Not checked

- **`xmldoc-batch` applying the name.** Its records carry no assembly, so nothing shows that it does. It shares `assemblyNameArgs` with `uses-project-batch`, which is checked.
- **The `TreatAsLocalProperty` and untrusted-TFM paths of the name.** The subagent couldn't reach them: its fixture was skipped for uncertain items first. The name comes from the same evaluation as the items and defines we send.
- **Sema and lsp fixture callers.** The many `invoke_fcs_dump_project_with_refs` callers in sema and lsp tests still send no name. They check generated fixtures, not real projects.
