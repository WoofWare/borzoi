//! Generative differential: runs of `Update`s between `Include`s, for the
//! four package item types and a plain one, read through the walk's probe
//! (`test_support::parse_fsproj_reads`) and held to MSBuild's evaluation, as a
//! build and as a design-time host evaluates (the oracle's `itemsMeta` op).
//!
//! An `Update` changes the metadata of the items already in a list that it
//! matches, and MSBuild matches them as normalised paths under
//! `OrdinalIgnoreCase`. Consecutive `Update`s also join a batch that may
//! leave a fragment stranded, applied past later `Include`s (the doc of
//! `update_may_strand` in `item_pass.rs`). Each generated project has one
//! type, an `Include` before its first `Update`, and runs of 1 to 6 `Update`s
//! after it, over:
//!
//! - specs of 1 to 3 fragments, repeating within an element and across them,
//!   or `@(T)` of the type itself, or `@(Source)` of another type;
//! - plain package ids, ASCII case variants of each other, and spellings
//!   MSBuild may match where a raw comparison does not (`./Alpha`,
//!   `Sub/../Alpha`, `Alpha%20`, `Alpha.`, `.\Alpha`, a non-ASCII id in both
//!   cases);
//! - a gate or none on each `Update` and each group, drawn as the compile
//!   order's batch sweep draws them (a group gate also undecided and false in
//!   MSBuild, and a group whose gate is undecided holding only `Update`s);
//! - values that are literal, `$(…)` or `%(Identity)`, as an attribute or as
//!   a child element with or without a condition;
//! - one item definition of the type, or none; a copy `<Copy
//!   Include="@(T)" />` after the last `Update`, or none; a project directory
//!   that is ASCII or not.
//!
//! The asserted property is certain-implies-exact: every exact list the probe
//! returns is of a project MSBuild evaluates, both ways, and has MSBuild's
//! identities, in order, and every metadatum not marked unknown reads as
//! MSBuild's. A list that is not exact makes no claim, so
//! every case's verdict is also pinned, by a pure-Rust test with an empty
//! environment ([`every_verdict_is_pinned`]), in
//! `tests/manifests/item_update_verdicts.txt`, with the counts that keep the
//! claim from going vacuous. Those counts also say, per type, how many lists
//! an `Update` that runs leaves exact, and so which types are graded on runs
//! of `Update`s rather than only pinned: among them the corners of
//! [`repeated_updates`], in which two `Update`s write one item.

use crate::common;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::test_support::{EvaluationReads, ItemRead, ReadProbe, parse_fsproj_reads};
use borzoi_oracle_harness::manifest::{self, Manifest};
use common::{Oracle, OracleItem, SplitMix64};

/// The item types a project draws one of.
const TYPES: [&str; 5] = [
    "PackageReference",
    "FrameworkReference",
    "PackageVersion",
    "GlobalPackageReference",
    "Helper",
];

/// The copy a project may end with.
const COPY: &str = "Copy";

/// Identities a raw ASCII case-insensitive comparison matches as MSBuild does.
const PLAIN: [&str; 8] = [
    "Alpha",
    "alpha",
    "Beta",
    "Gamma.Net",
    "Beta.Core",
    "BETA.CORE",
    "Gamma-Net",
    "Delta_Pkg",
];

/// Identities MSBuild may match where a raw comparison does not, or the
/// reverse: path spellings, a trailing space and a trailing dot that Windows
/// trims, a backslash that is a separator there, and a non-ASCII id in both
/// cases.
const HAZARD: [&str; 7] = [
    "./Alpha",
    "Sub/../Alpha",
    "Alpha%20",
    "Alpha.",
    ".\\Alpha",
    "\u{c5}ngstr\u{f6}m",
    "\u{e5}ngstr\u{f6}m",
];

/// The metadata an element may write: the dependency capture's five, and one
/// no consumer reads.
const NAMES: [&str; 6] = [
    "Version",
    "VersionOverride",
    "IncludeAssets",
    "ExcludeAssets",
    "PrivateAssets",
    "Flavor",
];

/// The literal values a metadatum may take.
const LITERALS: [&str; 6] = ["1.0", "2.0", "3.0", "all", "none", "compile"];

/// A value for an `Update`'s metadatum: literal the most often, since a
/// `$(…)` in a package item's metadata, or a `%(Identity)` anywhere but under a
/// gate that is certainly false, withdraws every package list today, and a
/// sweep that drew them often would grade little.
fn value(rng: &mut SplitMix64) -> &'static str {
    match rng.below(40) {
        0 => "%(Identity)",
        1 => "pre$(Name)",
        2 => "$(Name)",
        _ => rng.pick(&LITERALS),
    }
}

/// The literals of [`LITERALS`] no `Include` or item definition writes.
const UPDATE_ONLY_LITERALS: [&str; 4] = ["3.0", "all", "none", "compile"];

/// The values an `Include` may take: no `%(…)`.
const INCLUDE_VALUES: [&str; 4] = ["1.0", "2.0", "1.0", "$(Name)"];

