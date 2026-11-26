//! The served build's `<ProjectReference>` verdict, held at every consumer
//! (#1112, #1176).
//!
//! A project's reference list is published only when the served build's
//! verdict commits to it (`workspace::EvaluatedProject::references`). This grid
//! crosses every consumer of that verdict with every route by which the
//! verdict can decline, plus one by which it commits:
//!
//! - **Routes.** Each is a project `A` whose references to `B` (which
//!   references `A` back, closing a cycle) and to a project that does not
//!   exist reach the served evaluation through one construct: plainly, or
//!   through each cause the evaluator doubts a reference list for, or each
//!   served-build fact the LSP folds in. Each route's verdict is asserted
//!   first, so a route that stops exercising its cause fails here rather than
//!   passing vacuously.
//! - **Consumers.** Each reads the verdict and publishes something about the
//!   references: a build-cycle diagnostic, a missing-project diagnostic, a
//!   compile-closure edge, a dropped-edges deferral. [`CONSUMERS`] names the
//!   function each lives in, and [`every_consumer_of_the_served_references_has_a_row`]
//!   holds that list to the source, so a new consumer fails here until it is
//!   given an observation.
//!
//! Every cell is a point: where the verdict commits, every consumer must
//! publish (so the grid cannot pass by publishing nothing), and where it
//! declines, none may.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use borzoi::fsproj_diagnostics::{buffer_diagnostics, graph_diagnostics};
use borzoi::project_deferral::ReferencesUnknown;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::workspace::Workspace;
use borzoi_msbuild::observed::Observer;

use crate::common::host_fs::{self, HostPath};

/// The two references every route plants: one closing a cycle through `B`,
/// one to a project that does not exist.
const PLANTED: &str = r#"<ProjectReference Include="../B/B.fsproj" />
    <ProjectReference Include="../Missing/Missing.fsproj" />"#;

/// What a route's verdict must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The served build commits to the planted references.
    Certain,
    /// It declines them, for this cause.
    Unknown(ReferencesUnknown),
}

/// One way the planted references reach `A`'s served evaluation.
struct Route {
    name: &'static str,
    /// `A.fsproj`'s text, given the planted references.
    project: fn(&str) -> String,
    expected: Expected,
}

/// A property written under a condition the walk does not model (a static
/// property function), so the walk does not know whether MSBuild holds `D`
/// in it. A *refused* write (`<R>$([System.String]::Copy('D'))</R>`) would be
/// the more direct route, but the walk drops a reference gated on one where
/// the gate is false with it empty, and calls the list certain: #1181.
const REFUSED: &str =
    "<Refused Condition=\"$([System.String]::Copy('x')) == 'x'\">D</Refused>";

