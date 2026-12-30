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
diagnosed and resolved. Stage 2 corrected `DEBUG`, and stage 3 leaves `TRACE`
and the framework names open. In the project corpus the only symbol any source file
reads is `DEBUG`, in 10 files.

The answer is to know which names are open, and to answer for the files that
ask about others. The maintainer chose this on 2026-12-30 over working the names
out. A model of the SDK's targets had been written and reviewed by then (#2285):
3,300 lines for the framework names alone, with three stages to follow. In a
census of 324 restored projects, 34 ask an `#if` anything beyond `COMPILED`,
nearly all of them about `DEBUG`, and two about a framework.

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

**`define_constants()` is the evaluated list, or it declines, and
`build_added_symbols()` says which names the list leaves open.** Every reader
takes the one verdict formed in `workspace::served_evaluation`: the single-file
path (`Workspace::file_symbols_for_project`) and the project fold
(`semantic::ParseInputs::of`).

**The names that a build adds have a closed form.** The SDK's targets write the
target framework's identifier (`NET`, `NETCOREAPP`, `NETSTANDARD`), with or
without a version, the target platform's likewise (`WINDOWS10_0_19041_0`), names
that end in `_OR_GREATER`, and `CSWINRT3_0`. The `Fsc` task writes `NULLABLE`.
With `TRACE`, whose write the walk leaves undecided, that is all. An identifier
that the walk does not know, or that is not plain letters and digits, may give any
name. So may a document outside the SDK that spells out a write to
`BackwardsCompatFrameworkDefine` or `_ImplicitDefineConstant`, which the SDK's
targets join to the list, and an `OtherFlags` with a switch that defines a symbol or
reads a file of switches. A target outside the SDK that writes the list itself, as
Polyfill's does, or `DisableDiagnosticTracing`, makes the list uncertain, and so
does a `CoreCompile` of the project's own.
`ForeignDefinitions` records such writes. "Not claimed" below says where this ends.

**An open name costs only the files that ask about it.** A file whose `#if`s read
none is answered for as before. One that does gets no answer from its parse, with
a message that says why, and the project's fold is refused: with it goes every
cross-file answer in that project. Two of the 324 projects are in that case, and
were read from a guessed branch before.

**Exact names, should they ever be wanted,** are better asked of MSBuild
(`FscCommandLineArgs`), as #2279 does for C# projects, than worked out.

## Oracles

- `fsc_defines_grid` (`crates/msbuild/tests/all/`) really builds a closed table
  of projects on SDK 10 and SDK 8, and pins each one's outcome: exact, declined,
  or wrong with the symbols concerned.
- `served_compilation_diff` (`crates/corpus-diff`) compares what the LSP serves
  with a real build, over three fixtures.
- `fsproj_msbuild_corpus_diff` compares evaluated lists on the pinned corpus.
  It lets MSBuild's list hold extra SDK symbols
  (`sdk_injected_define_constants_extra`), so it cannot see this defect.

All three read what a build does through `msbuild_oracle::fsc_args` or MSBuild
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
     writes undoubted. `DisableDiagnosticTracing` declines, since the symbol it
     takes out may be the configuration's. This is the first change after
     which `#if DEBUG` is read correctly in an ordinary project.
3. **What the build adds is left open** (done). `ParsedProject::build_added_symbols`.
   The grid's `exact` compares the names that are decided, and lists the open ones.
4. **An escaped space.** One line of the grid is still `wrong`: a symbol with an
   escaped space at its edge, which fsc is handed with the space. No line is `wrong` any
   more, and the test asserts that from then on. #1250 closes.

## Not claimed

What symbols fsc is handed depends, in the end, on every target and every switch,
so the claim is about projects that use the build's inputs for what they are named
for. The maintainer ruled on 2026-12-27 that a build which goes out of its way to
interfere with itself is documented, not modelled. For these, a symbol may be there
that we decide is absent:

- a switch passed as something else: a `Compile` item named `--define:X` or
  `@flags.rsp`, or a line break and a `--define:X` inside another property, such as
  `DocumentationFile`, or inside a quoted flag;
- the SDK's private names (`BackwardsCompatFrameworkDefine` and its neighbours) set
  through a global or the environment, or the ones that its targets always assign
  written by a target in between;
- a property or an item that a target writes under a name the build works out
  (`PropertyName="%(X.Identity)"`), as Nerdbank.GitVersioning's does for its
  version properties;
- `-p:DefineConstants=…` in a `Directory.Build.rsp` or an `MSBuild.rsp`, which
  changes the evaluated list itself;
- a target in a workload's manifest that writes the list. None is known to;
- a compile other than `CoreCompile`: an `Fsc` or an `Exec` that a target of another
  name runs.

A finding that needs one of these is out of scope. One that an ordinary project or
a published package could meet is not.

## Out of scope

- **`Configuration=Debug`.** The LSP evaluates under that global, as a guess at
  the build a user means. It outranks a `Configuration` the project writes.
