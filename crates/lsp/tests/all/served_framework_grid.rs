//! Which inner build the LSP serves a multi-targeted project under, held to the
//! frameworks MSBuild's `TargetFrameworks` declares (#1121).
//!
//! A closed grid. The plural's first write is absent or `net9.0;net10.0`; a
//! second write of `net8.0;net10.0` follows under each [`Gate`]. Each cell's
//! project also defines `NINE` and references `Nine` only in its `net9.0`
//! inner build, and references `Any` in every build. MSBuild's answer for
//! each cell is data ([`Cell::msbuild`]): the frameworks its plural holds, and
//! from them which inner builds exist.
//!
//! Each cell is asked on its own, through the served framework and the served
//! defines verdict, and through a consumer that restored it under each of the
//! three frameworks, through the node the consumer's compile-closure walk
//! gives it. The answer is right when it names a framework MSBuild declares,
//! or none, and when a certain define list or a framework-labelled node's
//! edges are those of the build it names.
//!
//! [`answers_are_pinned_and_wrong_only_where_listed`] is pure Rust: it pins
//! every answer and fails on any cell that is wrong but not in [`KNOWN_WRONG`],
//! or listed there but right. [`the_msbuild_column_is_msbuild_s`] holds the
//! column to MSBuild itself through the condition oracle's `project` op.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use borzoi::project_deferral::ProjectEvaluation;
use borzoi::project_graph::{NodeTfm, ProjectNode};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::workspace::{ServedTfm, Workspace};
use borzoi_msbuild::PropertyRead;
use borzoi_msbuild::observed::Observer;
use borzoi_verdict::Verdict;

use crate::common::host_fs;

/// The three frameworks the grid's writes name.
const FRAMEWORKS: [&str; 3] = ["net8.0", "net9.0", "net10.0"];

/// The plural's first write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum First {
    Absent,
    NineTen,
}

/// The gate on the second write, `net8.0;net10.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// No condition.
    None,
    /// `Condition="true"`.
    True,
    /// `Condition="false"`.
    False,
    /// The arcade idiom: true in the outer build only.
    OuterBuild,
    /// On `Pick`, written as `$(Tfms.Substring(0))`, a function the walk
    /// refuses to compute; MSBuild reads `net8.0`.
    RefusedName,
    /// On `Imported`, written only in a file imported through a path the walk
    /// refuses to compute; MSBuild reads `net8.0`.
    BehindImport,
}

const FIRSTS: [First; 2] = [First::Absent, First::NineTen];
const GATES: [Gate; 6] = [
    Gate::None,
    Gate::True,
    Gate::False,
    Gate::OuterBuild,
    Gate::RefusedName,
    Gate::BehindImport,
];

#[derive(Debug, Clone, Copy)]
struct Cell {
    first: First,
    gate: Gate,
}

impl Cell {
    fn all() -> impl Iterator<Item = Cell> {
        FIRSTS
            .into_iter()
            .flat_map(|first| GATES.into_iter().map(move |gate| Cell { first, gate }))
    }

    fn name(self) -> String {
        format!("{:?}/{:?}", self.first, self.gate)
    }

    /// MSBuild's `TargetFrameworks` in the outer build, the build that
    /// dispatches the inner ones. Every gate but `False` holds there (the
    /// refused and imported names read `net8.0`, and `TargetFramework` is
    /// empty), so the second write wins wherever it fires.
    fn msbuild(self) -> &'static [&'static str] {
        match (self.first, self.gate) {
            (First::Absent, Gate::False) => &[],
            (First::NineTen, Gate::False) => &["net9.0", "net10.0"],
            (_, _) => &["net8.0", "net10.0"],
        }
    }

    /// The project's text.
    fn project(self) -> String {
        let first = match self.first {
            First::Absent => "",
            First::NineTen => "\n    <TargetFrameworks>net9.0;net10.0</TargetFrameworks>",
        };
        let condition = match self.gate {
            Gate::None => String::new(),
            Gate::True => " Condition=\"true\"".to_string(),
            Gate::False => " Condition=\"false\"".to_string(),
            Gate::OuterBuild => " Condition=\"'$(TargetFramework)' == ''\"".to_string(),
            Gate::RefusedName => " Condition=\"'$(Pick)' == 'net8.0'\"".to_string(),
            Gate::BehindImport => " Condition=\"'$(Imported)' == 'net8.0'\"".to_string(),
        };
        let import = match self.gate {
            Gate::BehindImport => "\n  <Import Project=\"$(Tfms.Substring(0)).props\" />",
            _ => "",
        };
        format!(
            "<Project>
  <PropertyGroup>
    <Tfms>net8.0</Tfms>
    <Pick>$(Tfms.Substring(0))</Pick>
  </PropertyGroup>{import}
  <PropertyGroup>{first}
    <TargetFrameworks{condition}>net8.0;net10.0</TargetFrameworks>
  </PropertyGroup>
  <PropertyGroup Condition=\"'$(TargetFramework)' == 'net9.0'\">
    <DefineConstants>NINE</DefineConstants>
  </PropertyGroup>
  <ItemGroup>
    <ProjectReference Include=\"../Any/Any.fsproj\" />
    <ProjectReference Include=\"../Nine/Nine.fsproj\" Condition=\"'$(TargetFramework)' == 'net9.0'\" />
  </ItemGroup>
</Project>"
        )
    }
}

