//! Generative differential: **certainty implies exactness** for the
//! package/framework dependency capture.
//!
//! `fsproj_packageref_diff` pins hand-written fixtures; this harness instead
//! *generates* small random projects plus a synthetic SDK, evaluates each with
//! our walker, reads the `PackageReference` and `FrameworkReference` lists
//! through its probe, and holds each exact list to MSBuild's evaluation of the
//! same synthetic SDK through `MSBuildSDKsPath`: its identities, and every
//! metadatum a row does not mark unknown. A list that is not exact makes no
//! claim, so it is skipped (a separate sanity test bounds how often that may
//! happen, because a property that always skips silently tests nothing).
//!
//! This is the mechanical enforcement of the certainty envelope: the flag's
//! soundness is maintained by many scattered "degrade here" sites, and this
//! property catches the class of bug where deleting or gating one of them
//! leaves us claiming certainty for an evaluation MSBuild disagrees with.
//!
//! Scope caveat: the oracle sees MSBuild's *evaluation-time* item view, so
//! restore-level semantics (CPM version application, `GlobalPackageReference`
//! conversion by `NuGet.targets`) are out of reach here. The generator still
//! emits CPM items — they must degrade the set to uncertain, and the sanity
//! test would notice if uncertainty became the norm — but a wrongly-*certain*
//! CPM capture whose evaluation items match MSBuild's would not be caught.
//! That end of the envelope belongs to the future restore-level oracle.
//!
//! The generated space deliberately stays inside constructs the unit and
//! fixture differentials already pin one-by-one (literal and `$(…)` items,
//! helper `@(…)` lists, attribute/child `Version`, defined/undefined-property
//! conditions, SDK/project property interleavings) — the value added here is
//! the *combinations*, especially across the SDK/project boundary. The one
//! exception is a value or identity spelt so that MSBuild reads it apart from
//! its text (`ODD_ATTRIBUTES`, `ODD_BODIES`, `ODD_IDS`: padding, a backslash,
//! what the XML layer touches, a body MSBuild reads as inner XML), which the
//! capture must read as MSBuild does or decline.
//!
//! MSBuild is the resident oracle (`itemsMeta`), its default SDK resolver
//! pointed at the synthetic SDK (`--sdks-path`), so a case costs milliseconds
//! rather than a `dotnet msbuild` launch; this runs under `nix develop`
//! (offline SDK) like the sibling differential tests.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::common;

use crate::common::{assert_rows_match, parse_package_lists};
use borzoi_msbuild::test_support::EvaluationReads;
use borzoi_msbuild::{SdkPaths, SdkResolution, SdkResolveError};
use common::Oracle;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};

// ---------------------------------------------------------------------------
// Fixture model. Everything renders from small index pools so shrinking is
// meaningful and the XML stays well-formed by construction.
// ---------------------------------------------------------------------------

const PROP_NAMES: [&str; 3] = ["VerA", "VerB", "PkgFlag"];
const IDS: [&str; 3] = ["Alpha", "Beta", "Gamma"];
const LITERALS: [&str; 3] = ["1.0", "2.0", "3.0-pre"];

/// Spellings of a value as an attribute that MSBuild reads apart from the
/// XML reader's value or from its own text, each of which the capture must
/// read as MSBuild does or decline (#642): a backslash, which MSBuild's Unix
/// path fixup may rewrite (`/tmp` exists wherever the oracle runs); padding,
/// which MSBuild keeps; a tab, line break or entity, which MSBuild reads as
/// written where XML's attribute normalisation would not; and a `<` (an
/// encoded CDATA section), which makes MSBuild parse the value as XML.
const ODD_ATTRIBUTES: [&str; 9] = [
    "\\tmp\\1.0",
    "1.0\\x",
    "%24(foo)\\x",
    " 1.0 ",
    "1.0\t",
    "1\n.0",
    "&lt;![CDATA[1.0]]&gt;",
    "1.0&#9;",
    "a&amp;b",
];

