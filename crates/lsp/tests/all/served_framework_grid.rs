//! Which inner build the LSP serves a multi-targeted project under, held to
//! the frameworks MSBuild's `TargetFrameworks` declares (#1121).
//!
//! The claim: over the closed grid below, the target framework the LSP serves
//! a project under is one MSBuild's outer build lists in `TargetFrameworks`,
//! or none; and so is the framework it gives that project as a graph node when
//! a consumer restored against some framework references it. Where the LSP
//! commits to the served build's `DefineConstants`, they are that build's, or,
//! where it serves none, every declared build's. Where it names a node's
//! framework, that is the one the consumer restored, and the node's edges are
//! that inner build's `<ProjectReference>`s; where it names none, the edges it
//! keeps are ones every build MSBuild declares takes. A consumer restored
//! against a framework `P` does not declare stands for a stale assets file.
//!
//! The projects use no SDK, so MSBuild dispatches no inner builds and defines
//! nothing of its own: an inner build here is the evaluation with
//! `TargetFramework` seeded as a global, as the LSP seeds it and as the SDK's
//! dispatch does.
//!
//! The grid crosses the plural's first write (absent, or `net9.0;net10.0`)
//! with a second write of `net8.0;net10.0` under each [`Gate`]. Every cell is
//! asked on its own ([`Workspace::served_tfm_for_project`] and the defines
//! verdict of [`Workspace::project_evaluation`]) and through a consumer
//! restored against each of the three frameworks
//! ([`Workspace::project_graph_with_producer_tfms`]).
//!
//! MSBuild's answer for each cell is data ([`Cell::msbuild_frameworks`] and
//! the rules beside it); [`the_msbuild_column_is_msbuilds`] holds that data to
//! real MSBuild through the condition oracle's `project` and `items` ops.
//! [`served_frameworks_are_ones_msbuild_declares`] is pure Rust: it pins what
//! the LSP answers in every cell ([`PINNED`]) and the cells where that answer
//! disagrees with MSBuild ([`KNOWN_WRONG`]), so a cell that moves, in either
//! direction, fails it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi::project_deferral::ProjectEvaluation;
use borzoi::project_graph::NodeTfm;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::workspace::{ServedTfm, Workspace};
use borzoi_msbuild::observed::Observer;
use borzoi_verdict::Verdict;

use crate::common::{SdkOracle, host_fs};

/// The frameworks the cells' writes name, in the order a consumer is restored
/// against them.
const FRAMEWORKS: [&str; 3] = ["net8.0", "net9.0", "net10.0"];

/// The plural's first write, ahead of the gated second one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum First {
    /// No first write.
    Absent,
    /// `<TargetFrameworks>net9.0;net10.0</TargetFrameworks>`.
    Nine,
}

/// The gate on the second write, `net8.0;net10.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gate {
    /// Unconditional.
    None,
    /// `'true' == 'true'`.
    True,
    /// `'true' == 'false'`.
    False,
    /// `'$(TargetFramework)' == ''`: the outer build's gate, the arcade idiom.
    OuterBuild,
    /// `'$(Pick)' == 'net8.0'`, where `Pick` is `$(Tfms.Substring(0))`, a
    /// write the walk refuses to compute; MSBuild reads `net8.0`.
    RefusedName,
    /// `'$(Pick)' == 'net8.0'`, where `Pick` is `net8.0`, written in a file
    /// imported through a path the walk refuses to compute.
    HiddenName,
}

const GATES: [Gate; 6] = [
    Gate::None,
    Gate::True,
    Gate::False,
    Gate::OuterBuild,
    Gate::RefusedName,
    Gate::HiddenName,
];

/// One cell of the grid: a project, `P`, written with this first write and
/// gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Cell {
    first: First,
    gate: Gate,
}

/// The file [`Gate::HiddenName`] imports, which writes `Pick`.
const HIDDEN_IMPORT: &str = "pick.props";

impl Cell {
    fn all() -> Vec<Cell> {
        [First::Absent, First::Nine]
            .into_iter()
            .flat_map(|first| GATES.into_iter().map(move |gate| Cell { first, gate }))
            .collect()
    }

