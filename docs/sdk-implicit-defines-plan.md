# SDK implicit defines: the `#if` symbols fsc receives

Tracking issue: #1250. Each stage is one pull request on `main`, making one
claim.

## The defect

The LSP parses a project's files under `{COMPILED}` and the evaluated
`$(DefineConstants)`. The .NET SDK's build hands fsc more than that. For a
plain net8.0 project with
`<DefineConstants>$(DefineConstants);MINE</DefineConstants>`, on SDK 10.0.401,
before the stages below:

| | symbols |
|---|---|
| our verdict | `Certain(["MINE"])` |
| MSBuild's evaluation | `TRACE;MINE;DEBUG` |
| what fsc is handed | those, then `NET`, `NET8_0`, `NETCOREAPP`, `NET5_0_OR_GREATER` to `NET8_0_OR_GREATER`, and `NETCOREAPP1_0_OR_GREATER` to `NETCOREAPP3_1_OR_GREATER` |

So `#if DEBUG` and `#if NET8_0_OR_GREATER` were read as false in every SDK
project, and the list was published as certain. The wrong branch was parsed,
diagnosed and resolved. Stage 2 corrected `DEBUG`, and stage 5 the framework
names. `TRACE` is still missing. In the project corpus the only symbol any source file
reads is `DEBUG`, in 10 files.

The answer is to model the symbols. Withholding answers from the files that
read them was considered as an interim step, and the maintainer declined it
(2026-12-23).

## Where the symbols come from

| symbols | written by | when |
|---|---|---|
| `TRACE` | `FSharp/Microsoft.FSharp.NetSdk.props`, in a `<Choose>` on `'$(DefineConstants)' == ''` | evaluation, before the project |
| `DEBUG`, `RELEASE`, any `$(Configuration)` | `Microsoft.NET.Sdk.FSharpTargetsShim.targets`: `$(Configuration.ToUpperInvariant())` with `-` and `.` replaced by `_`, unless `DisableImplicitConfigurationDefines` | evaluation, after the project |
| `NET`, `NET8_0`, `NETCOREAPP`, `NETSTANDARD2_0`, … | SDK 10 and 11: the target `GenerateTargetFrameworkDefineConstants`. **SDK 8: `Microsoft.NET.Sdk.FSharp.targets`** | targets on SDK 10 and 11; **evaluation on SDK 8** |
| the `_OR_GREATER` names, platform names | targets of `Microsoft.NET.Sdk.BeforeCommon.targets`, gathered by `AddImplicitDefineConstants` unless `DisableImplicitFrameworkDefines` | targets |
| the removal of `TRACE` | `_DisableDiagnosticTracing`, under `DisableDiagnosticTracing` | targets |
| `NULLABLE` | the `Fsc` task, when `$(Nullable)` is exactly `enable` (its match is case-sensitive) | the task |
| anything | `$(OtherFlags)`, which the task passes on | the task |

The text of the define targets is the same in SDKs 10.0.112, 10.0.401 and
11.0.100-rc.1, and the same in 8.0.131 and 8.0.425. SDK 9.0.321's is a third:
SDK 8's targets, run after `PrepareForBuild` as SDK 10's are. It writes the plain
names at evaluation, as SDK 8 does.

`_DisableDiagnosticTracing` puts the list through an item include and an item
`Remove`. So it removes `TRACE` in any case, and a wildcard in the list becomes
the names of the files it matches. The platform `_OR_GREATER` names are
upper-cased with `ToUpper()`, so in the build machine's culture.

## Why the evaluation lacks `TRACE` and `DEBUG`

The walk enters the whole SDK chain and decides every import and gate in it.
Two things stopped it, found by turning each off alone:

- **`DEBUG`**: the evaluator implemented neither `ToUpperInvariant` nor
  `Replace` (`eval_string_member`, `crates/msbuild/src/properties/expr.rs`).
  Stage 2b implements both.
