//! The reference-list diagnostics, held to the verdict they read (#1176).
//!
//! Two diagnostics name `<ProjectReference>`s: a missing referenced project,
//! from the buffer's evaluation, and a build cycle, from the declared-structure
//! walk over every node's served evaluation. Each names only references its
//! verdict holds as the build's: a `Certain` list's items, or the items an
//! `Incomplete` list retains.
//!
//! The grid crosses each diagnostic with every state of the verdict it reads,
//! a closed enum: the evaluator's `Certain`, `Incomplete` and `Uncertain`, and
//! for the served verdict, `InnerBuildDiscarded`. The cycle walk puts each
//! state at the entry and at a transitive node. Each state is reached through
//! one witness project. Its verdict is asserted first, so a witness that stops
//! reaching its state fails here rather than passing vacuously. A state that
//! holds the reference must fire, and any other state must not.

use borzoi::observed::Unobserved;
use std::path::PathBuf;

use borzoi::fsproj_diagnostics::{buffer_diagnostics, graph_diagnostics};
use borzoi::project_deferral::{ProjectEvaluation, ReferencesUnknown};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::workspace::Workspace;
use borzoi_verdict::Verdict;

use crate::common::host_fs;

/// The state of a reference verdict a witness reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// MSBuild's list exactly.
    Certain,
    /// Every item the build's, the build possibly having more: an `Include`
    /// behind a gate on a write the walk refuses to compute.
    Incomplete,
    /// An item the build may lack: an unmodelled `Update` that may run.
    Uncertain,
    /// Pass 1, kept in place of an inner build: a document that may overwrite
    /// its `TargetFramework`, with the reference reached only where it is
    /// empty.
    InnerBuildDiscarded,
}

impl State {
    /// Whether a verdict in this state holds the witness's reference as the
    /// build's.
    fn holds(self) -> bool {
        matches!(self, State::Certain | State::Incomplete)
    }

    /// A project whose reference to `target` reaches its verdict in this
    /// state.
    fn project(self, target: &str) -> String {
        let reference = format!("<ProjectReference Include=\"{target}\" />");
        match self {
            State::Certain => {
                format!("<Project>\n  <ItemGroup>\n    {reference}\n  </ItemGroup>\n</Project>")
            }
            State::Incomplete => format!(
                "<Project>\n  <PropertyGroup>\n    <Refused>$([System.String]::Copy('x'))</Refused>\n  </PropertyGroup>\n  <ItemGroup>\n    <ProjectReference Include=\"../Other/Other.fsproj\" Condition=\"'$(Refused)' == 'x'\" />\n    {reference}\n  </ItemGroup>\n</Project>"
            ),
            State::Uncertain => format!(
                "<Project>\n  <ItemGroup>\n    {reference}\n    <ProjectReference Update=\"{target}\" Private=\"false\" />\n  </ItemGroup>\n</Project>"
            ),
            State::InnerBuildDiscarded => format!(
                "<Project TreatAsLocalProperty=\"TargetFramework\">\n  <PropertyGroup>\n    <TargetFrameworks>net8.0;net10.0</TargetFrameworks>\n  </PropertyGroup>\n  <ItemGroup Condition=\"'$(TargetFramework)' == ''\">\n    {reference}\n  </ItemGroup>\n  <PropertyGroup>\n    <TargetFramework Condition=\"'$(TargetFramework)' != ''\">net10.0</TargetFramework>\n  </PropertyGroup>\n</Project>"
            ),
        }
    }

    /// Whether `verdict` is in this state.
    fn reached_by(
        self,
        verdict: &Verdict<&[borzoi_msbuild::ResolvedItem], ReferencesUnknown<'_>>,
    ) -> bool {
        matches!(
            (self, verdict),
            (State::Certain, Verdict::Certain(_))
                | (
                    State::Incomplete,
                    Verdict::Unknown(ReferencesUnknown::Incomplete { .. })
                )
                | (
                    State::Uncertain,
                    Verdict::Unknown(ReferencesUnknown::Evaluation)
                )
                | (
                    State::InnerBuildDiscarded,
                    Verdict::Unknown(ReferencesUnknown::InnerBuildDiscarded)
                )
        )
    }
}

const STATES: [State; 4] = [
    State::Certain,
    State::Incomplete,
    State::Uncertain,
    State::InnerBuildDiscarded,
];