    /// `P`'s project text. It defines `EIGHT`, `NINE` and `TEN` in the
    /// `net8.0`, `net9.0` and `net10.0` builds, and references `Q` in every
    /// build and `E`, `N` and `T` in the `net8.0`, `net9.0` and `net10.0`
    /// builds, so the defines and the edges each say which build was read.
    fn project(self) -> String {
        let setup = match self.gate {
            Gate::RefusedName => {
                "  <PropertyGroup>\n    <Tfms>net8.0</Tfms>\n    <Pick>$(Tfms.Substring(0))</Pick>\n  </PropertyGroup>\n"
                    .to_string()
            }
            Gate::HiddenName => format!(
                "  <Import Project=\"$([System.String]::Copy('{HIDDEN_IMPORT}'))\" />\n"
            ),
            Gate::None | Gate::True | Gate::False | Gate::OuterBuild => String::new(),
        };
        let first = match self.first {
            First::Absent => "",
            First::Nine => "    <TargetFrameworks>net9.0;net10.0</TargetFrameworks>\n",
        };
        let condition = match self.gate {
            Gate::None => String::new(),
            Gate::True => " Condition=\"'true' == 'true'\"".to_string(),
            Gate::False => " Condition=\"'true' == 'false'\"".to_string(),
            Gate::OuterBuild => " Condition=\"'$(TargetFramework)' == ''\"".to_string(),
            Gate::RefusedName | Gate::HiddenName => {
                " Condition=\"'$(Pick)' == 'net8.0'\"".to_string()
            }
        };
        format!(
            "<Project>\n{setup}  <PropertyGroup>\n{first}    <TargetFrameworks{condition}>net8.0;net10.0</TargetFrameworks>\n    <DefineConstants Condition=\"'$(TargetFramework)' == 'net8.0'\">EIGHT</DefineConstants>\n    <DefineConstants Condition=\"'$(TargetFramework)' == 'net9.0'\">NINE</DefineConstants>\n    <DefineConstants Condition=\"'$(TargetFramework)' == 'net10.0'\">TEN</DefineConstants>\n  </PropertyGroup>\n  <ItemGroup>\n    <ProjectReference Include=\"../Q/Q.fsproj\" />\n    <ProjectReference Include=\"../N/N.fsproj\" Condition=\"'$(TargetFramework)' == 'net9.0'\" />\n    <ProjectReference Include=\"../E/E.fsproj\" Condition=\"'$(TargetFramework)' == 'net8.0'\" />\n    <ProjectReference Include=\"../T/T.fsproj\" Condition=\"'$(TargetFramework)' == 'net10.0'\" />\n  </ItemGroup>\n</Project>\n"
        )
    }

    /// MSBuild's `TargetFrameworks` in the outer build: the second write
    /// wherever its gate holds there, else the first.
    fn msbuild_frameworks(self) -> &'static [&'static str] {
        let second_fires = !matches!(self.gate, Gate::False);
        match (second_fires, self.first) {
            (true, _) => &["net8.0", "net10.0"],
            (false, First::Nine) => &["net9.0", "net10.0"],
            (false, First::Absent) => &[],
        }
    }
}

/// MSBuild's `DefineConstants` in the build under `framework` (`None` for the
/// outer build).
fn msbuild_defines(framework: Option<&str>) -> Vec<String> {
    match framework {
        Some("net8.0") => vec!["EIGHT".to_string()],
        Some("net9.0") => vec!["NINE".to_string()],
        Some("net10.0") => vec!["TEN".to_string()],
        _ => Vec::new(),
    }
}

/// The projects MSBuild's build under `framework` (`None` for the outer
/// build) references, by name.
fn msbuild_edges(framework: Option<&str>) -> BTreeSet<String> {
    let mut edges = BTreeSet::from(["Q".to_string()]);
    match framework {
        Some("net9.0") => {
            edges.insert("N".to_string());
        }
        Some("net8.0") => {
            edges.insert("E".to_string());
        }
        Some("net10.0") => {
            edges.insert("T".to_string());
        }
        _ => {}
    }
    edges
}