/// The file the `BehindImport` gate's import names, as MSBuild computes it.
const IMPORTED: (&str, &str) = (
    "P/net8.0.props",
    "<Project>\n  <PropertyGroup>\n    <Imported>net8.0</Imported>\n  </PropertyGroup>\n</Project>",
);

/// Whether MSBuild's build under `tfm` defines `NINE`, and which of `Any` and
/// `Nine` it references; `""` is the build with no `TargetFramework`, the
/// outer one or the only one.
fn inner_build(tfm: &str) -> (bool, Vec<&'static str>) {
    if tfm == "net9.0" {
        (true, vec!["Any", "Nine"])
    } else {
        (false, vec!["Any"])
    }
}

/// The cell's project, its consumer and the projects it references, written
/// into a temporary directory.
struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl World {
    fn new(cell: Cell) -> Self {
        let dir = tempfile::TempDir::new().expect("a temporary directory");
        let root = host_fs::canonicalize(dir.path()).expect("a canonical temporary directory");
        let bare = "<Project />".to_string();
        let consumer = "<Project>\n  <ItemGroup>\n    <ProjectReference Include=\"../P/P.fsproj\" />\n  </ItemGroup>\n</Project>".to_string();
        let files = [
            ("P/P.fsproj", cell.project()),
            (IMPORTED.0, IMPORTED.1.to_string()),
            ("C/C.fsproj", consumer),
            ("Any/Any.fsproj", bare.clone()),
            ("Nine/Nine.fsproj", bare),
        ];
        for (name, text) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(&path, text).expect("a project file");
        }
        World { _dir: dir, root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn workspace(globals: &HashMap<String, String>) -> Workspace {
        crate::common::workspace::workspace_with_build_properties(
            SdkDiscoveryEnv::default(),
            globals.clone(),
        )
    }
}

/// What the LSP answers for one cell.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answers {
    /// `served_tfm_for_project` on the project itself.
    served: String,
    /// Its served defines verdict: `certain [..]` or `unknown`.
    defines: String,
    /// The project's node in the consumer's walk, the consumer having
    /// restored it under each of [`FRAMEWORKS`] in turn.
    nodes: [String; 3],
}

/// A node's framework, edges and whether its list was suppressed, as one line.
fn node_line(node: &ProjectNode) -> String {
    let tfm = match &node.tfm {
        NodeTfm::Known(tfm) => tfm.clone(),
        other => format!("{other:?}"),
    };
    let edges: Vec<String> = node
        .references
        .iter()
        .map(|edge| {
            edge.target
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("?")
                .to_string()
        })
        .collect();
    let suppressed = if node.references_uncertain {
        " suppressed"
    } else {
        ""
    };
    format!("{tfm} [{}]{suppressed}", edges.join(" "))
}