/// Conditions on a metadata child element, decided ones the most often.
const CHILD_CONDITIONS: [&str; 8] = [
    "'$(Name)' == 'n'",
    "'$(Name)' == 'other'",
    "'$(Name)' == 'n'",
    "'$(Name)' == 'other'",
    "'$(Name)' == 'n'",
    "'$(Name)' == 'other'",
    "'$(Name)' == 'n'",
    "'É' == 'é'",
];

/// A gate, as `common::compile_order::Cond` spells those the batch sweep draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    None,
    /// `'$(Switch)' == 'false'`: false, and decided so.
    SwitchFalse,
    /// A gate the walk cannot decide and MSBuild takes as the flag says.
    Undecided(bool),
    /// A gate the walk takes on an untrusted true and MSBuild skips.
    Flipped,
    /// `'$(MSBuildStartupDirectory)' == ''`: false in MSBuild, a toolset
    /// property the walk reads inexactly.
    ToolsetEmpty,
}

impl Gate {
    fn render(self) -> &'static str {
        match self {
            Gate::None => "",
            Gate::SwitchFalse => " Condition=\"'$(Switch)' == 'false'\"",
            Gate::Undecided(true) => " Condition=\"'É' == 'é'\"",
            Gate::Undecided(false) => " Condition=\"'É' != 'é'\"",
            Gate::Flipped => " Condition=\"'$(Flip)' == 'on'\"",
            Gate::ToolsetEmpty => " Condition=\"'$(MSBuildStartupDirectory)' == ''\"",
        }
    }

    /// An element's gate: mostly none, weighted as `batch_cond_strategy`.
    fn draw(rng: &mut SplitMix64) -> Gate {
        match rng.below(17) {
            0 => Gate::SwitchFalse,
            1 => Gate::Undecided(true),
            2 => Gate::Undecided(false),
            3 => Gate::Flipped,
            4 => Gate::ToolsetEmpty,
            _ => Gate::None,
        }
    }

    /// A run's group gate: gated more often than an element, weighted as
    /// `batch_group_cond_strategy`, and also undecided and false in MSBuild.
    fn draw_group(rng: &mut SplitMix64) -> Gate {
        match rng.below(11) {
            0 => Gate::SwitchFalse,
            1 => Gate::Undecided(true),
            2 => Gate::Flipped,
            3 => Gate::ToolsetEmpty,
            4 => Gate::Undecided(false),
            _ => Gate::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Spec {
    Fragments(Vec<&'static str>),
    /// `@(T)` of the element's own type.
    Itself,
    /// `@(Source)`, a type of its own holding `Alpha;Beta`.
    Source,
}

impl Spec {
    fn render(&self, item_type: &str) -> String {
        match self {
            Spec::Fragments(fragments) => fragments.join(";"),
            Spec::Itself => format!("@({item_type})"),
            Spec::Source => "@(Source)".to_owned(),
        }
    }
}

/// One metadatum an element writes: as an attribute (`child` is `None`) or a
/// child element, perhaps under a condition.
#[derive(Debug, Clone)]
struct Meta {
    name: &'static str,
    value: &'static str,
    child: Option<Option<&'static str>>,
}

#[derive(Debug, Clone)]
struct Element {
    update: bool,
    spec: Spec,
    metadata: Vec<Meta>,
    gate: Gate,
}

#[derive(Debug, Clone)]
struct Group {
    gate: Gate,
    elements: Vec<Element>,
}

/// One generated project.
#[derive(Debug, Clone)]
struct Case {
    item_type: &'static str,
    groups: Vec<Group>,
    /// A default for `Flavor` in an item definition of the type.
    definition: bool,
    copy: bool,
    /// Whether the project directory's name is non-ASCII.
    non_ascii_directory: bool,
}

impl Case {
    fn uses_source(&self) -> bool {
        self.elements().any(|(_, e)| e.spec == Spec::Source)
    }

    /// Every element with its group's gate, in document order.
    fn elements(&self) -> impl Iterator<Item = (Gate, &Element)> {
        self.groups
            .iter()
            .flat_map(|g| g.elements.iter().map(move |e| (g.gate, e)))
    }

    fn xml(&self) -> String {
        let t = self.item_type;
        let mut out = String::from(
            "<Project>\n  <PropertyGroup>\n    <Name>n</Name>\n    <Switch>true</Switch>\n    \
             <Flip>on</Flip>\n    <Flip Condition=\"'É' == 'é'\">off</Flip>\n  </PropertyGroup>\n",
        );
        if self.definition {
            out.push_str(&format!(
                "  <ItemDefinitionGroup>\n    <{t}><Flavor>def</Flavor></{t}>\n  </ItemDefinitionGroup>\n"
            ));
        }
        if self.uses_source() {
            out.push_str("  <ItemGroup>\n    <Source Include=\"Alpha;Beta\" />\n  </ItemGroup>\n");
        }
        for group in &self.groups {
            out.push_str(&format!("  <ItemGroup{}>\n", group.gate.render()));
            for e in &group.elements {
                let op = if e.update { "Update" } else { "Include" };
                let mut attributes = String::new();
                let mut children = String::new();
                for m in &e.metadata {
                    match m.child {
                        None => attributes.push_str(&format!(" {}=\"{}\"", m.name, m.value)),
                        Some(condition) => {
                            let condition = condition
                                .map(|c| format!(" Condition=\"{c}\""))
                                .unwrap_or_default();
                            children.push_str(&format!(
                                "      <{n}{condition}>{v}</{n}>\n",
                                n = m.name,
                                v = m.value
                            ));
                        }
                    }
                }
                let head = format!(
                    "    <{t} {op}=\"{}\"{attributes}{}",
                    e.spec.render(t),
                    e.gate.render()
                );
                if children.is_empty() {
                    out.push_str(&format!("{head} />\n"));
                } else {
                    out.push_str(&format!("{head}>\n{children}    </{t}>\n"));
                }
            }
            out.push_str("  </ItemGroup>\n");
        }
        if self.copy {
            out.push_str(&format!(
                "  <ItemGroup>\n    <{COPY} Include=\"@({t})\" />\n  </ItemGroup>\n"
            ));
        }
        out.push_str("</Project>\n");
        out
    }

    /// The types a probe of this case reads.
    fn probed(&self) -> Vec<&'static str> {
        let mut probed = vec![self.item_type];
        if self.copy {
            probed.push(COPY);
        }
        probed
    }
}

/// Another spelling of `id`, one MSBuild may match to it where a raw
/// comparison does not, or the reverse: so that an `Update` names an included
/// identity spelt otherwise.
fn partner(rng: &mut SplitMix64, id: &'static str) -> &'static str {
    match id {
        "Alpha" => rng.pick(&[
            "alpha",
            "./Alpha",
            "Sub/../Alpha",
            ".\\Alpha",
            "Alpha%20",
            "Alpha.",
        ]),
        "alpha" | "./Alpha" | ".\\Alpha" => "Alpha",
        "Sub/../Alpha" | "Alpha%20" | "Alpha." => "alpha",
        "\u{c5}ngstr\u{f6}m" => "\u{e5}ngstr\u{f6}m",
        "\u{e5}ngstr\u{f6}m" => "\u{c5}ngstr\u{f6}m",
        "Beta.Core" => "BETA.CORE",
        "BETA.CORE" => "beta.core",
        "Gamma.Net" => "./GAMMA.NET",
        other => other,
    }
}

fn fragment(rng: &mut SplitMix64) -> &'static str {
    if rng.below(10) == 0 {
        rng.pick(&HAZARD)
    } else {
        rng.pick(&PLAIN)
    }
}

fn metadata(rng: &mut SplitMix64, update: bool) -> Vec<Meta> {
    let mut out = Vec::new();
    for name in NAMES {
        // An `Include` mostly carries a version; an `Update` writes about two
        // names, and at least one.
        let wanted = if update {
            rng.below(3) == 0
        } else {
            name == "Version" && rng.below(8) != 0 || name == "Flavor" && rng.below(4) == 0
        };
        if !wanted {
            continue;
        }
        let value = if update {
            value(rng)
        } else {
            rng.pick(&INCLUDE_VALUES)
        };
        let child = match rng.below(3) {
            0 => Some((rng.below(2) == 0).then(|| *rng.pick(&CHILD_CONDITIONS))),
            _ => None,
        };
        out.push(Meta { name, value, child });
    }
    if update && out.is_empty() {
        out.push(Meta {
            name: rng.pick(&NAMES),
            value: value(rng),
            child: None,
        });
    }
    out
}

fn include(rng: &mut SplitMix64) -> Element {
    let fragments = (0..1 + rng.below(3)).map(|_| fragment(rng)).collect();
    Element {
        update: false,
        spec: Spec::Fragments(fragments),
        metadata: metadata(rng, false),
        gate: Gate::None,
    }
}

/// An `Update`, whose fragments are half the time ones an earlier `Include`
/// spelt (`included`), so that it matches.
fn update(rng: &mut SplitMix64, included: &[&'static str]) -> Element {
    let spec = match rng.below(12) {
        0 => Spec::Itself,
        1 => Spec::Source,
        _ => {
            // Mostly one fragment: a second may strand, which declines.
            let count = if rng.below(4) == 0 {
                2 + rng.below(2)
            } else {
                1
            };
            let mut fragments: Vec<&str> = (0..count)
                .map(|_| {
                    if rng.below(2) == 0 {
                        let id = *rng.pick(included);
                        if rng.below(3) == 0 {
                            partner(rng, id)
                        } else {
                            id
                        }
                    } else {
                        fragment(rng)
                    }
                })
                .collect();
            // A repeat within the spec, as the batch keys on it.
            if fragments.len() > 1 && rng.below(4) == 0 {
                fragments[1] = fragments[0];
            }
            Spec::Fragments(fragments)
        }
    };
    Element {
        update: true,
        spec,
        metadata: metadata(rng, true),
        gate: Gate::draw(rng),
    }
}

fn generate(rng: &mut SplitMix64, item_type: &'static str) -> Case {
    let first = include(rng);
    let mut included: Vec<&'static str> = match &first.spec {
        Spec::Fragments(fragments) => fragments.clone(),
        _ => unreachable!("an Include spells its fragments"),
    };
    let mut groups = vec![Group {
        gate: Gate::None,
        elements: vec![first],
    }];
    // One run and short runs the most often: each `Update` is a chance to
    // decline.
    let runs = if rng.below(3) == 0 { 2 } else { 1 };
    for _ in 0..runs {
        let length = if rng.below(3) != 0 {
            1
        } else {
            1 + rng.below(6)
        };
        let elements: Vec<Element> = (0..length).map(|_| update(rng, &included)).collect();
        let gate = Gate::draw_group(rng);
        groups.push(Group { gate, elements });
        // An `Include` after the run, in the run's group unless that group's
        // gate is undecided: there it would decline the list whatever its
        // `Update`s, which an undecided gate alone must.
        if rng.below(2) == 0 {
            let include = include(rng);
            if let Spec::Fragments(fragments) = &include.spec {
                included.extend(fragments);
            }
            if matches!(gate, Gate::Undecided(_)) {
                groups.push(Group {
                    gate: Gate::None,
                    elements: vec![include],
                });
            } else {
                groups.last_mut().unwrap().elements.push(include);
            }
        }
    }
    Case {
        item_type,
        groups,
        definition: rng.below(4) == 0,
        copy: rng.below(3) == 0,
        non_ascii_directory: rng.below(4) == 0,
    }
}

/// The generated sweep: the types in turn, so each has a fifth of the cases.
fn cases() -> Vec<Case> {
    let mut rng = SplitMix64(0x0b5e_55ed_u64);
    (0..CASES)
        .map(|i| generate(&mut rng, TYPES[i % TYPES.len()]))
        .collect()
}

const CASES: usize = 1000;

/// The hand-picked runs: as `PackageReference` projects, the stranded batch,
/// and an `Update` beside one `Include` over each way an identity may match or
/// not (ASCII case, order, a path spelling, a trimmed space or dot, a
/// backslash, non-ASCII case, a repeat within the spec), on either side; then,
/// for each type, the runs of [`repeated_updates`].
fn corners() -> Vec<Case> {
    let include = |id: &'static str, version: &'static str| Element {
        update: false,
        spec: Spec::Fragments(vec![id]),
        metadata: vec![Meta {
            name: "Version",
            value: version,
            child: None,
        }],
        gate: Gate::None,
    };
    let update = |ids: Vec<&'static str>, name: &'static str, value: &'static str| Element {
        update: true,
        spec: Spec::Fragments(ids),
        metadata: vec![Meta {
            name,
            value,
            child: None,
        }],
        gate: Gate::None,
    };
    let runs: Vec<Vec<Element>> = vec![
        // MSBuild leaves fragments stranded in the batch and applies them past
        // the `Include` ([`a_stranded_update_is_declined`]).
        vec![
            update(vec!["Alpha", "Alpha"], "VersionOverride", "1.0"),
            update(vec!["Beta", "Alpha"], "VersionOverride", "2.0"),
            Element {
                update: false,
                spec: Spec::Fragments(vec!["Alpha", "Beta"]),
                metadata: vec![Meta {
                    name: "Version",
                    value: "1",
                    child: None,
                }],
                gate: Gate::None,
            },
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec!["Alpha"], "Version", "2.0.0"),
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec!["alpha"], "Version", "2.0.0"),
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec!["Alpha"], "VersionOverride", "9.9.9"),
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec!["Beta"], "Version", "2.0.0"),
        ],
        vec![
            update(vec!["Alpha"], "Version", "2.0.0"),
            include("Alpha", "1.0.0"),
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec!["./Alpha"], "Version", "2.0.0"),
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec!["Alpha%20"], "Version", "2.0.0"),
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec!["Alpha."], "Version", "2.0.0"),
        ],
        vec![
            include("Alpha", "1.0.0"),
            update(vec![".\\Alpha"], "Version", "2.0.0"),
        ],
        vec![
            include("\u{c5}ngstr\u{f6}m", "1.0.0"),
            update(vec!["\u{e5}ngstr\u{f6}m"], "Version", "2.0.0"),
        ],
        vec![
            update(vec!["Alpha", "Alpha"], "Version", "2.0.0"),
            include("Alpha", "1.0.0"),
        ],
        vec![
            include("./Alpha", "1.0.0"),
            update(vec!["Alpha"], "Version", "2.0.0"),
        ],
        vec![
            include("Sub/../Alpha", "1.0.0"),
            update(vec!["Alpha"], "Version", "2.0.0"),
        ],
    ];
    let case = |item_type: &'static str, elements: Vec<Element>| Case {
        item_type,
        groups: vec![Group {
            gate: Gate::None,
            elements,
        }],
        definition: false,
        copy: false,
        non_ascii_directory: false,
    };
    let mut corners: Vec<Case> = runs
        .into_iter()
        .map(|elements| case("PackageReference", elements))
        .collect();
    for item_type in TYPES {
        corners.extend(
            repeated_updates(include, update)
                .into_iter()
                .map(|elements| case(item_type, elements)),
        );
    }
    corners
}

