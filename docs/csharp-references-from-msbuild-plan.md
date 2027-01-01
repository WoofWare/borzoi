# Reading C# project references from the build MSBuild says is current

Issue: WoofWare/borzoi#2279. Version 4. It replaces version 3
(`claude/csharp-references-plan-2279`, `01b26ef`), which planned to compile
each C# project from its sources with a helper of our own. This version reads
the assemblies the user's own build made, and asks MSBuild whether that build
is still current.

## The decision (2026-12-31)

The owner agreed that where a host turns C# project references on
(`enableCSharpProjectReferences`), borzoi may run the whole
`dotnet build -question` of the F# project: its restore, and its pre- and
post-build commands, as the user's own build runs them. The option stays off
unless a host turns it on, and its text says what it runs.

## The idea

A C# project that an F# project references is read the way a referenced
package is: from the assembly the build gives the F# compiler. borzoi
doesn't compile C#. It asks MSBuild, in question mode, whether the F#
project's last build is still current, and if it is, which assemblies that
build gives the compiler (`ReferencePathWithRefAssemblies`). Those files'
bytes are then read like any other reference. Where MSBuild can't say yes,
the C# references are unread, and the user is told to build.

## The claim

If the question answers, the reference paths it gives, in order, and the
bytes behind them, are what `dotnet build` of the F# project would then give
the F# compiler.

**Not claimed:**
- **An edit saved with a timestamp older than the build's outputs.** The real
  build doesn't see it either, so the answer is still the real build's, but
  not the sources'. (Measured: an edit to a C# file with an old timestamp,
  and a new file with an old timestamp, each answer, and agree with the real
  build.)
- **Changes nothing watches until the next question.** Each question is
  fresh. Between questions borzoi keeps the answer, and a change it doesn't
  watch (a file above the workspace, the environment) is seen only at the
  next question.
- **`-c Release` builds,** and any build with other global properties than
  the question's. The question asks about a plain `dotnet build`.
- **A project that reads how the question is invoked,** where the user's
  build is invoked otherwise: the node count (`-m:1`, so
  `$(MSBuildNodeCount)`); the working directory (`$(MSBuildStartupDirectory)`).
- **References the F# compiler gets other than through
  `ReferencePathWithRefAssemblies`:** a `-r:` in `OtherFlags`, a response
  file, a `CoreCompile` of the project's own.
- **A build that changes its outputs every time it runs** (a post-build step
  that stamps a counter into an assembly): the question runs it too.

The last three came from the first review of step 1 (below). The last two
are rows of step 1's test, recorded as differing rather than failed.

## The question

```text
dotnet build <entry> -t:Build -question -m:1 -nodeReuse:false
  -getItem:ReferencePathWithRefAssemblies
  -getProperty:MSBuildProjectDefaultTargets
  -getProperty:IsCrossTargetingBuild
  -getProperty:MSBuildBinPath
  -getResultOutputFile:<scratch>/result.json
  -logger:BuildQuestionLogger.QuestionLogger,<logger>;<scratch>/events.jsonl
```

started by the host root's own `dotnet` (as every build the server starts
is), in the entry's directory, with the entry's path as given (made
absolute, not resolved: a linked `.fsproj`'s name is the project's name). In
question mode MSBuild runs the build, but a target with work to do fails
instead of doing it. It adds no property.

`-t:Build` is there because `-getItem` without targets only evaluates. A
plain `dotnet build` runs the entry's default targets, so the question reads
them and declines unless they are `Build`. It declines an entry that builds
several frameworks (`IsCrossTargetingBuild`), whose `-getItem` answers for
the outer build. `MSBuildBinPath` says where the SDK's own files are.

**The rule** (`build_question::accept` and `unchanged_since`), one fixed
test over MSBuild's events, which our logger (`tools/build-question-logger`)
reports, and over the project directories:
1. No task failed anywhere, even one `ContinueOnError` hid.
2. The entry's `CoreCompile` began, and from then on every target that
   begins in the entry, in any request on it, is defined in a file of the
   SDK. MSBuild's result holds the item as the build left it; the compiler
   reads it as `CoreCompile` begins. So nothing of the project's or of a
   package's may run in between: not a target that edits the item, nor one
   skipped as up to date whose outputs MSBuild infers into it (it raises no
   item event for that), nor one that puts back a file it swapped before the
   compile. A target skipped by its condition, or built before, runs nothing.
