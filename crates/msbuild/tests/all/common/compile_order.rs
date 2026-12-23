//! The compile-order harness's fixture model and oracle plumbing, shared by
//! `fsproj_compile_order_generative_diff.rs` (the generated fixtures and the
//! hand-picked grids) and `metadata_property_value_diff.rs` (the hostile
//! property values read by item metadata): a fixture of property and item
//! groups in a project and a synthetic SDK, laid out under every installed
//! SDK, evaluated by the walk and graded against that SDK's MSBuild.
//!
//! Each uses a different subset. The two share one fixture root and oracle
//! set ([`shared`]), so a case of either is laid out beside the other's.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::common::{Oracle, oracle_environment, parse_fsproj_with_imports};
use borzoi_msbuild::{ParsedProject, RejectionCertainty, SdkPaths, SdkResolution, SdkResolveError};

/// Source files, as MSBuild text spells them (escaped): the last two name
/// `S p.fs` and `S;q.fs`, so escapes meet the spellings, `Update` matching
/// and batching (stage F4). Distinct under case folding, so no two can collide
/// in MSBuild's case-insensitive batching of `Update` targets.
pub const FILES: [&str; 7] = ["A.fs", "B.fs", "C.fs", "D.fs", "E.fs", "S p.fs", "S%3bq.fs"];

pub const PROP_NAMES: [&str; 3] = ["Src", "Pair", "Order"];

/// `CompileOrder` values: the five buckets, two in another case
/// (`WithMetadataValue` compares ignoring case), and six naming no bucket,
/// which the target drops from the compile list altogether: another word, a
/// bucket's name or nothing with padding, which MSBuild keeps, and one spelt
/// with an escape, which the target compares as written.
pub const ORDERS: [&str; 13] = [
    "CompileFirst",
    "CompileBefore",
    "",
    "CompileAfter",
    "CompileLast",
    "compilelast",
    "COMPILEBEFORE",
    "Middle",
    " CompileFirst",
    "CompileLast ",
    "%20CompileAfter",
    "%43ompileFirst",
    " ",
];

/// A property value.
#[derive(Debug, Clone, Copy)]
pub enum PropValue {
    File(usize),
    /// Two *distinct* files, `;`-separated, so the value is an item list and
    /// an `Update` through it never names one file twice.
    Pair(usize, usize),
    Order(usize),
    /// `$(Name)`: a reference to another property.
    Ref(usize),
}

impl PropValue {
    pub fn render(self) -> String {
        match self {
            PropValue::File(i) => FILES[i].to_string(),
            PropValue::Pair(a, b) => format!("{};{}", FILES[a], FILES[b]),
            PropValue::Order(i) => ORDERS[i].to_string(),
            PropValue::Ref(i) => format!("$({})", PROP_NAMES[i]),
        }
    }
}

/// A `Condition` attribute. `Switch` is always defined (`true`, first in
/// `Sdk.props`) so the `SwitchEq` variants evaluate cleanly; `NeverSet` is never
/// written, so both `Undef*` variants lean on an undefined property.
#[derive(Debug, Clone, Copy)]
pub enum Cond {
    None,
    SwitchEq(bool),
    UndefEmpty,
    UndefEqTrue,
    /// A gate the walk cannot decide and MSBuild can: `'É' == 'é'` is true
    /// under MSBuild's ordinal case folding, and the walk models none.
    Undecided(bool),
    /// A gate the walk takes on an untrusted true: `Flip` is `on` unless an
    /// undecided write (true in MSBuild) made it `off` ([`Group::Flip`]).
    Flipped,
    /// A gate on a toolset property MSBuild sets: `'$(MSBuildStartupDirectory)'
    /// == ''` is false there, and a walk that reads the property inexactly
    /// must not take the gate as decided.
    ToolsetEmpty,
}

