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
  build is invoked otherwise: `$(MSBUILDLOGTASKINPUTS)`, which the question
  sets; the node count (`-m:1`, so `$(MSBuildNodeCount)`); the working
  directory (`$(MSBuildStartupDirectory)`).
- **References the F# compiler gets other than through
  `ReferencePathWithRefAssemblies`:** a `-r:` in `OtherFlags`, a response
  file, a `CoreCompile` of the project's own.
- **A build that changes its outputs every time it runs** (a post-build step
  that stamps a counter into an assembly): the question runs it too.

The last three came from the fresh review of step 1 (below). The second and
third are rows of step 1's test, recorded as differing rather than failed.

## The question

```text
dotnet build <entry> -t:Build -question -m:1 -nodeReuse:false
  -getItem:ReferencePathWithRefAssemblies
  -getProperty:MSBuildProjectDefaultTargets
  -getResultOutputFile:<scratch>/result.json
  -logger:BuildQuestionLogger.QuestionLogger,<logger>;<scratch>/events.jsonl
```

with `MSBUILDLOGTASKINPUTS=1` in its environment, started by the host root's
own `dotnet` (as every build the server starts is), in the entry's directory.
In question mode MSBuild runs the build, but a target with work to do fails
instead of doing it. It adds no property but the one environment variable,
which MSBuild's own logging reads: without it, MSBuild reports no change to
an item, and the rule below needs those.

`-t:Build` is there because `-getItem` without targets only evaluates. A
plain `dotnet build` runs the entry's default targets, so the question reads
them too and declines unless they are `Build`.

**The rule** (`build_question::accept`), one fixed test over MSBuild's
events, which our logger (`tools/build-question-logger`) reports:
1. No task failed anywhere, even one `ContinueOnError` hid.
2. The entry's `CoreCompile` began (or was skipped), its
   `ReferencePathWithRefAssemblies` was filled in before that, and it didn't
   change after that in any request on the entry. MSBuild's result holds the
   item as the build left it; the compiler reads it as `CoreCompile` begins.
   The item is the project's, so a target that calls the entry again through
   the `MSBuild` task changes the same item.
3. The build succeeded, or every target that failed is the entry's own
   `CoreCompile`, and every error was raised in one of those. What the entry
   compiles doesn't change what it references, so the entry's own compile
   being out of date is no reason to decline.
4. The entry's default targets are `Build`, which the question ran.

No list of special cases: every decline is one of these.

## What step 1 measured

Step 1 is the question alone, held to the real build by a generated test
(`crates/lsp/tests/all/build_question_diff.rs`), and called by nothing in the
server. On SDK 10.0.401 and SDK 8.0.425, over project kinds (plain; a
two-framework library; F# between the C#; ten references; a generating
target with and without inputs and outputs; an IL weaver; pre- and
post-build commands; a source generator; `Touch`, `Move` and `Delete`; an
inline task; the review's cases), changes since the last build (none; an
edit, with a new or an old timestamp; a touch; a new or deleted file; a
define; an import with an old timestamp; a package; a generator edit; a
command-line setting of the last build; `bin` or `obj` deleted), built or
not, and under a directory name with a space, `;`, `%41`, `'` and `$(`:

- 612 rows, the same verdicts in two consecutive full runs, and **no wrong
  answer**. 34 answer at once; 226 decline, then answer after one ordinary
  build; 196 decline still after it, by design (a late edit of the item,
  `DefaultTargets`, an IL weaver whose copy is always out of date, `Touch`
  and `Move`, an inline task); 64 rows outside the claim differ, as
  recorded; the odd directory fails MSBuild's own build.
- A first rule (the brief's) gave a wrong answer: an entry target after
  `CoreCompile` that removes a reference. The fresh review gave five more;
  two are fixed by the rule's clauses 2 and 4, three are listed above as not
  claimed.
- Time: on ten references, about 5 s built and current, 2–3 s unbuilt;
  about 1.7 s for three projects (four cases at once on four cores).

## The steps

1. **The question, as tests only.** Written:
   `claude/ask-whether-the-build-is-current-2279` (`c3d845f`). `build_question::ask`,
   the logger, the differential. Nothing in the server calls it.
2. **Delete the C# helper** (`claude/delete-the-csharp-helper-2279`). What
   goes is listed below. The feature stays off; with the helper gone, an F#
   project's C# references are unread whatever the host asks, until step 4.
3. **Ship the logger.** `build.rs` and `flake.nix` bundle it the way they
   bundled the helper: built in tree, installed beside the binary, found
   once and latched for the session. A test that the bundled logger is the
   one the differential held.
4. **The server asks.** Under the option, when an F# project's environment
   needs a C# reference: ask, read the answered assemblies like any other
   reference, and record the answer's reads. A decline leaves the C#
   references unread, with a diagnostic that says why and to build.
   - At most one question at a time per entry; a second request waits for
     the first's answer.
   - The question runs only when its answer is wanted and missing or stale,
     never on a timer or on every edit, since each runs the user's pre- and
     post-build commands. A cap per entry per hour, past which the reference
     is unread and the diagnostic says why.
   - Deadline: ten minutes, then the question's process tree is killed
     (`borzoi_spawn`, #1392), and the references are unread.
5. **Freshness.** An answer stands until a file it depends on changes: the
   answered assemblies (their stamps, read when the answer is used), and
   every project and import the question's log names. A watched change to
   any of those asks again. What isn't watched is seen at the next question
   only (not claimed, above).
   - **Git's `HEAD` is one of those files.** Inside a git work tree the SDK
     stamps the commit into every assembly it builds (Source Link writes it
     into `AssemblyInformationalVersion` and `<name>.sourcelink.json`). So a
     commit, an amend or a checkout makes every SDK project in the tree out
     of date, and the next build compiles each C# project again (measured,
     by accident: step 1's test kept its fixtures inside this repository
     while commits were made in it, and three real builds rewrote a
     reference assembly the question had answered seconds before). The question itself
     reads it through tasks, not imports, so its log doesn't name it: watch
     the work tree's `HEAD` and the ref it points at.

## What is deleted, and what goes with it

From version 3, nothing of its machinery survives: the query that stopped
before the compiler (`BuildProjectReferences=false`), the restore check
against the recorded dependency spec, the text rule over leaking
properties, the compiler-arguments helper, and its rows. The real build
answers each of those itself: a stale restore, a steering target, a
property a project reads are all just parts of the build the question
runs.

Step 2 deletes, in the server:
- `plan_csharp_builds`, `CsharpPlan`, `CsharpBuild`;
- `src/csharp_sidecar/` and `sidecar_manager.rs`;
- `tools/csharp-sidecar` and `tools/csharp-sidecar.tests`, with the tests
  that drive them.

It keeps the bundling in `build.rs` and `flake.nix`, for the logger in
step 3. The CI job that builds and tests the helper is in
`.github/workflows`, which the step's author may not edit; its report names
the lines that would go.

Before deleting, step 2 lists what still uses the helper in
`borzoi-corpus-diff` and in tests, and what they would no longer check.

## Not decided here

- Where the logger's output and the result file go: borzoi's own cache, not
  the user's tree. The question itself writes in the user's tree what a
  build would (restore's files when the restore is stale, a generating
  target's or an inline task's output, the pre-build command's own files,
  `ILLink.Substitutions.xml` when current, and a C# project's
  `*.sourcelink.json` in a git work tree), and runs the user's commands. The
  option's text must say both.
- Whether a declined question should be retried after the user's next build
  without any watched change. Step 5's freshness asks again on a change to a
  file the last question named, which a build writes.