- **`TRACE`**: the evaluator never takes an absent `$(DefineConstants)` for a
  fact (`undefined_read_is_exact_but_for_opacity`,
  `crates/msbuild/src/evaluator.rs`), so the `<Choose>` stays undecided and
  neither branch is written.

With both gone, the evaluated value is MSBuild's, `TRACE;MINE;DEBUG`.

Behind them lie two traps, and a defect of its own:

- A project that sets `DisableDiagnosticTracing` then gets a certain `TRACE`
  that fsc is not handed.
- The verdict stayed `Certain` when a write in the SDK's own files was
  refused, so an SDK write the evaluator could not read was a wrong answer, not
  a decline. Stage 2b declines it, `TRACE`'s `<Choose>` aside.
- `define_constants_from_escaped` trims each symbol after decoding it. For
  `%20MINE%20` fsc is handed ` MINE`, which is not the `MINE` we publish.

## Design

**`define_constants()` is what fsc is handed, or it declines.** It is the
evaluated list, then what the targets and the `Fsc` task do to it. Every
reader already takes the one verdict formed in `workspace::served_evaluation`:
the single-file path (`Workspace::file_symbols_for_project`) and the project
fold (`semantic::ParseInputs::of`).

**The targets are modelled as a pure function** over evaluated inputs, in a
closed domain:

- It answers only where the text of the SDK's define targets is one it has been
  graded on. That is keyed by the text, not the SDK's version, so an SDK that
  ships the same targets needs no change.
- It declines a target platform (`net8.0-windows`) and an input the walk does not
  trust. A project that sets `DisableDiagnosticTracing` is declined outright.
- It declines where a target outside the SDK may change the result: one that
  writes an input or an output of the define targets or the task, replaces
  one of those targets, or runs the compiler's task itself. `ParsedProject::foreign_definitions` records what is
  needed.
- It answers from SDK 10 on. SDK 8 and 9 add the symbols by other texts and, SDK 8,
  at another point of the build; there it says only that they add to the list.
- It takes the SDK's own running order as given, and declines a project that could
  change it. A target that compiles before the SDK adds the names hands fsc none
  of them, and one of the SDK's targets run sooner than the SDK runs it may change
  what they are. So a target from outside the SDK that may start by then may run
  only others from outside it, and the lists the SDK reads its early targets from
  may only be extended, with such targets. `evaluator::target_order` has the rule.
  It does not interpret what a project's or a package's targets say: a list of
  targets there is literal names, or declines.
- The project's own files are held to a closed list of what they may do to the order
  of the build (`evaluator::own_files`), and anything else in one declines, naming the
  file. They may not extend one of the SDK's lists of targets, name `InitialTargets`,
  replace a target that leads to the define targets, or import the SDK's files
  otherwise than its `Sdk.props` and `Sdk.targets` once each. A target of theirs that
  may start early may only set properties and items, print messages, and depend on
  others from outside the SDK. A package's files, in a folder NuGet's restore names,
  are held to `evaluator::target_order` alone: `Nerdbank.GitVersioning` and
  `Microsoft.NET.Test.Sdk` do more than the list allows. The maintainer chose this
  split (2026-12-25), after reviews kept finding arrangements that a rule had not
  thought of. A package could still hold one.
- It declines a project that sets `TargetFrameworks` and no `TargetFramework`, for
  every symbol, `DEBUG` too. MSBuild builds one for each framework from another build
  (the outer one), which has targets and documents of its own and may start another
  than the SDK's: with other targets (`InnerTargets`), more global properties, or
  other frameworks. The LSP knows which evaluation it serves, so it declines for one
  of the inner builds (`workspace::served_defines`), not the evaluator. The evaluator
  declines for the outer build itself, which meets none of the SDK's define targets:
  a `TargetFramework` written after the SDK chose that build would otherwise have the
  LSP serve it. `framework_choice_diff` holds the two to real builds over every place
  to write each property. The maintainer chose to land projects of one framework first
  (2026-12-26), after three reviews of a check of the outer build each found a wrong
  answer. Stage 5c takes it up.
