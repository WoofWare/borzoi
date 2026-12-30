# `borzoi-msbuild`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

MSBuild `.fsproj` parser /
evaluator: extracts the Compile order, expands `$(…)` substitution, evaluates
the condition subset, follows the SDK's `Directory.Build.props|targets`
import points, and — when an SDK resolves to the canonical dotnet
layout — walks the real `Microsoft.Common.props` → `NuGet.props` chain,
including the `Directory.Packages.props` central-package import.
Self-contained: depends only on `roxmltree`, `self_cell` (which holds a
parsed document beside its text, so the crate forbids `unsafe`) and
`borzoi-verdict` (the defines and the `<ProjectReference>` list are published
as its `Verdict`s, the walk's raw values only through
`ParsedProject::best_guess`, #1112), and, behind
`test-support` only, `borzoi-spawn` (the soundness sweep's FIFO watch holds
the FIFO open while no child is launched). Intended to be reusable outside
this repo. Every file-system query an evaluation makes
goes through `observed`, which records it in the result's `read_set` (absences
included); the crate's own `clippy.toml` bans the `std` calls elsewhere, and
test code reaches them through `observed::host_fs`. A resolver the caller
passes must query through the `Observer` it is handed. The read set is held
to `observed::soundness::sweep` (perturb each file; a read set that still
validates must mean an unchanged evaluation), which every
`with_imports_tests` helper runs over its test's tree, so a new reader that
skips the observer fails there or in clippy. A whole-file read opens only a
regular file (`observed::open_regular`): a FIFO's open waits for a writer.
The helpers' sweeps also make each file a link to a FIFO in turn
(`soundness::fifo_perturbations`), and fail, rather than hang, on any query
that opens it. An `Observer` asks each query
once per evaluation, and `parse_fsproj_with_imports_reusing` reuses an
earlier evaluation's parse of an imported file whose bytes, read again, are
the same (`observed::ImportDocuments`); `observed::reuse` holds both to the
reference that asks every time (`Observer::asking_every_time`) at every step
of every helper's sweep and on every integration test's evaluation
(`tests/all/common`'s `parse_fsproj_with_imports`). The evaluator is
differentially tested against the
real MSBuild evaluator via `tools/msbuild-condition-oracle` — a test-only
JSONL batch oracle (in the `tools/fcs-dump` / `tools/nuget-oracle` mould)
that evaluates in-process through the MSBuild API; it is never a
runtime dependency of the LSP. Reached from the tests through the crate's
`test-support`-feature `test_support` module. It has four ops, and the
distinction matters: `eval` (a `Condition` string) and `expand` (a property
*body*) both take their input *after* MSBuild's XML layer has run, so they
are structurally blind to it. Their stubs write a tab, line feed or
carriage return as a character reference, so MSBuild reads each as itself,
as it does in a project file (it normalises neither attribute values nor
line ends); `condition_diff` and `property_expr_diff` each grade their
evaluator on such text with a whitespace axis. `project` hands MSBuild a
whole document verbatim and reads back the evaluated property table, which is the only way
to diff the XML layer itself (insignificant whitespace, entity decoding,
CDATA, comment-split text); `items` is `project`'s item-side twin, reading
back an item type's evaluated `FullPath`s (what `-getItem:` reports, but
resident — a per-case `dotnet msbuild` pays .NET startup every time, which a
generative sweep cannot afford). `project` and `items` also carry the
evaluation's **global properties** — the `-p:` set, which is *not* a
property-group write: it is read-only to the document, outranking every write
of that name unless `TreatAsLocalProperty` opts out. Both evaluate as a build
does (a `ProjectInstance`, as `dotnet build` and `dotnet restore` do), so a
toolset name such as `MSBuildSDKsPath` is a global like any other. The
editable `Project` a design-time host loads (`"designTime": true` on
`project`) also evaluates the items under a false gate, so it rejects every
project a build rejects and more.
`fsproj_hostile_text_generative_diff.rs` holds the property table, the Compile
and reference lists and the defines to MSBuild's over generated projects whose
conditions, bodies and item texts it may throw on (hostile values, uncertain
operands in every position). The five
differentials that ride on these ops:
`condition_diff.rs`, `property_expr_diff.rs`,
`fsproj_property_table_diff.rs`,
`fsproj_item_escape_generative_diff.rs` (item specs over an escape-bearing
alphabet — the harness that guards MSBuild's escaped-value domain, where the
rule is *scan and split before you decode; trim in the domain; decode at the
leaf*; see `docs/completed/msbuild-escaped-value-plan.md`), and
`fsproj_global_perturbation_diff.rs`. All assert
*certain-implies-exact*: when we commit a value, MSBuild must agree exactly;
a decline makes no claim.
Which MSBuild matters too: what it reads moves between releases, and most of
the walk does not know which one a build runs. So `fsproj_property_table_diff`
asks the MSBuild of every SDK of the devshell but SDK 11
(`Oracle::spawn_for_each_sdk`) about each body, `element_contents_diff` about
each element's contents, and a value we commit must be every one's.
The last one exists because the other four are structurally blind to one
defect class. They evaluate both sides under the *same* globals, so a value
whose evaluation depends on a global the caller supplied — through a route we
do not model — agrees with MSBuild exactly and passes every one of them. The
LSP injects `Configuration=Debug, Platform=AnyCPU` as a guess and publishes
what comes back as fixed fact, so that class is live. Sweeping the global set
turns it back into an ordinary certain-implies-exact violation; no new
contract was needed, only a harness that varies what the others hold fixed.
It runs the corner list of routes (gates, `<Choose>` arms, property-selected
imports, `TreatAsLocalProperty`, toolset names as globals), a generated
sweep, the Compile item set, and the **real SDK chain**, and prints a movement
census — how many values MSBuild moves across the sweep, and for each whether
we tracked it, declined it as untrusted, or never reached it. Every point is
also evaluated by MSBuild started from three directories (one oracle child
each) and by the walk with no startup directory, where nothing the directory
moves may be committed, and with each, where every commit must be MSBuild's
from there; the census counts those points too. Read that census before investing in a
"depends on a caller-supplied global" provenance dimension: today the
evaluator is sound on this axis and pays for it in declines
(`OutDir`/`OutputPath`/`DefineConstants` are untrusted under every global set
on a real SDK project), which makes such a dimension a coverage investment,
not a soundness fix.
Three ops execute rather than evaluate. `targetItems` runs one target on an
evaluation and reads back an item list: `fsproj_compile_order_generative_diff.rs`
runs F#'s `FSharpSourceCodeCompileOrder` (its text lifted from the installed
SDK into a synthetic SDK) and holds the compile order we commit to
certain-implies-exact, since the order the compiler sees is not the evaluated
`@(Compile)`. It asks every SDK of the devshell but SDK 11, SDK 8.0.1xx
(`BORZOI_DOTNET_ROOT_SDK8_1XX`) among them: one older than 8.0.400 has no such
target, so there a written `CompileOrder` declines. `restoreCone`
builds `GenerateRestoreGraphFile` in-process and reports every target and
task that ran, with file hashes and task-assembly identities.
`restore_cone_census.rs` pins that cone per project and per installed SDK
(stage 8 of `docs/nuget-dgspec-boundary-plan.md`), under the global
properties `borzoi_oracle_harness::restore_globals` holds to `restore.rs`'s
command line.
`restoreCone` also returns the `_RestoreGraphEntry` items
`WriteRestoreGraphTask` was handed, logged as its input. The census
puts each cone's entries through `borzoi_nuget`'s `write_restore_graph`
and pins the item seam's verdict on each cone of SDK targets alone: the
cone's own spec, byte for byte, or a decline.
It also reads every property and item type the cone's targets reference,
in two places. One is the end of our evaluation, through a probe on the walk
(`test_support::parse_fsproj_reads`), which must leave the `ParsedProject`
unchanged. The other is the end of MSBuild's, through the `evaluated` op,
which evaluates without building. A trusted value MSBuild disagrees with
panics. Every other verdict (unset, inexact, untrusted, an item table's
identities and taint, and their metadata) is pinned in
`restore_cone_reads_*.txt`. That is the worklist for A₁.3's executor.
The probe also answers where each target the cone ran is defined, and an
exact answer that is not the definition MSBuild's target table keeps
panics. `fsproj_target_definitions_generative_diff` holds those answers to
the same table on generated import graphs.
`fsproj_target_execution_generative_diff` holds A₁.3c's executor (the
probe's `execute`) to the oracle's `runTargets` op, which builds targets
in-process and reports the targets that started and the properties and
items left; the census pins where the executor stops on each cone.
`fsproj_generic_items_generative_diff` holds the generic item tables the
probe reads, metadata included, to the `itemsMeta` op on generated
projects.
`definitions_diff` holds `ForeignDefinitions`, the record of what the
documents outside the SDK define, to MSBuild's own parse of generated documents
(the `definitions` op): every definition, condition and expansion the parse
holds must be on the record, which may hold more.
`fsproj_item_update_generative_diff` holds the probe's lists to the same
op, as a build and as a design-time host evaluates, on generated runs of
`Update`s for the four package types and a plain one, and pins every
case's verdict in `item_update_verdicts.txt`.
What fsc is really handed comes from
`borzoi_oracle_harness::msbuild_oracle::fsc_args` (`crates/oracle-harness/AGENTS.md`):
use it rather than re-deriving an fsc input from evaluated values, since
every hand re-derivation leaked. Its first consumer is
`borzoi_msbuild::fsc::compiled_assembly_name`, the name of the assembly a
project compiles to. It commits only over a positive domain: every property,
item type, item metadata name, global and environment variable set from
outside the .NET install is on one of its lists, and each allowed property's
value matches its grammar; documents outside the install are literal and
unconditional (#993, #1060). Widen the domain by adding a name to a list,
never by subtracting a route. `fsproj_assembly_name_perturbation_diff`
grades every listed name: it sets each one, everywhere it can be set, to
line-break and option-shaped values, and holds each commit to fsc's `-o:`
(its ignored `deep_every_perturbation` covers every case, and with
`BORZOI_UPDATE_MANIFESTS=1` records the SDK and its workload manifests in
`src/fsc_verified_sdks.txt`). A name goes on a list only together with its
grading. The derivation's register is keyed by what fsc receives, not by
where input comes from: `fsc::FSC_PARAMETERS` lists every parameter of the
SDK's `<Fsc>` invocation, its whole expression and what feeds it, and
`fsc::BUILD_TIME_SITES` every write the SDK's targets make to those at build
time, each by its expression and every condition it runs under, with its
gate. `fsc_parameter_register` reads every verified SDK's targets and fails
on a parameter, an expression, a feed or a build-time site the register does
not hold. A finding that names an input reaching fsc other than through a
registered parameter and its sites means that test is wrong: fix the test
first, then report. The module documentation tabulates the gates; the
assets file's freshness is assumed, as the LSP's env assumes it (#1044).
The environment is a positive list too (`fsc::classify_variable`): the
toolchain's own variables by exact name (`TOOLCHAIN_VARIABLES`, each value
of the shape that table gives it, a `ToolchainValue`: an absolute path, a list
of them, or an on-off switch; the grading holds them fixed, as it cannot build
under another value), allowed properties, and `ALLOWED_ENVIRONMENT`, graded
inert by name.
A name goes on `ALLOWED_ENVIRONMENT` only with its grading.
`fsc_name_census` (ignored, `BORZOI_FSC_NAME_CENSUS_ROOTS`) reports how much
of a corpus the derivation commits for and every rule each project breaks.
`fsc_defines_grid` holds `ParsedProject::define_constants` to the `--define:`
arguments of real builds, on SDK 10 and SDK 8, over a closed table of projects,
and pins each outcome in `tests/manifests/fsc_defines_grid.txt`. A `wrong` line
there is a defect on record (#1250, `docs/sdk-implicit-defines-plan.md`), which
no change may add to.
The framework's symbols in that list (`NET8_0_OR_GREATER`) come from
`evaluator::framework_defines`, a model of the SDK's define targets keyed by
their text (`evaluator/define_targets/`). `framework_defines_diff` runs the
targets of each installed SDK but SDK 11, which has SDK 10's text, and holds the
model to them; SDK 9 is graded by
hand, by naming its directory in `BORZOI_FRAMEWORK_DEFINES_SDKS`. A text joins
the graded ones only with its grading. The symbols are worked out from SDK 10 on;
of an older SDK's targets only that they add to the list is claimed. Whether a
project may change the order in which the SDK runs its targets before then is
`evaluator::target_order`'s. It takes the SDK's own order as given, which
`sdk_running_order` holds each installed SDK's text to, and declines a project
that may start one of the SDK's targets sooner; `target_order_diff` holds the
answer to the symbols real builds compile with. It does not predict what an SDK
target started early would do, nor interpret what a target outside the SDK says:
a list there that is not literal names declines, and so must any new reading.
The project's own files, as against a package's, are held to more:
`evaluator::own_files` lists what they may do to the order of the build, and the rest
declines. So a finding about an arrangement in a project's own file is answered by
that list, not by a rule for it; `target_order_diff` draws whose the documents are.
A project of several frameworks is built for each by a build that compiles nothing
itself, and has targets and documents of its own. That one is not modelled: the define
list of an inner evaluation says nothing of what it does, and the LSP, which knows
which evaluation it serves, takes the symbols of one it starts for unknown
(`workspace::ServedBuild::Inner`). The `Build` of the build that starts them
does not lead to the define targets, and an SDK's evaluation where it does not declines,
every symbol of it, whatever the reason. So a fixture SDK whose define list is to be certain needs them
(`test_support::define_targets`).
Where MSBuild's command line adds the switches of a `Directory.Build.rsp` or a
`MSBuild.rsp` to the build, the define list declines whatever the file holds;
`auto_response_file_diff` holds the search for one to `dotnet msbuild`. A
`MSBuild.rsp` above the project declines too: a build of a solution beside it reads it.
The list is that of a plain `dotnet build`, which builds `Build`. A finding about
what a rebuild, `pack`, `publish`, `test` or another target on the command line does
is out of the claim, which the maintainer chose (2026-12-26).
The list is of the project as last restored, whose packages' files the evaluation
read. That there was such a restore is the LSP's to see to (`borzoi::restore_record`).
A finding that the project's packages have changed since is out of the claim, which
the maintainer chose (2026-12-26). So is one that needs a project whose own restore does
more than NuGet's, or that sets out in another way to interfere with its own build
(2026-12-27): `docs/sdk-implicit-defines-plan.md` lists those met.
Three gaps are
accepted (`ParsedProject::define_constants`'s documentation), so a review finding
of any of these kinds is closed: a property whose name the build works out is not
looked for, nor is a build of this project by another one that a target outside
the SDK builds with an `MSBuild` task, nor is a build of this project under other
global properties than those it was evaluated under.
The workload locator SDKs (`sdk_resolver/workloads.rs`) have their own
test-only oracle, `tools/workload-oracle`, which loads each installed SDK's
workload resolver by reflection (on that SDK's runtime, so SDK 11's
prerelease is graded too). `workload_locator_diff` holds the feature band,
the band order and both locators' answers on generated dotnet layouts to it,
for every SDK of `BORZOI_DOTNET_ROOT_SDK11`, for the released SDK 11
(`BORZOI_DOTNET_ROOT_SDK11_RELEASE`), for SDK 8.0.4xx
(`BORZOI_DOTNET_ROOT_SDK8`) and for SDK 8.0.1xx
(`BORZOI_DOTNET_ROOT_SDK8_1XX`), each on hosts of its own release: an SDK older
than 10.0.100 selects workload sets by other rules, which decline, and on a
host older than 8.0.400 everything does, but for a release of 8.0.1xx, the band
Linux distributions package. SDK 9 is graded only by hand, by naming its
directory in `BORZOI_WORKLOAD_SDKS`. The oracle is handed a dotnet root, so
`sdk_directory_probe_diff` asks a real build which workloads it imports past a
link.

A build goes by the real path of its SDK's directory: it spells the SDK's files
by it, and takes the .NET install from two levels up and the SDK's version from
its name. Nix's combined .NET links every `sdk/{version}` to an install of its
own, so that path is often not under the root a build is started from. The
resolver answers by it (`running_sdk_dir`), and declines where it is no
`sdk/{version}` of the name the SDK was selected by. `sdk_directory_probe_diff`
holds a plain project to a build of each SDK, in place and through links: what it
compiles, and how the properties read that the walk or one of the SDK's files
names.

## What is out of domain

Nothing borzoi says of these is wrong, and a review finding about one needs no
fix (the maintainer's rulings). The first two have no answer to match (#1779):

- **A project MSBuild rejects**, as a build evaluates it (`ProjectInstance`,
  which `dotnet build` and `dotnet restore` use). The unit is one evaluation:
  a document, its globals, its environment and the directory MSBuild runs from.
  Where MSBuild rejects from one directory and evaluates from another, the
  second is graded. A project only design-time evaluation rejects has a build's
  values, and is graded against them.
- **A workload file .NET never finishes reading**, such as a flat
  `WorkloadManifest.json` with a comment longer than the segments the SDK reads
  by.
- **A string search in a build under a Thai culture.** .NET ignores punctuation
  there, so `'osx-arm64'.IndexOf('-')` is 0, and the walk does not know the
  build's culture. Every other culture is in domain: where they differ among
  themselves, as they do on letters (Czech finds no `c` in `chab`), the walk
  declines (`string_position_diff`).

Some differentials still ask that the walk commit nothing for a project MSBuild
rejects, which is more than this asks. Relax one when a change needs it.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-msbuild`; the repository's root `AGENTS.md` has the pre-push gate.

This crate's CI job also runs ignored sweeps, which `cargo test` skips. Run them before pushing:

```sh
bash tools/ci/corpus-sweeps.sh msbuild            # all of them
bash tools/ci/corpus-sweeps.sh --list msbuild     # their names, to run one
```

The MSBuild corpus differential (`msbuild-corpus`) evaluates the F# compiler's
own projects, whose `global.json` asks for SDK 11, so it evaluates them against
the devshell's second dotnet root, `BORZOI_DOTNET_ROOT_SDK11`
(`dotnet-sdk-corpus` in `flake.nix`). Keep SDK 11 out of the default root: with
no `global.json` above them, every temporary fixture would resolve it as the
newest SDK. The same step runs `global_json_host_field_diff`'s ignored grid,
which asks the host which SDK each of thousands of `global.json` `sdk`
blocks selects, and `sdk_directory_probe_diff`'s, which asks it which SDK
directory it runs beside each of thousands of misspelt directory names, and
asks `dotnet msbuild` where it runs from under every placement of links on the
way to the selected SDK's `dotnet.dll` and every kind of file at their end, and,
in process and out, under every shape of its two entry assemblies
(`dotnet.dll`, `MSBuild.dll`); each ordinary test runs a small part of its
grid.

What that grid checks is **layout**: which directory's files a build runs
(`runs_its_own_files`, `runs_on_its_own_root`, and the LSP's
`launcher_runs_from`). **Content** is trusted: a selected SDK version
directory holds what the SDK of that name shipped (the install-content
axiom), so nothing guards against an edited `deps.json` or
`runtimeconfig.json`, a patched PE image or unsorted metadata. Such content
is a non-claim, as the user's environment is (#1304, #1436). The evaluator
already relies on this: `toolset_product_version` reads the SDK's version
from its directory's name.

Workspace builds always turn this crate's `test-support` feature on, so an item gated on `any(test, feature = "test-support")` can hide a use or an intra-doc link from them. After a change here run CI's featureless pair as well:

```sh
nix develop -c cargo clippy -p borzoi-msbuild --lib -- -D warnings
RUSTDOCFLAGS="-D warnings" nix develop -c cargo doc -p borzoi-msbuild --no-deps --document-private-items
```

Read first:

- `docs/completed/msbuild-escaped-value-plan.md` before touching escaped values
- `docs/nuget-dgspec-boundary-plan.md` for the restore cone and A₁
- skills: `msbuild-condition-oracle`, `msbuild-trust-audit`