/// The runs, for each type, in which two `Update`s write the same item, each
/// ending in [`REPEATED_UPDATE_VALUE`] on `Alpha` where MSBuild applies them in
/// document order: the same spelling twice, then another case of it; one
/// `Update` naming another item between them; and two writing different names,
/// both of which stay.
fn repeated_updates(
    include: impl Fn(&'static str, &'static str) -> Element,
    update: impl Fn(Vec<&'static str>, &'static str, &'static str) -> Element,
) -> [Vec<Element>; REPEATED_RUNS] {
    [
        vec![
            include("Alpha", "1.0"),
            update(vec!["Alpha"], "Version", "2.0"),
            update(vec!["Alpha"], "Version", REPEATED_UPDATE_VALUE),
        ],
        vec![
            include("Alpha", "1.0"),
            update(vec!["Alpha"], "Version", "2.0"),
            update(vec!["alpha"], "Version", REPEATED_UPDATE_VALUE),
        ],
        vec![
            include("Alpha", "1.0"),
            include("Beta", "1.0"),
            update(vec!["ALPHA"], "Version", "2.0"),
            update(vec!["Beta"], "Version", "2.5"),
            update(vec!["Alpha"], "Version", REPEATED_UPDATE_VALUE),
        ],
        vec![
            include("Alpha", "1.0"),
            update(vec!["Alpha"], "Version", REPEATED_UPDATE_VALUE),
            update(vec!["alpha"], "PrivateAssets", "all"),
        ],
    ]
}

/// The `Version` every run of [`repeated_updates`] leaves on `Alpha`.
const REPEATED_UPDATE_VALUE: &str = "3.0";

/// Write `case` into a directory of its own under `root`, and return its path.
fn write(root: &Path, case: &Case) -> PathBuf {
    let directory = if case.non_ascii_directory {
        "pr\u{f8}j"
    } else {
        "proj"
    };
    let path = root.join(directory).join("p.fsproj");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, case.xml()).unwrap();
    path
}