/// A temporary directory holding `C`, which references `P`, a cell's
/// project, and the projects `P` references.
struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl World {
    fn new(cell: Cell) -> World {
        let dir = tempfile::TempDir::new().expect("a temporary directory");
        let root = host_fs::canonicalize(dir.path()).expect("a canonical temporary directory");
        let write = |name: &str, text: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(&path, text).expect("a project file");
        };
        write("P/P.fsproj", &cell.project());
        write(
            &format!("P/{HIDDEN_IMPORT}"),
            "<Project>\n  <PropertyGroup>\n    <Pick>net8.0</Pick>\n  </PropertyGroup>\n</Project>\n",
        );
        for leaf in ["Q", "E", "N", "T"] {
            write(&format!("{leaf}/{leaf}.fsproj"), "<Project />\n");
        }
        write(
            "C/C.fsproj",
            "<Project>\n  <PropertyGroup>\n    <TargetFramework>net10.0</TargetFramework>\n  </PropertyGroup>\n  <ItemGroup>\n    <ProjectReference Include=\"../P/P.fsproj\" />\n  </ItemGroup>\n</Project>\n",
        );
        World { _dir: dir, root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

fn workspace() -> Workspace {
    crate::common::workspace::workspace(SdkDiscoveryEnv::default())
}

/// What the LSP serves `P` under on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Own {
    served: ServedTfm,
    /// The served defines, when the LSP commits to them.
    defines: Option<Vec<String>>,
}

impl Own {
    fn ask(world: &World) -> Own {
        let p = world.path("P/P.fsproj");
        let mut ws = workspace();
        let served = ws.served_tfm_for_project(&p);
        let defines = match ws.project_evaluation(&p) {
            ProjectEvaluation::Evaluated {
                defines: Verdict::Certain(defines),
                ..
            } => Some(defines.to_vec()),
            ProjectEvaluation::Evaluated { .. } | ProjectEvaluation::Failed => None,
        };
        Own { served, defines }
    }

    fn pin(&self) -> String {
        let served = match &self.served {
            ServedTfm::Tfm(tfm) => tfm.clone(),
            ServedTfm::NoneDeclared => "none-declared".to_string(),
            ServedTfm::Untrusted => "untrusted".to_string(),
        };
        let defines = match &self.defines {
            Some(defines) => format!("[{}]", defines.join(";")),
            None => "unknown".to_string(),
        };
        format!("{served} defines={defines}")
    }

    /// Why this answer is not MSBuild's in `cell`, if it is not.
    fn wrong(&self, cell: Cell) -> Option<String> {
        let declared = cell.msbuild_frameworks();
        // The builds whose defines a committed list must be: the one served,
        // or, with none served, every one MSBuild declares (the outer build
        // where it declares none).
        let builds: Vec<Option<&str>> = match &self.served {
            ServedTfm::Tfm(tfm) if !declared.contains(&tfm.as_str()) => {
                return Some(format!("serves {tfm}, which MSBuild does not declare"));
            }
            ServedTfm::Tfm(tfm) => vec![Some(tfm.as_str())],
            ServedTfm::NoneDeclared if !declared.is_empty() => {
                return Some(format!(
                    "declares no framework, where MSBuild declares {declared:?}"
                ));
            }
            ServedTfm::NoneDeclared | ServedTfm::Untrusted if declared.is_empty() => vec![None],
            ServedTfm::NoneDeclared | ServedTfm::Untrusted => {
                declared.iter().copied().map(Some).collect()
            }
        };
        let defines = self.defines.as_ref()?;
        builds
            .iter()
            .find(|build| *defines != msbuild_defines(**build))
            .map(|build| {
                format!(
                    "commits to defines {defines:?}, where MSBuild's under {build:?} are {:?}",
                    msbuild_defines(*build)
                )
            })
    }
}

/// `P` as a node of the graph its consumer `C` walks, `C` restored against a
/// framework of `P`'s.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AsNode {
    tfm: NodeTfm,
    edges: BTreeSet<String>,
    /// The node's reference list may lack references the build has.
    short: bool,
}