- It declines where MSBuild's command line would add the switches of a file to the
  build (a `Directory.Build.rsp` in the project's directory or above it, or a
  `MSBuild.rsp` beside the project or MSBuild), whatever the file holds: it may set
  a global property or name another target. The maintainer chose this over leaving
  such projects out of the claim (2026-12-25). `auto_response_file_diff` holds the
  search to `dotnet msbuild`. What a person types on a command line is not known.
  A build of a solution looks beside the solution instead, so a `MSBuild.rsp` in any
  directory above the project declines too. One beside a solution elsewhere goes
  unnoticed.
- It is of a plain `dotnet build`, which builds the target `Build`.
- It is of the project as last restored. A package adds symbols through files that a
  restore writes, and an evaluation has those of the last restore, as the assemblies
  the LSP resolves against are. A build restores first, and evaluates after. So the
  evaluation is the build's where that restore has nothing to do, which NuGet decides
  for each project it covers by a hash of what it would restore and by the files of the
  last one. That the hash is the same is taken as given: where the project's packages
  have changed since, a build may have other symbols. The LSP (`borzoi::restore_record`)
  holds the project, and each whose assemblies it takes, to all the rest of NuGet's
  rule, by what NuGet itself recorded; otherwise no symbol is known.
  The maintainer chose this (2026-12-26). Comparing what the project references with
  what the restore recorded was tried first: whether a restore is out of date is a
  question of what a new one would do, which conditions, targets and other projects
  decide, and one review found seven answers it got wrong. A decline where any file
  read is newer than the restore was measured: it lost 69 up-to-date projects of 216,
  and a restore with nothing to do touches no file, so would not bring them back. Of
  the 1,189 packages in the cache of the machine this was measured on, one sets a
  symbol. `restore_record_diff` (`crates/corpus-diff`) holds what the LSP serves to a
  build of the project as it was at its last restore, whatever it says of packages now.
  It also deletes each file of a restore by itself, and there the LSP is to answer just
  where the restore of a build does nothing.
- **Not claimed:** the symbols that another command compiles with: a rebuild
  (`--no-incremental`), `publish`, `pack`, `test`, or a target named with `-t`. Each
  starts targets of the SDK's before those that a build does: a rebuild cleans first.
  An ordinary project compiles with the same symbols under each of the first four (one
  was built by each, 2026-12-26). One that has its own targets start there may not. The
  maintainer chose this (2026-12-26), after a review of a rule for all of them found
  three arrangements it had missed, each right for a plain build.
- **Not claimed:** what another project does that a target outside the SDK builds,
  with an `MSBuild` task of its own, before the symbols are added. The answer can
  be wrong only if that other project then builds this one again, and so compiles
  it too soon. The maintainer accepted this gap (2026-12-24).
  `Nerdbank.GitVersioning` builds a project of its own there (which does not build
  this one), so declining this would decline every project that uses that package.
- **Not claimed:** a build of this same project under other global properties,
  which a target of its own may start with an `MSBuild` task. The answer is for the
  project under the globals it is served for. MSBuild takes the other build for a
  project of its own, which may compile before the symbols are added and is handed
  a list of its own. The maintainer accepted this gap (2026-12-25). A target that
  builds this project again under the *same* globals is covered: it declines where
  it may start one of the SDK's targets too soon.
- **Not claimed:** a build, or a run of the compiler, started by a task other than
  MSBuild's own (`Exec` of a `dotnet build` or of fsc, or a package's task that does
  either). What a task's code does is not seen.
- **Not claimed:** the symbols of a project whose packages, or those of a project it
  references, have changed since its last restore. That is so too where the last restore
  was another command's, for which the project has other packages: one that references a
  package under `-c Release` alone, after a `dotnet build -c Release`.