3. The build succeeded, or every target that failed is the entry's own
   `CoreCompile`, and every error was raised in one of those. What the entry
   compiles doesn't change what it references, so the entry's own compile
   being out of date is no reason to decline.
4. No file in the directory of any project the build started (the SDK's
   aside), outside its `bin` and `obj`, was made or changed while the
   question ran, by its inode's change time. A target that writes a source
   where a project's items are gathered, after they were gathered, would be
   compiled by the next real build, though the question found the project
   current.

No list of special cases: every decline is one of these.

**Why these, and what they cost (measured).** Clause 2 could have started at
the moment the item is filled, or covered every project of the build. Over
the project corpus's F# projects that build offline here (6 of 24, the rest
lack packages), every one runs a package's target (Nerdbank.GitVersioning's
version stamping) after the fill and before the compile, so either would
decline all six. Started at the compile, and kept to the entry, it declines
none, and still covers the late edit, the self-call, the inferred outputs
and the swap. Clause 4 declines none of the six either. What it costs: a
pre- or post-build command that writes into the project's own directory
declines every question (step 1's `PrePostBuild` rows). The corpus has no
F# project that references a C# one, so none of this is measured on one.

## What step 1 measured

Step 1 is the question alone, held to the real build by a generated test
(`crates/lsp/tests/all/build_question_diff.rs`), and called by nothing in the
server. On SDK 10.0.401 and SDK 8.0.425, over project kinds (plain; a
two-framework library; F# between the C#; ten references; a generating
target with and without inputs and outputs; an IL weaver; pre- and
post-build commands; a source generator; `Touch`, `Move` and `Delete`; an
inline task; the reviews' cases: a late edit of the item, a self-call after
the compile, inferred outputs of a skipped target, a DLL swapped around the
compile, a cross-targeting entry, a linked `.fsproj`, a source generated
once into the C# project), changes since the last build (none; an edit,
with a new or an old timestamp; a touch; a new or deleted file; a define; an
import with an old timestamp, and one that generates a source; a package; a
generator edit; a command-line setting of the last build; `bin` or `obj`
deleted), built or not, and under a directory name with a space, `;`,
`%41`, `'` and `$(`:

- 844 rows and **no wrong answer**. 34 answer at once; 274 decline, then
  answer after one ordinary build; 346 decline still after it, by design;
  68 rows outside the claim differ, as recorded; 116 changes don't apply to
  their kind; the odd directory fails MSBuild's own build. Every answer
  agrees with a second question asked straight after, paths and bytes, and
  every answer is followed by a decline once a new C# file appears in the C#
  project.
- Each clause is needed: without clause 2, the late edit, the self-call and
  the inferred outputs answer wrongly; without the cross-targeting check,
  the cross-targeting entry does; without clause 4, the generating import
  answers once and then declines.
- A first rule (the brief's) gave a wrong answer: an entry target after
  `CoreCompile` that removes a reference. The reviews since gave more
  cases; each is a row, and those the clauses don't cover are listed above
  as not claimed.
- Time: on ten references, about 5 s built and current, 2–3 s unbuilt;
  about 1.7 s for three projects (four cases at once on four cores). A file
  changed within two seconds before the question counts as changed during
  it (clause 4's slack for the clock's coarseness), so a question asked
  straight after an edit declines and is asked again.

## The steps

1. **The question, as tests only.** Written:
   `claude/ask-whether-the-build-is-current-2279`. `build_question::ask`,
   the logger, the differential. Nothing in the server calls it.
2. **This plan.**
3. **The server asks, and `corpus-diff` reads C# references that way.**
   Under the option, when an F# project's environment needs a C# reference:
   ask, read the answered assemblies like any other reference, and record
   the answer's reads; a decline leaves the C# references unread, with a
   diagnostic that says why and to build. `borzoi-corpus-diff`, which turns
   the helper on today (`corpus_semantic_state`), turns this on instead, so
   the whole-project gate keeps what it checks. The logger gets its
   bundling here (`build.rs`, `flake.nix`, as the helper's: built in tree,
   installed beside the binary, found once and latched), with a test that
   the bundled logger is the one the differential held. The helper stays in
   place, unused, behind the same option.
   - At most one question at a time per entry; a second request waits for
     the first's answer.
   - The question runs only when its answer is wanted and missing or stale,
     never on a timer or on every edit, since each runs the user's pre- and
     post-build commands. A cap per entry per hour, past which the reference
     is unread and the diagnostic says why.
   - Deadline: ten minutes, then the question's process tree is killed
     (`borzoi_spawn`, #1392), and the references are unread.
4. **Freshness.** An answer stands until a file it depends on changes:
   - the answered assemblies (their stamps, read when the answer is used);
   - every project and import the question's log names;
   - **every C# source of the projects it answered for,** created, changed
     or deleted: what `State::apply_watched_changes` does for `.cs` files
     today, creation and deletion included, stays, and so does its test in
     `csharp_ref_assembly_env_e2e`. Without it an edit in the C# project
     would go on being served the old API, though a fresh question would
     decline (step 1 has the row: once it has answered, a new C# file in
     `Lib` makes the next question decline);
   - **git's `HEAD`, and the ref it points at.** Inside a git work tree the
     SDK stamps the commit into every assembly it builds (Source Link writes
     it into `AssemblyInformationalVersion` and `<name>.sourcelink.json`),
     so a commit, an amend or a checkout makes every SDK project in the tree
     out of date, and the next build compiles each C# project again
     (measured, by accident: step 1's test kept its fixtures inside this
     repository while commits were made in it, and real builds rewrote a
     reference assembly the question had answered for seconds before). The
     question reads it through tasks, not imports, so its log doesn't name
     it.
   A watched change to any of those asks again. What isn't watched is seen
   at the next question only (not claimed, above).
5. **Delete the helper, last,** in one change with `flake.nix` (which
   builds from `tools/csharp-sidecar`, around line 423), `build.rs`, and
   `.github/workflows/ci.yml` (which runs the helper's xUnit tests). **That
   step needs the user's permission to edit `ci.yml`**; without it the
   folders stay. The list for that step is below.

## What step 5 deletes, and what it would no longer check

From version 3, nothing of its machinery survives: the query that stopped
before the compiler (`BuildProjectReferences=false`), the restore check
against the recorded dependency spec, the text rule over leaking
properties, the compiler-arguments helper, and its rows. The real build
answers each of those itself.

In the server (`crates/lsp/src`): `csharp_sidecar/` (mod, process,
protocol) and `sidecar_manager.rs` (1,752 lines); in `semantic.rs`,
`SidecarManager` in `SemanticState`, the C# branch of the reference set
(`plan_csharp_builds`, `CsharpPlan`, `CsharpBuild`) and its unit tests;
`observed.rs`'s `Unobserved::CSharpSidecar`. By then step 3 has moved the
gate (`set_csharp_project_references_enabled`) and `corpus-diff` to the
question.

Tests that go, or lose a part, and what each checks now:
- `tests/all/csharp_sidecar/` (cache, differential, errors, multi_tfm,
  project_ref, sdk_choice, smoke): the helper's own protocol and Roslyn
  emit; go.
- `csharp_sidecar_bundled_e2e.rs`: the bundled helper starts and answers;
  goes.
- `csharp_ref_assembly_env_e2e.rs`: an F# env gains a C# project's types
  through the runtime path; stays, through the question (step 3).
- `reference_set_msbuild_diff.rs`: the reference set held to MSBuild, C#
  references through the helper among its sources; its C# rows move to the
  question.
- `host_launcher.rs`: that the helper is started with the host root's
  `dotnet`; that line becomes the question's.
- `resolve_real_project_diff.rs`, `xml_doc_source_diff/project.rs`,
  `common/mod.rs`: turn the helper on; turn the question on instead.
- `tools/csharp-sidecar.tests`: the helper's xUnit tests; go.

In `ci.yml` (with the user's permission): the `sidecar` change filter
(around line 60) and its uses in the gates (283, 1269, 1345) with their
comments (1257–1259, 1333–1335); the `test-sidecar` job (1447–1484) and its
place in the final job's `needs` (1831). In `tools/ci/detect-changes.sh`,
the `sidecar)` line and its test.

## Not decided here

- Where the logger's output and the result file go: borzoi's own cache, not
  the user's tree. The question itself writes in the user's tree what a
  build would (restore's files when the restore is stale, a generating
  target's or an inline task's output, the pre-build command's own files,
  `ILLink.Substitutions.xml` when current, and a C# project's
  `*.sourcelink.json` in a git work tree), and runs the user's commands. The
  option's text must say both.
- Whether to let a pre- or post-build command that writes into its own
  project's directory through clause 4, by the file's kind.
- Whether a declined question should be retried after the user's next build
  without any watched change. Step 5's freshness asks again on a change to a
  file the last question named, which a build writes.