impl AsNode {
    fn ask(world: &World, restored: &str) -> AsNode {
        AsNode::ask_in(&workspace(), world, restored)
    }

    fn ask_in(ws: &Workspace, world: &World, restored: &str) -> AsNode {
        let p = world.path("P/P.fsproj");
        let producer_tfms = BTreeMap::from([(p.clone(), restored.to_string())]);
        let graph = ws.project_graph_with_producer_tfms(
            &world.path("C/C.fsproj"),
            &producer_tfms,
            &Observer::new(),
        );
        let node = graph
            .nodes
            .iter()
            .find(|node| node.path == p)
            .unwrap_or_else(|| panic!("P is a node of C's graph: {graph:?}"));
        AsNode {
            tfm: node.tfm.clone(),
            edges: node
                .references
                .iter()
                .map(|edge| stem(&edge.target))
                .collect(),
            short: node.references_uncertain || node.references_incomplete,
        }
    }

    fn pin(&self) -> String {
        let tfm = match &self.tfm {
            NodeTfm::Known(tfm) => tfm.clone(),
            NodeTfm::NoneDeclared => "none-declared".to_string(),
            NodeTfm::Unresolved => "unresolved".to_string(),
            NodeTfm::NotEvaluated => "not-evaluated".to_string(),
        };
        let edges: Vec<&str> = self.edges.iter().map(String::as_str).collect();
        let short = if self.short { " short" } else { "" };
        format!("{tfm} [{}]{short}", edges.join(","))
    }