- **Not claimed:** the symbols of a project whose own restore does more than NuGet's
  left to itself. The answer takes it that a restore with nothing to do changes nothing.
  A project may have every build restore again, whatever is there (`RestoreForce`,
  `RestoreForceEvaluate`, `RestoreNoCache` or `RestoreNoHttpCache`, written in a document
  or by a target): that may put back a file that NuGet does not otherwise miss, or find a
  newer package. Or it may run steps of its own then, from documents that a build does
  not import (under `$(MSBuildIsRestoring)`), and write a file that the build reads. The
  maintainer chose this (2026-12-27) over declining each, since there is no end to the
  ways.
- **Not claimed:** the symbols of a project that looks for itself whether a file is there
  that the restore of another writes, one it references without taking its assembly
  (`ReferenceOutputAssembly="false"`). A build restores that one too, but the record of
  this project's restore does not name it, so nothing sees that its files are gone.
- **Not claimed:** the symbols of a project where a file that a restore wrote has been
  edited or damaged since. NuGet reads some of them more strictly than the LSP does.
- **Not claimed:** in general, the symbols of a project that sets out to interfere with
  its own build. A review finding that needs one is written here, and does not hold up a
  change; one that an ordinary project could meet does (the maintainer's choice,
  2026-12-27).
- **Not claimed:** a property whose *name* the build works out, as
  `Nerdbank.GitVersioning` sets its own (`PropertyName="%(X.Identity)"`). A
  package that set `DefineConstants` that way could make the answer wrong. The
  maintainer accepted this gap (2026-12-24): declining it would decline every
  project that uses that package.

**A decline costs only the files that ask.** Where the model declines, a file
whose `#if`s read none of the undecided names is still answered for, and so is
the project if none of its files reads one. Otherwise
every `net8.0-windows` project would go from a partly wrong list to no
cross-file answers at all.

The define targets only add to the list, so where all that is unknown is what
they add, each symbol of the evaluated list is still decided.

## Oracles

- `fsc_defines_grid` (`crates/msbuild/tests/all/`) really builds a closed table
  of projects on SDK 10 and SDK 8, and pins each one's outcome: exact, declined,
  or wrong with the symbols concerned.
- `served_compilation_diff` (`crates/corpus-diff`) compares what the LSP serves
  with a real build, over three fixtures.
- `fsproj_msbuild_corpus_diff` compares evaluated lists on the pinned corpus.
  It lets MSBuild's list hold extra SDK symbols
  (`sdk_injected_define_constants_extra`), so it cannot see this defect.

- `framework_defines_diff` (`crates/msbuild/tests/all/`) runs the define targets
  of each installed SDK but SDK 11, whose text is SDK 10's, on generated projects,
  and holds what we add to it.
- `auto_response_file_diff` holds which file of switches a build reads to
  `dotnet msbuild`.
- `sdk_running_order` holds each installed SDK's text, from SDK 10 on, to the order
  `evaluator::target_order` takes as given: none of the targets that may start
  before the names are added compiles, builds a project or writes what they are
  worked out from.
- `restore_record_diff` and `framework_choice_diff` (`crates/corpus-diff`) hold what
  the LSP serves to real builds: the one over every pair of a last restore and what the
  project says of packages now, the other over every place to write the framework.
- `target_order_diff` holds `evaluator::target_order` to the symbols real builds
  hand `CoreCompile`, where a project has a target of its own. It generates what
  runs that target, how it runs another, how it names the other, which target of
  the SDK's that is, and the XML of it all.