/// What the LSP answers for `cell` under the caller's build `globals`.
fn answers(cell: Cell, globals: &HashMap<String, String>) -> Answers {
    let world = World::new(cell);
    let project = world.path("P/P.fsproj");
    let mut ws = World::workspace(globals);
    let served = match ws.served_tfm_for_project(&project) {
        ServedTfm::Tfm(tfm) => tfm,
        other => format!("{other:?}"),
    };
    // The two refused gates are refused: a walk that computes the name they
    // read gates nothing it cannot see, and the cell no longer tests what it
    // is named for.
    let refused = match cell.gate {
        Gate::RefusedName => Some("Pick"),
        Gate::BehindImport => Some("Imported"),
        _ => None,
    };
    if let Some(name) = refused {
        let read = ws
            .project(&project)
            .unwrap_or_else(|| panic!("{} does not evaluate", cell.name()))
            .property(name);
        assert!(
            !matches!(read, PropertyRead::Value(_) | PropertyRead::Unset),
            "{}: the walk reads {name} as {read:?}, so the gate is not refused",
            cell.name()
        );
    }
    let defines = match ws.project_evaluation(&project) {
        ProjectEvaluation::Evaluated {
            defines: Verdict::Certain(defines),
            ..
        } => format!("certain [{}]", defines.join(" ")),
        ProjectEvaluation::Evaluated {
            defines: Verdict::Unknown(_),
            ..
        } => "unknown".to_string(),
        ProjectEvaluation::Failed => "failed".to_string(),
    };
    let nodes = FRAMEWORKS.map(|restored| {
        let ws = World::workspace(globals);
        let producer_tfms = BTreeMap::from([(project.clone(), restored.to_string())]);
        let graph = ws.project_graph_with_producer_tfms(
            &world.path("C/C.fsproj"),
            &producer_tfms,
            &Observer::new(),
        );
        graph
            .nodes
            .iter()
            .find(|node| node.path == project)
            .map_or_else(|| "absent".to_string(), node_line)
    });
    Answers {
        served,
        defines,
        nodes,
    }
}

/// The labels an answer gives where it names no framework: every
/// [`ServedTfm`] and [`NodeTfm`] variant but the one that carries a framework,
/// and a node the walk did not reach. Any other label names a framework.
const NO_FRAMEWORK: [&str; 5] = [
    "Untrusted",
    "NoneDeclared",
    "Unresolved",
    "NotEvaluated",
    "absent",
];

/// The framework `label` names, or `None` when it names none.
fn framework(label: &str) -> Option<&str> {
    (!NO_FRAMEWORK.contains(&label)).then_some(label)
}

/// The symbols of a `certain [..]` defines answer.
fn symbols(defines: &str) -> Vec<&str> {
    defines
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split_whitespace()
        .collect()
}

/// Why `answers` is wrong for `cell`, held to [`Cell::msbuild`]: each reason
/// one sentence.
fn wrongs(cell: Cell, answers: &Answers) -> Vec<String> {
    let declared = cell.msbuild();
    let mut wrongs = Vec::new();
    let served = framework(&answers.served);
    if let Some(tfm) = served
        && !declared.contains(&tfm)
    {
        wrongs.push(format!("serves {tfm}, a build MSBuild does not have"));
    }
    if let Some(defines) = answers.defines.strip_prefix("certain ") {
        // With no framework served, the build in hand is the outer one or the
        // only one: the build with no `TargetFramework`.
        let build = served.unwrap_or("");
        if !declared.contains(&build) && !build.is_empty() {
            wrongs.push(format!(
                "certain defines {defines} for {build}, a build MSBuild does not have"
            ));
        } else if symbols(defines).contains(&"NINE") != inner_build(build).0 {
            wrongs.push(format!(
                "certain defines {defines} for the build serving {served:?}"
            ));
        }
    }
    for (restored, line) in FRAMEWORKS.iter().zip(&answers.nodes) {
        let (label, rest) = line.split_once(' ').unwrap_or((line, ""));
        // A suppressed list claims no edge, whatever it holds.
        let suppressed = rest.ends_with("suppressed");
        let edges: Vec<&str> = rest
            .trim_end_matches(" suppressed")
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split_whitespace()
            .collect();
        match framework(label) {
            Some(tfm) if !declared.contains(&tfm) => wrongs.push(format!(
                "restored {restored}: the node is {tfm}, a build MSBuild does not have"
            )),
            Some(tfm) => {
                if !suppressed && edges != inner_build(tfm).1 {
                    wrongs.push(format!(
                        "restored {restored}: the node is {line}, where MSBuild's {tfm} build \
                         references {:?}",
                        inner_build(tfm).1
                    ));
                }
            }
            // A node that names no framework claims only the edges every
            // build MSBuild has takes: the only build where it declares none.
            None if !suppressed => {
                let builds: Vec<&str> = if declared.is_empty() {
                    vec![""]
                } else {
                    declared.to_vec()
                };
                if let Some(build) = builds.iter().find(|build| {
                    edges
                        .iter()
                        .any(|edge| !inner_build(build).1.contains(edge))
                }) {
                    wrongs.push(format!(
                        "restored {restored}: the node is {line}, but MSBuild's {build:?} build \
                         references {:?}",
                        inner_build(build).1
                    ));
                }
            }
            None => {}
        }
    }
    wrongs
}