impl Cond {
    pub fn render(self) -> String {
        match self {
            Cond::None => String::new(),
            Cond::SwitchEq(want) => format!(" Condition=\"'$(Switch)' == '{want}'\""),
            Cond::UndefEmpty => " Condition=\"'$(NeverSet)' == ''\"".to_string(),
            Cond::UndefEqTrue => " Condition=\"'$(NeverSet)' == 'true'\"".to_string(),
            Cond::Undecided(true) => " Condition=\"'É' == 'é'\"".to_string(),
            Cond::Undecided(false) => " Condition=\"'É' != 'é'\"".to_string(),
            Cond::Flipped => " Condition=\"'$(Flip)' == 'on'\"".to_string(),
            Cond::ToolsetEmpty => " Condition=\"'$(MSBuildStartupDirectory)' == ''\"".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PropWrite {
    pub name: usize,
    pub value: PropValue,
    pub cond: Cond,
}

#[derive(Debug, Clone, Copy)]
pub enum ItemType {
    Compile,
    CompileBefore,
    CompileAfter,
}

impl ItemType {
    pub fn tag(self) -> &'static str {
        match self {
            ItemType::Compile => "Compile",
            ItemType::CompileBefore => "CompileBefore",
            ItemType::CompileAfter => "CompileAfter",
        }
    }
}

/// How a fragment spells one of [`FILES`]. Every spelling but `Lower` names
/// the same item as the bare name; `Lower` names a different file on this
/// host, which an `Update` nonetheless matches, ignoring case.
#[derive(Debug, Clone, Copy)]
pub enum Spelling {
    Bare,
    /// `$(MSBuildProjectDirectory)/A.fs`.
    Rooted,
    /// `./A.fs`.
    DotSlash,
    /// `sub/../A.fs`, through a directory that need not exist.
    ParentHop,
    /// `.\A.fs`.
    Backslash,
    /// `a.fs`.
    Lower,
    /// `A.fs/`: SDK 10 trims a trailing separator before comparing, SDK 8
    /// keeps it.
    TrailingSlash,
    /// `A.fs\`: the same, the separator a backslash. Not drawn by
    /// [`spelling_strategy`]: [`trailing_separators_decline_an_order_update`]
    /// holds every trailing separator to a decline.
    TrailingBackslash,
    /// `%41.fs`: the first character escaped. MSBuild stops batching an
    /// `Update` spec at an escaped fragment.
    Escaped,
}

impl Spelling {
    pub fn of(self, file: usize) -> String {
        let name = FILES[file];
        match self {
            Spelling::Bare => name.to_string(),
            Spelling::Rooted => format!("$(MSBuildProjectDirectory)/{name}"),
            Spelling::DotSlash => format!("./{name}"),
            Spelling::ParentHop => format!("sub/../{name}"),
            Spelling::Backslash => format!(".\\{name}"),
            Spelling::Lower => name.to_ascii_lowercase(),
            Spelling::TrailingSlash => format!("{name}/"),
            Spelling::TrailingBackslash => format!("{name}\\"),
            Spelling::Escaped => format!("%{:02x}{}", name.as_bytes()[0], &name[1..]),
        }
    }
}

/// An `Include` spec.
#[derive(Debug, Clone, Copy)]
pub enum IncludeSpec {
    File(usize, Spelling),
    /// `a;b` — possibly the same file twice, which makes two items.
    Two(usize, usize),
    Prop(usize),
}

impl IncludeSpec {
    pub fn render(self) -> String {
        match self {
            IncludeSpec::File(i, spelling) => spelling.of(i),
            IncludeSpec::Two(a, b) => format!("{};{}", FILES[a], FILES[b]),
            IncludeSpec::Prop(i) => format!("$({})", PROP_NAMES[i]),
        }
    }
}

/// An `Update` spec: files, each in some [`Spelling`], or one property. A
/// spec naming a file twice, or an escaped fragment after a literal one, is
/// where MSBuild strands fragments (see the module doc).
#[derive(Debug, Clone)]
pub enum UpdateSpec {
    Files(Vec<(usize, Spelling)>),
    Prop(usize),
}

impl UpdateSpec {
    pub fn render(&self) -> String {
        match self {
            UpdateSpec::Files(files) => files
                .iter()
                .map(|&(i, spelling)| spelling.of(i))
                .collect::<Vec<_>>()
                .join(";"),
            UpdateSpec::Prop(i) => format!("$({})", PROP_NAMES[*i]),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum OrderValue {
    Lit(usize),
    Prop(usize),
}

impl OrderValue {
    pub fn render(self) -> String {
        match self {
            OrderValue::Lit(i) => ORDERS[i].to_string(),
            OrderValue::Prop(i) => format!("$({})", PROP_NAMES[i]),
        }
    }
}

/// `CompileOrder` metadata: an optional attribute, then child elements, each
/// with its own condition. The last write that runs wins.
#[derive(Debug, Clone, Default)]
pub struct OrderMeta {
    pub attr: Option<OrderValue>,
    pub children: Vec<(OrderValue, Cond)>,
}

impl OrderMeta {
    pub fn attr(&self) -> String {
        self.attr
            .map(|v| format!(" CompileOrder=\"{}\"", v.render()))
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.attr.is_none() && self.children.is_empty()
    }
}

#[derive(Debug, Clone)]
pub enum ItemDecl {
    Include {
        item_type: ItemType,
        spec: IncludeSpec,
        order: OrderMeta,
        cond: Cond,
    },
    /// `<Compile Update="…">` carrying only `CompileOrder`: the one `Update`
    /// the evaluator models. It moves every *earlier* matching item.
    OrderUpdate {
        spec: UpdateSpec,
        order: OrderMeta,
        cond: Cond,
    },
    /// An operation outside the modelled set, which must decline or be right.
    Boundary(Boundary),
}

/// Rare probes of the edge of the modelled domain: each is something the
/// evaluator either models exactly or must decline, and the property holds it
/// to that like any other case.
#[derive(Debug, Clone)]
pub enum Boundary {
    /// `<Compile Remove="…">`.
    Remove(UpdateSpec),
    /// `<Compile Update="…" Visible="false">`: an `Update` that writes no
    /// `CompileOrder`, so it cannot move anything.
    OtherMetadataUpdate(UpdateSpec),
    /// [`Boundary::OtherMetadataUpdate`] under a gate: it moves nothing
    /// itself, but takes part in MSBuild's batch of `Update`s, or not.
    GatedMetadataUpdate(UpdateSpec, Cond),
    /// `<Compile Include="a" Exclude="b">`.
    Exclude(IncludeSpec, usize),
    /// `<Compile Include="@(Compile)">`: duplicates every item so far.
    SelfReference,
}

impl ItemDecl {
    pub fn render(&self, out: &mut String) {
        let (open, order, cond) = match self {
            ItemDecl::Boundary(boundary) => {
                let line = match boundary {
                    Boundary::Remove(spec) => format!("<Compile Remove=\"{}\" />", spec.render()),
                    Boundary::OtherMetadataUpdate(spec) => {
                        format!("<Compile Update=\"{}\" Visible=\"false\" />", spec.render())
                    }
                    Boundary::GatedMetadataUpdate(spec, cond) => format!(
                        "<Compile Update=\"{}\" Visible=\"false\"{} />",
                        spec.render(),
                        cond.render()
                    ),
                    Boundary::Exclude(spec, file) => format!(
                        "<Compile Include=\"{}\" Exclude=\"{}\" />",
                        spec.render(),
                        FILES[*file]
                    ),
                    Boundary::SelfReference => "<Compile Include=\"@(Compile)\" />".to_string(),
                };
                let _ = writeln!(out, "    {line}");
                return;
            }
            ItemDecl::Include {
                item_type,
                spec,
                order,
                cond,
            } => (
                format!("{} Include=\"{}\"", item_type.tag(), spec.render()),
                order,
                cond,
            ),
            ItemDecl::OrderUpdate { spec, order, cond } => {
                (format!("Compile Update=\"{}\"", spec.render()), order, cond)
            }
        };
        let tag = open.split(' ').next().expect("tag");
        let attrs = format!("{open}{}{}", order.attr(), cond.render());
        if order.children.is_empty() {
            let _ = writeln!(out, "    <{attrs} />");
        } else {
            let _ = writeln!(out, "    <{attrs}>");
            for (value, cond) in &order.children {
                let _ = writeln!(
                    out,
                    "      <CompileOrder{}>{}</CompileOrder>",
                    cond.render(),
                    value.render()
                );
            }
            let _ = writeln!(out, "    </{tag}>");
        }
    }
}

#[derive(Debug, Clone)]
pub enum Group {
    Props {
        cond: Cond,
        writes: Vec<PropWrite>,
    },
    Items {
        cond: Cond,
        items: Vec<ItemDecl>,
    },
    /// `<ItemDefinitionGroup>` with a default `CompileOrder` for `Compile`.
    CompileOrderDefault(OrderValue),
    /// An `<ItemGroup>` body written out verbatim: the hand-picked corners.
    Raw(&'static str),
    /// `Flip`, `on` unless an undecided write (true in MSBuild) makes it
    /// `off`: what [`Cond::Flipped`] reads. And `Src`, written `A.fs;A.fs`
    /// under the same gate: unset to the walk.
    Flip,
}

impl Group {
    pub fn render(&self, out: &mut String) {
        match self {
            Group::Raw(body) => {
                let _ = writeln!(out, "  <ItemGroup>\n{body}\n  </ItemGroup>");
            }
            Group::Flip => {
                let _ = writeln!(
                    out,
                    "  <PropertyGroup>\n    <Flip>on</Flip>\n    <Flip Condition=\"'É' == 'é'\">off</Flip>\n    <Src Condition=\"'É' == 'é'\">A.fs;A.fs</Src>\n  </PropertyGroup>"
                );
            }
            Group::CompileOrderDefault(value) => {
                let _ = writeln!(
                    out,
                    "  <ItemDefinitionGroup>\n    <Compile>\n      <CompileOrder>{}</CompileOrder>\n    </Compile>\n  </ItemDefinitionGroup>",
                    value.render()
                );
            }
            Group::Props { cond, writes } => {
                let _ = writeln!(out, "  <PropertyGroup{}>", cond.render());
                for write in writes {
                    let _ = writeln!(
                        out,
                        "    <{name}{cond}>{value}</{name}>",
                        name = PROP_NAMES[write.name],
                        cond = write.cond.render(),
                        value = write.value.render(),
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
pub struct Fixture {
    pub sdk_props: Vec<Group>,
    pub project: Vec<Group>,
    pub sdk_targets: Vec<Group>,
}

impl Fixture {
    pub fn sdk_props_xml(&self) -> String {
        // `Switch` is pinned first so `SwitchEq` conditions are deterministic
        // in both walkers.
        let mut out = String::from(
            "<Project>\n  <PropertyGroup>\n    <Switch>true</Switch>\n  </PropertyGroup>\n",
        );
        for group in &self.sdk_props {
            group.render(&mut out);
        }
        out.push_str("</Project>\n");
        out
    }

    pub fn project_xml(&self, sdk: &str) -> String {
        let mut out = format!("<Project Sdk=\"{sdk}\">\n");
        for group in &self.project {
            group.render(&mut out);
        }
        out.push_str("</Project>\n");
        out
    }

    pub fn sdk_targets_xml(&self, order_target: &str) -> String {
        let mut out = String::from("<Project>\n");
        for group in &self.sdk_targets {
            group.render(&mut out);
        }
        out.push_str("  ");
        out.push_str(order_target);
        out.push_str("\n</Project>\n");
        out
    }

    /// Whether it writes a `CompileOrder`, as an attribute or an element.
    pub fn writes_compile_order(&self) -> bool {
        let documents = [
            self.sdk_props_xml(),
            self.project_xml("Sdk"),
            self.sdk_targets_xml(""),
        ];
        documents.iter().any(|xml| xml.contains("CompileOrder"))
    }

    pub fn describe(&self) -> String {
        format!(
            "--- Sdk.props ---\n{}--- project ---\n{}--- Sdk.targets (order target elided) ---\n{}",
            self.sdk_props_xml(),
            self.project_xml("Sdk"),
            self.sdk_targets_xml("<!-- FSharpSourceCodeCompileOrder -->"),
        )
    }
}

/// The root the cases and each SDK's synthetic layout lie under, and one oracle
/// per SDK the devshell provides, shared by every test in the binary.
pub struct Shared {
    pub root: PathBuf,
    pub sdks: Vec<SdkOracle>,
}

/// One SDK's resident oracle, running that SDK's MSBuild, the ordering target
/// lifted from that SDK's `Microsoft.FSharp.Targets`, and the `Sdks` directory
/// its cases' synthetic SDKs lie in.
pub struct SdkOracle {
    /// The SDK's version, its directory's name (`8.0.425`).
    pub version: String,
    /// The version's major number (`8`).
    pub major: u32,
    /// `<dotnet root>/sdk/<version>`, as the oracle was pinned to it.
    pub dir: PathBuf,
    /// `<shared root>/dotnet-<version>/sdk/<version>/Sdks`: the canonical
    /// layout of a .NET SDK, so that our evaluator reads each synthetic SDK as
    /// this SDK's, as it reads an installed one
    /// (`evaluator::dotnet_sdk_version_dir`), and its verdict may depend on the
    /// SDK as MSBuild's does. The oracle's SDK resolver reads it too.
    pub sdks: PathBuf,
    pub oracle: Mutex<Oracle>,
    /// The target that puts the Compile items in the order the compiler is
    /// handed them ([`lift_order_target`]).
    pub order_target: String,
    /// Whether that order reads the items' `CompileOrder`: whether the SDK's own
    /// F# targets define `FSharpSourceCodeCompileOrder`. Where they do not, the
    /// walk declines a fixture that writes one ([`Graded::failures`]).
    pub sorts: bool,
}

impl SdkOracle {
    pub fn oracle(&self) -> std::sync::MutexGuard<'_, Oracle> {
        self.oracle.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Every SDK the devshell provides whose MSBuild the oracle can run: those in
/// `DOTNET_ROOT`, the root `dotnet` resolves; in `BORZOI_DOTNET_ROOT_SDK8`,
/// which adds SDK 8.0.4xx; and in `BORZOI_DOTNET_ROOT_SDK8_1XX`, which holds SDK
/// 8.0.1xx (`flake.nix`'s `dotnet-sdk-sdk8` and `dotnet-sdk-sdk8-1xx`); one per
/// version, in version order. A certain order must be every one's: MSBuild's
/// item semantics move between releases (#1175). SDK 11's root is not among
/// them: the oracle, a net10 program, cannot load SDK 11's MSBuild.
pub fn sdk_dirs() -> Vec<(String, PathBuf)> {
    let mut found = std::collections::BTreeMap::new();
    for var in [
        "DOTNET_ROOT",
        "BORZOI_DOTNET_ROOT_SDK8",
        "BORZOI_DOTNET_ROOT_SDK8_1XX",
    ] {
        let root = std::env::var_os(var).unwrap_or_else(|| {
            panic!("{var} is unset: run the compile-order differentials in the devshell")
        });
        let sdk = Path::new(&root).join("sdk");
        let entries = borzoi_msbuild::observed::host_fs::read_dir(&sdk)
            .unwrap_or_else(|e| panic!("list {} ({var}): {e}", sdk.display()));
        for entry in entries {
            let entry = entry.expect("read an SDK directory entry");
            let version = entry.file_name().to_string_lossy().into_owned();
            if borzoi_msbuild::observed::host_fs::metadata(entry.path().join("MSBuild.dll"))
                .is_ok_and(|metadata| metadata.is_file())
            {
                found
                    .entry(sdk_version_key(&version))
                    .or_insert((version, entry.path()));
            }
        }
    }
    found.into_values().collect()
}

/// `version` (`10.0.112`) as numbers, for ordering SDKs by release.
pub fn sdk_version_key(version: &str) -> Vec<u64> {
    version
        .split(['.', '-'])
        .map(|part| part.parse().unwrap_or(u64::MAX))
        .collect()
}

pub fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("compile-order-generative-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("mkdir root");
        let root =
            borzoi_msbuild::observed::host_fs::canonicalize(root).expect("canonicalize root");
        let sdks = sdk_dirs()
            .into_iter()
            .map(|(version, dir)| {
                let sdks = root
                    .join(format!("dotnet-{version}"))
                    .join("sdk")
                    .join(&version)
                    .join("Sdks");
                std::fs::create_dir_all(&sdks).expect("mkdir Sdks");
                let mut oracle = Oracle::spawn_for_sdk_with_sdks_path(&dir, &sdks);
                let (order_target, sorts) = lift_order_target(&mut oracle);
                let major = version
                    .split('.')
                    .next()
                    .and_then(|major| major.parse().ok())
                    .unwrap_or_else(|| panic!("SDK version {version} has no major number"));
                SdkOracle {
                    version,
                    major,
                    dir,
                    sdks,
                    oracle: Mutex::new(oracle),
                    order_target,
                    sorts,
                }
            })
            .collect();
        Shared { root, sdks }
    })
}

/// The text of a target that leaves `@(Compile)` as the F# targets of the
/// MSBuild the oracle runs hand it to the compiler: their own
/// `FSharpSourceCodeCompileOrder`, verbatim. An SDK older than 8.0.400 has none,
/// and names the items in its `Fsc` task's `Sources`, so there it is a target of
/// that name which gathers what that attribute, verbatim, names. And whether it is
/// their own.
pub fn lift_order_target(oracle: &mut Oracle) -> (String, bool) {
    let names = ["MSBuildBinPath".to_string()];
    let bin = oracle
        .project("<Project />", &names, None, &[])
        .expect("an empty project evaluates")
        .remove("MSBuildBinPath")
        .expect("MSBuildBinPath is reported");
    let path = Path::new(&bin).join("FSharp/Microsoft.FSharp.Targets");
    let text = borzoi_msbuild::observed::host_fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let doc = borzoi_msbuild::document::parse(&text)
        .unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    let target = doc.descendants().find(|n| {
        n.has_tag_name("Target")
            && borzoi_msbuild::document::attribute(*n, "Name").as_deref()
                == Some("FSharpSourceCodeCompileOrder")
    });
    if let Some(target) = target {
        return (text[target.range()].to_string(), true);
    }
    let sources = doc
        .descendants()
        .filter(|n| n.has_tag_name("Fsc"))
        .find_map(|fsc| borzoi_msbuild::document::attribute(fsc, "Sources"))
        .unwrap_or_else(|| panic!("{} hands the compiler no Sources", path.display()));
    let gathered = format!(
        "<Target Name=\"FSharpSourceCodeCompileOrder\">\n    <ItemGroup>\n      \
         <__Sources Include=\"{sources}\" />\n      \
         <Compile Remove=\"@(Compile)\" />\n      \
         <Compile Include=\"@(__Sources)\" />\n    </ItemGroup>\n  </Target>"
    );
    (gathered, false)
}

/// One case laid out on disk: `<sdk>/Sdk/Sdk.{props,targets}` in its SDK's
/// `Sdks` directory ([`SdkOracle::sdks`]), and the project in a directory of
/// its own, removed on drop.
pub struct Laid {
    pub case_dir: PathBuf,
    pub sdk_dir: PathBuf,
    pub proj: PathBuf,
    pub sdk: String,
}

impl Drop for Laid {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.case_dir);
        let _ = std::fs::remove_dir_all(&self.sdk_dir);
    }
}

/// `fixture` laid out with `msbuild`'s ordering target, and our evaluation of it.
pub fn write_and_parse(fixture: &Fixture, msbuild: &SdkOracle) -> (Laid, ParsedProject) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let shared = shared();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let sdk = format!("Sdk{n}");
    let sdks = &msbuild.sdks;
    let sdk_root = sdks.join(&sdk);
    let sdk_dir = sdk_root.join("Sdk");
    std::fs::create_dir_all(&sdk_dir).expect("mkdir sdk");
    let props = sdk_dir.join("Sdk.props");
    let targets = sdk_dir.join("Sdk.targets");
    std::fs::write(&props, fixture.sdk_props_xml()).expect("write Sdk.props");
    std::fs::write(&targets, fixture.sdk_targets_xml(&msbuild.order_target))
        .expect("write Sdk.targets");
    let case_dir = shared.root.join(format!("case{n}"));
    std::fs::create_dir_all(case_dir.join("proj")).expect("mkdir proj");
    let proj = case_dir.join("proj/Demo.fsproj");
    let project_xml = fixture.project_xml(&sdk);
    std::fs::write(&proj, &project_xml).expect("write project");

    let resolver = {
        let sdk = sdk.clone();
        let sdk_dir = sdk_dir.clone();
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
    let mut environment = oracle_environment();
    environment.insert(
        "MSBuildSDKsPath".to_string(),
        sdks.to_string_lossy().into_owned(),
    );
    let parsed = parse_fsproj_with_imports(
        &borzoi_msbuild::ProjectFile::buffer(&proj, &project_xml)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &environment,
        Some(&resolver),
        None,
    )
    .unwrap_or_else(|e| panic!("our parse: {e}\n{}", fixture.describe()));
    (
        Laid {
            case_dir,
            sdk_dir: sdk_root,
            proj,
            sdk,
        },
        parsed,
    )
}

/// What grading a fixture found under one SDK: our evaluator declined it
/// under that SDK's layout, committed to the order that SDK's MSBuild gives,
/// committed to an order for a project its MSBuild rejects, which is out of
/// domain and grades nothing, or committed to an order MSBuild does not give,
/// said how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Declined,
    Exact,
    Rejected,
    Wrong(String),
}

/// What grading a fixture found under every SDK ([`grade`]): each SDK's
/// version and [`Verdict`], in version order.
#[derive(Debug)]
pub struct Graded {
    pub sdks: Vec<(String, u32, Verdict)>,
    /// Whether the fixture writes a `CompileOrder`
    /// ([`Fixture::writes_compile_order`]).
    writes_compile_order: bool,
}

impl Graded {
    /// Whether it holds a verdict of every SDK the harness provides, each
    /// once, in version order, checked apart from what the verdicts are: an
    /// SDK left ungraded must not pass for one that agreed.
    pub fn missing_sdks(&self) -> Option<String> {
        let graded: Vec<&str> = self
            .sdks
            .iter()
            .map(|(version, ..)| version.as_str())
            .collect();
        let every: Vec<&str> = shared()
            .sdks
            .iter()
            .map(|sdk| sdk.version.as_str())
            .collect();
        (graded != every).then(|| format!("graded SDKs {graded:?}, not every SDK {every:?}"))
    }

    /// Everything wrong with the verdicts, against `expect`, at once: every
    /// SDK missing from them ([`Self::missing_sdks`]), and otherwise every
    /// wrong commit and every SDK whose verdict departs from the expected
    /// one.
    pub fn failures(&self, expect: Expect) -> Vec<String> {
        if let Some(missing) = self.missing_sdks() {
            return vec![missing];
        }
        // A `CompileOrder` declines where the SDK's targets do not read it, so
        // there a fixture that writes one owes no commit.
        let excused = |version: &str| {
            let mut sdks = shared().sdks.iter();
            self.writes_compile_order && sdks.any(|sdk| sdk.version == version && !sdk.sorts)
        };
        let failures: Vec<String> = self
            .sdks
            .iter()
            .filter_map(|(version, major, verdict)| match (verdict, expect) {
                (Verdict::Wrong(how), _) => Some(format!("SDK {version}: {how}")),
                // There is no order to have owed or withheld.
                (Verdict::Rejected, Expect::Commits(commits)) if !commits.under(*major) => None,
                (Verdict::Declined, Expect::Commits(_)) if excused(version) => None,
                (_, Expect::Commits(commits)) => {
                    let expected = if commits.under(*major) {
                        Verdict::Exact
                    } else {
                        Verdict::Declined
                    };
                    (*verdict != expected)
                        .then(|| format!("SDK {version}: {verdict:?}, recorded {expected:?}"))
                }
                (_, Expect::AnyVerdict) => None,
            })
            .collect();
        failures
    }
}

/// What a caller holds a fixture's verdicts to ([`Graded::failures`]): any
/// verdict under each SDK, so long as every SDK's is graded and none commits
/// wrongly, or the SDKs a [`Commits`] names. A fixture's meaning may turn on
/// the SDK without naming one (SDK 10 matches `A.fs/` against `A.fs`, SDK 8
/// does not), so a verdict that is exact under one SDK and declines under
/// another is no failure unless the fixture pins otherwise.
#[derive(Debug, Clone, Copy)]
pub enum Expect {
    AnyVerdict,
    Commits(Commits),
}

/// Which SDKs a fixture's order commits under, named by major version: every
/// SDK of `from_major` or later, or none. (Not one whose targets do not sort,
/// where the fixture writes a `CompileOrder`: [`Graded::failures`].)
#[derive(Debug, Clone, Copy)]
pub struct Commits {
    pub from_major: Option<u32>,
}

impl Commits {
    /// Under every SDK the harness grades.
    pub const EVERY_SDK: Commits = Commits {
        from_major: Some(0),
    };
    /// Under none.
    pub const NO_SDK: Commits = Commits { from_major: None };

    /// Under every SDK of `major` or later, and none before.
    pub const fn from_major(major: u32) -> Commits {
        Commits {
            from_major: Some(major),
        }
    }

    pub fn under(self, major: u32) -> bool {
        self.from_major.is_some_and(|from| major >= from)
    }
}

/// The property body: under every SDK ([`sdk_dirs`]), each laid out as that
/// SDK's, our evaluator either declines or commits to that SDK's MSBuild's
/// compile order, exactly. Every SDK is asked, and each one's verdict
/// reported, wrong ones included: the caller holds them to what the fixture
/// expects ([`Graded::failures`], [`check_certain_implies_exact`]), so one
/// SDK's failure hides no other's.
pub fn grade(fixture: &Fixture) -> Graded {
    // Every SDK's layout is evaluated before any is graded.
    let evaluated: Vec<_> = shared()
        .sdks
        .iter()
        .map(|sdk| {
            let (laid, parsed) = write_and_parse(fixture, sdk);
            (sdk, laid, parsed)
        })
        .collect();
    let mut graded = Vec::new();
    for (sdk, laid, parsed) in &evaluated {
        if parsed.items_uncertain {
            graded.push((sdk.version.clone(), sdk.major, Verdict::Declined));
            continue;
        }
        // A project MSBuild rejects has no compile order to hold ours to.
        let Some(theirs) =
            sdk.oracle()
                .target_items(&laid.proj, "FSharpSourceCodeCompileOrder", "Compile")
        else {
            graded.push((sdk.version.clone(), sdk.major, Verdict::Rejected));
            continue;
        };
        let ours: Vec<String> = parsed
            .items
            .iter()
            .map(|item| full_path(&item.include))
            .collect();
        let verdict = if ours == theirs {
            Verdict::Exact
        } else {
            Verdict::Wrong(format!(
                "claimed certain, but the compile order diverges from its MSBuild's:\n  ours:   {ours:?}\n  theirs: {theirs:?}\nour diagnostics: {:#?}",
                parsed.diagnostics
            ))
        };
        graded.push((sdk.version.clone(), sdk.major, verdict));
    }
    Graded {
        sdks: graded,
        writes_compile_order: fixture.writes_compile_order(),
    }
}

/// Our captured identity as MSBuild's `FullPath` spells it: a captured
/// include keeps its authored `.` and `..` segments (`/p/sub/../A.fs`), while
/// `FullPath` resolves them (`/p/A.fs`). Both name the same file; the order is
/// what is compared.
pub fn full_path(include: &Path) -> String {
    let mut out = PathBuf::new();
    for component in include.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    let mut full = out.to_string_lossy().into_owned();
    // `GetFullPath` keeps a trailing separator; `components` drops it.
    if include.to_string_lossy().ends_with('/') && !full.ends_with('/') {
        full.push('/');
    }
    full
}

/// The fixture of a project holding `body` in an item group after its
/// Compile items `B.fs;A.fs` and [`Group::Flip`]'s properties.
pub fn project_fixture(body: &str) -> Fixture {
    let body: &'static str =
        Box::leak(format!("    <Compile Include=\"B.fs;A.fs\" />\n{body}").into_boxed_str());
    Fixture {
        sdk_props: Vec::new(),
        project: vec![Group::Flip, Group::Raw(body)],
        sdk_targets: Vec::new(),
    }
}

/// `text` as an XML attribute's value or an element's text: markup and the
/// whitespace XML would normalise spelt as references.
pub fn xml_escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => {
                let _ = write!(out, "&#{};", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

/// Under each SDK, in version order: the SDK's version, the error code with
/// which its MSBuild rejects `fixture` in design-time evaluation (`None`
/// where it evaluates it), which the walk's rejection model is held to (a
/// build may accept what it rejects: a false-gated `Update`'s malformed
/// metadatum), and how certain the walk is that it does.
pub fn msbuild_rejects(
    fixture: &Fixture,
) -> Vec<(String, Option<String>, Option<RejectionCertainty>)> {
    shared()
        .sdks
        .iter()
        .map(|sdk| {
            let (laid, parsed) = write_and_parse(fixture, sdk);
            let xml = borzoi_msbuild::observed::host_fs::read_to_string(&laid.proj)
                .expect("read the laid-out project");
            let code = sdk
                .oracle()
                .design_time_rejection_code(&xml, &laid.proj)
                .unwrap_or_else(|error| panic!("the oracle fails the project: {error}\n{xml}"));
            let ours = parsed.rejection.as_ref().map(|r| r.certainty);
            (sdk.version.clone(), code, ours)
        })
        .collect()
}