They read what a build does through `msbuild_oracle::fsc_args` or MSBuild
itself. An in-process imitation of the build (#288) was tried and closed: every
review found another way it differed from a real one.

## Stages

They land in the order 1, 2, 5, 3, 4, 6. Stage 3 makes certain some lists that
stage 2 declines, so before stage 5 it would turn those declines into lists that
lack the framework's names (agreed 2026-12-24).

1. **The grid** (done). `fsc_defines_grid` lands with today's answers pinned. Tests
   only.
2. **`DEBUG`** (done), in two parts, as an independent design review of a first
   attempt advised (2026-12-23). What the walk holds until stage 3 is MSBuild's
   list without the SDK's symbols, and only joining whole `;`-separated
   fragments keeps it so.
   - **2a. A list that reads itself.** It is certain only where each read of
     `$(DefineConstants)` is a whole fragment of the new list. Text beside the
     reference, and a function of the list, decline.
     `define_list_generative_diff` holds generated writes on each side of the
     SDK's own to MSBuild.
   - **2b. `ToUpperInvariant` and `Replace`.** The evaluator implements the two
     methods, held to MSBuild by `property_expr_diff`. A `<PropertyGroup>`
     write of the list in the SDK's files whose gate or value is doubted makes
     the list uncertain. `fsc_defines_grid` shows that ordinary projects on
     SDK 8 and SDK 10, and a multi-targeted one's inner builds, reach those
     writes undoubted. `DisableDiagnosticTracing` declines, since the symbol it
     takes out may be the configuration's. This is the first change after
     which `#if DEBUG` is read correctly in an ordinary project.
3. **The evaluated list is MSBuild's.** An absent `$(DefineConstants)` is a
   fact where any other name's absence is, so 2a's rule goes, functions of the
   list are exact, and the generated sweep asserts equality.
   A symbol's escaped whitespace is kept
   as fsc is handed it, or declines. `sdk_injected_define_constants_extra`
   stops accepting `DEBUG` and `TRACE`.
4. **What the `Fsc` task adds.** `NULLABLE` is modelled. An `OtherFlags` that
   could define a symbol declines. No line of the grid is `wrong` any more, and
   the test asserts that from then on.
5. **What the targets add**, in three parts.
   - **5a. A decline costs only the files that ask** (done).
   - **5b. The model above** (done): `evaluator::framework_defines`, held to the
     targets' own work by `framework_defines_diff`, and to real builds by
     `fsc_defines_grid` and `target_order_diff`. An independent design review
     narrowed it to SDK 10 and later, in the SDK's own running order (2026-12-24).
   - **5c. Projects of several frameworks.** The symbols are known where the outer
     build is the SDK's ordinary one, held to real builds of such projects. Known to
     need a decline: `$(InnerTargets)` other than `Build`; one of the targets by which
     the SDK starts each build, or an item they build, that the project replaces or
     adds to; a value of `TargetFrameworks` that the outer evaluation does not vouch
     for; and a target from outside the SDK that may start one of the SDK's before
     each is built.
6. **End to end.** A restored project's `#if DEBUG` and `#if NET8_0_OR_GREATER`
   are read from the branch fsc compiles, by the single-file path and by the
   fold, and for each served framework of a multi-targeted project. The
   corpus projects' served defines are compared with a real build's.
   #1250 closes.

## Out of scope

- **`Configuration=Debug`.** The LSP evaluates under that global, as a guess at
  the build a user means. It outranks a `Configuration` the project writes.
- **SDK 8 and 9.** The evaluated list is kept, and the names their targets add
  are left undecided ([#2036](https://github.com/WoofWare/borzoi/issues/2036)).
- **A project that rearranges the SDK's own targets**, which declines
  ([#2037](https://github.com/WoofWare/borzoi/issues/2037)), and one with a
  package that spells a target's hook with a property, as SourceLink's does
  ([#2038](https://github.com/WoofWare/borzoi/issues/2038)).
- **Target platforms**, which decline. Modelling them is a later decision, for
  which stage 5's measurement is the input.
- **SDKs whose define targets have not been graded**, which decline. A new text
  is added to `evaluator/define_targets/` with its grading.