/// Spellings of a value as element content, as [`ODD_ATTRIBUTES`]: what only
/// a body can hold (an element or processing instruction, which MSBuild reads
/// as inner XML; a CRLF, which it keeps; CDATA; comments), and the padding
/// and backslashes an attribute can.
const ODD_BODIES: [&str; 10] = [
    "<n>1.0</n>",
    "1.0<?p q?>",
    "1.0\r\n",
    "1\r\n.0",
    "1\r.0",
    "<![CDATA[1.0]]>",
    "\n      1.0\n    ",
    "a&amp;b&#9;c",
    "<!-- c -->1.0",
    "\\tmp\\1.0",
];

/// A `$(…)`-expandable value position.
#[derive(Debug, Clone, Copy)]
enum Value {
    Lit(usize),
    Prop(usize),
    /// One of [`ODD_ATTRIBUTES`] in an attribute, [`ODD_BODIES`] in a body.
    Odd(usize),
}

impl Value {
    /// The value as an attribute's text.
    fn render(self) -> String {
        match self {
            Value::Lit(i) => LITERALS[i].to_string(),
            Value::Prop(i) => format!("$({})", PROP_NAMES[i]),
            Value::Odd(i) => ODD_ATTRIBUTES[i % ODD_ATTRIBUTES.len()].to_string(),
        }
    }

    /// The value as element content.
    fn render_body(self) -> String {
        match self {
            Value::Odd(i) => ODD_BODIES[i % ODD_BODIES.len()].to_string(),
            other => other.render(),
        }
    }
}

/// A `Condition` attribute. `Switch` is always defined (`true`, first SDK
/// group) so the `SwitchEq` variants evaluate cleanly; `NeverSet` is never
/// written anywhere, so both `Undef*` variants lean on an undefined property
/// and must degrade whatever package decision they gate.
#[derive(Debug, Clone, Copy)]
enum Cond {
    None,
    SwitchEq(bool),
    UndefEmpty,
    UndefEqTrue,
}

