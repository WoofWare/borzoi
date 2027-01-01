# `borzoi`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

The package id is `borzoi`, *not* `borzoi-lsp`: use `cargo test -p borzoi`.

The LSP server (binary + library):
diagnostics, project-assets resolution, and the C# sidecar, which the server
runs for no host yet: the `enableCSharpProjectReferences` initialization option
is ignored, and every C# reference is unread, until the sidecar reads the
builds MSBuild chooses (#2279); only tests and library embeddings switch it on
(`SemanticState::set_csharp_project_references_enabled`). On-demand restore
runs only for a host that sets `enableOnDemandRestore`, as it executes the
workspace's MSBuild targets. One native call needs no opt-in: `sdk_host` asks the
install root SDK discovery found which SDK its own `libhostfxr` resolves,
loading that library in a helper child (or in a resident one,
`__hostfxr-serve`, which `sdk_host::ResidentHostfxr` keeps one of, asking a
fresh helper wherever it does not answer, within one 10 s budget for the
whole ask's waits, so a server that spends it gets no fallback and gives no
answer). The resident one forks for each
call, except for a hostfxr version on `sdk_host/verified_hostfxr.txt`, which
it calls in its own process on a target the grading set is graded on
(`sdk_host::verified::GRADED_TARGETS`: aarch64 macOS and x86_64 glibc Linux,
the systems of `nix/hostfxr-grading.nix`): a version reaches that list only by being
graded against fresh helpers (`tests/all/sdk_host_verified.rs`), and the
list is exactly the versions of the flake's grading set
(`nix/hostfxr-grading.nix`: the devshell's hostfxr and Microsoft's builds of
the others, exported as `BORZOI_HOSTFXR_GRADING`), so an SDK bump or a change
to that set fails that test until the list is regenerated. Nothing makes
the call yet: SDK
discovery's host cross-check (#1455) will. The root comes from the
user's environment (`$DOTNET_ROOT`, else the first `PATH` entry holding an
install), which is trusted as the `dotnet` the user runs, even where that
entry is one the user's shell would not run (a `dotnet` that is not
executable, or one past a shim discovery skips). The user ruled this in
under #1304, so a review finding that asks for an opt-in or a trusted-root
guard there is out of domain. What is checked is that the root's own
`dotnet` runs from the root (its real path a regular file named `dotnet` in
the root's real directory): the muxer finds its install from its own real
path, so discovery declines every pick of a root whose launcher links to
another install's (#1620). Every build the LSP runs is started with that
launcher or not at all (`sdk_discovery::HostLauncher`), whichever root the
project's reference packs are read from (#1622). A pick in another
`sdk.paths` root is committed too, as that launcher runs it (#1664), but only
where the host is seen to start it: it runs the SDK on a runtime of the root it
was picked in, never on the host root's (#1295), so that root's
`shared/Microsoft.NETCore.App` must hold the version the SDK names, every name
there must be a canonical version of a runtime for the host's platform, no
link may lead to the SDK or to a runtime, and the root's path must be plainly
spelt (`sdk_discovery::starts_on_a_runtime_of`).
Anything else there declines, though the host may start the SDK all the same,
and so does any such pick while a variable that steers the host's choice of
runtime is set (`RUNTIME_VARIABLES`). The claim ends where the SDK has started.
What a version directory holds, and the processes the SDK starts in turn
(MSBuild's worker nodes, a task host, a compiler), are outside it: a restore that
then fails is a missing answer, not a wrong one.
Depends on
`borzoi-cst` for tokens/parse trees and `borzoi-sema` for name
resolution. Consumes `borzoi-msbuild`
for `.fsproj` evaluation *at runtime* — every per-file lookup evaluates
the owning `.fsproj` via `parse_fsproj_with_imports` (SDK + glob
resolvers wired). The evaluation's `define_constants` and diagnostics,
its ordered Compile `items` (the semantic layer's fold order), and its
`project_references` (the inter-project graph: `.fsproj` diagnostics and
the assembly env's reference edges) are all consumed
(`docs/fsproj-consumption-plan.md` tracks the remaining consumers).
The defines and the reference list are `borzoi-verdict` verdicts, and the
LSP forms the served build's once, in `workspace::served_evaluation`, folding in
what the evaluator cannot see (pass 1 kept in place of an inner build the LSP
did not serve); every reader takes them from the `ProjectEvaluation` it forms. `crates/lsp/clippy.toml` bans the
evaluator's own verdicts and `ParsedProject::best_guess` elsewhere, so a reader
of the walk's raw values carries an `#[expect]` saying why (#1112, #1176).
`borzoi-assembly` is runtime-live too: referenced assemblies are
read into each project's `AssemblyEnv` (`crates/lsp/src/semantic.rs`).
The crate observes the file system only through `crates/lsp/src/observed.rs`
(`docs/incremental-lsp-plan.md`, D3): source text is owned by the `Vfs`
(`crates/lsp/src/vfs.rs`), whose disk is `observed::HostDisk` and which
counts its opens and `stat`s per generation of the dispatch loop, and every
other read is a method of `Unobserved`, whose variant names the reader and
the plan stage that will route it. The `Vfs` re-reads a disk file only when
its stamp moves or is racy (git's rule, a 2 s window), and every cached fold
is validated against it in each generation that reads it, so a closed
source rewritten with no watch event is still seen
(`incremental_state_machine`'s `WITNESSED`). A source that isn't UTF-8 has no text, unless its
odd bytes are all in comments and each stands alone (`disk_text::with_stray_bytes`): such a
file has the same code under every code page a build can pass, so we never ask which. Valid
UTF-8 is read as UTF-8, whatever the build passes.
`crates/lsp/clippy.toml` bans the `std` calls
everywhere else; test code reaches them through `host_fs` (the lib's
`observed::host_fs`, `tests/all/common/host_fs.rs`), never through a
wholesale allow, which would also lift the spawn ban.
A read set the server makes checks of is a `DatedReads`
(`crates/lsp/src/dated_reads.rs`), which carries the date of the observer
`Workspace::reads_begin` returned: the functions that make the checks take no
date beside it, so pairing a set with a date taken after its reads does not
compile. The module's docs name callers the date still rests on. The same `clippy.toml` bans a bare `Observer::new`: a reader
nothing confirms, a test among them, uses `Unobserved::msbuild_observer`.
A handler reads its request's text through `Vfs::request_text`, which answers
only when the buffer under the request's URI is the text every fold reads for
its path: two path-equal URIs can hold two texts (#754). The same
`clippy.toml` bans the exact-URI readers, so a reader that parses that text
alone, and reads no fold, carries an `#[expect]` saying so.
A project's `<LangVersion>` is read as the F# compiler of its resolved SDK
reads it (`crates/lsp/src/sdk_language.rs`: default, aliases, newest
recognised and oldest supported version, per feature band). Only bands
`sdk_language_diff` grades against an installed SDK's own `fsc.dll` have a
row, and that test fails on a row no installed SDK grades, so an SDK bump in
the devshell can fail it until the table follows. The compiler is named as
the SDK's own only while nothing outside the SDK can choose another: no
document the evaluation entered outside the SDK's version directory defines a
compiler selector or runs build code of its own (a target or task), whatever
its condition (`ParsedProject::foreign_definitions`; the install's workload
manifests, `ParsedProject::workload_definitions`, are held to the selectors
alone), and the walk hid nothing (`ParsedProject::hidden_content`). Where the
compiler can't be named, the files still parse at the version the SDK's own
compiler would read, if that SDK has a row and its compiler knows every version
the pinned one does: that compiler is much the likeliest. (SDK 10.0.1xx's doesn't:
it has no `#elif` feature, so it never reports FS3350 for one, and the pinned
compiler's reading is kept there.)
It is a guess, so no refusal (FS3880, FS0246) is reported and the floor is the
oldest version. The accepted cost is that a project which really does use a newer
compiler may be shown an FS3350 its build doesn't report (#2440).
`sdk_language_diff` derives the selector set from each SDK's own F# files, accounts for
every variable the `Fsc` task's assembly names, and checks real MSBuild runs
the compiler named. Routes the evaluation cannot see stay unmodelled, as the
rest of the LSP already assumes its own compiler: an SDK-performed import a
project property steers (`NuGetBuildTasksPackTargets`), and response files
(`Directory.Build.rsp`); the boundary is stated in `sdk_language.rs`'s module
docs, so a review finding of that kind is known and out of scope.
A project whose evaluation ends with a `<Reference>` item has an incomplete env
(`crates/lsp/src/assembly_references.rs`), unless a restored package's own file wrote
each such item and we know what comes of it: `NETStandard.Library`'s name DLLs that we
list already, and another package's adds the DLL of the same package that its `HintPath`
names, as MSTest's and NUnit's do. An item with another name than its DLL's, or with
metadata that no test has shown to be harmless, isn't one of those, nor is a DLL with the file name or the assembly name of
another. A project for .NET Framework always has such items, which the SDK writes. That's all that is claimed, of the build that we serve (`Debug`, `AnyCPU`,
no `Directory.Build.rsp`), and `reference_items_msbuild_diff` holds it to MSBuild's
evaluation and to real builds. Not claimed, so a review finding of that kind is known:
an item that only another configuration or platform has; what a target does to the
items; any item of another type, such as `ReferencePath`, `TransitiveFrameworkReference`,
or a `Content` or `None` that is a DLL, also where a build finds it before a package's
DLL of the same name; the SDK's properties and switches, such as `AssemblySearchPaths`
and `AssemblySearchPath_UseRawFileName`; `-r:` in `OtherFlags`; a project that isn't
restored; and whether the other DLLs that we list are the right ones.
A referenced F# library is left out of its consumer's env once a saved
source has changed since its build (`crates/lsp/src/built_from.rs`). What
that promises: in any generation that begins after the library's files
(its DLL, its debug file and its sources) stop changing, the answer is a
fresh server's. A request during which they are written may miss the
change, or serve the build before it; the next one does not. A build writes
those files with no common snapshot, so nothing stronger can hold, and a
write during a request is out of scope, as it is for an installed package
(`docs/incremental-lsp-plan.md`, D3's limits): a review finding that needs
one is known. A later request that is wrong, or that says nothing of a
change, is in scope; `semantic::stale_build_tests` lands every kind of
write at every point a request can be at and holds the next two
generations to a fresh server.
Hover's XML documentation lives in `crates/lsp/src/xml_doc/`. Its
`<inheritdoc>` work is held to Roslyn's IDE through
`tools/inheritdoc-oracle`, a test-only C# JSONL batch tool (the
`nuget-oracle` mould) that calls Roslyn's internal expansion by
reflection, evaluates Roslyn's XPath selection, and compiles purpose-built
C# fixtures (rewriting a method name or an `AssemblyRef` in one, for
metadata no compiler writes) or emits assemblies from a description
(System.Reflection.Metadata). `xml_doc_inheritdoc_xpath_diff` holds the
XPath subset to certain-implies-exact against it; `xml_doc_inheritdoc_diff`
(handwritten fixtures), `xml_doc_inheritdoc_cref_diff` (generated reference
sets whose dimensions are the ways Roslyn's importer and declaration-ID
lookup see metadata differently from the env's index, every documented ID
cited by a `cref`), `xml_doc_inheritdoc_generated_diff` (generated C#),
`xml_doc_inheritdoc_metadata_diff` (generated metadata: accessor names,
reference versions/cultures/case, facades, core-library shapes, custom
modifiers, `MethodImpl` rows, doc-file layouts — with a per-dimension
census and liveness) — the generators run a few dozen cases each in
the normal suite, hundreds in their ignored `deep_*` twins,
`BORZOI_INHERITDOC_CASES` overriding them all — and the ignored
`xml_doc_inheritdoc_sweep` (the ASP.NET Core pack, plus a NuGet cache under
`BORZOI_INHERITDOC_SWEEP_ROOT`) hold every `<inheritdoc>` expansion to it.
The oracle's `type-ids` op grades a type's own ID: `xml_doc_type_id_diff`
emits rows whose `` `n `` suffix need not count their parameters (Roslyn
then appends the count; fsc, whose side `borzoi-assembly`'s
`doc_id_fsharp_diff` grades, does not) and holds every one to Roslyn's
`GetDocumentationCommentId`.
The expansion certifies only metadata shaped as C# writes it: every type it
reads must pass `borzoi_assembly::shape::compiler_shape`, or it declines.
So a disagreement with Roslyn over metadata outside that shape (an event's
`fire` accessor, accessors named apart from their property, a `modopt`) is
a bug in the predicate, which must reject it, not a Roslyn rule to model;
and a review finding on such metadata that already declines is closed. The
metadata generator asserts the decline for its out-of-domain dimensions
without the oracle. What the predicate rejects in real packages is measured,
not guessed: `compiler_shape::package_cache_shape_census` (ignored,
`BORZOI_SHAPE_SWEEP_ROOT`) counts it by cause over a NuGet cache, and the
reference pack and csc output must pass it whole.

## Working here

Iterate with `nix develop -c cargo test -p borzoi`; the repository's root `AGENTS.md` has the pre-push gate.

This crate's CI job also runs ignored sweeps, which `cargo test` skips. Run them before pushing:

```sh
bash tools/ci/corpus-sweeps.sh lsp            # all of them
bash tools/ci/corpus-sweeps.sh --list lsp     # their names, to run one
```

Read first:

- `docs/incremental-lsp-plan.md` before changing what a request reads or caches
- `docs/fsproj-consumption-plan.md` for the remaining `.fsproj` consumers
- skills: `resolve-real-project-diff`, `msbuild-trust-audit`