/// Every cell's answers today, as `(cell, served, defines, [node restored
/// net8.0, net9.0, net10.0])`.
const PINNED: &[(&str, &str, &str, [&str; 3])] = &[
    (
        "Absent/None",
        "net8.0",
        "certain []",
        ["net8.0 [Any]", "Unresolved [Any]", "net10.0 [Any]"],
    ),
    (
        "Absent/True",
        "net8.0",
        "certain []",
        ["net8.0 [Any]", "Unresolved [Any]", "net10.0 [Any]"],
    ),
    (
        "Absent/False",
        "NoneDeclared",
        "certain []",
        [
            "NoneDeclared [Any]",
            "NoneDeclared [Any]",
            "NoneDeclared [Any]",
        ],
    ),
    (
        "Absent/OuterBuild",
        "net8.0",
        "certain []",
        ["net8.0 [Any]", "Unresolved [Any]", "net10.0 [Any]"],
    ),
    (
        "Absent/RefusedName",
        "Untrusted",
        "unknown",
        [
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
        ],
    ),
    (
        "Absent/BehindImport",
        "Untrusted",
        "unknown",
        [
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
        ],
    ),
    (
        "NineTen/None",
        "net8.0",
        "certain []",
        ["net8.0 [Any]", "Unresolved [Any]", "net10.0 [Any]"],
    ),
    (
        "NineTen/True",
        "net8.0",
        "certain []",
        ["net8.0 [Any]", "Unresolved [Any]", "net10.0 [Any]"],
    ),
    (
        "NineTen/False",
        "net9.0",
        "certain [NINE]",
        ["Unresolved [Any]", "net9.0 [Any Nine]", "net10.0 [Any]"],
    ),
    (
        "NineTen/OuterBuild",
        "net8.0",
        "certain []",
        ["net8.0 [Any]", "Unresolved [Any]", "net10.0 [Any]"],
    ),
    (
        "NineTen/RefusedName",
        "Untrusted",
        "unknown",
        [
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
        ],
    ),
    (
        "NineTen/BehindImport",
        "Untrusted",
        "unknown",
        [
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
            "Unresolved [] suppressed",
        ],
    ),
];

/// The cells answered wrongly today, each with its reasons.
const KNOWN_WRONG: &[(&str, &[&str])] = &[];

