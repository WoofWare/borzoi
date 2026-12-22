//! Generative differential: **certainty implies exactness** for the F#
//! compile order.
//!
//! `fsproj_msbuild_diff` pins a handful of hand-written compile-order fixtures;
//! this harness generates small projects plus a synthetic SDK, evaluates each
//! with our walker, and — whenever we claim `items_uncertain == false` — diffs
//! our ordered Compile list against the order MSBuild hands the compiler. That
//! order is not the evaluated `@(Compile)`: F#'s `FSharpSourceCodeCompileOrder`
//! target re-sorts the evaluated items by their `CompileOrder` metadata into
//! five buckets around the explicit `CompileBefore`/`CompileAfter` lists, and
//! drops an item whose `CompileOrder` names no bucket. So the oracle *runs* the
//! target (the `targetItems` op), in-process and resident, and reads back the
//! Compile list it leaves.
//!
//! The target is the SDK's own: its text is lifted, at test time, out of the
//! `Microsoft.FSharp.Targets` installed beside the MSBuild the oracle runs, and
//! written into the synthetic SDK's `Sdk.targets`. Importing that whole file
//! instead would drag `Microsoft.Common.targets` in after it; the target reads
//! nothing but the three item lists, so the lifted copy runs exactly as it runs
//! in a real build.
//!
//! The synthetic SDK is imported through the `Sdk` attribute on both sides —
//! the oracle's default SDK resolver is pointed at it (`--sdks-path`) — so our
//! walker treats its groups as SDK groups, as it does a real SDK's. Each case
//! gets an SDK of its own name, so no resolution or file can be served from an
//! earlier case.
//!
//! ## The generated space
//!
//! Stages F0–F4 of `docs/completed/compile-item-fidelity-plan.md`:
//!
//! - literal and `$(…)`-valued includes across `Compile`, `CompileBefore` and
//!   `CompileAfter`;
//! - each file in one of several spellings — bare,
//!   `$(MSBuildProjectDirectory)`-rooted, `./`, `sub/../`, `.\`, lower case,
//!   a trailing `/` —
//!   in includes and `Update` targets alike. An `Update` matches the full path
//!   ignoring case, so `Update="a.fs"` moves an item `A.fs`, though on this
//!   host the two spellings name different files;
//! - `CompileOrder` metadata on includes and on metadata-only
//!   `<Compile Update>`s, as an attribute, as conditioned child elements, and
//!   through a property, including a value in another case and a value naming
//!   no bucket;
//! - defined- and undefined-property conditions;
//! - property and item groups interleaved across `Sdk.props`, the project and
//!   `Sdk.targets`;
//! - `Update` specs that name one file twice, under any two spellings, or
//!   carry an escaped fragment (`%41.fs`) after a literal one: stage F3. Those
//!   are where MSBuild's lazy evaluator abandons batching part-way through a
//!   spec and strands the fragments before (`LazyItemEvaluator.ComputeItems`
//!   removes them under their written text, not their key), so they apply
//!   again to items `Include`d after the `Update`. The evaluator declines
//!   them, and the oracle sees the bug wherever it changes the order;
//! - in a sweep of its own (`update_batches_match_msbuild`), runs of
//!   consecutive `Update`s whose fragments repeat across specs, each
//!   `Update` and each group perhaps under a gate MSBuild skips, the walk
//!   cannot decide, or the walk takes on an untrusted or inexact read: the
//!   batch of `Update`s the walk follows across elements, and which
//!   operations join it.
//!
//! Two of the files carry characters MSBuild escapes (a space and a `;`), so
//! escapes meet every other dimension at once (stage F4). Escape spellings in
//! general (padding, `%25`, splices of escaped values) are the escape
//! generative differential's.
//!
//! Inputs come from a proptest runner with its persisted-failure file, so a
//! divergence shrinks to a small witness and reproduces.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::common::compile_order;

use borzoi_msbuild::RejectionCertainty;
use borzoi_msbuild::test_support::escape;
use borzoi_oracle_harness::hostile;
use compile_order::{
    Boundary, Commits, Cond, Expect, FILES, Fixture, Graded, Group, IncludeSpec, ItemDecl,
    ItemType, ORDERS, OrderMeta, OrderValue, PROP_NAMES, PropValue, PropWrite, SdkOracle, Spelling,
    UpdateSpec, Verdict, full_path, grade, msbuild_rejects, project_fixture, shared,
    write_and_parse,
};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};

// ---------------------------------------------------------------------------
// Fixture model. Everything renders from small index pools so shrinking is
// meaningful and the XML stays well-formed by construction.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Strategies. Weights keep the undecidable constructs in the pool (the
// boundary is the point) but rare enough that most cases stay certain and
// reach the oracle — `most_generated_cases_are_certain` enforces that.
// ---------------------------------------------------------------------------

fn file() -> impl Strategy<Value = usize> {
    0..FILES.len()
}

fn prop_value_strategy() -> impl Strategy<Value = PropValue> {
    prop_oneof![
        4 => file().prop_map(PropValue::File),
        3 => (file(), 1..FILES.len())
            .prop_map(|(a, step)| PropValue::Pair(a, (a + step) % FILES.len())),
        3 => (0..ORDERS.len()).prop_map(PropValue::Order),
        1 => (0..PROP_NAMES.len()).prop_map(PropValue::Ref),
    ]
}

fn cond_strategy() -> impl Strategy<Value = Cond> {
    // A cleanly-false gate on a certain item is the sharpest probe (an
    // evaluator that over-resolves it stays certain and diverges); the
    // `Undef*` variants mostly push a case into the skipped uncertain bucket.
    prop_oneof![
        8 => Just(Cond::None),
        5 => proptest::bool::ANY.prop_map(Cond::SwitchEq),
        1 => Just(Cond::UndefEmpty),
        1 => Just(Cond::UndefEqTrue),
    ]
}

fn prop_write_strategy() -> impl Strategy<Value = PropWrite> {
    (0..PROP_NAMES.len(), prop_value_strategy(), cond_strategy())
        .prop_map(|(name, value, cond)| PropWrite { name, value, cond })
}

fn include_spec_strategy() -> impl Strategy<Value = IncludeSpec> {
    prop_oneof![
        8 => (file(), spelling_strategy()).prop_map(|(i, s)| IncludeSpec::File(i, s)),
        2 => (file(), file()).prop_map(|(a, b)| IncludeSpec::Two(a, b)),
        2 => (0..PROP_NAMES.len()).prop_map(IncludeSpec::Prop),
    ]
}

fn spelling_strategy() -> impl Strategy<Value = Spelling> {
    prop_oneof![
        6 => Just(Spelling::Bare),
        1 => Just(Spelling::Rooted),
        1 => Just(Spelling::DotSlash),
        1 => Just(Spelling::ParentHop),
        1 => Just(Spelling::Backslash),
        1 => Just(Spelling::Lower),
        1 => Just(Spelling::TrailingSlash),
        1 => Just(Spelling::Escaped),
    ]
}

fn update_spec_strategy() -> impl Strategy<Value = UpdateSpec> {
    prop_oneof![
        5 => proptest::collection::btree_map(file(), spelling_strategy(), 1..3)
            .prop_map(|files| UpdateSpec::Files(files.into_iter().collect())),
        // Possibly one file twice: where MSBuild strands a fragment (F3).
        2 => proptest::collection::vec((file(), spelling_strategy()), 2..4)
            .prop_map(UpdateSpec::Files),
        1 => (0..PROP_NAMES.len()).prop_map(UpdateSpec::Prop),
    ]
}

fn order_value_strategy() -> impl Strategy<Value = OrderValue> {
    prop_oneof![
        // Weighted towards the buckets: the case variants and the bucketless
        // value are single, sharp probes.
        8 => (0..5usize).prop_map(OrderValue::Lit),
        2 => (5..ORDERS.len()).prop_map(OrderValue::Lit),
        1 => (0..PROP_NAMES.len()).prop_map(OrderValue::Prop),
    ]
}

fn order_meta_strategy() -> impl Strategy<Value = OrderMeta> {
    (
        proptest::option::weighted(0.7, order_value_strategy()),
        proptest::collection::vec((order_value_strategy(), cond_strategy()), 0..3),
    )
        .prop_map(|(attr, children)| OrderMeta { attr, children })
}

fn item_type_strategy() -> impl Strategy<Value = ItemType> {
    prop_oneof![
        5 => Just(ItemType::Compile),
        1 => Just(ItemType::CompileBefore),
        1 => Just(ItemType::CompileAfter),
    ]
}

