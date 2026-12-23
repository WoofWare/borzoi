# What hover says about references that weren't built or read

Stack `lsp-after-env`. Branch: `claude/night/lsp-after-env`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** It follows a finished stack. Start from the tip of its branch: `git fetch origin claude/night/sema-env-constructor && git switch -c claude/night/lsp-after-env FETCH_HEAD`. The code has moved on since the tickets were written, so check each one against what that branch changed.

**Why these belong together.** Both edit code the finished stack `sema-env-constructor` changed.

## 1. A consumer of a built project that redirects its output gets no assembly answer

Issue: [1611](https://github.com/WoofWare/borzoi/issues/1611). Size S. Value: missing answer.

**Claim.** Where a name is declined because a referenced project has no built output (UnavailableReason::ReferencesNotBuilt), the hover says the output is looked for in bin/<configuration>/<target framework>/ beside that project, and that a project which writes its output elsewhere (OutDir, BaseOutputPath, the artifacts layout) is not found there even when it is built. The server log says the same beside the project paths it already lists. No answer changes.

**First test.** Pure Rust, in mod tests of crates/lsp/src/handlers/definition_availability.rs: extend the_unbuilt_explanation_says_to_build_and_not_that_a_read_failed to require that ReferencesNotBuilt.sentence() names the bin/<configuration>/<target framework>/ layout and says the output may be elsewhere. Today the text holds neither. No reference tool is involved. Then add to unbuilt_reference_answers.rs a producer with <OutDir>artifacts/</OutDir>, built with dotnet, and pin that the consumer's hover is this explanation.

**Files.** `crates/lsp/src/handlers/definition_availability.rs`, `crates/lsp/src/semantic.rs`, `crates/lsp/tests/all/unbuilt_reference_answers.rs`, `docs/output-dir-verdict-plan.md`

**Suites.** borzoi

**Note.** It was left out of the first stacks for this reason, which may now be out of date: After foundation 1782. The whole change is a rewording of the ReferencesNotBuilt sentence, which its stage 10 also rewords. It could be folded into that stage.

**What the first reader found on 1611.** The output scan still looks only under bin/<config>/<tfm>/ beside the project, and the hover tells the user to build the referenced projects without saying where it looked. The issue accepts a hover that says so as done. Reading the output directory from the project file was tried twice and abandoned, so only the message is ready to write. Root cause: crates/lsp/src/handlers/definition_availability.rs::UnavailableReason::sentence, ReferencesNotBuilt arm: the text gives 'build it' as the only remedy, though OutputLocation::Absent means only that the standard layout held nothing. This meets the issue's second 'done when' branch only. Getting real answers for redirected producers still needs project references read from source, or asking MSBuild for OutDir, which docs/output-dir-verdict-plan.md recommends for a third attempt; file that as its own issue before closing this one, because the user-visible loss stays. Put the path in backticks, or Markdown may drop the angle brackets. unbuilt_reference_answers.rs compares the hover with explain(), so its existing assertion follows the new text. Issue 1612 (which reasons get this text) edits DefinitionUnavailable::in_env in the same file, so put the two on one branch. The census of real workspaces that redirect their output is separate, and I did not count any.
- crates/lsp/src/semantic.rs:4434 'fn locate_fsharp_output_dll(' with 'let bin = project_dir.join("bin");'
- crates/lsp/src/handlers/definition_availability.rs:242 'UnavailableReason::ReferencesNotBuilt => {' ... 'has no built output where the analyzer looks for it (usually because it hasn't been built yet)' ... 'Build the referenced projects.'
- crates/lsp/src/semantic.rs:3308 'project references have no built output; the env's identity set is incomplete until they are built' names the projects, not the directory
- docs/output-dir-verdict-plan.md:3 'Status: abandoned (2026-07-30)'

## 2. lsp: the incomplete-assemblies hover points at a server log line a default build never prints

Issue: [1584](https://github.com/WoofWare/borzoi/issues/1584). Size S. Value: wrong answer real code.

**Claim.** In a default build, whenever building an env finds a referenced DLL whose identity is unknown, or a project reference graded Unread, a line on standard error names each one. The IncompleteAssemblies hover says the server log names what could not be read, whether that is a DLL or a project reference.

**First test.** A unit test in semantic.rs's tests module that runs a child copy of the test binary with --nocapture. The child calls build_env_from_dll_paths on a file `unreadable.dll` holding `MZ but nothing else`, the input a_native_pe_in_reference_position_leaves_the_identity_set_complete already uses. The parent asserts that the child's standard error contains `borzoi:` and that path. Today standard error has no such line. Second case: build_assembly_env on a ReferenceSet with one ReferenceOutcome::Unread edge, whose project path must be printed. Pure Rust, no reference tool.

**Files.** `crates/lsp/src/semantic.rs`, `crates/lsp/src/handlers/definition_availability.rs`

**Suites.** borzoi

**Note.** It was left out of the first stacks for this reason, which may now be out of date: After foundation 1782. The log lines to convert are in build_env_from_dll_paths and enumerate_view_catching, which its stage 3 rewrites, and stage 10 rewords the hover sentence this ticket corrects. The fault is real and small, so do it soon after stage 10.

**What the first reader found on 1584.** The hover still ends `The server log names the DLL.`, while every line that names an unread DLL or project reference is a bare tracing::warn!. A default build has no subscriber, so it prints none of them. The unbuilt-reference line beside them already goes through log_warn!. Root cause: crates/lsp/src/semantic.rs::build_env_from_dll_paths and ::build_assembly_env report the two sources of ReferenceShortfall::Unread with bare tracing::warn!, which only the otel feature subscribes to. The sentence in definition_availability.rs also says `the DLL`, though the unread thing may be a project (a C# reference, or a project whose reference list is not trusted). The issue also allows dropping the promise. I chose logging because the hover does not itself name the file, so without the line the user has no way to learn which reference failed. Convert the two env-level lines at least. Also convert the four per-DLL lines that say why (failed to read, failed to parse, failed to enumerate, reader panicked), and leave the other warnings alone: dropped types and skipped overlays do not cause this decline and could be many. log_warn! fields must be Display, so wrap Debug lists in format_args!("{x:?}") as the not-built line does; `stage` is a shorthand field and must be written `stage = stage`. eprintln! output is captured by libtest and can't be read in-process, hence the child: stack_probe::run_case does not return the child's standard error, so spawn through borzoi_spawn::BoundedCommand as that function does. The first test holds only without the otel feature, so gate it with cfg(not(feature = "otel")). Same file and sentences as 1723 and 1612: one branch.
- crates/lsp/src/handlers/definition_availability.rs:239 the analyzer declines all of them rather than guess. The server log names the DLL.
- crates/lsp/src/semantic.rs:4821 tracing::warn!( dlls = ?identity_unknown, "referenced assemblies whose identity and types are unknown;
- crates/lsp/src/semantic.rs:3296 tracing::warn!( ... "project references could not be read; the env's identity set is incomplete"
- crates/lsp/src/semantic.rs:5022 tracing::warn!(dll = %path.display(), error = %err, "failed to read DLL; skipping")
- crates/lsp/src/semantic.rs:3307 crate::log_warn!( "project references have no built output
- crates/lsp/src/logging.rs:16 Without the feature they expand to an `eprintln!`