/// The LSP's answers over the grid are exactly [`PINNED`], and wrong exactly
/// where [`KNOWN_WRONG`] says.
#[test]
fn answers_are_pinned_and_wrong_only_where_listed() {
    let mut observed = Vec::new();
    let mut wrong = Vec::new();
    for cell in Cell::all() {
        let answers = answers(cell, &HashMap::new());
        let reasons = wrongs(cell, &answers);
        if !reasons.is_empty() {
            wrong.push((cell.name(), reasons));
        }
        observed.push((cell.name(), answers));
    }
    // The arcade idiom's plural is no doubted one: its cells are served.
    for (name, answers) in &observed {
        if name.ends_with("/OuterBuild") {
            assert_eq!(answers.served, "net8.0", "{name} is no longer served");
        }
    }
    let pinned: Vec<(String, Answers)> = PINNED
        .iter()
        .map(|(name, served, defines, nodes)| {
            (
                name.to_string(),
                Answers {
                    served: served.to_string(),
                    defines: defines.to_string(),
                    nodes: nodes.map(str::to_string),
                },
            )
        })
        .collect();
    let known: Vec<(String, Vec<String>)> = KNOWN_WRONG
        .iter()
        .map(|(name, reasons)| {
            (
                name.to_string(),
                reasons.iter().map(|r| r.to_string()).collect(),
            )
        })
        .collect();
    let render_pinned = observed
        .iter()
        .map(|(name, a)| {
            format!(
                "    (\"{name}\", \"{}\", \"{}\", [\"{}\", \"{}\", \"{}\"]),",
                a.served, a.defines, a.nodes[0], a.nodes[1], a.nodes[2]
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let render_wrong = wrong
        .iter()
        .map(|(name, reasons)| format!("    (\"{name}\", &{reasons:?}),"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        observed == pinned && wrong == known,
        "the grid moved; today it reads\nPINNED:\n{render_pinned}\nKNOWN_WRONG:\n{render_wrong}"
    );
}

/// Under an empty `TargetFramework` global, which asks for the outer build
/// (a caller's choice the LSP honours without a second pass), no cell is
/// answered wrongly. MSBuild's plural is the column's there too: an empty
/// global leaves `'$(TargetFramework)' == ''` true and writes nothing.
#[test]
fn under_an_empty_target_framework_global_no_cell_is_wrong() {
    let globals = HashMap::from([("TargetFramework".to_string(), String::new())]);
    let wrong: Vec<String> = Cell::all()
        .flat_map(|cell| {
            let answers = answers(cell, &globals);
            wrongs(cell, &answers)
                .into_iter()
                .map(move |reason| format!("{}: {reason} ({answers:?})", cell.name()))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A resident condition oracle, asked for properties of a project file.
fn msbuild_properties(
    oracle: &mut crate::common::SdkOracle,
    world: &World,
    cell: Cell,
    globals: &HashMap<&str, &str>,
    names: &[&str],
) -> HashMap<String, String> {
    oracle
        .project_properties(&cell.project(), &world.path("P/P.fsproj"), names, globals)
        .unwrap_or_else(|| panic!("MSBuild rejects {}", cell.name()))
}

/// Each cell's [`Cell::msbuild`] column, and the inner builds it names, are
/// what MSBuild evaluates.
#[test]
fn the_msbuild_column_is_msbuild_s() {
    let packages = tempfile::TempDir::new().expect("a temporary directory");
    let mut oracle = crate::common::SdkOracle::spawn(packages.path());
    let mut failures = Vec::new();
    for cell in Cell::all() {
        let world = World::new(cell);
        let outer = msbuild_properties(
            &mut oracle,
            &world,
            cell,
            &HashMap::new(),
            &["TargetFrameworks"],
        );
        let plural: Vec<&str> = outer["TargetFrameworks"]
            .split(';')
            .map(str::trim)
            .filter(|tfm| !tfm.is_empty())
            .collect();
        let under_empty = msbuild_properties(
            &mut oracle,
            &world,
            cell,
            &HashMap::from([("TargetFramework", "")]),
            &["TargetFrameworks"],
        );
        if under_empty["TargetFrameworks"] != outer["TargetFrameworks"] {
            failures.push(format!(
                "{}: an empty TargetFramework global moves MSBuild's plural to {:?}",
                cell.name(),
                under_empty["TargetFrameworks"]
            ));
        }
        if plural != cell.msbuild() {
            failures.push(format!(
                "{}: MSBuild's plural is {plural:?}, the column says {:?}",
                cell.name(),
                cell.msbuild()
            ));
            continue;
        }
        // `""` is the build with no `TargetFramework` global: the outer build,
        // or the only one where the plural is empty.
        for tfm in std::iter::once("").chain(plural) {
            let globals: HashMap<&str, &str> = if tfm.is_empty() {
                HashMap::new()
            } else {
                HashMap::from([("TargetFramework", tfm)])
            };
            let inner =
                msbuild_properties(&mut oracle, &world, cell, &globals, &["DefineConstants"]);
            let nine = inner["DefineConstants"].split(';').any(|d| d == "NINE");
            if nine != inner_build(tfm).0 {
                failures.push(format!(
                    "{}: MSBuild's {tfm} build defines {:?}",
                    cell.name(),
                    inner["DefineConstants"]
                ));
            }
            let references: Vec<String> = oracle
                .items(
                    &cell.project(),
                    &world.path("P/P.fsproj"),
                    "ProjectReference",
                    &globals,
                )
                .unwrap_or_else(|| panic!("MSBuild rejects {}", cell.name()))
                .iter()
                .map(|path| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("?")
                        .to_string()
                })
                .collect();
            if references != inner_build(tfm).1 {
                failures.push(format!(
                    "{}: MSBuild's {tfm} build references {references:?}",
                    cell.name()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