fn item_strategy() -> impl Strategy<Value = ItemDecl> {
    prop_oneof![
        6 => (
            item_type_strategy(),
            include_spec_strategy(),
            prop_oneof![1 => Just(OrderMeta::default()), 1 => order_meta_strategy()],
            cond_strategy(),
        )
            .prop_map(|(item_type, spec, order, cond)| ItemDecl::Include {
                item_type,
                spec,
                order,
                cond,
            }),
        3 => (
            update_spec_strategy(),
            order_meta_strategy().prop_filter("an order update writes CompileOrder", |o| {
                !o.is_empty()
            }),
            cond_strategy(),
        )
            .prop_map(|(spec, order, cond)| ItemDecl::OrderUpdate { spec, order, cond }),
        1 => boundary_strategy().prop_map(ItemDecl::Boundary),
    ]
}

fn boundary_strategy() -> impl Strategy<Value = Boundary> {
    prop_oneof![
        update_spec_strategy().prop_map(Boundary::Remove),
        update_spec_strategy().prop_map(Boundary::OtherMetadataUpdate),
        (include_spec_strategy(), file()).prop_map(|(spec, file)| Boundary::Exclude(spec, file)),
        Just(Boundary::SelfReference),
    ]
}

/// `<ItemDefinitionGroup>` giving every later `Compile` a default
/// `CompileOrder`: rare, and a probe like [`Boundary`].
fn item_definition_strategy() -> impl Strategy<Value = Group> {
    order_value_strategy().prop_map(Group::CompileOrderDefault)
}

fn group_strategy() -> impl Strategy<Value = Group> {
    prop_oneof![
        10 => (cond_strategy(), proptest::collection::vec(prop_write_strategy(), 1..3))
            .prop_map(|(cond, writes)| Group::Props { cond, writes }),
        20 => (cond_strategy(), proptest::collection::vec(item_strategy(), 1..4))
            .prop_map(|(cond, items)| Group::Items { cond, items }),
        1 => item_definition_strategy(),
    ]
}

fn fixture_strategy() -> impl Strategy<Value = Fixture> {
    (
        proptest::collection::vec(group_strategy(), 0..3),
        proptest::collection::vec(group_strategy(), 1..4),
        proptest::collection::vec(group_strategy(), 0..3),
    )
        .prop_map(|(sdk_props, project, sdk_targets)| Fixture {
            sdk_props,
            project,
            sdk_targets,
        })
}

// ---------------------------------------------------------------------------
// Both-ways evaluation.
// ---------------------------------------------------------------------------

/// Each SDK's oracle runs that SDK's MSBuild, so a certain order is graded
/// against every one, not against whichever `dotnet` resolves under several
/// names: a pinned oracle that fell back would leave an SDK ungraded and every
/// test green. The identity is read here, without the oracle's help: the
/// directory from the devshell's roots ([`sdk_dirs`]), the version from the
/// `ProductVersion` of that directory's `Microsoft.Build.dll`, which MSBuild's
/// `MSBuildVersion` reports from the assembly it loaded. And the set holds an
/// SDK 8 and an SDK 10, so a devshell that loses one fails here.
#[test]
fn every_sdk_oracle_runs_that_sdks_msbuild() {
    // Every SDK, read here directly: this is the oracles' identity, not a
    // count a check could meet for another SDK ([`per_sdk`]).
    let sdks = &shared().sdks;
    let versions: Vec<&str> = sdks.iter().map(|sdk| sdk.version.as_str()).collect();
    for major in ["8", "10"] {
        assert!(
            versions
                .iter()
                .any(|version| version.split('.').next() == Some(major)),
            "no SDK {major} among {versions:?}: the compile-order differentials grade SDK 8 and SDK 10 at least"
        );
    }
    for sdk in sdks {
        let names = ["MSBuildBinPath".to_string(), "MSBuildVersion".to_string()];
        let mut values = sdk
            .oracle()
            .project("<Project />", &names, None, &[])
            .expect("an empty project evaluates");
        let bin = values.remove("MSBuildBinPath").expect("MSBuildBinPath");
        let canonical = |path: &Path| {
            borzoi_msbuild::observed::host_fs::canonicalize(path)
                .unwrap_or_else(|e| panic!("canonicalize {}: {e}", path.display()))
        };
        assert_eq!(
            canonical(Path::new(&bin)),
            canonical(&sdk.dir),
            "the oracle pinned to SDK {} ran the MSBuild in {bin}",
            sdk.version
        );
        let reported = values.remove("MSBuildVersion").expect("MSBuildVersion");
        let installed = product_version(&sdk.dir.join("Microsoft.Build.dll"));
        // `ProductVersion` is the version and `+` the build's commit.
        let installed_version = installed.split('+').next().unwrap_or_default();
        assert_eq!(
            reported, installed_version,
            "the oracle pinned to SDK {} reports MSBuild {reported}, but its Microsoft.Build.dll is {installed}",
            sdk.version
        );
    }
}