    /// Why this answer is not MSBuild's in `cell`, the consumer restored
    /// against `restored`, if it is not. A node named under a framework must
    /// be named under the restored one, which MSBuild must declare.
    fn wrong(&self, cell: Cell, restored: &str) -> Option<String> {
        let declared = cell.msbuild_frameworks();
        match &self.tfm {
            NodeTfm::Known(tfm) if !declared.contains(&tfm.as_str()) => {
                Some(format!("names {tfm}, which MSBuild does not declare"))
            }
            NodeTfm::Known(tfm) if tfm != restored => Some(format!(
                "names {tfm}, where the consumer restored against {restored}"
            )),
            NodeTfm::Known(tfm) => {
                let build = msbuild_edges(Some(tfm));
                let exact = if self.short {
                    self.edges.is_subset(&build)
                } else {
                    self.edges == build
                };
                (!exact).then(|| format!("edges {:?}, where {tfm}'s are {build:?}", self.edges))
            }
            NodeTfm::NoneDeclared if !declared.is_empty() => Some(format!(
                "declares no framework, where MSBuild declares {declared:?}"
            )),
            NodeTfm::NoneDeclared | NodeTfm::Unresolved | NodeTfm::NotEvaluated => {
                // Edges every build takes: of each declared one, or of the
                // one build there is.
                let every: BTreeSet<String> = if declared.is_empty() {
                    msbuild_edges(None)
                } else {
                    declared
                        .iter()
                        .map(|tfm| msbuild_edges(Some(tfm)))
                        .reduce(|a, b| a.intersection(&b).cloned().collect())
                        .expect("a framework")
                };
                (!self.edges.is_subset(&every)).then(|| {
                    format!(
                        "keeps edges {:?}, where every build takes only {every:?}",
                        self.edges
                    )
                })
            }
        }
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .expect("a project name")
        .to_string()
}

/// What the LSP answers in each cell: on its own, then as a node of a
/// consumer restored against `net8.0`, `net9.0` and `net10.0`.
const PINNED: &[(First, Gate, &str, [&str; 3])] = &[
    (
        First::Absent,
        Gate::None,
        "net8.0 defines=[EIGHT]",
        ["net8.0 [E,Q]", "unresolved [Q] short", "net10.0 [Q,T]"],
    ),
    (
        First::Absent,
        Gate::True,
        "net8.0 defines=[EIGHT]",
        ["net8.0 [E,Q]", "unresolved [Q] short", "net10.0 [Q,T]"],
    ),
    (
        First::Absent,
        Gate::False,
        "none-declared defines=[]",
        [
            "none-declared [Q]",
            "none-declared [Q]",
            "none-declared [Q]",
        ],
    ),
    (
        First::Absent,
        Gate::OuterBuild,
        "net8.0 defines=[EIGHT]",
        ["net8.0 [E,Q]", "unresolved [Q] short", "net10.0 [Q,T]"],
    ),
    (
        First::Absent,
        Gate::RefusedName,
        "untrusted defines=unknown",
        [
            "unresolved [] short",
            "unresolved [] short",
            "unresolved [] short",
        ],
    ),
    (
        First::Absent,
        Gate::HiddenName,
        "untrusted defines=unknown",
        [
            "unresolved [] short",
            "unresolved [] short",
            "unresolved [] short",
        ],
    ),
    (
        First::Nine,
        Gate::None,
        "net8.0 defines=[EIGHT]",
        ["net8.0 [E,Q]", "unresolved [Q] short", "net10.0 [Q,T]"],
    ),
    (
        First::Nine,
        Gate::True,
        "net8.0 defines=[EIGHT]",
        ["net8.0 [E,Q]", "unresolved [Q] short", "net10.0 [Q,T]"],
    ),
    (
        First::Nine,
        Gate::False,
        "net9.0 defines=[NINE]",
        ["unresolved [Q] short", "net9.0 [N,Q]", "net10.0 [Q,T]"],
    ),
    (
        First::Nine,
        Gate::OuterBuild,
        "net8.0 defines=[EIGHT]",
        ["net8.0 [E,Q]", "unresolved [Q] short", "net10.0 [Q,T]"],
    ),
    (
        First::Nine,
        Gate::RefusedName,
        "untrusted defines=unknown",
        [
            "unresolved [] short",
            "unresolved [] short",
            "unresolved [] short",
        ],
    ),
    (
        First::Nine,
        Gate::HiddenName,
        "untrusted defines=unknown",
        [
            "unresolved [] short",
            "unresolved [] short",
            "unresolved [] short",
        ],
    ),
];

/// The cells where the LSP's answer is not MSBuild's, by the question: `None`
/// for the project on its own, else the framework its consumer restored.
const KNOWN_WRONG: &[(First, Gate, Option<&str>)] = &[];

#[test]
fn served_frameworks_are_ones_msbuild_declares() {
    let mut moved = Vec::new();
    let mut wrong = BTreeSet::new();
    let mut reasons = Vec::new();
    let pinned: BTreeMap<Cell, (&str, [&str; 3])> = PINNED
        .iter()
        .map(|(first, gate, own, nodes)| {
            (
                Cell {
                    first: *first,
                    gate: *gate,
                },
                (*own, *nodes),
            )
        })
        .collect();
    let mut actual_table = Vec::new();
    for cell in Cell::all() {
        let world = World::new(cell);
        let own = Own::ask(&world);
        if let Some(why) = own.wrong(cell) {
            wrong.insert((cell.first, cell.gate, None));
            reasons.push(format!("{cell:?} on its own: {why}"));
        }
        let nodes: Vec<AsNode> = FRAMEWORKS
            .iter()
            .map(|restored| AsNode::ask(&world, restored))
            .collect();
        for (restored, node) in FRAMEWORKS.iter().zip(&nodes) {
            if let Some(why) = node.wrong(cell, restored) {
                wrong.insert((cell.first, cell.gate, Some(*restored)));
                reasons.push(format!("{cell:?} restored against {restored}: {why}"));
            }
        }
        let actual = (own.pin(), [nodes[0].pin(), nodes[1].pin(), nodes[2].pin()]);
        actual_table.push(format!(
            "    (First::{:?}, Gate::{:?}, {:?}, [{:?}, {:?}, {:?}]),",
            cell.first, cell.gate, actual.0, actual.1[0], actual.1[1], actual.1[2]
        ));
        let matches = pinned.get(&cell).is_some_and(|(own, nodes)| {
            *own == actual.0 && nodes.iter().zip(&actual.1).all(|(a, b)| *a == b)
        });
        if !matches {
            moved.push(format!(
                "{cell:?}: pinned {:?}, answers {actual:?}",
                pinned.get(&cell)
            ));
        }
    }
    let known: BTreeSet<(First, Gate, Option<&str>)> = KNOWN_WRONG.iter().copied().collect();
    assert!(
        moved.is_empty(),
        "the LSP's answers moved:\n{}\n\nthe whole table now:\n{}",
        moved.join("\n"),
        actual_table.join("\n")
    );
    assert_eq!(
        wrong,
        known,
        "the cells that disagree with MSBuild moved; why each disagrees:\n{}",
        reasons.join("\n")
    );
}

/// An empty `TargetFramework` global asks for the outer build and is no choice
/// of framework, so it reaches the graph's seed path without passing through
/// `tfm_choice`'s first-declared seed: every cell's node, under every restored
/// framework, is still one MSBuild declares, or none.
#[test]
fn an_empty_target_framework_global_names_only_declared_frameworks() {
    let ws = crate::common::workspace::workspace_with_build_properties(
        SdkDiscoveryEnv::default(),
        std::collections::HashMap::from([("TargetFramework".to_string(), String::new())]),
    );
    let mut wrong = Vec::new();
    for cell in Cell::all() {
        let world = World::new(cell);
        for restored in FRAMEWORKS {
            let node = AsNode::ask_in(&ws, &world, restored);
            if let Some(why) = node.wrong(cell, restored) {
                wrong.push(format!(
                    "{cell:?} restored against {restored}: {why} ({})",
                    node.pin()
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The column [`served_frameworks_are_ones_msbuild_declares`] grades against,
/// held to MSBuild: each cell's `TargetFrameworks` in the outer build, and its
/// `DefineConstants` and `<ProjectReference>`s in the outer build and under
/// each framework seeded as a global, as an inner build is.
#[test]
fn the_msbuild_column_is_msbuilds() {
    let nuget = tempfile::TempDir::new().expect("a temporary directory");
    let mut oracle = SdkOracle::spawn(nuget.path());
    let mut failures = Vec::new();
    for cell in Cell::all() {
        let world = World::new(cell);
        let path = world.path("P/P.fsproj");
        let text = cell.project();
        let frameworks = oracle
            .project_values(&text, &path, &["TargetFrameworks"], &[])
            .unwrap_or_else(|| panic!("MSBuild rejects {cell:?}:\n{text}"));
        let frameworks: Vec<&str> = frameworks["TargetFrameworks"]
            .split(';')
            .filter(|tfm| !tfm.is_empty())
            .collect();
        if frameworks != cell.msbuild_frameworks() {
            failures.push(format!(
                "{cell:?}: MSBuild declares {frameworks:?}, the column {:?}",
                cell.msbuild_frameworks()
            ));
        }
        for build in std::iter::once(None).chain(FRAMEWORKS.iter().map(Some)) {
            let globals: Vec<(&str, &str)> =
                build.iter().map(|tfm| ("TargetFramework", **tfm)).collect();
            let defines = oracle
                .project_values(&text, &path, &["DefineConstants"], &globals)
                .unwrap_or_else(|| panic!("MSBuild rejects {cell:?}:\n{text}"));
            let defines: Vec<String> = defines["DefineConstants"]
                .split(';')
                .filter(|define| !define.is_empty())
                .map(String::from)
                .collect();
            let build = build.copied();
            if defines != msbuild_defines(build) {
                failures.push(format!(
                    "{cell:?} under {build:?}: MSBuild defines {defines:?}, the column {:?}",
                    msbuild_defines(build)
                ));
            }
            let edges: BTreeSet<String> = oracle
                .items(&text, &path, "ProjectReference", &globals)
                .unwrap_or_else(|| panic!("MSBuild rejects {cell:?}:\n{text}"))
                .iter()
                .map(|item| stem(Path::new(item)))
                .collect();
            if edges != msbuild_edges(build) {
                failures.push(format!(
                    "{cell:?} under {build:?}: MSBuild references {edges:?}, the column {:?}",
                    msbuild_edges(build)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
