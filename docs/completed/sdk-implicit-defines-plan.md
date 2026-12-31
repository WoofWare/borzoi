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
diagnosed and resolved. Stage 2 fixed `DEBUG`. Since stage 3 we no longer guess about
`TRACE` or the framework symbols: we say that we don't know. In the project corpus the
only symbol any source file reads is `DEBUG`, in 10 files.

We considered working out exactly which framework symbols the SDK adds, and wrote a
model of its targets (#2285). The framework symbols alone took 3,300 lines, and three
more stages would have followed. The benefit is small. We looked at 324 restored
projects. Only 34 of them have an `#if` that reads anything except `COMPILED`, and
nearly all of those read `DEBUG`. Two read a framework symbol. On 2026-12-30 the
maintainer chose to recognise the symbols we can't be sure about, and to give no answer
for files that read them.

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
- `define_constants_from_escaped` used to trim each symbol after decoding it. For
  `%20MINE%20` fsc is handed ` MINE`, which is not the `MINE` we published.

## Design

Two functions describe a project's symbols. `define_constants()` gives the evaluated
list, or says why we don't know it. `build_added_symbols()` says which other symbols the
build may define. Two callers use the answer that `workspace::served_evaluation` forms
from them: `Workspace::file_symbols_for_project`, which handles one file, and
`semantic::ParseInputs::of`, which handles a whole project.

**We recognise the symbols that a build may add by their names.** The SDK's targets can
add:

- the target framework, with or without its version, such as `NET`, `NET8_0`,
  `NETCOREAPP` and `NETSTANDARD2_0`;
- the target platform, with or without its version, such as `WINDOWS10_0_19041_0`;
- a name that ends in `_OR_GREATER` after a framework name or the target platform (its dots made underscores);
- `CSWINRT3_0`.

The `Fsc` task can add `NULLABLE`. We also include `TRACE` here, because the evaluator
doesn't work out whether the SDK defines it.

**Sometimes the build may define a symbol with any name.** Then we are only sure about
the symbols in the evaluated list. This happens if:

- we can't tell what the target framework or platform is called, or its name contains
  anything except ASCII letters, digits and dots;
- a file outside the SDK sets `BackwardsCompatFrameworkDefine` or
  `_ImplicitDefineConstant`, which the SDK's targets add to the list;
- `OtherFlags` contains a switch that defines a symbol, or names a response file.

**Sometimes we can't even trust the evaluated list.** A target outside the SDK may set
`DefineConstants`, as the Polyfill package does, or turn on `DisableDiagnosticTracing`.
A project may also replace the SDK's `CoreCompile` target. In these cases
`define_constants()` says that it doesn't know the list. `ForeignDefinitions` records
what files outside the SDK set. "Builds we don't handle", below, lists what we miss.

**If a file reads an undecided symbol, we give no answer that depends on parsing it.** A
message names the symbol and says why. We also give no cross-file answers for its
project, because we can't tell what the file defines. This affects two of the 324
projects, and we used to guess which branch they compile. Files that don't read such a
symbol keep their answers, unless another file in the project does.

If we ever want the exact symbols, we should ask MSBuild for them
(`FscCommandLineArgs`), as #2279 does for C# projects.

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
3. **Say which symbols the build may add** (done). `ParsedProject::build_added_symbols`
   does this. An `exact` line in the grid means that we gave no wrong answer, and lists
   the symbols we left undecided.
4. **Escaped spaces** (done). If a symbol starts with an escaped space, fsc receives the
   space as part of the symbol. We now keep it too. No line of the grid is `wrong` any
   more, and the test fails if one ever is.

## Builds we don't handle

Any target and any compiler switch can affect which symbols fsc receives, so we can't
cover every possible build. The maintainer decided on 2026-12-27 that if a build goes out
of its way to interfere with itself, we document the case and don't try to handle it. In
the builds below, we may say that a symbol is undefined when the build defines it:

- A switch is disguised as something else. For example, a `Compile` item is called
  `--define:X` or `@flags.rsp`. Or a property such as `DocumentationFile` contains a line
  break followed by `--define:X`. A quoted compiler flag can hide a line break too.
- A global property or environment variable sets one of the SDK's private properties,
  such as `BackwardsCompatFrameworkDefine`.
- A target changes one of the SDK's private properties after the SDK sets it and before
  the SDK reads it.
- A target computes the name of the property or item that it sets, as in
  `PropertyName="%(X.Identity)"`. Nerdbank.GitVersioning does this, but only for its
  version properties.
- `Directory.Build.rsp` or `MSBuild.rsp` contains `-p:DefineConstants=…`. This changes the
  evaluated list itself.
- A target in a workload's manifest sets `DefineConstants`. We don't know of a workload
  that does.
- A target other than `CoreCompile` runs the compiler, through the `Fsc` or `Exec` task.

A review finding is out of scope if it needs one of these builds. It is in scope if an
ordinary project or a published package could cause it.

## Out of scope

- **`Configuration=Debug`.** The LSP evaluates under that global, as a guess at
  the build a user means. It outranks a `Configuration` the project writes.