/// The walk's reads of every type `case` probes, under `environment`, after
/// an evaluation through `common::parse_fsproj_with_imports`, which holds its
/// reuse of parsed imports to one asking every time.
fn reads(path: &Path, case: &Case, environment: &HashMap<String, String>) -> EvaluationReads {
    let project =
        borzoi_msbuild::ProjectFile::read(path, &borzoi_msbuild::observed::Observer::new())
            .expect("the project reads back from its full path");
    common::parse_fsproj_with_imports(&project, &HashMap::new(), environment, None, None)
        .expect("a generated project parses");
    let probe = ReadProbe {
        properties: Vec::new(),
        item_types: case.probed().into_iter().map(str::to_owned).collect(),
        targets: Vec::new(),
        execute: None,
    };
    parse_fsproj_reads(
        &project,
        &HashMap::new(),
        environment,
        None,
        None,
        None,
        &probe,
    )
    .unwrap()
    .1
}

/// Hold `read`, if exact, to MSBuild's `theirs`: its identities, the escaped
/// spelling of each row that claims one, and every metadatum not marked
/// unknown. Returns whether it was compared.
fn grade(read: &ItemRead, theirs: &[OracleItem], what: &str, xml: &str) -> bool {
    if !read.exact {
        return false;
    }
    let rows = read.items.as_deref().unwrap_or_default();
    let ours: Vec<&str> = rows.iter().map(|r| r.identity.as_str()).collect();
    let msbuild: Vec<&str> = theirs.iter().map(|item| item.identity.as_str()).collect();
    assert_eq!(
        ours, msbuild,
        "{what}: an exact list differs from MSBuild's in\n{xml}"
    );
    for (row, item) in rows.iter().zip(theirs) {
        if let Some(escaped) = &row.escaped_identity {
            assert_eq!(
                escaped, &item.escaped,
                "{what}: item {:?} is spelt {escaped:?}, by MSBuild {:?}, in\n{xml}",
                row.identity, item.escaped
            );
        }
        for (name, expected) in &item.metadata {
            let name = name.to_ascii_lowercase();
            if row.uncertain_metadata.contains(&name) {
                continue;
            }
            let Some(read) = row
                .metadata
                .get(&name)
                .map(String::as_str)
                .or(row.metadata_complete.then_some(""))
            else {
                continue;
            };
            assert_eq!(
                read, expected,
                "{what}: item {:?} reads %({name}) as {read:?}, MSBuild as {expected:?}, in\n{xml}",
                row.identity
            );
        }
    }
    true
}

