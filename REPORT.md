# #2279, step 1: a C# project compiled from the compiler's own arguments

Branch `claude/csharp-compiler-arguments-2279`: one commit, `aaedb10`, on `origin/main` `350c866`. No pull request opened.

## The claim

*For one C# project with given global properties, the compiler's own arguments give the real build's defines, references and public types, or we decline.*

It held on every row below. Nothing had to be stopped for.

## What it is

- **The sidecar's `compileArguments`** (protocol 0.5.0; `tools/csharp-sidecar/ArgumentsService.cs`). Given the C# compiler's arguments as MSBuild gives them (`CscCommandLineArgs`), the project's directory, and references to read from another file:
  - parses them with Roslyn's own `CSharpCommandLineParser`, and loads no MSBuild, so no property of the sidecar's reaches the project;
  - runs the source generators of the arguments' `/analyzer:`s, with the options of their `/analyzerconfig:`s, and the additional files;
  - reads each reference named in `substitutions` from the file given there: a referenced project that isn't built is named by its output path (`Dep/obj/Debug/net10.0/ref/Dep.dll`), which the caller replaces with a DLL of its own;
  - emits a metadata-only DLL under a key over the arguments and the bytes of every file they name, in the cache root `buildMetadata` uses;
  - declines (`ArgumentsDeclined`) arguments that don't parse, name a file that isn't there, or whose generator throws; reports a compilation with errors as `BuildFailed`.
- **The Rust client's `SidecarHandle::compile_arguments`**, and `CompileArgumentsResult` (the DLL, its key, the defines and generators compiled with).
- **The arguments are asked of MSBuild in the test** (`compiler_arguments`, in `crates/lsp/tests/all/csharp_compiler_arguments_diff.rs`): `dotnet msbuild -t:BeforeBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveReferences;PrepareResources;ResolveKeySource;Compile -p:SkipCompilerExecution=true -p:ProvideCommandLineArgs=true -p:BuildProjectReferences=false -p:DisablePackageAssetsCache=true -p:NonExistentFile=__NonExistentSubDir__/__NonExistentFile__ -getItem:CscCommandLineArgs`, with the project's globals. Nothing in the server calls any of it, so no product behaviour changes.

Left out, as you asked: the deletion of `plan_csharp_builds`, and tests of `MSBuildWorkspace`.

## The rows (`csharp_compiler_arguments_diff`, 7 tests)

Each is held to a real `dotnet build` of the same project under the same globals, `-p:ProvideCommandLineArgs=true -getItem:CscCommandLineArgs`: our arguments' `/define:`s and `/reference:`s equal the real build's, the defines the sidecar compiled with equal them, and the public types and members of the sidecar's DLL (read by `borzoi-assembly`) equal the real build's output's.

| row | what it shows |
|---|---|
| a library with a define from its own `Directory.Build.props`, a type under it, and a `[JsonSerializable]` context; **SDK 10 (`net10.0`) and SDK 8 (`net8.0`, by `global.json`)** | defines, references and public surface equal; the JSON generator ran |
| **a source generator** | the generated `GetTypeInfo` is public on `Ctx`, as in the real build |
| **a reference to an unbuilt C# project** | Lib's arguments name `Dep/obj/…/ref/Dep.dll`, which isn't there; the sidecar reads the DLL it compiled for Dep from Dep's own arguments; Lib's surface equals the real build's |
| **an already-built project** | `CoreCompile` would be skipped as up to date and give no arguments; `NonExistentFile` makes it run, and the arguments are the real build's |
| **a two-framework project, given `TargetFramework`** (`net8.0`, `net10.0`) | each framework's arguments and surface are that build's (`#if NET10_0_OR_GREATER` types) |
| **what asking writes**, pinned | under `obj/Debug/net10.0/`: `.NETCoreApp,Version=v10.0.AssemblyAttributes.cs`, `Lib.AssemblyInfo.cs`, `Lib.AssemblyInfoInputs.cache`, `Lib.GeneratedMSBuildEditorConfig.editorconfig`, `Lib.csproj.CoreCompileInputs.cache`, and `Lib.sourcelink.json` (the fixture is inside a git repository); nothing else, nothing in `bin` |
| **the declines** | MSBuild fails on a project that doesn't evaluate; the sidecar declines arguments naming a reference that isn't there |

**What `obj` holds before and after:** the files above are written; nothing is deleted. They are what a build writes before its compiler, and some are compiler inputs, so a step that won't touch `obj` would have to decline every project; the coordinator's note allows that. Here they are written and pinned.

**The tests catch the change** (mutations, each then reverted):
- generators off in the sidecar (`.Take(0)`): 5 of the 7 fail (every row that compiles the JSON context), the compile failing with CS0534 (`Ctx` doesn't implement `JsonSerializerContext`'s abstract members);
- before the fixes below, three tests failed on real differences, which is how each was found.

What the first run of the rows found, and what was done:
- **`DEBUG_ONLY`**: the fixture's props add it under `'$(Configuration)' == 'Debug'`. A plain build doesn't define it (`Configuration` isn't set yet there), and neither do we: the row asserts its absence. That's correction 1 of the plan, measured.
- **The real build gave no arguments** on the already-built row: its compiler was skipped as up to date. The real build is now run with `NonExistentFile` too, which runs the compiler without changing what it compiles.
- **`Lib.sourcelink.json`** is written when the project is inside a git repository: pinned.

## What it doesn't claim

- Which globals a referring build hands the project: that's the entry's query (step 3 of the plan).
- That the query's own properties don't reach the project: the plan's section 7 declines by text where a document names one; this fixture names none. Measured before: `BuildProjectReferences=false` reached a define through a props file that reads it.
- An analyzer's diagnostics: only generators run, as the metadata needs.

## Gate

On `aaedb10`, all under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`:
- `cargo fmt --check`: passed;
- workspace clippy (`--all-targets --all-features -- -D warnings`): passed, after two fixes in the new test (`host_fs` in place of `std::fs` and `DirEntry::metadata`);
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items`: passed;
- `dotnet test tools/csharp-sidecar.tests` (CI runs it): 24 passed;
- `cargo test -p borzoi`: 1234 + 799 passed;
- `bash tools/ci/corpus-sweeps.sh lsp`: passed.

No featureless runs: the change touches no `cst`, `assembly`, `msbuild` or `sema` code. `origin/main` hadn't moved since `350c866` when I pushed.

Not run: `tools/ci/codex-review.sh` (the brief forbids it); the whole-project gate (it needs the corpus, outside this session's scope; nothing in the server changes).