const ROUTES: &[Route] = &[
    Route {
        name: "plain",
        project: |refs| format!("<Project>\n  <ItemGroup>\n    {refs}\n  </ItemGroup>\n</Project>"),
        expected: Expected::Certain,
    },
    Route {
        name: "an unmodelled Update that may run",
        project: |refs| {
            format!(
                "<Project>\n  <ItemGroup>\n    {refs}\n    <ProjectReference Update=\"../B/B.fsproj\" Private=\"false\" />\n  </ItemGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::Evaluation),
    },
    Route {
        name: "a Remove of an unpinned value",
        project: |refs| {
            format!(
                "<Project>\n  <PropertyGroup>{REFUSED}</PropertyGroup>\n  <ItemGroup>\n    {refs}\n    <ProjectReference Remove=\"$(Refused)\" />\n  </ItemGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::Evaluation),
    },
    Route {
        name: "a gate on an unpinned value",
        project: |refs| {
            format!(
                "<Project>\n  <PropertyGroup>{REFUSED}</PropertyGroup>\n  <ItemGroup Condition=\"'$(Refused)' == 'D'\">\n    {refs}\n  </ItemGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::Evaluation),
    },
    Route {
        name: "an ItemDefinitionGroup default",
        project: |refs| {
            format!(
                "<Project>\n  <ItemDefinitionGroup><ProjectReference><Private>false</Private></ProjectReference></ItemDefinitionGroup>\n  <ItemGroup>\n    {refs}\n  </ItemGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::Evaluation),
    },
    Route {
        name: "an import under an unpinned gate",
        project: |refs| {
            format!(
                "<Project>\n  <PropertyGroup>{REFUSED}</PropertyGroup>\n  <Import Project=\"Elsewhere.props\" Condition=\"'$(Refused)' == 'D'\" />\n  <ItemGroup>\n    {refs}\n  </ItemGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::Evaluation),
    },
    Route {
        name: "a project MSBuild rejects",
        project: |refs| {
            format!(
                "<Project>\n  <Import Project=\"Missing.props\" />\n  <ItemGroup>\n    {refs}\n  </ItemGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::Evaluation),
    },
    Route {
        // #993 PR 6's second witness: a reference only the outer build has.
        name: "an outer build possibly served for an unknown plural",
        project: |refs| {
            format!(
                "<Project>\n  <PropertyGroup>\n    <Tfms>net8.0;net10.0</Tfms>\n    <TargetFrameworks>$(Tfms.Substring(0))</TargetFrameworks>\n  </PropertyGroup>\n  <ItemGroup Condition=\"'$(TargetFramework)' == ''\">\n    {refs}\n  </ItemGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::MayBeOuterBuild),
    },
    Route {
        // Unconditional, so the evaluator commits to them and only the
        // served-build fact withholds them: a gate on `TargetFramework` would
        // read the untrusted singular and be the evaluator's doubt instead.
        name: "an outer build possibly served for an untrusted singular",
        project: |refs| {
            format!(
                "<Project>\n  <PropertyGroup>\n    <TargetFrameworks>net8.0;net10.0</TargetFrameworks>\n  </PropertyGroup>\n  <ItemGroup>\n    {refs}\n  </ItemGroup>\n  <PropertyGroup>\n    <Blank></Blank>\n    <TargetFramework>$(Blank.Substring(0))</TargetFramework>\n  </PropertyGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::MayBeOuterBuild),
    },
    Route {
        name: "a document no evaluation of which is an inner build",
        project: |refs| {
            format!(
                "<Project TreatAsLocalProperty=\"TargetFramework\">\n  <PropertyGroup>\n    <TargetFrameworks>net8.0;net10.0</TargetFrameworks>\n  </PropertyGroup>\n  <ItemGroup Condition=\"'$(TargetFramework)' == ''\">\n    {refs}\n  </ItemGroup>\n  <PropertyGroup>\n    <TargetFramework Condition=\"'$(TargetFramework)' != ''\">net10.0</TargetFramework>\n  </PropertyGroup>\n</Project>"
            )
        },
        expected: Expected::Unknown(ReferencesUnknown::NotAnInnerBuild),
    },
];

/// What a consumer publishes about the planted references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Observe {
    /// A build-cycle diagnostic on `A`'s reference to `B`
    /// (`fsproj_diagnostics::graph_diagnostics` over the declared-structure
    /// walk).
    CycleDiagnostic,
    /// A missing-project diagnostic on `A`'s buffer
    /// (`fsproj_diagnostics::buffer_diagnostics`).
    MissingProjectDiagnostic,
    /// `B` as an edge of `A` in the compile-closure walk the assembly env
    /// folds.
    CompileClosureEdge,
    /// The reference edges *kept*: the negation of the dropped-edges
    /// deferral (`ProjectEvaluation::drops_reference_edges`).
    EdgesKept,
}

/// Every function in `crates/lsp/src` that reads the served build's
/// reference verdict, or the walk's raw list, outside the functions that form
/// the verdict ([`FORMING`]), each with what it publishes.
const CONSUMERS: &[(&str, &str, &[Observe])] = &[
    (
        "crates/lsp/src/workspace.rs",
        "edges_of",
        &[Observe::CycleDiagnostic, Observe::CompileClosureEdge],
    ),
    (
        "crates/lsp/src/fsproj_diagnostics.rs",
        "buffer_diagnostics_observed",
        &[Observe::MissingProjectDiagnostic],
    ),
    (
        "crates/lsp/src/project_deferral.rs",
        "drops_reference_edges",
        &[Observe::EdgesKept],
    ),
];

/// The functions that form the served build's verdicts, rather than consume
/// them.
const FORMING: &[(&str, &str)] = &[
    // `ServedBuild::{references, evaluation}`.
    ("crates/lsp/src/project_deferral.rs", "references"),
    ("crates/lsp/src/project_deferral.rs", "evaluation"),
    // `EvaluatedProject::{references, evaluation}`, which ask it.
    ("crates/lsp/src/workspace.rs", "references"),
    ("crates/lsp/src/workspace.rs", "evaluation"),
];

/// A world: `A` by `route`, and `B`, which references `A` back.
struct World {
    _dir: tempfile::TempDir,
    a: PathBuf,
    a_text: String,
}

impl World {
    fn new(route: &Route) -> Self {
        let dir = tempfile::TempDir::new().expect("a temporary directory");
        let root = host_fs::canonicalize(dir.path()).expect("a canonical temporary directory");
        let a = root.join("A/A.fsproj");
        let b = root.join("B/B.fsproj");
        let a_text = (route.project)(PLANTED);
        for (path, text) in [
            (&a, a_text.as_str()),
            (
                &b,
                "<Project>\n  <ItemGroup>\n    <ProjectReference Include=\"../A/A.fsproj\" />\n  </ItemGroup>\n</Project>",
            ),
        ] {
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(path, text).expect("a project file");
        }
        World {
            _dir: dir,
            a,
            a_text,
        }
    }

    fn workspace() -> Workspace {
        Workspace::with_env_and_extra_build_properties(SdkDiscoveryEnv::default(), HashMap::new())
    }

    /// What `consumer` publishes about the planted references here.
    fn observe(&self, observe: Observe) -> bool {
        let mut ws = Self::workspace();
        let b = self.a.parent().and_then(Path::parent).expect("a root").join("B/B.fsproj");
        match observe {
            Observe::CycleDiagnostic => {
                let graph = ws.project_graph(&self.a, &Observer::new());
                graph_diagnostics(&self.a_text, &self.a, &graph)
                    .iter()
                    .any(|d| d.message.contains("project reference cycle"))
            }
            Observe::MissingProjectDiagnostic => {
                let properties = ws.build_properties();
                buffer_diagnostics(&self.a_text, &self.a, ws.env(), &properties)
                    .diagnostics
                    .iter()
                    .any(|d| d.message.contains("referenced project does not exist"))
            }
            Observe::CompileClosureEdge => {
                let graph =
                    ws.project_graph_with_producer_tfms(&self.a, &BTreeMap::new(), &Observer::new());
                graph
                    .nodes
                    .iter()
                    .filter(|node| node.path == self.a)
                    .flat_map(|node| &node.references)
                    .any(|edge| edge.target == b)
            }
            Observe::EdgesKept => !ws.project_evaluation(&self.a).drops_reference_edges(),
        }
    }

    /// The served build's verdict on `A`'s references.
    fn verdict(&self) -> Expected {
        let mut ws = Self::workspace();
        match ws.project_evaluation(&self.a) {
            borzoi::project_deferral::ProjectEvaluation::Evaluated { references, .. } => {
                match references {
                    borzoi_verdict::Verdict::Certain(_) => Expected::Certain,
                    borzoi_verdict::Verdict::Unknown(why) => Expected::Unknown(why),
                }
            }
            borzoi::project_deferral::ProjectEvaluation::Failed => {
                panic!("A evaluates: {}", self.a_text)
            }
        }
    }
}

#[test]
fn every_consumer_publishes_exactly_what_the_served_verdict_commits_to() {
    let mut failures = Vec::new();
    for route in ROUTES {
        let world = World::new(route);
        let verdict = world.verdict();
        if verdict != route.expected {
            failures.push(format!(
                "route `{}` gives {verdict:?}, not {:?}: it no longer exercises its cause:\n{}",
                route.name, route.expected, world.a_text
            ));
            continue;
        }
        let commits = verdict == Expected::Certain;
        for (file, function, observations) in CONSUMERS {
            for &observe in *observations {
                let published = world.observe(observe);
                if published != commits {
                    failures.push(format!(
                        "route `{}`: {file}::{function} {} {observe:?} where the verdict is {verdict:?}",
                        route.name,
                        if published { "published" } else { "withheld" },
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The functions of `crates/lsp/src`, outside test code, that read the served
/// reference verdict or the walk's raw list: a call of a method named
/// `references` with no arguments, a struct pattern binding a field named
/// `references`, or a read of `project_references` off a `best_guess()`.
fn reference_readers() -> BTreeSet<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = BTreeSet::new();
    let mut stack = vec![root.join("src")];
    while let Some(dir) = stack.pop() {
        for entry in host_fs::read_dir(&dir).expect("a source directory") {
            let path = entry.expect("an entry").path();
            if path.host_is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs")
                || path.file_name().is_some_and(|n| n == "tests.rs")
            {
                continue;
            }
            let source = host_fs::read_to_string(&path).expect("a source file");
            let file = syn::parse_file(&source).expect("a parseable source file");
            let mut visitor = Readers {
                file: format!(
                    "crates/lsp/{}",
                    path.strip_prefix(root)
                        .expect("under the crate")
                        .to_string_lossy()
                        .replace('\\', "/")
                ),
                function: Vec::new(),
                found: &mut found,
            };
            syn::visit::Visit::visit_file(&mut visitor, &file);
        }
    }
    found
}

struct Readers<'a> {
    file: String,
    function: Vec<String>,
    found: &'a mut BTreeSet<(String, String)>,
}

fn is_test_code(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && quote::ToTokens::to_token_stream(&a.meta).to_string().contains("test"))
    })
}

impl Readers<'_> {
    fn record(&mut self) {
        if let Some(function) = self.function.last() {
            self.found.insert((self.file.clone(), function.clone()));
        }
    }
}

impl<'ast> syn::visit::Visit<'ast> for Readers<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !is_test_code(&m.attrs) {
            syn::visit::visit_item_mod(self, m);
        }
    }
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if is_test_code(&f.attrs) {
            return;
        }
        self.function.push(f.sig.ident.to_string());
        syn::visit::visit_item_fn(self, f);
        self.function.pop();
    }
    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if is_test_code(&f.attrs) {
            return;
        }
        self.function.push(f.sig.ident.to_string());
        syn::visit::visit_impl_item_fn(self, f);
        self.function.pop();
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "references" && call.args.is_empty() {
            self.record();
        }
        syn::visit::visit_expr_method_call(self, call);
    }
    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        if let syn::Member::Named(name) = &field.member
            && name == "project_references"
            && let syn::Expr::MethodCall(call) = &*field.base
            && call.method == "best_guess"
        {
            self.record();
        }
        syn::visit::visit_expr_field(self, field);
    }
    fn visit_pat_struct(&mut self, pat: &'ast syn::PatStruct) {
        if pat.fields.iter().any(|f| {
            matches!(&f.member, syn::Member::Named(name) if name == "references")
        }) {
            self.record();
        }
        syn::visit::visit_pat_struct(self, pat);
    }
}

#[test]
fn every_consumer_of_the_served_references_has_a_row() {
    let found = reference_readers();
    let listed: BTreeSet<(String, String)> = CONSUMERS
        .iter()
        .map(|(file, function, _)| ((*file).to_string(), (*function).to_string()))
        .chain(
            FORMING
                .iter()
                .map(|(file, function)| ((*file).to_string(), (*function).to_string())),
        )
        .collect();
    let unlisted: Vec<_> = found.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "these read the served references but have no row in CONSUMERS (give each the \
         observation of what it publishes) or FORMING: {unlisted:#?}"
    );
    let stale: Vec<_> = CONSUMERS
        .iter()
        .map(|(file, function, _)| ((*file).to_string(), (*function).to_string()))
        .filter(|row| !found.contains(row))
        .collect();
    assert!(
        stale.is_empty(),
        "these rows name no function that reads the served references: {stale:#?}"
    );
}