impl Cond {
    fn render(self) -> String {
        match self {
            Cond::None => String::new(),
            Cond::SwitchEq(want) => {
                format!(" Condition=\"'$(Switch)' == '{want}'\"")
            }
            Cond::UndefEmpty => " Condition=\"'$(NeverSet)' == ''\"".to_string(),
            Cond::UndefEqTrue => " Condition=\"'$(NeverSet)' == 'true'\"".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PropWrite {
    name: usize,
    value: Value,
    cond: Cond,
}

#[derive(Debug, Clone, Copy)]
enum Identity {
    Id(usize),
    TwoIds(usize, usize),
    Prop(usize),
    /// `@(HelperPkg)` — consumes whatever helper items precede it.
    Helper,
    /// One of [`ODD_IDS`].
    Odd(usize),
}

impl Identity {
    fn render(self) -> String {
        match self {
            Identity::Id(i) => IDS[i].to_string(),
            Identity::TwoIds(a, b) => format!("{};{}", IDS[a], IDS[b]),
            Identity::Prop(i) => format!("$({})", PROP_NAMES[i]),
            Identity::Helper => "@(HelperPkg)".to_string(),
            Identity::Odd(i) => ODD_IDS[i].to_string(),
        }
    }
}

/// Identities outside a package id's shape that MSBuild may read apart from
/// their text (#642): a backslash its Unix path fixup may rewrite, and an
/// escaped one.
const ODD_IDS: [&str; 3] = ["\\tmp\\Alpha", "Alpha\\x", "%5ctmp%5cAlpha"];

/// The `Version` metadatum on a `PackageReference Update`: absent, an explicit
/// empty *clear* (`Version=""`), or a value.
#[derive(Debug, Clone, Copy)]
enum UpdateVersion {
    Absent,
    Clear,
    Val(Value),
}

#[derive(Debug, Clone, Copy)]
enum VersionSpec {
    /// No version at all — a versionless `PackageReference` is a deliberate
    /// conservative-uncertainty case, so this is generated rarely.
    Absent,
    Attr(Value),
    Child(Value),
}

#[derive(Debug, Clone, Copy)]
enum ItemDecl {
    Package {
        identity: Identity,
        version: VersionSpec,
        cond: Cond,
    },
    Framework {
        identity: Identity,
        cond: Cond,
    },
    /// `<HelperPkg …>` — feeds later `@(HelperPkg)` consumers.
    Helper {
        id: usize,
        version: Option<Value>,
        /// A `PrivateAssets`, whose absence on a copy makes no cause of its
        /// own (a copy without `Version` is versionless).
        private_assets: Option<Value>,
        cond: Cond,
    },
    /// `<PackageReference Update="…" …>` — merges onto every prior matching
    /// `Include` (dropped if none), exercising the Include+Update collapse,
    /// including an explicit `Version=""` *clear*.
    PackageUpdate {
        identity: Identity,
        version: UpdateVersion,
        version_override: Option<Value>,
        private_assets: bool,
        cond: Cond,
    },
    /// CPM inputs: conservative uncertainty by design (rare; see module doc).
    CpmVersion {
        id: usize,
        version: Value,
    },
    CpmGlobal {
        id: usize,
        version: Value,
    },
}

impl ItemDecl {
    fn render(self, out: &mut String) {
        match self {
            ItemDecl::Package {
                identity,
                version,
                cond,
            } => {
                let id = identity.render();
                let cond = cond.render();
                match version {
                    VersionSpec::Absent => {
                        let _ = writeln!(out, r#"    <PackageReference Include="{id}"{cond} />"#);
                    }
                    VersionSpec::Attr(v) => {
                        let v = v.render();
                        let _ = writeln!(
                            out,
                            r#"    <PackageReference Include="{id}" Version="{v}"{cond} />"#
                        );
                    }
                    VersionSpec::Child(v) => {
                        let v = v.render_body();
                        let _ = writeln!(out, r#"    <PackageReference Include="{id}"{cond}>"#);
                        let _ = writeln!(out, "      <Version>{v}</Version>");
                        let _ = writeln!(out, "    </PackageReference>");
                    }
                }
            }
            ItemDecl::Framework { identity, cond } => {
                let id = identity.render();
                let cond = cond.render();
                let _ = writeln!(out, r#"    <FrameworkReference Include="{id}"{cond} />"#);
            }
            ItemDecl::Helper {
                id,
                version,
                private_assets,
                cond,
            } => {
                let id = IDS[id];
                let cond = cond.render();
                let mut attrs = String::new();
                if let Some(v) = version {
                    let _ = write!(attrs, r#" Version="{}""#, v.render());
                }
                if let Some(v) = private_assets {
                    let _ = write!(attrs, r#" PrivateAssets="{}""#, v.render());
                }
                let _ = writeln!(out, r#"    <HelperPkg Include="{id}"{attrs}{cond} />"#);
            }
            ItemDecl::PackageUpdate {
                identity,
                version,
                version_override,
                private_assets,
                cond,
            } => {
                let id = identity.render();
                let mut attrs = String::new();
                match version {
                    UpdateVersion::Absent => {}
                    UpdateVersion::Clear => attrs.push_str(r#" Version="""#),
                    UpdateVersion::Val(v) => {
                        let _ = write!(attrs, r#" Version="{}""#, v.render());
                    }
                }
                if let Some(v) = version_override {
                    let _ = write!(attrs, r#" VersionOverride="{}""#, v.render());
                }
                if private_assets {
                    attrs.push_str(r#" PrivateAssets="all""#);
                }
                let _ = writeln!(
                    out,
                    r#"    <PackageReference Update="{id}"{attrs}{} />"#,
                    cond.render()
                );
            }
            ItemDecl::CpmVersion { id, version } => {
                let _ = writeln!(
                    out,
                    r#"    <PackageVersion Include="{}" Version="{}" />"#,
                    IDS[id],
                    version.render()
                );
            }
            ItemDecl::CpmGlobal { id, version } => {
                let _ = writeln!(
                    out,
                    r#"    <GlobalPackageReference Include="{}" Version="{}" />"#,
                    IDS[id],
                    version.render()
                );
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Group {
    Props { cond: Cond, writes: Vec<PropWrite> },
    Items { cond: Cond, items: Vec<ItemDecl> },
}

impl Group {
    fn render(&self, out: &mut String) {
        match self {
            Group::Props { cond, writes } => {
                let _ = writeln!(out, "  <PropertyGroup{}>", cond.render());
                for write in writes {
                    let _ = writeln!(
                        out,
                        "    <{name}{cond}>{value}</{name}>",
                        name = PROP_NAMES[write.name],
                        cond = write.cond.render(),
                        value = write.value.render_body(),
                    );
                }
                let _ = writeln!(out, "  </PropertyGroup>");
            }
            Group::Items { cond, items } => {
                let _ = writeln!(out, "  <ItemGroup{}>", cond.render());
                for item in items {
                    item.render(out);
                }
                let _ = writeln!(out, "  </ItemGroup>");
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Fixture {
    sdk_groups: Vec<Group>,
    project_groups: Vec<Group>,
}

impl Fixture {
    fn sdk_props_xml(&self) -> String {
        // `Switch` is pinned first so `SwitchEq` conditions are always
        // deterministic in both walkers.
        let mut out = String::from(
            "<Project>\n  <PropertyGroup>\n    <Switch>true</Switch>\n  </PropertyGroup>\n",
        );
        for group in &self.sdk_groups {
            group.render(&mut out);
        }
        out.push_str("</Project>\n");
        out
    }

    fn project_xml(&self, sdk: &str) -> String {
        let mut out = format!("<Project Sdk=\"{sdk}\">\n");
        for group in &self.project_groups {
            group.render(&mut out);
        }
        out.push_str("</Project>\n");
        out
    }
}

// ---------------------------------------------------------------------------
// Strategies. Weights keep genuinely-unknowable constructs in the pool (the
// boundary is the point) but rare enough that most cases stay certain and
// exercise the oracle — `most_generated_cases_are_certain` enforces that.
// ---------------------------------------------------------------------------

fn value_strategy() -> impl Strategy<Value = Value> {
    prop_oneof![
        3 => (0..LITERALS.len()).prop_map(Value::Lit),
        2 => (0..PROP_NAMES.len()).prop_map(Value::Prop),
        1 => (0..ODD_ATTRIBUTES.len().max(ODD_BODIES.len())).prop_map(Value::Odd),
    ]
}

fn cond_strategy() -> impl Strategy<Value = Cond> {
    // `SwitchEq` is weighted up deliberately: a cleanly-false gate on a
    // certain item is the sharpest probe this oracle has (an evaluator that
    // over-resolves it stays *certain* and diverges — the cardinal sin),
    // whereas the `Undef*` variants merely push a case into the skipped
    // uncertain bucket.
    prop_oneof![
        6 => Just(Cond::None),
        6 => proptest::bool::ANY.prop_map(Cond::SwitchEq),
        1 => Just(Cond::UndefEmpty),
        1 => Just(Cond::UndefEqTrue),
    ]
}

fn prop_write_strategy() -> impl Strategy<Value = PropWrite> {
    (0..PROP_NAMES.len(), value_strategy(), cond_strategy())
        .prop_map(|(name, value, cond)| PropWrite { name, value, cond })
}

fn identity_strategy() -> impl Strategy<Value = Identity> {
    prop_oneof![
        5 => (0..IDS.len()).prop_map(Identity::Id),
        2 => (0..IDS.len(), 0..IDS.len()).prop_map(|(a, b)| Identity::TwoIds(a, b)),
        1 => (0..PROP_NAMES.len()).prop_map(Identity::Prop),
        2 => Just(Identity::Helper),
        1 => (0..ODD_IDS.len()).prop_map(Identity::Odd),
    ]
}

fn update_version_strategy() -> impl Strategy<Value = UpdateVersion> {
    // `Clear` is weighted in deliberately: an `Update Version=""` that erases a
    // prior Include's version is the sharpest probe for the merge's clear
    // handling (getting it wrong keeps a stale version and stays *certain* —
    // the cardinal sin).
    prop_oneof![
        3 => Just(UpdateVersion::Absent),
        2 => Just(UpdateVersion::Clear),
        4 => value_strategy().prop_map(UpdateVersion::Val),
    ]
}

fn version_strategy() -> impl Strategy<Value = VersionSpec> {
    prop_oneof![
        1 => Just(VersionSpec::Absent),
        6 => value_strategy().prop_map(VersionSpec::Attr),
        3 => value_strategy().prop_map(VersionSpec::Child),
    ]
}

fn item_strategy() -> impl Strategy<Value = ItemDecl> {
    prop_oneof![
        6 => (identity_strategy(), version_strategy(), cond_strategy()).prop_map(
            |(identity, version, cond)| ItemDecl::Package {
                identity,
                version,
                cond,
            }
        ),
        2 => (identity_strategy(), cond_strategy())
            .prop_map(|(identity, cond)| ItemDecl::Framework { identity, cond }),
        3 => (
            0..IDS.len(),
            proptest::option::of(value_strategy()),
            proptest::option::weighted(0.25, value_strategy()),
            cond_strategy()
        )
            .prop_map(|(id, version, private_assets, cond)| ItemDecl::Helper {
                id,
                version,
                private_assets,
                cond,
            }),
        3 => (
            identity_strategy(),
            update_version_strategy(),
            proptest::option::of(value_strategy()),
            proptest::bool::ANY,
            cond_strategy(),
        )
            .prop_map(|(identity, version, version_override, private_assets, cond)| {
                ItemDecl::PackageUpdate {
                    identity,
                    version,
                    version_override,
                    private_assets,
                    cond,
                }
            }),
        1 => (0..IDS.len(), value_strategy())
            .prop_map(|(id, version)| ItemDecl::CpmVersion { id, version }),
        1 => (0..IDS.len(), value_strategy())
            .prop_map(|(id, version)| ItemDecl::CpmGlobal { id, version }),
    ]
}

fn group_strategy() -> impl Strategy<Value = Group> {
    prop_oneof![
        1 => (cond_strategy(), proptest::collection::vec(prop_write_strategy(), 1..3))
            .prop_map(|(cond, writes)| Group::Props { cond, writes }),
        1 => (cond_strategy(), proptest::collection::vec(item_strategy(), 1..4))
            .prop_map(|(cond, items)| Group::Items { cond, items }),
    ]
}

fn fixture_strategy() -> impl Strategy<Value = Fixture> {
    (
        proptest::collection::vec(group_strategy(), 0..3),
        proptest::collection::vec(group_strategy(), 1..4),
    )
        .prop_map(|(sdk_groups, project_groups)| Fixture {
            sdk_groups,
            project_groups,
        })
}

// ---------------------------------------------------------------------------
// Both-ways evaluation.
// ---------------------------------------------------------------------------

/// The resident oracle and the `Sdks` directory its default SDK resolver
/// reads (`--sdks-path`), shared by every test in the binary. Each case lays
/// out an SDK of its own name there, so no resolution or file can be served
/// from an earlier case.
struct Shared {
    root: PathBuf,
    oracle: Mutex<Oracle>,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("packageref-generative-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Sdks")).expect("mkdir Sdks");
        let root =
            borzoi_msbuild::observed::host_fs::canonicalize(root).expect("canonicalize root");
        let oracle = Oracle::spawn_with_sdks_path(&root.join("Sdks"));
        Shared {
            root,
            oracle: Mutex::new(oracle),
        }
    })
}

/// One case laid out on disk: `Sdks/<sdk>/Sdk/Sdk.{props,targets}` under the
/// shared root, and the project in a directory of its own, removed on drop.
struct Laid {
    case_dir: PathBuf,
    sdk_root: PathBuf,
    proj: PathBuf,
    project_xml: String,
}

impl Drop for Laid {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.case_dir);
        let _ = std::fs::remove_dir_all(&self.sdk_root);
    }
}

/// Lay the fixture out on disk in the canonical `MSBuildSDKsPath` shape
/// (`Sdks/<name>/Sdk/Sdk.{props,targets}`) shared by both walkers, parse it
/// with our evaluator, and read the package lists through its probe.
fn write_and_parse(fixture: &Fixture) -> (Laid, EvaluationReads) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let shared = shared();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let sdk = format!("MySdk{n}");
    let sdks = shared.root.join("Sdks");
    let sdk_root = sdks.join(&sdk);
    let sdk_dir = sdk_root.join("Sdk");
    std::fs::create_dir_all(&sdk_dir).expect("mkdir sdk");
    let props = sdk_dir.join("Sdk.props");
    let targets = sdk_dir.join("Sdk.targets");
    std::fs::write(&props, fixture.sdk_props_xml()).expect("write Sdk.props");
    std::fs::write(&targets, "<Project/>").expect("write Sdk.targets");
    let case_dir = shared.root.join(format!("case{n}"));
    std::fs::create_dir_all(case_dir.join("proj")).expect("mkdir proj");
    let proj = case_dir.join("proj/Demo.fsproj");
    let project_xml = fixture.project_xml(&sdk);
    std::fs::write(&proj, &project_xml).expect("write project");
    let resolver = {
        let sdk = sdk.clone();
        move |name: &str, _: &borzoi_msbuild::observed::Observer| {
            if name == sdk {
                Ok(SdkResolution::Single(SdkPaths {
                    root: sdk_dir.clone(),
                    props: props.clone(),
                    targets: targets.clone(),
                }))
            } else {
                Err(SdkResolveError::NotFound)
            }
        }
    };
    // The oracle sets `MSBuildSDKsPath` in its own environment, which MSBuild
    // folds in as an initial property; our side sees the same snapshot.
    let mut environment = common::oracle_environment();
    environment.insert(
        "MSBuildSDKsPath".to_string(),
        sdks.to_string_lossy().into_owned(),
    );
    let parse = || {
        parse_package_lists(
            &borzoi_msbuild::ProjectFile::buffer(&proj, &project_xml)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &environment,
            Some(&resolver),
            None,
        )
        .unwrap_or_else(|e| panic!("our parse: {e}\n{project_xml}"))
    };
    let (parsed, reads) = parse();
    // An evaluation is a function of its inputs: the causes it records, and
    // their order, may not turn on a hash map's iteration order.
    let (again, reads_again) = parse();
    assert_eq!(
        parsed, again,
        "two evaluations of one project differ\n{project_xml}"
    );
    assert_eq!(
        canonical(&reads),
        canonical(&reads_again),
        "two probes of one project differ\n{project_xml}"
    );
    (
        Laid {
            case_dir,
            sdk_root,
            proj,
            project_xml,
        },
        reads,
    )
}

/// `reads` with each row's unknown names in order, which a row lists in a hash
/// map's.
fn canonical(reads: &EvaluationReads) -> String {
    let mut reads = reads.clone();
    for read in reads.items.values_mut() {
        for row in read.items.iter_mut().flatten() {
            row.uncertain_metadata.sort();
        }
    }
    format!("{reads:?}")
}

/// The dependency metadata the capture models, as the oracle's `itemsMeta`
/// op reads it (an unset metadatum reads back as `""`).
const PKG_METADATA: [&str; 5] = [
    "Version",
    "VersionOverride",
    "IncludeAssets",
    "ExcludeAssets",
    "PrivateAssets",
];

/// MSBuild's evaluated `item_type` items, with `metadata`, through the
/// resident oracle.
fn msbuild_items(
    laid: &Laid,
    item_type: &str,
    metadata: &[&str],
) -> Vec<(String, HashMap<String, String>)> {
    shared()
        .oracle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .items_meta(&laid.project_xml, &laid.proj, item_type, metadata)
        .unwrap_or_else(|| {
            panic!(
                "MSBuild rejected a generated project:\n{}",
                laid.project_xml
            )
        })
}

/// The property body: each exact list, of `PackageReference` and of
/// `FrameworkReference`, matches MSBuild's on identities and every name not
/// marked unknown. Returns how many lists were exact (and so compared).
fn check_certain_implies_exact(fixture: &Fixture) -> Result<usize, TestCaseError> {
    let (laid, reads) = write_and_parse(fixture);
    let mut compared = 0;
    for (item_type, names) in [
        ("PackageReference", &PKG_METADATA[..]),
        ("FrameworkReference", &[][..]),
    ] {
        let read = &reads.items[item_type];
        if !read.exact {
            continue;
        }
        let theirs = msbuild_items(&laid, item_type, names);
        // A panic fails the case, as a `prop_assert!` would.
        assert_rows_match(
            read,
            &theirs,
            names,
            &format!(
                "an exact {item_type} list.\n--- Sdk.props ---\n{}\n--- project ---\n{}",
                fixture.sdk_props_xml(),
                laid.project_xml
            ),
        );
        compared += 1;
    }
    Ok(compared)
}

/// Driven through a manual [`TestRunner`] (rather than the `proptest!` macro)
/// so the run can *prove* it exercised the oracle: uncertain cases skip the
/// comparison, and a run where every case happened to skip would otherwise be
/// indistinguishable from a passing one.
#[test]
fn certain_capture_matches_msbuild() {
    let mut runner = TestRunner::new(ProptestConfig {
        // The resident oracle answers a case in milliseconds. `PROPTEST_CASES`
        // raises it for a soak.
        cases: std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|cases| cases.parse().ok())
            .unwrap_or(1000),
        source_file: Some(file!()),
        ..ProptestConfig::default()
    });
    let oracle_hits = std::cell::Cell::new(0u32);
    runner
        .run(&fixture_strategy(), |fixture| {
            if check_certain_implies_exact(&fixture)? > 0 {
                oracle_hits.set(oracle_hits.get() + 1);
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    // With the generator's weights roughly half the cases are certain
    // (`most_generated_cases_are_certain` pins the stable lower bound); a run
    // with *zero* oracle comparisons means the harness itself is broken.
    assert!(
        oracle_hits.get() > 0,
        "no generated case reached the MSBuild oracle — the property tested nothing"
    );
}

/// The property above skips uncertain cases, so on its own it could rot into
/// testing (almost) nothing if the generator (or a regression) made
/// uncertainty the norm. Sample the strategy deterministically — our parser
/// only, no oracle — and require a healthy certain fraction.
#[test]
fn most_generated_cases_are_certain() {
    let mut runner = TestRunner::deterministic();
    let strategy = fixture_strategy();
    let total = 128;
    let mut certain = 0;
    for _ in 0..total {
        let fixture = strategy
            .new_tree(&mut runner)
            .expect("generate fixture")
            .current();
        let (_laid, reads) = write_and_parse(&fixture);
        if reads.items["PackageReference"].exact && reads.items["FrameworkReference"].exact {
            certain += 1;
        }
    }
    assert!(
        certain * 4 >= total,
        "only {certain}/{total} generated cases were certain; the differential \
         property is barely exercising the oracle — rebalance the generator \
         weights or investigate an over-degrading evaluator"
    );
}

/// Deterministic end-to-end pin of the harness itself: a hand-built fixture
/// that is certain by construction, with a cleanly-false gate MSBuild must
/// also skip. If the plumbing rots (SDK layout, `MSBuildSDKsPath` env,
/// `-getItem` JSON shape), or the evaluator over-resolves a cleanly-false
/// item group (the exact mutation this canary was validated against), this
/// fails without depending on generator luck: both lists are exact, so both
/// reach the oracle, and `Beta`'s `Version` is known, so it is compared.
#[test]
fn known_certain_fixture_reaches_oracle_and_matches() {
    let fixture = Fixture {
        sdk_groups: vec![Group::Items {
            cond: Cond::None,
            items: vec![ItemDecl::Framework {
                identity: Identity::Id(2),
                cond: Cond::None,
            }],
        }],
        project_groups: vec![
            Group::Items {
                cond: Cond::SwitchEq(false),
                items: vec![ItemDecl::Package {
                    identity: Identity::Id(0),
                    version: VersionSpec::Attr(Value::Lit(0)),
                    cond: Cond::None,
                }],
            },
            Group::Items {
                cond: Cond::None,
                items: vec![ItemDecl::Package {
                    identity: Identity::Id(1),
                    version: VersionSpec::Child(Value::Lit(1)),
                    cond: Cond::None,
                }],
            },
        ],
    };
    assert_eq!(
        check_certain_implies_exact(&fixture).expect("known-certain fixture must match MSBuild"),
        2,
        "a list of the known-certain fixture was not exact, so the oracle never compared it"
    );
    let (_laid, reads) = write_and_parse(&fixture);
    let packages = reads.items["PackageReference"].items.as_deref().unwrap();
    assert!(
        packages.len() == 1
            && !packages[0]
                .uncertain_metadata
                .contains(&"version".to_owned()),
        "Beta's Version is not known, so it was not compared: {packages:?}"
    );
}