/// The evaluations a list is graded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Mode {
    Build,
    DesignTime,
}

/// Evaluate `case` both ways, and hold every exact list to MSBuild's build and
/// design-time evaluations, neither of which may reject the project. Returns
/// the lists compared, by mode and type.
fn check(oracle: &mut Oracle, case: &Case) -> Vec<(Mode, &'static str)> {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&host_fs::canonicalize(dir.path()).unwrap(), case);
    let xml = case.xml();
    let reads = reads(&path, case, &common::oracle_environment());
    let mut compared = Vec::new();
    for item_type in case.probed() {
        let read = &reads.items[item_type];
        let mut names: Vec<String> = NAMES.iter().map(|n| (*n).to_owned()).collect();
        for row in read.items.iter().flatten() {
            names.extend(row.metadata.keys().cloned());
        }
        names.sort_by_key(|n| n.to_ascii_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        for mode in [Mode::Build, Mode::DesignTime] {
            let theirs = match mode {
                Mode::Build => oracle.items_meta_spelled(&xml, &path, item_type, &names),
                Mode::DesignTime => {
                    oracle.items_meta_spelled_design_time(&xml, &path, item_type, &names)
                }
            };
            match theirs {
                Some(theirs) => {
                    if grade(read, &theirs, item_type, &xml) {
                        compared.push((mode, item_type));
                    }
                }
                None => assert!(
                    !read.exact,
                    "{item_type} is exact, and MSBuild's {mode:?} evaluation rejects\n{xml}"
                ),
            }
        }
    }
    compared
}

/// Every exact list is MSBuild's, and the generated cases (the corners
/// aside) reach the comparison for every type in both modes.
#[test]
fn exact_lists_match_msbuild_in_both_evaluations() {
    let mut oracle = Oracle::spawn();
    for case in &corners() {
        check(&mut oracle, case);
    }
    let mut compared: BTreeMap<(Mode, &str), usize> = BTreeMap::new();
    for case in &cases() {
        for key in check(&mut oracle, case) {
            *compared.entry(key).or_default() += 1;
        }
    }
    for mode in [Mode::Build, Mode::DesignTime] {
        for item_type in TYPES {
            assert!(
                compared
                    .get(&(mode, item_type))
                    .copied()
                    .unwrap_or_default()
                    > 0,
                "no generated {item_type} list reached the {mode:?} comparison: {compared:?}"
            );
        }
    }
}

/// MSBuild strands fragments of the batch of the first two `Update`s and
/// applies them past the `Include`, which in document order they precede and
/// so could not touch: `Alpha` takes the first override, `Beta` the second.
/// The walk declines the list rather than miss that.
#[test]
fn a_stranded_update_is_declined() {
    let case = &corners()[0];
    let dir = tempfile::tempdir().unwrap();
    let path = write(&host_fs::canonicalize(dir.path()).unwrap(), case);
    let mut oracle = Oracle::spawn();
    let theirs = oracle
        .items_meta(&case.xml(), &path, "PackageReference", &["VersionOverride"])
        .expect("MSBuild evaluates the project");
    let overrides: Vec<(&str, &str)> = theirs
        .iter()
        .map(|(identity, m)| (identity.as_str(), m["VersionOverride"].as_str()))
        .collect();
    assert_eq!(overrides, [("Alpha", "1.0"), ("Beta", "2.0")]);
    let reads = reads(&path, case, &common::oracle_environment());
    assert!(!reads.items["PackageReference"].exact);
}

/// The corners whose `PackageReference` set the walk must withdraw, by their
/// place in [`corners`]: an `Update` spelt as a hazard, a spec that repeats a
/// fragment, and a plain `Update` MSBuild matches onto an `Include` spelt as
/// one. A hazard's match differs between platforms, and some (`Alpha%20`,
/// `Alpha.`) match only on Windows, so the comparison with MSBuild here cannot
/// show the withdrawal; and the probe's list is not exact for these
/// identities by their shape alone, so its `exact` cannot either.
const WITHDRAWN_CORNERS: std::ops::Range<usize> = 6..14;

/// Each of [`WITHDRAWN_CORNERS`] marks the `PackageReference` set uncertain
/// (the probe's `tainted`, which is the set's own flag), on the `Update`'s
/// side and on a captured `Include`'s. Pure Rust: the walk runs with an empty
/// environment and no SDK.
#[test]
fn a_hazardous_identity_withdraws_the_package_set() {
    let root = tempfile::tempdir().unwrap();
    let root = host_fs::canonicalize(root.path()).unwrap();
    let corners = corners();
    for (i, case) in corners[WITHDRAWN_CORNERS].iter().enumerate() {
        let fragments: Vec<&str> = case
            .groups
            .iter()
            .flat_map(|g| &g.elements)
            .flat_map(|e| match &e.spec {
                Spec::Fragments(ids) => ids.clone(),
                _ => Vec::new(),
            })
            .collect();
        let repeats = case.groups.iter().flat_map(|g| &g.elements).any(|e| {
            matches!(&e.spec, Spec::Fragments(ids) if ids.iter().enumerate().any(|(j, id)| ids[..j].contains(id)))
        });
        assert!(
            repeats || fragments.iter().any(|f| HAZARD.contains(f)),
            "corner {i} of the withdrawn ones holds no hazard:\n{}",
            case.xml()
        );
        let path = write(&root.join(format!("withdrawn-{i}")), case);
        let reads = reads(&path, case, &HashMap::new());
        assert!(
            reads.items["PackageReference"].tainted,
            "the walk does not withdraw the package set of\n{}",
            case.xml()
        );
    }
}

/// The oracle evaluates as a design-time host does when asked: an illegal
/// condition on an item under a false group gate is skipped by a build and
/// read, and rejected, by a design-time evaluation.
#[test]
fn the_oracle_takes_the_design_time_flag() {
    let xml = r#"<Project>
  <ItemGroup>
    <Helper Include="a%2Eb" />
  </ItemGroup>
  <ItemGroup Condition="'x' == 'y'">
    <Helper Include="c" Condition="(" />
  </ItemGroup>
</Project>
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = host_fs::canonicalize(dir.path()).unwrap().join("p.fsproj");
    std::fs::write(&path, xml).unwrap();
    let mut oracle = Oracle::spawn();
    let build = oracle
        .items_meta_spelled(xml, &path, "Helper", &[])
        .expect("a build skips the gated item");
    let spelt: Vec<(&str, &str)> = build
        .iter()
        .map(|item| (item.identity.as_str(), item.escaped.as_str()))
        .collect();
    assert_eq!(spelt, [("a.b", "a%2Eb")]);
    assert!(
        oracle
            .items_meta_spelled_design_time(xml, &path, "Helper", &[])
            .is_none(),
        "a design-time evaluation reads the gated item's condition and rejects"
    );
}

/// The fragments of an earlier `Include` in `case`, for each `Update` that
/// names one of them, read from the document: an `Update` of `@(T)` names
/// every earlier item, and one of fragments names those it spells as an
/// earlier `Include` does, ASCII case aside.
fn updates_naming_an_include(case: &Case) -> Vec<(Gate, &Element, Vec<&'static str>)> {
    let mut included: Vec<&'static str> = Vec::new();
    let mut out = Vec::new();
    for (group, e) in case.elements() {
        match (&e.spec, e.update) {
            (Spec::Fragments(fragments), false) => included.extend(fragments),
            (Spec::Fragments(fragments), true) => {
                let named: Vec<&str> = fragments
                    .iter()
                    .copied()
                    .filter(|f| included.iter().any(|i| i.eq_ignore_ascii_case(f)))
                    .collect();
                if !named.is_empty() {
                    out.push((group, e, named));
                }
            }
            (Spec::Itself, true) => out.push((group, e, included.clone())),
            _ => {}
        }
    }
    out
}

/// Whether some `Update` of `case` names an earlier `Include`'s identity spelt
/// otherwise: in another case, or another of the spellings [`partner`] pairs.
fn updates_an_included_identity_spelt_otherwise(case: &Case) -> bool {
    let stem = |id: &str| {
        let lower = id.to_lowercase();
        let lower = lower
            .trim_start_matches("./")
            .trim_start_matches(".\\")
            .trim_start_matches("sub/../");
        lower
            .trim_end_matches("%20")
            .trim_end_matches('.')
            .to_owned()
    };
    let mut included: Vec<&str> = Vec::new();
    for (_, e) in case.elements() {
        if let Spec::Fragments(fragments) = &e.spec {
            if !e.update {
                included.extend(fragments);
            } else if fragments
                .iter()
                .any(|f| included.iter().any(|i| i != f && stem(i) == stem(f)))
            {
                return true;
            }
        }
    }
    false
}

/// Whether `case`'s list is exact and holds the value of some `Update` that
/// certainly runs and names a plain identity an earlier `Include` holds: a
/// row of that identity holds, not marked unknown, the value of a name the
/// `Update` writes with no condition or a true one, a literal only an
/// `Update` writes.
fn exact_with_an_update_certain(case: &Case, read: &ItemRead) -> bool {
    if !read.exact {
        return false;
    }
    let rows = read.items.as_deref().unwrap_or_default();
    updates_naming_an_include(case)
        .into_iter()
        .filter(|(group, e, _)| *group == Gate::None && e.gate == Gate::None)
        .any(|(_, e, named)| {
            named.iter().filter(|n| PLAIN.contains(n)).any(|n| {
                rows.iter()
                    .filter(|row| row.identity.eq_ignore_ascii_case(n))
                    .any(|row| {
                        e.metadata
                            .iter()
                            .filter(|m| {
                                matches!(m.child, None | Some(None | Some("'$(Name)' == 'n'")))
                            })
                            .any(|m| {
                                let name = m.name.to_ascii_lowercase();
                                // A literal no `Include` or definition writes,
                                // so the row holds it only through an `Update`.
                                UPDATE_ONLY_LITERALS.contains(&m.value)
                                    && !row.uncertain_metadata.contains(&name)
                                    && row.metadata.get(&name).map(String::as_str) == Some(m.value)
                            })
                    })
            })
        })
}

/// How many runs [`repeated_updates`] gives each type: [`corners`] ends
/// with them.
const REPEATED_RUNS: usize = 4;

/// Whether `read` is exact and its `Alpha` row holds, not marked unknown,
/// the `Version` the last of a [`repeated_updates`] run's `Update`s writes,
/// so that grading it against MSBuild tests the runs' order.
fn holds_the_repeated_update_value(read: &ItemRead) -> bool {
    read.exact
        && read.items.as_deref().unwrap_or_default().iter().any(|row| {
            row.identity == "Alpha"
                && !row.uncertain_metadata.iter().any(|name| name == "version")
                && row.metadata.get("version").map(String::as_str) == Some(REPEATED_UPDATE_VALUE)
        })
}

/// Every case's verdict, the corners' among them, pinned in
/// `item_update_verdicts.txt`, with two counts per type: the cases holding an
/// `Update` that names an earlier `Include`'s identity, read from the
/// document, and the exact lists holding a certain `Update`'s value. Pure
/// Rust: the walk runs with an empty environment and no SDK.
#[test]
fn every_verdict_is_pinned() {
    let root = tempfile::tempdir().unwrap();
    let root = host_fs::canonicalize(root.path()).unwrap();
    let empty = HashMap::new();
    let mut pins = Vec::new();
    let mut by_type: BTreeMap<&str, (usize, usize, usize, usize, usize)> = BTreeMap::new();
    let pin = |key: String, case: &Case, pins: &mut Vec<(String, String)>| {
        let dir = root.join(key.replace(' ', "-"));
        let path = write(&dir, case);
        let reads = reads(&path, case, &empty);
        for item_type in case.probed() {
            pins.push((
                format!("{key} {item_type}"),
                common::list_verdict(&reads.items[item_type]),
            ));
        }
        reads
    };
    let mut repeated: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let corners = corners();
    let repeated_from = corners.len() - TYPES.len() * REPEATED_RUNS;
    for (i, case) in corners.iter().enumerate() {
        let reads = pin(format!("corner {i:02}"), case, &mut pins);
        if i >= repeated_from {
            let read = &reads.items[case.item_type];
            let counts = repeated.entry(case.item_type).or_default();
            counts.0 += 1;
            counts.1 += usize::from(holds_the_repeated_update_value(read));
        }
    }
    for (item_type, (corners, graded)) in &repeated {
        pins.push((
            format!("count {item_type} repeated updates"),
            format!("{corners} corners, {graded} exact with the last update's value"),
        ));
    }
    for (i, case) in cases().iter().enumerate() {
        let reads = pin(format!("case {i:04}"), case, &mut pins);
        let read = &reads.items[case.item_type];
        let counts = by_type.entry(case.item_type).or_default();
        counts.0 += 1;
        counts.1 += usize::from(!updates_naming_an_include(case).is_empty());
        counts.2 += usize::from(exact_with_an_update_certain(case, read));
        counts.4 += usize::from(updates_an_included_identity_spelt_otherwise(case));
        // An `Update` that may run, under an undecided group gate, declines
        // the whole list, and any copy of it.
        if case.groups.iter().any(|g| {
            matches!(g.gate, Gate::Undecided(_))
                && g.elements
                    .iter()
                    .any(|e| e.update && e.gate != Gate::SwitchFalse)
        }) {
            counts.3 += 1;
            for item_type in case.probed() {
                assert!(
                    !reads.items[item_type].exact,
                    "an undecided group's Update, yet {item_type} is exact:\n{}",
                    case.xml()
                );
            }
        }
    }
    for (item_type, (cases, naming, certain, undecided, spelt)) in &by_type {
        assert!(
            *spelt * 20 >= *cases,
            "only {spelt} {item_type} cases update an included identity spelt otherwise"
        );
        assert!(
            naming * 4 >= *cases,
            "only {naming} of {cases} {item_type} cases update an included identity"
        );
        assert!(
            *undecided > 0,
            "no {item_type} case has an undecided group gate"
        );
        pins.push((
            format!("count {item_type}"),
            format!(
                "{cases} cases, {naming} update an included identity ({spelt} spelt \
                 otherwise), {certain} exact with an update's value, {undecided} with an \
                 undecided group gate"
            ),
        ));
    }
    let (cases, _, certain, _, _) = by_type["PackageReference"];
    assert!(
        certain * 40 >= cases,
        "only {certain} of {cases} PackageReference lists are exact with an update's value"
    );
    manifest::check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/item_update_verdicts.txt"),
        &Manifest::from_keyed(pins).expect("well-formed entries"),
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \\\n    \
         fsproj_item_update_generative_diff::every_verdict_is_pinned",
    );
}