/// Projects written into a temporary directory, keyed by their directory and
/// file name (`"A/A.fsproj"`).
struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl World {
    fn new(projects: &[(&str, &str)]) -> Self {
        let dir = tempfile::TempDir::new().expect("a temporary directory");
        let root = host_fs::canonicalize(dir.path()).expect("a canonical temporary directory");
        for (name, text) in projects {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(&path, text).expect("a project file");
        }
        World { _dir: dir, root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn workspace() -> Workspace {
        crate::common::workspace::workspace(SdkDiscoveryEnv::default())
    }

    /// Whether the served verdict on `name`'s references is in `state`, and
    /// what it is.
    fn verdict_is(&self, name: &str, state: State) -> Result<(), String> {
        let mut ws = Self::workspace();
        match ws.project_evaluation(&self.path(name)) {
            ProjectEvaluation::Evaluated { references, .. } if state.reached_by(&references) => {
                Ok(())
            }
            ProjectEvaluation::Evaluated { references, .. } => {
                Err(format!("{name}'s verdict is {references:?}, not {state:?}"))
            }
            ProjectEvaluation::Failed => Err(format!("{name} does not evaluate")),
        }
    }
}

/// The missing-project diagnostic follows the buffer evaluation's verdict: it
/// warns on a missing project the verdict holds, and on none it does not.
/// The buffer and the workspace decide which build an evaluation is served as
/// through one function (`workspace::served_build`), so the workspace's
/// served verdict on each witness is the buffer evaluation's, the
/// `InnerBuildDiscarded` witness's included: its reference is reached only
/// where `TargetFramework` is empty, which no inner build is.
#[test]
fn a_missing_project_is_reported_only_where_the_verdict_holds_it() {
    let mut failures = Vec::new();
    for state in STATES {
        let text = state.project("../Missing/Missing.fsproj");
        let world = World::new(&[("A/A.fsproj", &text)]);
        if let Err(why) = world.verdict_is("A/A.fsproj", state) {
            failures.push(format!(
                "{state:?}: the witness no longer reaches it: {why}\n{text}"
            ));
            continue;
        }
        let ws = World::workspace();
        let reported: Vec<String> = buffer_diagnostics(
            &text,
            &world.path("A/A.fsproj"),
            ws.env(),
            &ws.build_properties(),
            ws.reads_begin().began(),
            ws.import_documents(),
        )
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("referenced project does not exist"))
        .map(|d| d.message.clone())
        .collect();
        // Exactly the witness's own reference: the `Incomplete` witness's
        // gated `Other.fsproj` is missing too, and the verdict does not hold it.
        let expected: &[&str] = if state.holds() {
            &["Missing.fsproj"]
        } else {
            &[]
        };
        let matches = reported.len() == expected.len()
            && reported
                .iter()
                .zip(expected)
                .all(|(message, name)| message.ends_with(name));
        if !matches {
            failures.push(format!(
                "{state:?}: reported {reported:?}, not {expected:?}:\n{text}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The other ways pass 1 is served in place of an inner build, each with a
/// reference to a missing project that pass 1 holds as certain: the buffer
/// names none, as the workspace serves the reference list as
/// `InnerBuildDiscarded`. The unreadable plural is a property function the
/// evaluator refuses, so it holds no list; to MSBuild it is `net8.0;net10.0`,
/// and its reference is gated on an empty `TargetFramework`, which only the
/// outer dispatch build reads, so no build has it. The other two references
/// are unconditional, since an item gated on an untrusted singular is doubted
/// by the evaluator itself; MSBuild may well build them, and not naming them
/// is a decline.
#[test]
fn a_discarded_inner_build_reports_no_missing_project() {
    let reference = "<ProjectReference Include=\"../Missing/Missing.fsproj\" />";
    let gated = format!(
        "<ItemGroup Condition=\"'$(TargetFramework)' == ''\">\n    {reference}\n  </ItemGroup>"
    );
    // Each row: what discards the build, the project, and the caller's globals.
    type Globals = &'static [(&'static str, &'static str)];
    let rows: [(&str, String, Globals); 3] = [
        (
            "a TargetFrameworks the evaluator cannot read",
            format!(
                "<Project>\n  <PropertyGroup>\n    <TargetFrameworks>$([System.String]::Copy('net8.0;net10.0'))</TargetFrameworks>\n  </PropertyGroup>\n  {gated}\n</Project>"
            ),
            &[],
        ),
        (
            "an untrusted singular beside a plural",
            format!(
                "<Project>\n  <ItemGroup>\n    {reference}\n  </ItemGroup>\n  <PropertyGroup>\n    <Refused>$([System.String]::Copy('x'))</Refused>\n    <TargetFrameworks>net8.0;net10.0</TargetFrameworks>\n    <TargetFramework Condition=\"'$(Refused)' == 'x'\">net8.0</TargetFramework>\n  </PropertyGroup>\n</Project>"
            ),
            &[],
        ),
        (
            "a caller-supplied TargetFramework the document may overwrite",
            format!(
                "<Project TreatAsLocalProperty=\"TargetFramework\">\n  <ItemGroup>\n    {reference}\n  </ItemGroup>\n  <PropertyGroup>\n    <TargetFramework>net10.0</TargetFramework>\n  </PropertyGroup>\n</Project>"
            ),
            &[("TargetFramework", "net8.0")],
        ),
    ];
    let mut failures = Vec::new();
    for (name, text, globals) in rows {
        let world = World::new(&[("A/A.fsproj", &text)]);
        let globals: std::collections::HashMap<String, String> = globals
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let mut ws = crate::common::workspace::workspace_with_build_properties(
            SdkDiscoveryEnv::default(),
            globals,
        );
        match ws.project_evaluation(&world.path("A/A.fsproj")) {
            ProjectEvaluation::Evaluated { references, .. }
                if State::InnerBuildDiscarded.reached_by(&references) => {}
            ProjectEvaluation::Evaluated { references, .. } => {
                failures.push(format!(
                    "{name}: the witness's verdict is {references:?}, not InnerBuildDiscarded\n{text}"
                ));
                continue;
            }
            ProjectEvaluation::Failed => {
                failures.push(format!("{name}: the witness does not evaluate\n{text}"));
                continue;
            }
        }
        let reported: Vec<String> = buffer_diagnostics(
            &text,
            &world.path("A/A.fsproj"),
            ws.env(),
            &ws.build_properties(),
            ws.reads_begin().began(),
            ws.import_documents(),
        )
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("referenced project does not exist"))
        .map(|d| d.message.clone())
        .collect();
        if !reported.is_empty() {
            failures.push(format!("{name}: reported {reported:?}\n{text}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The control for the discards: a multi-targeted project served as the
/// first-declared inner build (`ServedBuild::Inner`, after a reseed) reports
/// the missing project that build references, and not one only another TFM
/// references. The served build is `net8.0`, MSBuild's first entry of
/// `TargetFrameworks`, so `Missing` is in it and `Other` is not.
#[test]
fn a_reseeded_inner_build_reports_its_own_missing_project() {
    let text = "<Project>\n  <PropertyGroup>\n    <TargetFrameworks>net8.0;net10.0</TargetFrameworks>\n  </PropertyGroup>\n  <ItemGroup>\n    <ProjectReference Include=\"../Missing/Missing.fsproj\" Condition=\"'$(TargetFramework)' == 'net8.0'\" />\n    <ProjectReference Include=\"../Other/Other.fsproj\" Condition=\"'$(TargetFramework)' == 'net10.0'\" />\n  </ItemGroup>\n</Project>";
    let world = World::new(&[("A/A.fsproj", text)]);
    world
        .verdict_is("A/A.fsproj", State::Certain)
        .unwrap_or_else(|why| panic!("the witness no longer reaches it: {why}"));
    let ws = World::workspace();
    let reported: Vec<String> = buffer_diagnostics(
        text,
        &world.path("A/A.fsproj"),
        ws.env(),
        &ws.build_properties(),
        ws.reads_begin().began(),
        ws.import_documents(),
    )
    .diagnostics
    .iter()
    .filter(|d| d.message.contains("referenced project does not exist"))
    .map(|d| d.message.clone())
    .collect();
    assert!(
        reported.len() == 1 && reported[0].ends_with("Missing.fsproj"),
        "reported {reported:?}"
    );
}

/// Where the state sits in the cycle `A → B → A`.
#[derive(Debug, Clone, Copy)]
enum Position {
    /// `A`, the project whose buffer is diagnosed.
    Entry,
    /// `B`, reached from it.
    Transitive,
}

/// The cycle diagnostic follows every node's served verdict: it reports the
/// cycle exactly when both edges are ones their verdicts hold.
#[test]
fn a_cycle_is_reported_only_along_edges_the_verdicts_hold() {
    let mut failures = Vec::new();
    for state in STATES {
        for position in [Position::Entry, Position::Transitive] {
            let (a_text, b_text, witness) = match position {
                Position::Entry => (
                    state.project("../B/B.fsproj"),
                    State::Certain.project("../A/A.fsproj"),
                    "A/A.fsproj",
                ),
                Position::Transitive => (
                    State::Certain.project("../B/B.fsproj"),
                    state.project("../A/A.fsproj"),
                    "B/B.fsproj",
                ),
            };
            let world = World::new(&[("A/A.fsproj", &a_text), ("B/B.fsproj", &b_text)]);
            let case = format!("{state:?} at the {position:?} node");
            if let Err(why) = world.verdict_is(witness, state) {
                failures.push(format!("{case}: the witness no longer reaches it: {why}"));
                continue;
            }
            let a = world.path("A/A.fsproj");
            let graph = World::workspace().project_graph(&a, &Unobserved::Harness.dated_observer());
            let reported = graph_diagnostics(&a_text, &a, &graph)
                .iter()
                .any(|d| d.message.contains("project reference cycle"));
            if reported != state.holds() {
                failures.push(format!(
                    "{case}: the cycle was {}:\nA: {a_text}\nB: {b_text}",
                    if reported { "reported" } else { "not reported" }
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A cycle closes only through edges each node takes whichever of its
/// declared TFMs the build reaching it selects (#1234). `A` targets
/// `netstandard2.0` and references `B`; `B` targets `net8.0;netstandard2.0`
/// and references `A` only under `net8.0`, its first-declared TFM. MSBuild
/// builds `B` as `netstandard2.0` for `A` (the nearest framework), and that
/// build has no reference back, so there is no cycle (inferred from the
/// nearest-framework protocol, not run). With `B`'s reference unconditional
/// every build of `B` has it, and the cycle stands. The reference back is
/// `ReferenceOutputAssembly="false"`, which keeps NuGet's own cycle check
/// (NU1108) out of the fixture. Each is walked from either end: the
/// multi-targeted node at the entry or transitively, and under no globals and
/// under an empty caller `TargetFramework` global. The latter evaluates `B`'s
/// outer dispatch pass in place of its first-declared build, so a reference
/// back that every TFM but the first takes (`!= 'net8.0'`) is in that pass
/// too, and `net8.0` must still be evaluated to drop it. The same holds for a
/// one-entry `TargetFrameworks` (`netstandard2.0`): it still dispatches, so
/// `A` gets its `netstandard2.0` build, which lacks a reference back gated on
/// `!= 'netstandard2.0'` that the dispatch pass has.
#[test]
fn no_cycle_is_reported_through_an_edge_only_some_frameworks_take() {
    let a_text = "<Project>\n  <PropertyGroup>\n    <TargetFramework>netstandard2.0</TargetFramework>\n  </PropertyGroup>\n  <ItemGroup>\n    <ProjectReference Include=\"../B/B.fsproj\" />\n  </ItemGroup>\n</Project>";
    let b_text_targeting = |tfms: &str, condition: &str| {
        format!(
            "<Project>\n  <PropertyGroup>\n    <TargetFrameworks>{tfms}</TargetFrameworks>\n  </PropertyGroup>\n  <ItemGroup{condition}>\n    <ProjectReference Include=\"../A/A.fsproj\" ReferenceOutputAssembly=\"false\" />\n  </ItemGroup>\n</Project>"
        )
    };
    let b_text = |condition: &str| b_text_targeting("net8.0;netstandard2.0", condition);
    let mut failures = Vec::new();
    for (case, b_text, cycle) in [
        (
            "only under net8.0",
            b_text(" Condition=\"'$(TargetFramework)' == 'net8.0'\""),
            false,
        ),
        (
            "under every TFM but net8.0",
            b_text(" Condition=\"'$(TargetFramework)' != 'net8.0'\""),
            false,
        ),
        ("unconditional", b_text(""), true),
        (
            "with one entry, under every TFM but it",
            b_text_targeting(
                "netstandard2.0",
                " Condition=\"'$(TargetFramework)' != 'netstandard2.0'\"",
            ),
            false,
        ),
        (
            "with one entry, unconditional",
            b_text_targeting("netstandard2.0", ""),
            true,
        ),
    ] {
        let world = World::new(&[("A/A.fsproj", a_text), ("B/B.fsproj", &b_text)]);
        for (globals, global_target_framework) in [
            ("no globals", None),
            ("an empty TargetFramework global", Some("")),
        ] {
            let ws = match global_target_framework {
                None => World::workspace(),
                Some(value) => crate::common::workspace::workspace_with_build_properties(
                    SdkDiscoveryEnv::default(),
                    std::collections::HashMap::from([(
                        "TargetFramework".to_string(),
                        value.to_string(),
                    )]),
                ),
            };
            for (entry, entry_text) in [("A/A.fsproj", a_text), ("B/B.fsproj", b_text.as_str())] {
                let path = world.path(entry);
                let graph = ws.project_graph(&path, &ws.reads_begin());
                let reported = graph_diagnostics(entry_text, &path, &graph)
                    .iter()
                    .any(|d| d.message.contains("project reference cycle"));
                if reported != cycle {
                    failures.push(format!(
                        "{case}, under {globals}, walked from {entry}: the cycle was {}:\nB: {b_text}",
                        if reported { "reported" } else { "not reported" }
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
