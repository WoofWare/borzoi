//! Which ordinary projects the server loads, and what stops the rest.
//!
//! A project whose evaluation or fold the server declines falls back to
//! single-file analysis, and one import or condition we do not model is enough
//! (`borzoi::project_deferral`). The whole-project gate cannot see that
//! happen to a test project: it grades answers against FCS, over library
//! projects. This census records, for each pinned project against each dotnet
//! root, `loads`, or each capability the server declined with the first cause
//! it gives, so that a project that stops loading fails it, and one that starts
//! to is a line to record.
//!
//! Only the first cause is pinned, so one cause can hide another. `loads` is no
//! claim that any answer is right.
//!
//! `tools/ci/project-load.sh` restores the projects and runs it.

use std::path::{Path, PathBuf};

use borzoi::project_deferral::{Causes, DeferredCapability, deferrals};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{ProjectId, SemanticState};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::checkout_key;

/// The devshell's dotnet roots, by the name each has in the manifest and the
/// variable that names it: SDK 10 alone, and SDK 10 beside SDK 8, whose
/// workload sets every SDK in the root reads (#1134).
const ROOTS: &[(&str, &str)] = &[
    ("sdk10", "DOTNET_ROOT"),
    ("sdk8+10", "BORZOI_DOTNET_ROOT_SDK8"),
];

/// What the server makes of `project` against the dotnet root `root`, as the
/// manifest records it, with `folders` spelt by their names.
fn verdict(project: &Path, root: &Path, folders: &[(&str, &Path)]) -> String {
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(root.to_owned()),
        ..SdkDiscoveryEnv::from_process_env()
    });
    let mut sema = SemanticState::new();
    let docs = borzoi::vfs::Vfs::new();
    let folded = sema
        .parses_for_project(project, &mut workspace, &docs)
        .is_some();
    let id = ProjectId::new(project);
    let outcome = sema.fold_outcome(&id, workspace.evaluation_id(&id));
    let declined = deferrals(workspace.project_evaluation(project), outcome);
    assert_eq!(
        folded,
        !declined
            .iter()
            .any(|deferral| deferral.capability() == DeferredCapability::ProjectFold),
        "{}: whether it folded and whether the server says so differ: {declined:?}",
        project.display()
    );
    if declined.is_empty() {
        return "loads".to_owned();
    }
    let mut clauses: Vec<String> = declined
        .iter()
        .map(|deferral| {
            let cause = match deferral.causes() {
                Causes::Recorded(causes) => causes[0].as_str(),
                Causes::Unrecorded => "no recorded cause",
            };
            format!("{:?}: {cause}", deferral.capability())
        })
        .collect();
    for clause in &mut clauses {
        for (name, folder) in folders {
            *clause = clause.replace(&folder.display().to_string(), name);
        }
        // One line, however the project file breaks the text it quotes.
        *clause = clause.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    clauses.join(" | ")
}

/// Every pinned project against every root of [`ROOTS`], exactly as the
/// manifest records it.
#[test]
#[ignore = "restores real projects; run tools/ci/project-load.sh"]
fn pinned_projects_load_as_recorded() {
    let variable = |name: &str| {
        std::env::var_os(name)
            .unwrap_or_else(|| panic!("{name} is not set; run tools/ci/project-load.sh"))
    };
    let projects: Vec<PathBuf> =
        std::env::split_paths(&variable("BORZOI_PROJECT_LOAD_LIST")).collect();
    assert_eq!(
        projects.len().to_string(),
        variable("BORZOI_PROJECT_LOAD_PINNED").to_string_lossy(),
        "every pinned project is graded"
    );
    let packages = PathBuf::from(variable("BORZOI_PROJECT_LOAD_PACKAGES"));
    let checkouts = PathBuf::from(variable("BORZOI_PROJECT_LOAD_CHECKOUTS"));
    let mut rows = Vec::new();
    for project in &projects {
        let assets = project.parent().unwrap().join("obj/project.assets.json");
        assert!(
            crate::common::host_fs::HostPath::host_is_file(&*assets),
            "{} is not restored",
            project.display()
        );
        for (name, root) in ROOTS {
            let root = PathBuf::from(variable(root));
            let verdict = verdict(
                project,
                &root,
                &[
                    ("<dotnet>", root.as_path()),
                    ("<packages>", packages.as_path()),
                    // Each run's checkouts are in a directory of their own.
                    ("<checkouts>", checkouts.as_path()),
                ],
            );
            let key = format!("{} {name}", checkout_key(project));
            println!("{key}: {verdict}");
            rows.push((key, verdict));
        }
    }
    let manifest = Manifest::from_keyed(rows).unwrap_or_else(|e| panic!("manifest: {e}"));
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/project_load.txt"),
        &manifest,
        &format!("{UPDATE_ENV}=1 bash tools/ci/project-load.sh"),
    );
}
