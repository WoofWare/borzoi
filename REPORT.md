# #2279 step 2: delete the C# helper — inventory, and a decision before the deletion

- Branch `claude/delete-the-csharp-helper-2279`, pushed empty at
  `origin/main` (`d722e38`). **No deletion committed yet:** one instruction
  in the brief can't be followed as written (below), and the deletion moves
  the whole-project gate.

## The decision needed

The brief says to keep the bundling in `crates/lsp/build.rs` and `flake.nix`
"for the logger". But that bundling builds `tools/csharp-sidecar` (`build.rs`
publishes `csharp-sidecar.dll` into `OUT_DIR`; `flake.nix`'s `sidecarWrap
csharp-sidecar` wraps the binary with it), and the logger it should build
instead (`tools/build-question-logger`) is only on
`claude/ask-whether-the-build-is-current-2279`, not on main. So either:
1. **cut this branch from `c3d845f`** (item 2) instead of main, and point the
   bundling at the logger now (which is the plan's step 3 folded in); or
2. **from main, leave the bundling with nothing to build:** `build.rs` and
   `sidecarWrap` kept in shape but given no project, until step 3 points
   them at the logger; or
3. **delete the bundling too,** and let step 3 bring it back for the logger.

I'd take 2 if the bundling's shape is what's worth keeping, else 3: both keep
this a deletion's claim ("nothing reads them"). Tell me which.

## What uses the helper today, and what would no longer be checked

In the server (`crates/lsp/src`): `csharp_sidecar/` (mod, process, protocol:
1,752 lines with `sidecar_manager.rs`); in `semantic.rs`, `SidecarManager`
in `SemanticState`, the gate `set_csharp_project_references_enabled`, the
C# branch of the reference set (`plan_csharp_builds`, `CsharpPlan`,
`CsharpBuild`, around lines 4165–4460) and its unit tests (7235–7523, 9305,
9821–9862); `observed.rs`'s `Unobserved::CSharpSidecar`; `lib.rs`'s two
modules. The server's own option stays withdrawn
(`withdrawn_csharp_option.rs` keeps passing).

**`borzoi-corpus-diff` turns the helper on** (`corpus_semantic_state`,
`src/lib.rs:302`). With it gone, every corpus project's C# references become
unread: names from C# projects stop resolving, so the whole-project gate's
manifests (`tools/ci/project-corpus-gate.sh`) will move, in the direction of
fewer answers. That run is outside `nix develop` and long; I haven't run it.

LSP tests that would go or lose a part, and what each checks now:
- `csharp_sidecar/` (cache, differential, errors, multi_tfm, project_ref,
  sdk_choice, smoke): the helper's own protocol and Roslyn emit; go.
- `csharp_sidecar_bundled_e2e.rs`: the bundled DLL starts and answers; goes.
- `csharp_ref_assembly_env_e2e.rs`: an F# project's env gains a C# project's
  types through the real runtime path; goes (step 4 would bring it back
  through the question).
- `reference_set_msbuild_diff.rs` (40 mentions): the reference set held to
  MSBuild, C# references through the helper among its sources; loses its C#
  rows, keeps the rest.
- `host_launcher.rs`: that the helper is started with the host root's
  `dotnet`; loses `host csharp-sidecar.dll`, keeps the restore's line.
- `resolve_real_project_diff.rs`, `xml_doc_source_diff/project.rs`: turn the
  helper on for real projects; would read no C# references.
- `common/mod.rs`: the shared switch.
- `tools/csharp-sidecar.tests`: the xUnit tests; go with the helper.

## Lines in `.github/workflows/ci.yml` that would go (I may not edit it)

- the `sidecar` change filter output (line 60) and its uses in the gates
  (283, 1269, 1345), with the comments at 1257–1259 and 1333–1335;
- the whole `test-sidecar` job (1447–1484), and its entry in the final
  job's `needs` (1831);
- `tools/ci/detect-changes.sh`'s `sidecar)` line (`tools/csharp-sidecar
  tools/csharp-sidecar.tests`), which I can edit, with its test.