/// Each SDK's layout reaches our evaluator as that SDK's, exactly: the toolset
/// our evaluator seeds from a case's synthetic SDK names that SDK's version
/// directory, `<root>/dotnet-<version>/sdk/<version>`, for every SDK, feature
/// band and all ([`SdkOracle::sdks`]). The oracles' identity is
/// [`every_sdk_oracle_runs_that_sdks_msbuild`]'s; this is our side's.
#[test]
fn every_sdk_layout_reaches_our_evaluator_as_that_sdks() {
    let fixture = Fixture {
        sdk_props: Vec::new(),
        project: vec![Group::Raw(
            "    <Compile Include=\"A.fs\" />\n  </ItemGroup>\n  <PropertyGroup><Bin>$(MSBuildBinPath)</Bin></PropertyGroup>\n  <ItemGroup>",
        )],
        sdk_targets: Vec::new(),
    };
    let mut failures = Vec::new();
    // Every SDK, each held to the same assertion: a per-SDK check outside
    // [`per_sdk`] because it asserts on each, and counts nothing.
    for sdk in &shared().sdks {
        let (_laid, parsed) = write_and_parse(&fixture, sdk);
        let expected = borzoi_msbuild::observed::host_fs::canonicalize(
            sdk.sdks.parent().expect("the version directory"),
        )
        .expect("canonicalize the version directory");
        let seen = parsed.properties.get("Bin").map(PathBuf::from);
        if seen.as_deref() != Some(expected.as_path())
            || expected.file_name().and_then(|name| name.to_str()) != Some(sdk.version.as_str())
        {
            failures.push(format!(
                "SDK {}'s layout: our evaluator's MSBuildBinPath is {seen:?}, not {}",
                sdk.version,
                expected.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The value of the `ProductVersion` string in a PE file's version resource.
///
/// A `StringFileInfo` entry is `{wLength, wValueLength, wType}` (three `u16`s),
/// the key as NUL-terminated UTF-16LE, padding to a 32-bit boundary, then the
/// value as NUL-terminated UTF-16LE. Resource data is 32-bit aligned in the
/// file, so the padding can be computed from the file offset. Panics unless the
/// key occurs exactly once.
fn product_version(dll: &Path) -> String {
    let bytes = borzoi_msbuild::observed::host_fs::read(dll)
        .unwrap_or_else(|e| panic!("read {}: {e}", dll.display()));
    let key: Vec<u8> = "ProductVersion\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let hits: Vec<usize> = bytes
        .windows(key.len())
        .enumerate()
        .filter(|(_, window)| *window == key.as_slice())
        .map(|(offset, _)| offset)
        .collect();
    let [hit] = hits.as_slice() else {
        panic!(
            "expected one ProductVersion entry in {}, found {}",
            dll.display(),
            hits.len()
        );
    };
    let value_start = (hit + key.len()).next_multiple_of(4);
    let value: Vec<u16> = bytes[value_start..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16(&value).expect("ProductVersion is UTF-16")
}

/// Each SDK's result of an anti-vacuity check ([`per_sdk`]), in version order.
type PerSdk<T> = Vec<(&'static SdkOracle, T)>;

/// Run `check` under every SDK the harness grades, and give each SDK's result.
///
/// Every anti-vacuity check (a fixed sample's floor, a sweep's oracle hits) is
/// a function of one SDK run through here and held per SDK
/// ([`assert_floor_per_sdk`]), so no SDK's count can stand in for another's.
/// Nothing else picks an SDK for a check: [`grade`] grades every SDK, and the
/// only other readers of [`Shared::sdks`] are tests that loop over every SDK
/// themselves (the identity tests and the canaries), each saying so.
fn per_sdk<T>(mut check: impl FnMut(&'static SdkOracle) -> T) -> PerSdk<T> {
    shared().sdks.iter().map(|sdk| (sdk, check(sdk))).collect()
}

/// Hold each SDK's count in `counts`, of `total`, to `holds`, printing every
/// SDK's count, and fail naming every SDK below it.
fn assert_floor_per_sdk(what: &str, counts: &PerSdk<u32>, total: u32, holds: impl Fn(u32) -> bool) {
    for (sdk, count) in counts {
        eprintln!("{what}: SDK {}: {count}/{total}", sdk.version);
    }
    let low: Vec<String> = counts
        .iter()
        .filter(|(_, count)| !holds(*count))
        .map(|(sdk, count)| format!("SDK {}: {count}/{total}", sdk.version))
        .collect();
    assert!(low.is_empty(), "{what}, below the floor under {low:?}");
}

/// Counts, per SDK version, the cases each SDK's oracle graded in a sweep.
#[derive(Default)]
struct OracleHits(std::cell::RefCell<HashMap<String, u32>>);

impl OracleHits {
    /// Count every SDK that committed exactly in `graded`.
    fn note(&self, graded: &Graded) {
        let mut hits = self.0.borrow_mut();
        for (version, _, verdict) in &graded.0 {
            if *verdict == Verdict::Exact {
                *hits.entry(version.clone()).or_default() += 1;
            }
        }
    }

    /// Hold every SDK to at least one graded case of `cases` ([`per_sdk`]).
    fn assert_every_sdk_graded(&self, what: &str, cases: u32) {
        let hits = self.0.borrow();
        let counts = per_sdk(|sdk| hits.get(&sdk.version).copied().unwrap_or(0));
        assert_floor_per_sdk(what, &counts, cases, |count| count > 0);
    }
}

/// [`grade`], for a fixture that pins no SDK's verdict
/// ([`Expect::AnyVerdict`]), each SDK that committed counted in `hits`.
fn check_certain_implies_exact(fixture: &Fixture, hits: &OracleHits) -> Result<(), TestCaseError> {
    let graded = grade(fixture);
    let failures = graded.failures(Expect::AnyVerdict);
    if !failures.is_empty() {
        return Err(TestCaseError::fail(format!(
            "{}\n{}",
            failures.join("\n"),
            fixture.describe()
        )));
    }
    hits.note(&graded);
    Ok(())
}

/// Driven through a manual [`TestRunner`] (rather than the `proptest!` macro)
/// so the run can prove it exercised the oracle: uncertain cases skip the
/// comparison, and a run where every case skipped would otherwise look like a
/// pass.
#[test]
fn certain_compile_order_matches_msbuild() {
    let mut runner = TestRunner::new(ProptestConfig {
        // 1,000 cases cost about five seconds; set
        // `BORZOI_COMPILE_ORDER_CASES` to sweep deeper.
        cases: std::env::var("BORZOI_COMPILE_ORDER_CASES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1000),
        source_file: Some(file!()),
        ..ProptestConfig::default()
    });
    let cases = runner.config().cases;
    let hits = OracleHits::default();
    runner
        .run(&fixture_strategy(), |fixture| {
            check_certain_implies_exact(&fixture, &hits)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    hits.assert_every_sdk_graded("generated cases reaching the oracle", cases);
}

/// An `Update` spec over three files only, so fragments repeat within a spec
/// and across consecutive specs, in spellings that are and are not their own
/// key (`Rooted` is the full path; the rest are not), with an escaped
/// fragment where the batch is left for certain.
fn batch_update_spec_strategy() -> impl Strategy<Value = UpdateSpec> {
    let spelling = prop_oneof![
        4 => Just(Spelling::Bare),
        3 => Just(Spelling::Rooted),
        1 => Just(Spelling::DotSlash),
        1 => Just(Spelling::Lower),
        1 => Just(Spelling::Escaped),
    ];
    prop_oneof![
        // One fragment, which cannot leave the batch past its first.
        5 => (0..3usize, spelling.clone()).prop_map(|file| UpdateSpec::Files(vec![file])),
        4 => proptest::collection::vec((0..3usize, spelling), 2..5).prop_map(UpdateSpec::Files),
        // `$(Src)`: `A.fs;A.fs` to MSBuild, and unset to the walk
        // ([`Group::Flip`]).
        1 => Just(UpdateSpec::Prop(0)),
    ]
}

/// A gate in the batch sweep: mostly none, else one MSBuild certainly skips,
/// one the walk cannot decide either way, or one it takes on an untrusted or
/// inexact read that MSBuild skips.
fn batch_cond_strategy() -> impl Strategy<Value = Cond> {
    prop_oneof![
        12 => Just(Cond::None),
        1 => Just(Cond::SwitchEq(false)),
        1 => Just(Cond::Undecided(true)),
        1 => Just(Cond::Undecided(false)),
        1 => Just(Cond::Flipped),
        1 => Just(Cond::ToolsetEmpty),
    ]
}

/// A run's group gate in the batch sweep: more often gated than an
/// operation, since a skipped or doubted group's `Update`s are what move the
/// batch apart from the walk's.
fn batch_group_cond_strategy() -> impl Strategy<Value = Cond> {
    prop_oneof![
        6 => Just(Cond::None),
        1 => Just(Cond::SwitchEq(false)),
        1 => Just(Cond::Undecided(true)),
        1 => Just(Cond::Flipped),
        1 => Just(Cond::ToolsetEmpty),
    ]
}

/// A run of consecutive `Update`s (each writing `CompileOrder` or only other
/// metadata) between `Include`s: MSBuild's batch of `Update`s, its strands
/// and what removing a fragment by its text leaves, are what this sweeps,
/// with each `Update`, and each run's group, perhaps under a gate
/// ([`batch_cond_strategy`]): an operation that does not run, or may not,
/// takes part in the batch otherwise.
fn batch_fixture_strategy() -> impl Strategy<Value = Fixture> {
    let update = prop_oneof![
        1 => (batch_update_spec_strategy(), (0..5usize), batch_cond_strategy())
            .prop_map(|(spec, order, cond)| ItemDecl::OrderUpdate {
                spec,
                order: OrderMeta {
                    attr: Some(OrderValue::Lit(order)),
                    children: Vec::new(),
                },
                cond,
            }),
        1 => (batch_update_spec_strategy(), batch_cond_strategy())
            .prop_map(|(spec, cond)| ItemDecl::Boundary(Boundary::GatedMetadataUpdate(spec, cond))),
    ];
    let include = (0..3usize).prop_map(|file| ItemDecl::Include {
        item_type: ItemType::Compile,
        spec: IncludeSpec::File(file, Spelling::Bare),
        order: OrderMeta::default(),
        cond: Cond::None,
    });
    // Two distinct files after the `Update`s, so every committed case has an
    // order to get wrong.
    let after = (0..3usize, 1..3usize).prop_map(|(first, step)| {
        [first, (first + step) % 3].map(|file| ItemDecl::Include {
            item_type: ItemType::Compile,
            spec: IncludeSpec::File(file, Spelling::Bare),
            order: OrderMeta::default(),
            cond: Cond::None,
        })
    });
    let run = (
        proptest::collection::vec(include, 0..2),
        proptest::collection::vec(update, 2..6),
        after,
    )
        .prop_map(|(before, updates, after)| {
            before
                .into_iter()
                .chain(updates)
                .chain(after)
                .collect::<Vec<_>>()
        });
    proptest::collection::vec((run, batch_group_cond_strategy()), 1..4).prop_map(|runs| Fixture {
        sdk_props: Vec::new(),
        project: std::iter::once(Group::Flip)
            .chain(
                runs.into_iter()
                    .map(|(items, cond)| Group::Items { cond, items }),
            )
            .collect(),
        sdk_targets: Vec::new(),
    })
}

/// [`certain_compile_order_matches_msbuild`] over runs of consecutive
/// `Update`s ([`batch_fixture_strategy`]), where the walk models MSBuild's
/// batch of them. How many cases commit is
/// [`batch_cases_often_commit`]'s, on a fixed sample.
#[test]
fn update_batches_match_msbuild() {
    let cases: u32 = std::env::var("BORZOI_COMPILE_ORDER_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        source_file: Some(file!()),
        ..ProptestConfig::default()
    });
    let hits = OracleHits::default();
    runner
        .run(&batch_fixture_strategy(), |fixture| {
            check_certain_implies_exact(&fixture, &hits)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    hits.assert_every_sdk_graded("batch cases reaching the oracle", cases);
}

/// [`update_batches_match_msbuild`] skips the cases the walk declines, so on
/// its own it could rot into grading (almost) nothing. Sample the strategy
/// deterministically, our walk only, and require that a fortieth commit to
/// an order of two or more distinct files, one a wrong batch could get
/// wrong (18 of the 400 do: an `Update` of two or more fragments, or the
/// unset `$(Src)`, declines the rest). The sample is fixed, so the count moves only with the
/// walk or the generator. Each SDK's layout is held to the floor on its own
/// ([`per_sdk`]).
#[test]
fn batch_cases_often_commit() {
    let total = 400;
    let counts = per_sdk(|sdk| {
        let mut runner = TestRunner::deterministic();
        let strategy = batch_fixture_strategy();
        let mut observable = 0;
        for _ in 0..total {
            let fixture = strategy
                .new_tree(&mut runner)
                .expect("generate fixture")
                .current();
            let (_laid, parsed) = write_and_parse(&fixture, sdk);
            let distinct: std::collections::HashSet<String> = parsed
                .items
                .iter()
                .map(|item| full_path(&item.include))
                .collect();
            if !parsed.items_uncertain && distinct.len() >= 2 {
                observable += 1;
            }
        }
        observable
    });
    assert_floor_per_sdk(
        "batch cases committed to an order of distinct files",
        &counts,
        total,
        |observable| observable * 40 >= total,
    );
}

/// The property above skips uncertain cases, so on its own it could rot into
/// testing (almost) nothing if the generator, or a regression, made
/// uncertainty the norm. Sample the strategy deterministically — our parser
/// only, no oracle — and require a healthy certain fraction under each SDK's
/// layout ([`per_sdk`]).
#[test]
fn most_generated_cases_are_certain() {
    let total = 200;
    let counts = per_sdk(|sdk| {
        let mut runner = TestRunner::deterministic();
        let strategy = fixture_strategy();
        let mut certain = 0;
        for _ in 0..total {
            let fixture = strategy
                .new_tree(&mut runner)
                .expect("generate fixture")
                .current();
            let (_laid, parsed) = write_and_parse(&fixture, sdk);
            if !parsed.items_uncertain {
                certain += 1;
            }
        }
        certain
    });
    // Every `Update` of two or more fragments declines (`update_may_strand`
    // in the evaluator), which costs this sample 23 cases: 91 of the 200 are
    // certain under every SDK. A floor that fails means the differential
    // property is barely exercising that SDK's oracle: rebalance the
    // generator weights or investigate an over-degrading evaluator.
    assert_floor_per_sdk("generated cases certain", &counts, total, |certain| {
        certain * 20 >= total * 9
    });
}

/// Deterministic end-to-end pin of the harness: a fixture certain by
/// construction whose answer is known, so a rotted plumbing (SDK layout, the
/// lifted target, the oracle op) fails here without depending on generator
/// luck. It crosses every bucket, an explicit `CompileBefore`, a bucketless
/// value (dropped), an `Update` in `Sdk.targets` that moves a project item,
/// and a cleanly-false gate MSBuild must also skip.
#[test]
fn known_certain_fixture_reaches_oracle_and_matches() {
    let order = |i| OrderMeta {
        attr: Some(OrderValue::Lit(i)),
        children: Vec::new(),
    };
    let include = |spec, order| ItemDecl::Include {
        item_type: ItemType::Compile,
        spec,
        order,
        cond: Cond::None,
    };
    let fixture = Fixture {
        sdk_props: vec![Group::Items {
            cond: Cond::None,
            items: vec![ItemDecl::Include {
                item_type: ItemType::CompileBefore,
                spec: IncludeSpec::File(4, Spelling::Bare),
                order: OrderMeta::default(),
                cond: Cond::None,
            }],
        }],
        project: vec![
            Group::Items {
                cond: Cond::SwitchEq(false),
                items: vec![include(
                    IncludeSpec::File(0, Spelling::Bare),
                    OrderMeta::default(),
                )],
            },
            Group::Items {
                cond: Cond::None,
                items: vec![
                    include(IncludeSpec::File(0, Spelling::Bare), order(4)),
                    include(IncludeSpec::File(1, Spelling::Bare), OrderMeta::default()),
                    include(IncludeSpec::File(2, Spelling::Rooted), order(7)),
                    include(IncludeSpec::File(3, Spelling::Bare), order(1)),
                ],
            },
        ],
        sdk_targets: vec![Group::Items {
            cond: Cond::None,
            items: vec![ItemDecl::OrderUpdate {
                spec: UpdateSpec::Files(vec![(1, Spelling::Lower)]),
                order: OrderMeta {
                    attr: Some(OrderValue::Lit(3)),
                    children: vec![(OrderValue::Lit(0), Cond::None)],
                },
                cond: Cond::None,
            }],
        }],
    };
    // Every SDK, each held to the same assertion: a per-SDK check outside
    // [`per_sdk`] because it asserts on each, and counts nothing.
    for sdk in &shared().sdks {
        let (laid, parsed) = write_and_parse(&fixture, sdk);
        let names = |paths: &[String]| -> Vec<String> {
            paths
                .iter()
                .map(|p| {
                    Path::new(p)
                        .strip_prefix(laid.proj.parent().expect("project dir"))
                        .unwrap_or_else(|_| panic!("{p} lies outside the project"))
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        };
        let expected = ["B.fs", "E.fs", "D.fs", "A.fs"];
        let theirs = sdk
            .oracle()
            .target_items(&laid.proj, "FSharpSourceCodeCompileOrder", "Compile")
            .expect("MSBuild evaluates the canary");
        assert_eq!(
            names(&theirs),
            expected,
            "SDK {}'s MSBuild oracle changed",
            sdk.version
        );
        assert!(
            !parsed.items_uncertain,
            "the canary must be certain: {:#?}",
            parsed.diagnostics
        );
        let ours: Vec<String> = parsed
            .items
            .iter()
            .map(|item| full_path(&item.include))
            .collect();
        assert_eq!(names(&ours), expected);
    }
}

/// Spellings the generator does not reach, held to the same property: each
/// corner either declines or matches MSBuild exactly. Its [`Commits`] records
/// which SDKs it commits under today, so a corner that starts declining is
/// seen rather than skipped. The project directory is `case<n>/proj`, and the
/// body follows [`Group::Flip`]'s property group.
const CORNERS: &[(&str, Commits)] = &[
    // Every case variant of the folded name moves.
    (
        r#"    <Compile Include="a.fs" />
    <Compile Include="B.fs" />
    <Compile Include="A.fs" />
    <Compile Update="A.FS" CompileOrder="CompileLast" />"#,
        Commits::EVERY_SDK,
    ),
    // Up out of the project directory and back in.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
    <Compile Update="../proj/B.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="./B.fs" />
    <Compile Update="$(MSBuildProjectDirectory)/../proj/./b.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    // MSBuild trims a spelling's trailing separators before combining it with
    // the project directory, so `/` names the project directory and `/..`
    // the root: the bucketless `/` stays out of the list. The `Update`
    // follows an `Include` spelling a trailing separator, which MSBuild's
    // versions key differently (#1195), so it declines, though here both
    // agree.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="/" CompileOrder="Middle" />
    <Compile Update="/.." CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // These three match through a trailing separator, which SDK 10.0.401
    // trims and SDK 8.0.425 keeps, so the two compile them in different
    // orders: they decline (#1195). They were certain only while this
    // differential graded one SDK's MSBuild.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="$(MSBuildProjectDirectory)" />
    <Compile Update="//" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="/" />
    <Compile Update="$(MSBuildProjectDirectory)/" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="sub/" />
    <Compile Update="sub" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // Batching (F3). A repeated fragment strands the one before it, which
    // then reaches the `A.fs` included after the `Update`: declined.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="A.fs;a.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#,
        Commits::NO_SDK,
    ),
    // An escape stops batching too: declined after a literal fragment...
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="B.fs;%41.fs" CompileOrder="CompileLast" />
    <Compile Include="B.fs" />
    <Compile Include="C.fs" />"#,
        Commits::NO_SDK,
    ),
    // ...but first in the spec it strands nothing, and the spec applies
    // unbatched, in document order.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="%41.fs;B.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#,
        Commits::EVERY_SDK,
    ),
    // A fragment written as its own full path is removed by that text, so
    // repeating it strands nothing; but only its key says so, and the walk
    // follows no batch keys: declined.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="$(MSBuildProjectDirectory)/A.fs;$(MSBuildProjectDirectory)/A.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#,
        Commits::NO_SDK,
    ),
    // `..` at the root stays at the root.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
    <Compile Update="/../../$(MSBuildProjectDirectory)/B.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    // .NET folds `é` and `É`, which the evaluator declines to decide; `ı` never
    // matches the ASCII `I`, which it commits to.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="é.fs" />
    <Compile Update="É.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="I.fs" />
    <Compile Update="ı.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    // Non-ASCII names that differ by an ASCII character need no folding.
    (
        r#"    <Compile Include="é.fs" />
    <Compile Include="é1.fs" />
    <Compile Update="É2.fs" CompileOrder="CompileFirst" />
    <Compile Update="é.fs" CompileOrder="CompileLast" />"#,
        Commits::EVERY_SDK,
    ),
    // `a:b.fs` is compared as written: its rooted spelling is another item to
    // an `Update`, and the evaluator, which keeps only the joined path,
    // declines.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="a:b.fs" />
    <Compile Update="$(MSBuildProjectDirectory)/a:b.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="a:b.fs" />
    <Compile Update="./a:b.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // MSBuild's batch of `Update`s takes only operations that run. Each of
    // these four skips `Z.fs` (or runs `A.fs;A.fs`), so `A.fs;A.fs` strands
    // `A.fs` with no batch pending and `B.fs;A.fs` strands `B.fs` with its
    // `CompileFirst`: MSBuild compiles `B.fs` first. A condition-false
    // `Update`:
    (
        r#"    <Compile Update="Z.fs" Visible="false" Condition="'$(Switch)' == 'false'" />
    <Compile Update="A.fs;A.fs" Visible="false" />
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // a group the walk takes on an untrusted read ([`Group::Flip`]):
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'on'"><Compile Update="Z.fs" Visible="false" /></ItemGroup>
  <ItemGroup>
    <Compile Update="A.fs;A.fs" Visible="false" />
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // a group the walk takes on an inexact read of a toolset property:
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(MSBuildStartupDirectory)' == ''"><Compile Update="Z.fs" Visible="false" /></ItemGroup>
  <ItemGroup>
    <Compile Update="A.fs;A.fs" Visible="false" />
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // a group the walk skips on an untrusted read, which MSBuild runs:
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'off'"><Compile Update="A.fs;A.fs" Visible="false" /></ItemGroup>
  <ItemGroup>
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // An undecided group whose only `Update` is certainly skipped changes
    // nothing, whichever way MSBuild takes it; but `B.fs;A.fs` may leave the
    // batch past its first fragment, which the walk does not follow.
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'off'"><Compile Update="Z.fs" Visible="false" Condition="'$(Switch)' == 'false'" /></ItemGroup>
  <ItemGroup>
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // MSBuild removes the rooted `A.fs` from the batch by its spelling, so
    // `A.fs;B.fs;B.fs` joins afresh and strands `B.fs`, and `C.fs;B.fs`
    // collides on it and strands `C.fs`: MSBuild compiles `C.fs` first.
    // Declined.
    (
        r#"    <Compile Update="$(MSBuildProjectDirectory)/A.fs;$(MSBuildProjectDirectory)/A.fs" Visible="false" />
    <Compile Update="A.fs;B.fs;B.fs" Visible="false" />
    <Compile Update="C.fs;B.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;C.fs" />"#,
        Commits::NO_SDK,
    ),
    // No `Update` here can leave the batch past its first fragment, however
    // its gate goes: one fragment each, or an item reference first. Certain.
    (
        r#"    <Compile Include="A.fs;B.fs" />
    <Compile Update="A.fs" CompileOrder="CompileLast" />
    <Compile Update="A.fs" Visible="false" Condition="'$(Flip)' == 'on'" />
    <Compile Update="@(Compile)" Visible="false" />
  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'off'">
    <Compile Update="B.fs" Visible="false" />"#,
        Commits::EVERY_SDK,
    ),
    // A trailing separator on the `Include`, then on the `Update`: SDK 10
    // matches, SDK 8 does not (#1195). Both decline.
    (
        r#"    <Compile Include="C.fs;A.fs/" />
    <Compile Update="A.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="C.fs;A.fs" />
    <Compile Update="A.fs/" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // Spellings MSBuild's versions key differently, found by codex on #1157,
    // which every SDK this differential grades holds to a decline. (Those
    // holding a NUL are #1224's acceptance cases.)
    // A `:` in the file name, which SDK 10.0.401 keys as written and SDK
    // 8.0.425 normalises (`PathIsInvalid`).
    (
        r#"    <Compile Include="B.fs;a:b.fs" />
    <Compile Update="./a:b.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // A rooted fragment holding a `(`, which SDK 8 escapes, so removing it by
    // its text strands it there.
    (
        r#"    <Compile Update="/tmp/A(x).fs;/tmp/A(x).fs" Link="a" />
    <Compile Update="B.fs;/tmp/A(x).fs" CompileOrder="CompileFirst" />
    <Compile Include="C.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // A corner our evaluator answers SDKs apart on, which is what shows the
    // synthetic layout reaches it as each SDK's and that a split verdict is
    // graded: `MSBuildAssemblyVersion` is `17.0` under SDK 8 and `18.0` under
    // SDK 10, so only SDK 8 takes the glob, which the harness resolves none
    // of, and declines; SDK 10 commits.
    (
        r#"    <Compile Include="A.fs;B.fs" />
    <Compile Include="*.fs" Condition="'$(MSBuildAssemblyVersion)' == '17.0'" />"#,
        Commits::from_major(10),
    ),
];

/// A metadatum's text in [`the_metadata_grid_declines_exactly_outside_the_no_throw_grammar`]:
/// its spelling, whether it lies in the no-throw grammar
/// (`rejection::metadata_cannot_throw`) as the walk reads it (a text it does
/// not read as MSBuild does is outside), and whether MSBuild throws
/// evaluating it on the grid's items, whose identities are four characters
/// long, and properties ([`METADATA_PROPERTIES`]).
struct MetadataText {
    text: &'static str,
    in_grammar: bool,
    throws: bool,
    /// Whether it is malformed, which MSBuild refuses as it collects an
    /// item's metadata references, before any condition: so the one throw a
    /// false-gated metadatum makes ([`FALSE_GATED_PLACEMENT`]).
    malformed: bool,
    /// Whether the walk reads it as MSBuild does in an attribute: one it
    /// does not is outside the grammar there, wherever its text lies.
    read_in_attributes: bool,
}

/// The texts of [`METADATA_TEXTS`] that lie in the grammar in an item
/// definition's metadatum alone: an unqualified reference to a modifier that is
/// a part of the item's own name. MSBuild keeps one there as text while it
/// expands the definition, and reads it off each item later, so it completes no
/// expression with the text around it.
const DEFINITION_ONLY_TEXTS: &[&str] = &[
    "%(Identity)",
    "%(Filename)",
    "%(Extension)",
    "a%(Filename)$(Plain)b",
    "$(Plain)\\%(filename).ilc.rsp",
    "$%(Filename)(Plain[9])",
];

/// The properties [`METADATA_TEXTS`] read: `Plain`, certain; `Flip`, which
/// the walk is not certain of ([`Group::Flip`]); `Refused`, which it does
/// not evaluate.
const METADATA_PROPERTIES: &str = "  </ItemGroup>\n  <PropertyGroup>\n    <Plain>x y</Plain>\n    <Refused>$([System.String]::Copy('x'))</Refused>\n  </PropertyGroup>\n  <ItemGroup>";

/// Every production of the no-throw grammar, and the forms outside it: reads
/// of properties the walk is not certain of, metadata reads, a literal `@`,
/// text the walk does not read, an item list's neighbours, transforms, item
/// functions and property functions that throw and that do not, a qualified
/// metadata reference, and the malformed openers.
const METADATA_TEXTS: &[MetadataText] = &[
    MetadataText {
        text: "x y",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Plain)",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Unset)",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(Identity)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(RecursiveDir)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(DefiningProjectName)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(Custom)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "a%(RecursiveDir)$(Plain)b",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile)",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile, ',')",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile,'x y')",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "a@(Other, ';')b",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "&#64;(Compile, ',')",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Missing, ',')",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Flip)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Refused)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Refused[9])",
        in_grammar: false,
        throws: true,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(Filename)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(Extension)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(FullPath)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "a%(Filename)$(Plain)b",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Plain)\\%(filename).ilc.rsp",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$%(Filename)(Plain[9])",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "x@y",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@$(Plain)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "a&lt;b",
        in_grammar: true,
        throws: false,
        malformed: false,
        read_in_attributes: false,
    },
    MetadataText {
        text: "&lt;@(Compile->Substring(0,5))",
        in_grammar: false,
        throws: true,
        malformed: false,
        read_in_attributes: false,
    },
    MetadataText {
        text: "@(Compile, '$(Plain)')",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile, '%(Filename)')",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile, '@(Other)')",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile, 'a&quot;b')",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@( Compile , ',' )",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile,  ',')",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile->'%(Filename)')",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile->Substring(0,5))",
        in_grammar: false,
        throws: true,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "@(Compile->Substring(0,1))",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$([System.String]::new('ab').Substring(0,5))",
        in_grammar: false,
        throws: true,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$([System.String]::Copy('ab'))",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Flip.Substring(0,9))",
        in_grammar: false,
        throws: true,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "%(Compile.Filename)",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "$(Plain[1)",
        in_grammar: false,
        throws: true,
        malformed: true,
        read_in_attributes: true,
    },
    MetadataText {
        text: "a%(b",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "a$(b",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
    MetadataText {
        text: "a@(b",
        in_grammar: false,
        throws: false,
        malformed: false,
        read_in_attributes: true,
    },
];

/// Where [`the_metadata_grid_declines_exactly_outside_the_no_throw_grammar`]
/// writes a metadatum holding `text` on an item of `item`: `Meta` as an
/// `Include`'s attribute or element, the attribute of an `Update` of an item
/// written just before it, or an item definition's element; the
/// `Include`'s namespace declaration, which MSBuild expands as a metadatum
/// and the walk does not read ([`NAMESPACE_PLACEMENT`]); and an `Include`'s
/// element under a false condition, whose properties MSBuild expands as it
/// collects the item's metadata references; an `Include` under a false
/// condition of its own or of its group, which design-time evaluation
/// evaluates; and an `Update` under either, whose metadata references
/// design-time evaluation collects ([`PARSE_ONLY_PLACEMENTS`]), as a
/// metadatum and as a namespace declaration (outside the grammar whatever it
/// holds, as on an `Include`). Remove items,
/// definitions under false gates, untaken `Choose` arms and targets throw on
/// none of the grid's texts in design-time evaluation (probed).
fn metadata_placements(item: &str, text: &str) -> [String; 11] {
    [
        format!("    <{item} Include=\"C.fs\" Meta=\"{text}\" />"),
        format!("    <{item} Include=\"C.fs\"><Meta>{text}</Meta></{item}>"),
        format!("    <{item} Include=\"D.fs\" />\n    <{item} Update=\"D.fs\" Meta=\"{text}\" />"),
        format!(
            "  </ItemGroup>\n  <ItemDefinitionGroup><{item}><Meta>{text}</Meta></{item}></ItemDefinitionGroup>\n  <ItemGroup>"
        ),
        format!("    <{item} Include=\"C.fs\" xmlns=\"{text}\" />"),
        format!("    <{item} Include=\"C.fs\"><Meta Condition=\"false\">{text}</Meta></{item}>"),
        format!("    <{item} Include=\"C.fs\" Condition=\"false\" Meta=\"{text}\" />"),
        format!(
            "  </ItemGroup>\n  <ItemGroup Condition=\"false\"><{item} Include=\"C.fs\" Meta=\"{text}\" /></ItemGroup>\n  <ItemGroup>"
        ),
        format!(
            "    <{item} Include=\"D.fs\" />\n    <{item} Update=\"D.fs\" Condition=\"false\" Meta=\"{text}\" />"
        ),
        format!(
            "    <{item} Include=\"D.fs\" />\n  </ItemGroup>\n  <ItemGroup Condition=\"false\"><{item} Update=\"D.fs\" Meta=\"{text}\" /></ItemGroup>\n  <ItemGroup>"
        ),
        format!(
            "    <{item} Include=\"D.fs\" />\n    <{item} Update=\"D.fs\" Condition=\"false\" xmlns=\"{text}\" />"
        ),
    ]
}

/// The index of [`metadata_placements`]' namespace declaration: outside the
/// grammar in the project whatever it holds, and not drawn in the SDK, where
/// a declaration the walk does not read is outside this claim.
const NAMESPACE_PLACEMENT: usize = 4;

/// The indices of [`metadata_placements`]' places that write the text as an
/// attribute's value: the rest write it as an element's.
const ATTRIBUTE_PLACEMENTS: [usize; 8] = [0, 2, NAMESPACE_PLACEMENT, 6, 7, 8, 9, 10];

/// The error MSBuild rejects a project with where it cannot evaluate an
/// expression: the code a throwing metadatum's rejection carries.
const EVALUATION_ERROR: &str = "MSB4184";

/// The error MSBuild's loader refuses an item list in an item definition's
/// metadatum with, before any evaluation.
const LOADER_LIST_ERROR: &str = "MSB4164";

/// The index of [`metadata_placements`]' false-gated metadatum.
const FALSE_GATED_PLACEMENT: usize = 5;

/// The indices of [`metadata_placements`]' places MSBuild expands the
/// properties of, as it collects metadata references, but evaluates nothing
/// at: a false-gated metadatum and a false-gated `Update`. A malformed text
/// throws there; no other.
const PARSE_ONLY_PLACEMENTS: [usize; 4] = [FALSE_GATED_PLACEMENT, 8, 9, 10];

/// The item metadata the walk passes without knowing its value is a closed
/// grammar ([`METADATA_TEXTS`]), so a project whose own item metadata may make
/// MSBuild throw declines (`rejection::judge_metadata_text`). Every text, at
/// every place ([`metadata_placements`]), on a Compile item and on an item of
/// another type, in the project and in its SDK:
///
/// - in the project, one in the grammar commits under every SDK, its order
///   graded against each; one outside it declines under every SDK by
///   withdrawing the project (a rejection, not only an uncertain order),
///   claiming no certain rejection where the SDK's MSBuild accepts it; and one that
///   throws is rejected by every SDK's MSBuild, which shows the place
///   evaluates the text it holds (but for an item list in a definition's
///   metadatum, which the loader refuses before any evaluation);
/// - in the SDK, the walk keeps the assumption that SDK content does not
///   throw on the values it is given (#1094): one that throws is out of the
///   claim and not drawn there, and the rest commit under every SDK, their
///   order graded against each, but for an item list read, which the walk's
///   item-list reading judges, held only to certain-implies-exact.
#[test]
fn the_metadata_grid_declines_exactly_outside_the_no_throw_grammar() {
    let mut failures = Vec::new();
    for meta in METADATA_TEXTS {
        for item in ["Compile", "Other"] {
            for in_sdk in [false, true] {
                if in_sdk && meta.throws {
                    continue;
                }
                for (index, placement) in
                    metadata_placements(item, meta.text).into_iter().enumerate()
                {
                    // The last placement is an item definition's, whose
                    // metadata MSBuild refuses an item list in, however
                    // spelt: outside the grammar in the project, and the
                    // loader's to judge in the SDK.
                    let reads_a_list = meta.text.contains("@(") || meta.text.contains("&#64;(");
                    let definition_reads_a_list = index == 3 && reads_a_list;
                    // One spelt with a reference, in the SDK, is the loader's
                    // gap (#1256), which checks the raw source: out of this
                    // claim, and not drawn.
                    if in_sdk && definition_reads_a_list && meta.text.contains("&#64;(") {
                        continue;
                    }
                    // The SDK draws the evaluated places and the
                    // false-gated metadatum; the namespace declaration and the
                    // gated items are the project's.
                    if in_sdk && index >= NAMESPACE_PLACEMENT && index != FALSE_GATED_PLACEMENT {
                        continue;
                    }
                    let placed: &'static str = Box::leak(placement.into_boxed_str());
                    let base: &'static str = Box::leak(
                        format!("{METADATA_PROPERTIES}\n    <Compile Include=\"B.fs;A.fs\" />")
                            .into_boxed_str(),
                    );
                    let fixture = if in_sdk {
                        Fixture {
                            sdk_props: vec![Group::Raw(placed)],
                            project: vec![Group::Flip, Group::Raw(base)],
                            sdk_targets: Vec::new(),
                        }
                    } else {
                        let body: &'static str =
                            Box::leak(format!("{base}\n{placed}").into_boxed_str());
                        Fixture {
                            sdk_props: Vec::new(),
                            project: vec![Group::Flip, Group::Raw(body)],
                            sdk_targets: Vec::new(),
                        }
                    };
                    let in_definition = index == 3 && DEFINITION_ONLY_TEXTS.contains(&meta.text);
                    let in_grammar = (meta.in_grammar || in_definition)
                        && (meta.read_in_attributes || !ATTRIBUTE_PLACEMENTS.contains(&index))
                        && !definition_reads_a_list
                        && index != NAMESPACE_PLACEMENT
                        && index != 10;
                    let expect = match (in_sdk, in_grammar) {
                        (true, _) if definition_reads_a_list => Expect::AnyVerdict,
                        (_, true) => Expect::Commits(Commits::EVERY_SDK),
                        (false, false) => Expect::Commits(Commits::NO_SDK),
                        // An item list read in SDK metadata is the walk's
                        // item-list reading's to judge, not this claim's.
                        (true, false) if reads_a_list => Expect::AnyVerdict,
                        (true, false) => Expect::Commits(Commits::EVERY_SDK),
                    };
                    let side = if in_sdk { "SDK" } else { "project" };
                    let failed = grade(&fixture).failures(expect);
                    if !failed.is_empty() {
                        failures.push(format!(
                            "{:?} in the {side}, on {item}: {failed:?}\n{placed}",
                            meta.text
                        ));
                    }
                    // Design-time MSBuild's verdict on every cell, the SDK's
                    // included, is predicted: an item list in a definition's
                    // metadatum is the loader's refusal (MSB4164), whatever
                    // the list (but a malformed opener, which is text); a throwing text is an expression MSBuild
                    // cannot evaluate (MSB4184) wherever it evaluates it,
                    // and at a place it only parses ([`PARSE_ONLY_PLACEMENTS`])
                    // only a malformed one is, the rest evaluating cleanly
                    // there; every other cell evaluates. The rejection is
                    // design-time evaluation's ([`msbuild_rejects`]).
                    // A malformed opener (`a@(b`) is text to MSBuild, no list.
                    let forms_a_list = meta
                        .text
                        .split("@(")
                        .skip(1)
                        .chain(meta.text.split("&#64;(").skip(1))
                        .any(|rest| rest.contains(')'));
                    let predicted = if definition_reads_a_list && forms_a_list {
                        Some(LOADER_LIST_ERROR)
                    } else if meta.throws
                        && (!PARSE_ONLY_PLACEMENTS.contains(&index) || meta.malformed)
                    {
                        Some(EVALUATION_ERROR)
                    } else {
                        None
                    };
                    for (version, code, ours) in msbuild_rejects(&fixture) {
                        if code.as_deref() != predicted {
                            failures.push(format!(
                                "{:?} in the {side}, on {item}: MSBuild {version} gives \
                                 {code:?} in design-time evaluation, not {predicted:?}\n{placed}",
                                meta.text
                            ));
                        }
                        // Where design-time MSBuild rejects the project, a
                        // commit is wrong however the build grades its order,
                        // and a decline of the order alone too: the walk
                        // withdraws the project. Where it evaluates it, the
                        // walk claims no certain rejection.
                        if code.is_some() && ours.is_none() {
                            failures.push(format!(
                                "{:?} in the {side}, on {item}: MSBuild {version} rejects \
                                 it in design-time evaluation, and the walk does not \
                                 withdraw the project\n{placed}",
                                meta.text
                            ));
                        }
                        if code.is_none() && ours == Some(RejectionCertainty::Certain) {
                            failures.push(format!(
                                "{:?} in the {side}, on {item}: MSBuild {version} accepts \
                                 it, and the walk claims it rejects it\n{placed}",
                                meta.text
                            ));
                        }
                        // Outside the grammar the walk withdraws the
                        // project, not the compile order alone.
                        if !in_sdk && !in_grammar && ours.is_none() {
                            failures.push(format!(
                                "{:?} in the project, on {item}: SDK {version}'s walk \
                                 declines the order and does not withdraw the \
                                 project\n{placed}",
                                meta.text
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The properties [`the_metadata_reach_grid_claims_certain_only_where_msbuild_evaluates`]
/// reads: `Plain`, certain, whose indexer `[9]` throws; `Maybe`, which MSBuild
/// sets to `x` and the walk may leave unset; `Gone`, which MSBuild leaves unset
/// and the walk may set to `x` (both behind `'É' == 'é'`, true to MSBuild and
/// undecided to the walk); `Missing` is never set.
const REACH_PROPERTIES: &str = "  </ItemGroup>\n  <PropertyGroup>\n    <Plain>x y</Plain>\n    <Maybe Condition=\"'É' == 'é'\">x</Maybe>\n    <Gone Condition=\"'É' != 'é'\">x</Gone>\n  </PropertyGroup>\n  <ItemGroup>";

/// Whether the walk claims a metadatum MSBuild throws on only where MSBuild
/// evaluates it. Per-item batching decides whether a metadatum is evaluated
/// at all: an item whose metadata read item metadata (`%(…)`), in a
/// sibling or in its namespace declaration, evaluates them once per item, so
/// not at all for an `Include` that names none. So every combination of:
///
/// - the item's namespace declaration: none, a literal, `%(Identity)`,
///   `%(Other)`, `$(Plain)`;
/// - a sibling metadatum reading item metadata, as an attribute or a child,
///   or none;
/// - the item's spec: certainly empty (`$(Missing)`), certainly not
///   (`C.fs`), and undecided to the walk, non-empty (`$(Maybe)`) or empty
///   (`$(Gone)`) to MSBuild;
/// - the metadatum's text, throwing (`$(Plain[9])`) or clean, as an
///   attribute or a child;
/// - the operation: an `Include`, an `Update` (of an item written before it)
///   and a `Remove`, in a true group and in a false one;
///
/// is held to design-time MSBuild (`msbuild_rejects`): where it rejects the
/// project, the walk withdraws it; where it evaluates it, the walk claims no
/// certain rejection. The cells are generated, so codex's witness
/// (`<I Include="$(Missing)" xmlns="%(Identity)" M="$(P[9])"/>`, #1263) is
/// among them, which the test checks.
#[test]
fn the_metadata_reach_grid_claims_certain_only_where_msbuild_evaluates() {
    let namespaces = [
        "",
        " xmlns=\"urn:x\"",
        " xmlns=\"%(Identity)\"",
        " xmlns=\"%(Other)\"",
        // A plain item list, which batches nothing: an over-decline of
        // certainty the grid draws (#1253).
        " xmlns=\"@(Compile)\"",
        " xmlns=\"$(Plain)\"",
        // Spellings MSBuild reads again as XML, to `%(Identity)`.
        " xmlns=\"%&lt;!--x--&gt;(Identity)\"",
        " xmlns=\"&amp;#37;(Identity)\"",
    ];
    // A sibling reading item metadata: `(attribute, child)`.
    let references = [
        ("", ""),
        (" R=\"%(Identity)\"", ""),
        ("", "<R>%(Identity)</R>"),
    ];
    let specs = ["$(Missing)", "C.fs", "$(Maybe)", "$(Gone)"];
    let texts = ["$(Plain[9])", "x"];
    let mut failures = Vec::new();
    let mut cells = BTreeSet::new();
    let (mut rejected, mut accepted, mut claimed, mut fixtures) = (0u32, 0u32, 0u32, 0u32);
    let mut controls = 0u32;
    for xmlns in namespaces {
        for (reference_attribute, reference_child) in references {
            for spec in specs {
                for text in texts {
                    for as_child in [false, true] {
                        for operation in ["Include", "Update", "Remove"] {
                            for group_true in [true, false] {
                                let (attribute, child) = if as_child {
                                    (String::new(), format!("<M>{text}</M>"))
                                } else {
                                    (format!(" M=\"{text}\""), String::new())
                                };
                                let children = format!("{reference_child}{child}");
                                let item = if children.is_empty() {
                                    format!(
                                        "<Other {operation}=\"{spec}\"{xmlns}{reference_attribute}{attribute} />"
                                    )
                                } else {
                                    format!(
                                        "<Other {operation}=\"{spec}\"{xmlns}{reference_attribute}{attribute}>{children}</Other>"
                                    )
                                };
                                cells.insert(item.clone());
                                // The item an `Update` or a `Remove` may match.
                                let seed = if operation == "Include" {
                                    ""
                                } else {
                                    "<Other Include=\"C.fs\" />"
                                };
                                let group = if group_true {
                                    ""
                                } else {
                                    " Condition=\"false\""
                                };
                                let body = format!(
                                    "{REACH_PROPERTIES}\n    {seed}\n  </ItemGroup>\n  <ItemGroup{group}>{item}</ItemGroup>\n  <ItemGroup>"
                                );
                                let fixture = project_fixture(&body);
                                fixtures += 1;
                                for (version, code, ours) in msbuild_rejects(&fixture) {
                                    match (&code, ours) {
                                        (Some(_), None) => failures.push(format!(
                                            "MSBuild {version} rejects ({code:?}), and the walk \
                                             does not withdraw the project: group {group_true}, {item}"
                                        )),
                                        (None, Some(RejectionCertainty::Certain)) => failures.push(format!(
                                            "MSBuild {version} evaluates it, and the walk claims \
                                             a certain rejection: group {group_true}, {item}"
                                        )),
                                        _ => {}
                                    }
                                    if code.is_some() {
                                        rejected += 1;
                                    } else {
                                        accepted += 1;
                                    }
                                    if code.is_some() && ours == Some(RejectionCertainty::Certain) {
                                        claimed += 1;
                                    }
                                    // The control: a throwing metadatum on an
                                    // item naming one, read by nothing, in a
                                    // true group, is a certain rejection, an
                                    // evaluation error, not the loader's.
                                    let control = xmlns.is_empty()
                                        && reference_attribute.is_empty()
                                        && reference_child.is_empty()
                                        && spec == "C.fs"
                                        && text == "$(Plain[9])"
                                        && operation == "Include"
                                        && group_true;
                                    if control {
                                        controls += 1;
                                        if code.as_deref() != Some("MSB4184")
                                            || ours != Some(RejectionCertainty::Certain)
                                        {
                                            failures.push(format!(
                                                "control: MSBuild {version} gives {code:?}, the \
                                                 walk {ours:?}: {item}"
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let witness = "<Other Include=\"$(Missing)\" xmlns=\"%(Identity)\" M=\"$(Plain[9])\" />";
    assert!(
        cells.contains(witness),
        "the generator draws codex's witness: {witness}"
    );
    eprintln!(
        "metadata reach grid: {} items in {fixtures} fixtures; per SDK verdict: {rejected} \
         rejected, {accepted} evaluated, {claimed} rejections claimed certain",
        cells.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Each side of the contract is exercised, the certain claim too.
    assert!(
        rejected > 0 && accepted > 0 && claimed > 0,
        "{rejected} / {accepted} / {claimed}"
    );
    // The control, attribute and child, under every SDK.
    assert_eq!(
        controls,
        2 * shared().sdks.len() as u32,
        "the control cells"
    );
}

/// MSBuild expands a metadatum's metadata before its properties, in the text
/// the metadata expanded to, so a metadata read may complete a property
/// expression with the text after it: with `Dollar="$"`, `%(Dollar)(Plain[9])`
/// is `$(Plain[9])`, which throws. No metadata read is in the grammar, so the
/// project declines, and every SDK's MSBuild rejects it.
#[test]
fn a_metadata_read_may_complete_a_property_expression() {
    let fixture = project_fixture(&format!(
        "{METADATA_PROPERTIES}\n    <Other Include=\"C.fs\" Dollar=\"$\" Meta=\"%(Dollar)(Plain[9])\" />"
    ));
    let failed = grade(&fixture).failures(Expect::Commits(Commits::NO_SDK));
    assert!(failed.is_empty(), "{failed:?}");
    for (version, code, ours) in msbuild_rejects(&fixture) {
        assert_eq!(
            code.as_deref(),
            Some(EVALUATION_ERROR),
            "SDK {version}'s MSBuild"
        );
        assert!(
            ours.is_some(),
            "SDK {version}'s walk does not withdraw the project"
        );
    }
}

/// An item definition's metadatum naming the item it is read off
/// ([`DEFINITION_ONLY_TEXTS`]'s references) makes no SDK's MSBuild throw,
/// whatever the item is called: each hostile file name as an identity spelt
/// with escapes and as written, under every text below, evaluates wherever the
/// project with a literal in the metadatum's place does, and the walk
/// withdraws neither.
#[test]
fn an_item_s_name_never_makes_a_definition_s_metadatum_throw() {
    const TEXTS: &[&str] = &[
        "%(Identity)",
        "%(Filename)",
        "%(Extension)",
        "$(Plain)\\%(Filename)$(Plain)",
        "$%(Filename)(Plain[9])",
        "$%(Identity)(Plain[9])",
        "%(Extension)%(Filename)",
    ];
    let project = |identity: &str, text: &str| {
        let identity = identity
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('"', "&quot;");
        project_fixture(&format!(
            "{METADATA_PROPERTIES}\n  </ItemGroup>\n  <ItemDefinitionGroup><Other><Meta>{text}</Meta></Other></ItemDefinitionGroup>\n  <ItemGroup>\n    <Other Include=\"{identity}\" />"
        ))
    };
    let mut names: Vec<String> = hostile::name::as_text("Stem", ".fs")
        .into_iter()
        .map(|entry| entry.value)
        // XML holds no control character but these three.
        .filter(|name| !name.contains(|c: char| c.is_control() && !matches!(c, '\t' | '\n' | '\r')))
        .collect();
    names.extend(names.clone().iter().map(|name| escape(name)));
    // A name that would complete an expression with the text around it, as
    // written and across the two parts of it, and one holding a NUL.
    names.extend(["(Plain[9]).$", "b$.fs", "%24(Plain[9]).fs", "abc%00def.fs"].map(str::to_owned));
    names.sort();
    names.dedup();
    let mut evaluated = 0;
    let mut failures = Vec::new();
    for name in &names {
        let literal = msbuild_rejects(&project(name, "literal"));
        for text in TEXTS {
            for ((version, without, plain), (_, with, ours)) in
                literal.iter().zip(msbuild_rejects(&project(name, text)))
            {
                // A name MSBuild or the walk stops on by itself says nothing
                // of the metadatum.
                if without.is_some() || plain.is_some() {
                    continue;
                }
                evaluated += 1;
                if with.is_some() || ours.is_some() {
                    failures.push(format!(
                        "SDK {version}, {text:?} of {name:?}: MSBuild {with:?}, the walk {ours:?}"
                    ));
                }
            }
        }
    }
    eprintln!(
        "definition name metadata: {evaluated} evaluated, {} names",
        names.len()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures[..failures.len().min(20)].join("\n")
    );
    assert!(evaluated >= 500, "too few names evaluate: {evaluated}");
}

/// The spellings a Compile `Update` declines on (`item_spec`'s
/// `key_is_version_dependent`) are a closed set: an identity ending in `/` or
/// `\`. This grid makes each, on each side of the match (the `Include`, the
/// `Update`), against an `Update` writing the order, and holds each to a
/// decline: SDK 10.0.401 trims the separator and SDK 8.0.425 keeps it, so a
/// certain order would be one SDK's (#1195). A decline is the evaluator's
/// alone, whichever MSBuild grades it.
#[test]
fn trailing_separators_decline_an_order_update() {
    let mut failures = Vec::new();
    for spelling in [Spelling::TrailingSlash, Spelling::TrailingBackslash] {
        let lossy = spelling.of(0);
        let plain = Spelling::Bare.of(0);
        for (include, update) in [(&lossy, &plain), (&plain, &lossy)] {
            let body = format!(
                "    <Compile Include=\"{}\" />\n    <Compile Include=\"{include}\" />\n    <Compile Update=\"{update}\" CompileOrder=\"CompileFirst\" />",
                Spelling::Bare.of(1)
            );
            let fixture = Fixture {
                sdk_props: Vec::new(),
                project: vec![Group::Raw(Box::leak(body.clone().into_boxed_str()))],
                sdk_targets: Vec::new(),
            };
            let departures = grade(&fixture).failures(Expect::Commits(Commits::NO_SDK));
            if !departures.is_empty() {
                failures.push(format!(
                    "{departures:?}, though MSBuild's versions match it differently:\n{body}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn corners_decline_or_match_msbuild() {
    // Every corner is graded, and every failure reported, before the test
    // fails: one SDK's departure hides no other. Each SDK's verdict is held to
    // the corner's [`Commits`], so one SDK's commit stands for no other's.
    let mut failures = Vec::new();
    for (index, &(body, commits)) in CORNERS.iter().enumerate() {
        let fixture = Fixture {
            sdk_props: Vec::new(),
            project: vec![Group::Flip, Group::Raw(body)],
            sdk_targets: Vec::new(),
        };
        let departures = grade(&fixture).failures(Expect::Commits(commits));
        if !departures.is_empty() {
            failures.push(format!("corner {index}: {departures:?}\n{body}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// MSBuild's stranded-prefix bug, pinned so that an upstream fix is seen: an
/// `Update` spec that names `A.fs` twice abandons batching at the second
/// fragment, strands the first (removed under `A.fs`, stored under its full
/// path), and the stranded fragment applies again at the end of the
/// evaluation — to the `A.fs` `Include`d *after* the `Update` too. In document
/// order only the first `A.fs` moves last (`A.fs B.fs A.fs`, the second `A.fs`
/// first); MSBuild moves both (`B.fs A.fs A.fs`). The evaluator declines.
///
/// If this starts failing on the MSBuild side, upstream has fixed the bug and
/// the decline (`DiagnosticKind::StrandedUpdatePrefix`) can be reconsidered.
#[test]
fn stranded_update_prefix_reaches_a_later_include() {
    let body = r#"    <Compile Include="A.fs" />
    <Compile Update="A.fs;./A.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#;
    let fixture = Fixture {
        sdk_props: Vec::new(),
        project: vec![Group::Raw(body)],
        sdk_targets: Vec::new(),
    };
    // Every SDK, each held to the same assertion: a per-SDK check outside
    // [`per_sdk`] because it asserts on each, and counts nothing.
    for sdk in &shared().sdks {
        let (laid, parsed) = write_and_parse(&fixture, sdk);
        let theirs = sdk
            .oracle()
            .target_items(&laid.proj, "FSharpSourceCodeCompileOrder", "Compile")
            .expect("MSBuild evaluates the canary");
        let dir = laid
            .proj
            .parent()
            .expect("project dir")
            .to_string_lossy()
            .into_owned();
        let names: Vec<&str> = theirs
            .iter()
            .map(|p| p.strip_prefix(&dir).expect("inside the project"))
            .collect();
        assert_eq!(
            names,
            ["/B.fs", "/A.fs", "/A.fs"],
            "SDK {}'s MSBuild no longer strands the prefix: reconsider StrandedUpdatePrefix",
            sdk.version
        );
        assert!(parsed.items_uncertain, "{:#?}", parsed.diagnostics);
        assert!(
            parsed.diagnostics.iter().any(|d| matches!(
                d.kind,
                borzoi_msbuild::DiagnosticKind::StrandedUpdatePrefix { .. }
            )),
            "{:#?}",
            parsed.diagnostics
        );
    }
}
