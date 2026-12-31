# #2279, step 1 (b): compile a C# project with the build's own compiler and arguments

- Branch: `claude/csharp-compiler-arguments-b-2279`.
- Commit: `6fc0668` (`6fc06686a0c281463933f40b8ef12b29a6964c3f`). It is one
  commit on `origin/main` at `9dddaa8`.
- It started from `98c9d0c` (the stuck session's push), rebased and
  squashed. The first rebase had one conflict: the module list in
  `crates/lsp/src/lib.rs`, where `main` had added `built_from`. I kept both
  modules. The second rebase, onto `9dddaa8`, had none.

## The claim, and where it stops

The claim: for one C# library with given global properties, compiling with
the project's own compiler and its own arguments gives the real build's
defines, references and public types, or we decline.

It holds on every row below, on SDK 10 and SDK 8, including your seven
cases and the six wrong answers the search found.

**Where it stops: the real build failing after the compiler.** Our query
stops at the compiler. When an SDK step after it fails, the real build
fails and we answer. I decline every case of this that was found:
- a program, which the SDK checks more (your case 5, `RollForward`);
- a post-build command (your case 5);
- a file to be copied to the output that is missing (found by the search).

The SDK's later steps aren't all listed, and I can't show that no other one
fails. Running them ourselves would write into the user's tree. So I count
this as the claim's boundary, not as solved. If "the real build's types"
should mean "only when the whole build succeeds", the next step is a
different design: run the full build with every output sent elsewhere. I
didn't try that.

## Which base: mine, not `93fb208`

`93fb208` (on `claude/csharp-compiler-arguments-2279`) differs from the
commit we both started from (`98c9d0c`) only in names and docs. It still
takes the compiler from `$(RoslynTargetsPath)/bincore/csc.dll`, which is
your case 4. Mine takes it from MSBuild's log (below), kills whole process
trees, and needs a `Permit`. I took its plainer decline names,
`UnknownArgument` and `NoSingleOutput`.

## Your seven cases

| # | Case (from `claude/cloud-notes-2279`) | Now | Row |
|---|---|---|---|
| 1 | a target after `CoreCompile` that rewrites the assembly (`cA2-postcompile`) | declines: a target outside the SDK | `what_could_change_the_build_declines` |
| 2 | a target added to `BuildDependsOn` (`cG-builddependson`) | declines: a target and a `DependsOn` property outside the SDK | the same |
| 3 | a stale restore (`cD-stale`) | answered right: `ask` restores first, as `dotnet build` does | `a_stale_restore_is_restored_first` |
| 4 | `Csc` from `RoslynTasksAssembly` with a `UsingTask` (`cB-usingtask`) | declines: a task outside the SDK | `what_could_change_the_build_declines` |
| 4 | the same by properties alone | where the real build succeeds, our compiler is the one its log ran; where it fails, we decline | `a_compiler_swapped_by_a_property_is_the_build_s` |
| 5 | a failing `PostBuildEvent` (`cJ-postbuild`) | declines | `what_could_change_the_build_declines` |
| 5 | `RollForward` `Sideways` (`cJ2-rollforward`) | declines: not a library | the same |
| 6 | `/doc:` with a comma (`cC-comma`) | answered right: a `/doc:` or `/pdb:` path is taken whole; only `/errorlog:` has a `,version=` suffix | `an_output_path_with_a_comma_stays_in_our_directory` |
| 7 | two asks with different globals (`cK-interleave`) | `ask` records the generated files under `obj/` that the compiler reads; `compile` declines if one changed, checking before and after the compiler runs. The latest ask's step still compiles | `a_step_whose_generated_inputs_changed_declines` |

## The decline rule, and what it costs

`ask` declines if a file outside the SDK defines any of these:
- a target;
- a task (`UsingTask`);
- a property whose name ends in `DependsOn`;
- a non-empty `PreBuildEvent` or `PostBuildEvent`.

Names are matched ignoring case, as MSBuild does. "The SDK" means the
install (two levels above `MSBuildBinPath`, so its workload manifests count
too) and `NetCoreTargetingPackRoot`.

`ask` reads these from MSBuild's preprocessed project (`-pp`), which marks
each imported file's start with a comment holding its full path. It checks
twice:
- before the restore, evaluated as the restore evaluates it
  (`ExcludeRestorePackageImports=true`), so a stale restore's package files
  don't count, and the project's own targets can't run during the restore;
- after the restore, with the packages' files.

So nothing of the project's or a package's runs during our query.

**What it costs.** I measured by script on the corpus's 25 projects (24 F#,
1 C#) and this repository's 21 C# and F# projects under `tools/` and
`crates/generator/`, counting what the rule finds. Every corpus restore
failed offline, so packages' files weren't seen there. The cost on
restored projects is higher.

| Set | Libraries | Libraries declined | Why |
|---|---|---|---|
| the corpus | 10 | 4 | three `analyzers` projects that import `Sdk.props`/`Sdk.targets` from a package (their own SDK); `WoofWare.LiangHyphenation`, which defines its own target and task |
| this repository | 14 | 1 | `WoofWare.Doggerel.csproj` defines a target |

Every program declines anyway, by the library rule. Among programs, the
packages most often seen were `Microsoft.CodeAnalysis.Analyzers`,
`Microsoft.Build.Locator` and `Microsoft.CodeCoverage`, each defining
targets. A library that references one of them would decline too.

I chose the rule because being right instead would mean running the
project's own steps, and we can't run those without writing into the
user's tree.

## Which compiler is run, and why it is the build's

`ask` reads MSBuild's own detailed log, written into the caller's scratch
directory:
- **The `Csc` task:** exactly one `Using "Csc" task from assembly
  "<path>"`, and the assembly must be Roslyn's
  `Microsoft.Build.Tasks.CodeAnalysis.dll`.
- **Its command line:** it must run the compiler beside that assembly: the
  launcher `bincore/csc` on SDK 10, or `dotnet exec bincore/csc.dll` on
  SDK 8. We run that `bincore/csc.dll` with `dotnet exec`.
- **Where it is:** the compiler must be inside the SDK. A compiler the
  project or a package placed could be anything: the search ran a script in
  place of the launcher, reached by properties alone.
- **Its environment:** the variables the task passes the compiler, which
  the log lists (`CscEnvironment`, `DOTNET_ROOT`), in order. A line we can't
  read as `NAME=value` declines, and so does a `CscEnvironment` holding a
  line break.

Anything else declines (`UnknownCompiler`):
- a task factory, or another task assembly;
- `CscToolPath` or `CscToolExe`;
- two `Csc` tasks, or no command line;
- a log in another language.

**A toolset package (`Microsoft.Net.Compilers.Toolset`) declines,** since
its compiler is outside the SDK. It has no row: the offline NuGet sources
don't hold it (NU1101).

**The log must be in English, and we can't force it.** I tried
`DOTNET_CLI_UI_LANGUAGE=en`. It reached the compiler's arguments as
`/preferreduilang`, so they were no longer the real build's, and I took it
out. On a machine in another language, `ask` declines.

## Every compiler option, sorted

`OPTIONS` lists every option of `csc -help` on SDK 10 and SDK 8, which I
compared by script. The exceptions:
- `help` and `version` are left off, so they decline (they print and exit);
- `analyzerconfig` and `features` are listed though the help omits them.

Any option not listed declines.

| Kind | Options | What `rewrite` does |
|---|---|---|
| the output | `out` | sent to our directory |
| other outputs | `doc`, `pdb`, `errorlog` | sent to a directory of ours for each option, so two outputs never share a path |
| outputs nothing reads | `refout`, `generatedfilesout` | left out |
| inputs | `reference`/`r` (or the caller's substitute), `recurse`, `addmodule`, `link`, `analyzer`, `additionalfile`, `analyzerconfig`, `embed`, `win32res`, `win32icon`, `win32manifest`, `resource`, `linkresource`, `sourcelink`, `ruleset`, `keyfile`, `keycontainer`, `sdkpath`, `lib`, `appconfig` | kept as given |
| neither | everything else on the list | kept as given |

`ask` declines if an output's own directory doesn't exist (taking `..` as
the compiler does): the real compiler couldn't write it (CS0016), while
ours writes elsewhere.

**What asking and compiling write** is pinned in
`asking_and_compiling_write_only_these_files`:
- **`compile`** writes only `borzoi-out/writes/Lib.dll` and `Lib.pdb`, and
  empty directories for the other outputs.
- **`ask`** writes the build's own files from before the compiler, under
  `obj/`: generated assembly info, the editorconfig, two caches, and
  `sourcelink.json` in a git repository. It also creates directories that
  the real build creates too: `bin/Debug/net10.0`, and
  `obj/Debug/net10.0/ref` and `refint`. These are compiler inputs that any
  build writes, so asking can't avoid them. MSBuild's log and the
  preprocessed projects go to the caller's scratch directory.

**`/refonly` is not used,** as you said. With it, a project whose method
body has a type error (CS0029) compiles with exit 0, where the real build
fails. As a mutation, `/refonly` failed 8 of the then 12 rows.
`/skipanalyzers` is out for the same reason.

**A response file declines** (`@file`).

## The review's programs, as rows

Every row here is held to a real build.

| Matter | Row |
|---|---|
| source generators | `a_library_s_arguments_and_types_are_the_real_build_s` (the JSON context), `two_generators_of_one_identity` |
| additional files | `a_generator_s_additional_file_changing_between_compiles` (four rounds) |
| analysers raised to errors | `a_step_declines_where_it_cannot_answer` (CA1822) |
| `.editorconfig` severities | the same (CS0168) |
| response files | the same (a decline) |
| `/codepage:` | `a_code_page` |
| relative paths | `a_reference_by_a_relative_hint_path`, and every row's sources |
| environment | `the_compiler_gets_the_build_s_environment` |
| full type identities | every row |

## The comparison

`hold_to_the_real_build` compares three things:
- the arguments, whole;
- the type identities: namespace, name, arity, and the chain of types each
  is nested in;
- every `Entity`, whole.

`borzoi-assembly` must report no skipped type and no skipped member, at any
depth.

## Only when the host turns it on

`ask` and `compile` need a `Permit`. `SemanticState::csharp_compiler_permit`
gives one only while C# project references are on, and the server never
turns them on. Nothing in the server calls either function.

## Time limits

Every MSBuild and compiler call has a 10-minute limit, through the new
`BoundedCommand::kill_tree` in `borzoi-spawn`. The child runs in a process
group of its own, which is killed (SIGKILL) on time-out and as soon as the
child exits. A process that calls `setsid` leaves the group and escapes it.
No project code runs during our calls now, but packages' tasks run in the
query and the compiler's generators run in the compile.

Tests: `kill_tree_kills_what_the_child_left_behind` and
`kill_tree_kills_the_whole_tree_on_a_time_out`. Each fails with the group
kill removed. On macOS and Windows, `kill_tree` does nothing.

## `ArgumentsService.cs`

There is nothing to delete. It isn't on `main` or on `98c9d0c`.

## Searching for wrong answers

One subagent, given the code and the issue but not my reasoning, searched
my then-head. It ran the real `ask` and `compile` through a scratch harness
on fixtures of its own, against real `dotnet build`s.

**It broke four things on `611eedf`** (before your seven cases were
handled), all handled by the commit since: a `BuildDependsOn` set after
`Sdk.targets`, a weaving target, a wrapped compiler through `UsingTask`,
and a stale restore.

**It broke six on `aaa688f`.** Each is now fixed or declines, with a row:

| Found | Now | Row |
|---|---|---|
| `CscEnvironment` reaching a generator: wrong types | the compiler gets the task's environment | `the_compiler_gets_the_build_s_environment` |
| a script in place of `bincore/csc`, reached by `RoslynTargetsPath`/`RoslynTasksAssembly` alone: wrong types | declines: the compiler is outside the SDK | `a_compiler_outside_the_sdk_declines` |
| an `ErrorLog` in a missing directory: the real build fails (CS0016), ours didn't; and the log, named `Lib.dll`, shared our assembly's path | declines; each output has its own directory | `an_output_whose_directory_is_missing_declines`, `outputs_with_one_file_name_stay_apart` |
| a lower-case `<postbuildevent>` | names are matched ignoring case | `what_could_change_the_build_declines`, `what_changes_the_build_is_found_in_any_case` |
| a missing `CopyToOutputDirectory` file: the real build fails (MSB3030) | declines | `what_could_change_the_build_declines` |
| a `PreBuildEvent` ran during `ask`, wrote into `bin/` and left a `setsid` process | declines before anything of the project's runs | the same (no file written) |

It also pointed out that the writes test missed the directories `ask`
creates; they are pinned now.

**It found no break in:** other spellings of `/out:`, the redirection of
`/doc:` and `/errorlog:`, or which file the `-pp` reading blamed.

**It didn't try:** `PathMap` or deterministic settings, response files
reached indirectly, SDK 8, or the compiler server. I haven't searched these
either.

## Mutations

Each was undone afterwards, and `cmp` confirmed it.

| Mutation | Caught by |
|---|---|
| `/refout` kept as an input | `asking_and_compiling_write_only_these_files` |
| `/refonly` added | 8 of the then 12 rows |
| the check that the command line runs the compiler beside the task, removed | `a_compiler_we_cannot_place_declines` |
| a message line about a file taken for the command line | `the_compiler_is_the_one_beside_roslyn_s_task` |
| the process-group kill removed | both `kill_tree` tests |
| the outside-the-SDK rule turned off | `what_could_change_the_build_declines` |
| the library rule turned off | the same |
| the restore before the query removed | `a_stale_restore_is_restored_first` |
| `/doc:` split at a comma again | `an_output_path_with_a_comma_stays_in_our_directory` |
| both generated-input checks removed | `a_step_whose_generated_inputs_changed_declines` |
| only the check before the compiler runs removed | **nothing**: the check after it still declines |
| the task's environment not passed | `the_compiler_gets_the_build_s_environment` |
| the inside-the-SDK check removed | `a_compiler_outside_the_sdk_declines` |
| names matched with case | `what_could_change_the_build_declines` |
| the output-directory check removed | `an_output_whose_directory_is_missing_declines` |
| the missing-copy check removed | `what_could_change_the_build_declines` |
| the check before the restore removed | at first **nothing**; I added a target hooked on the restore to the declines row, which then caught it |
| the check before the restore made with packages' files | `a_stale_restore_is_restored_first` |
| each output in our one directory again | `outputs_with_one_file_name_stay_apart`, `only_the_outputs_and_the_substituted_references_change` |

## Commands and results

These ran through `nix develop --command`, with
`CARGO_TARGET_DIR=/home/user/borzoi-s2/target`. Tests ran under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| hang probes: an inline `Csc`, a `UsingTask` of the SDK's task, a `TaskHostFactory` | each finished in about 1 s. You said the hang was a permission prompt, so I stopped there |
| `csc -help` on SDK 10 and SDK 8, compared with `OPTIONS` | as above |
| `/refonly` on a body type error | exit 0 with it; exit 1 (CS0029) without |
| a toolset-package probe | **failed**: NU1101, offline |
| the rule measured on 46 projects, twice | as above; the same both times |
| rows, first run | **12 failed**: `DOTNET_CLI_UI_LANGUAGE` (above) |
| rows, second | **2 failed**: SDK 8's `dotnet exec` form, which I then handled |
| rows, after the decline rule | **15 of 16 failed**: my `-pp` reading took a comment heading for a file name. It now accepts only a full path |
| rows, after that | **1 failed**: my first toolset row assumed a swap by `RoslynTasksAssembly` alone takes effect. The SDK sets it again, or, with `RoslynCompilerType=Package`, expects the package. The row now holds us to the real build either way |
| rows, after the search's fixes | **5 failed**, each mine: a stale package's targets seen before the restore (now evaluated as the restore does), `..` in an output path (now lexical), the test's copy of Roslyn, an analyser rule in the test's generator, and a wrong pin |
| rows, then | 19 passed |
| `cargo fmt --all -- --check` | passed |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | passed |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` (and `-p borzoi-spawn`) | the first run **failed** (a public doc linked a private function); fixed, then passed |
| `cargo test -p borzoi-spawn` | passed (30 + 15 + 3) |
| `cargo test -p borzoi --lib` | 1270 passed |
| `cargo test -p borzoi --test all` | 842 passed, 29 ignored |

## Not checked

- The workspace-wide `cargo test`, the corpus sweeps and
  `tools/ci/project-corpus-gate.sh`. The change touches only `borzoi`
  (unused by the server) and `borzoi-spawn`.
- macOS and Windows.
- A toolset package, and a machine whose language isn't English.
- The cost in time: `ask` now makes four MSBuild calls (evaluate, two
  preprocesses, restore) and the query.
- SDK steps after the compiler other than those listed (above).

## For the reviewer

- `outside_the_sdk` reads MSBuild's `-pp` comments. That format is
  MSBuild's, not a documented interface.
- The restore runs as `-t:Restore` with `ExcludeRestorePackageImports` and
  `MSBuildIsRestoring` set, which is my reading of what `-restore` does. The
  stale-restore row agrees with the real build.
- Every program and many libraries decline. Whether that is acceptable is
  your call.
