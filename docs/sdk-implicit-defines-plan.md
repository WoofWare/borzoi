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
diagnosed and resolved. Stage 2 corrected `DEBUG`, and stage 3 `TRACE`. The
framework names are still missing. In the project corpus the only symbol any source file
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
| `NULLABLE` | the `Fsc` task, when `$(Nullable)` is exactly `enable` (its match is case-sensitive) and `CoreCompile` passes it: SDKs 10 and 11 do, **SDK 8 does not** | the task |
| anything | `$(OtherFlags)`, which the task passes on | the task |

The text of the define targets is the same in SDKs 10.0.112, 10.0.401 and
11.0.100-rc.1. SDK 9 is not in the devshell and has not been read.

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
- **`TRACE`**: the evaluator never took an absent `$(DefineConstants)` for a
  fact (`undefined_read_is_exact_but_for_opacity`,
  `crates/msbuild/src/evaluator.rs`), so the `<Choose>` stayed undecided and
  neither branch was written. Stage 3 takes it for one.

With both gone, the evaluated value is MSBuild's, `TRACE;MINE;DEBUG`.

Behind them lie two traps, and a defect of its own:

- A project that sets `DisableDiagnosticTracing` would then get a certain
  `TRACE` that fsc is not handed. Stage 3 declines it.
- The verdict stayed `Certain` when a write in the SDK's own files was
  refused, so an SDK write the evaluator could not read was a wrong answer, not
  a decline. Stages 2b and 3 decline it.
- `define_constants_from_escaped` trimmed each symbol after decoding it. For
  `%20MINE%20` fsc is handed ` MINE`, which is not the `MINE` we published.
  Stage 3 keeps the leading space.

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
- It declines a target platform (`net8.0-windows`), an input the walk does not
  trust, and a list that `_DisableDiagnosticTracing` would expand as a wildcard.
- It declines where a target outside the SDK may change the result: one that
  writes an input or an output of the define targets or the task, or replaces
  one of those targets. `ParsedProject::foreign_definitions` records what is
  needed.

**A decline costs only the files that ask.** Where the model declines, a file
whose `#if`s read none of the undecided names is still answered for. Otherwise
every `net8.0-windows` project would go from a partly wrong list to no
cross-file answers at all.

## Oracles

- `fsc_defines_grid` (`crates/msbuild/tests/all/`) really builds a closed table
  of projects on SDK 10 and SDK 8, and pins each one's outcome: exact, declined,
  or wrong with the symbols concerned.
- `served_compilation_diff` (`crates/corpus-diff`) compares what the LSP serves
  with a real build, over three fixtures.
- `define_list_generative_diff` (`crates/msbuild/tests/all/`) holds the
  evaluated list of generated projects to MSBuild's, over the real SDK.
- `fsproj_msbuild_corpus_diff` compares evaluated lists on the pinned corpus,
  exactly, and records each project's outcome.

They read what a build does through `msbuild_oracle::fsc_args` or MSBuild
itself. An in-process imitation of the build (#288) was tried and closed: every
review found another way it differed from a real one.

## Stages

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
     writes undoubted. This is the first change after
     which `#if DEBUG` is read correctly in an ordinary project.
3. **The evaluated list is MSBuild's** (done). An absent `$(DefineConstants)`
   is a fact where any other name's absence is, so 2a's rule is gone and
   functions of the list are exact. `DisableDiagnosticTracing` declines.
4. **What the `Fsc` task adds** (done). `NULLABLE` is modelled, where the
   `CoreCompile` the project runs passes `Nullable`, which is read off that
   target's text. An `OtherFlags` that could define a symbol declines. So does a
   `CoreCompile` or `Fsc` defined outside the SDK, and a target outside it that
   writes one of the task's inputs.
5. **What the targets add.** The model above. No line of the grid is `wrong`
   any more, and the test asserts that from then on. A generated sweep of
   combinations joins the table under the same assertion. The cost of the
   declines is measured on the project corpus.
6. **End to end.** A restored project's `#if DEBUG` and `#if NET8_0_OR_GREATER`
   are read from the branch fsc compiles, by the single-file path and by the
   fold, and for each served framework of a multi-targeted project. The
   corpus projects' served defines are compared with a real build's.
   #1250 closes.

## Out of scope

- **`Configuration=Debug`.** The LSP evaluates under that global, as a guess at
  the build a user means. It outranks a `Configuration` the project writes.
- **Target platforms**, which decline. Modelling them is a later decision, for
  which stage 5's measurement is the input.
- **SDKs whose define targets have not been graded**, which decline.
