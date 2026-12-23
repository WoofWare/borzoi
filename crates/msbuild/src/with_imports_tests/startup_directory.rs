//! `MSBuildStartupDirectory`, seeded from the `startup_directory` an
//! evaluation of a launched process supplies ([`crate::parse_fsproj_probed`]).
//! What it reads is held to MSBuild by `tests/all/startup_directory_diff.rs`; this
//! module holds the rules that differential cannot reach: the name is
//! reserved, so neither a global nor the environment displaces the seed, the
//! seed's resolution is in the read set, and a directory the walk cannot
//! resolve seeds nothing.

use super::*;
use crate::observed::soundness::{Why, sweep};
use tempfile::TempDir;

/// The project's copy of the name.
const COPY: &str =
    "<Project><PropertyGroup><Seen>$(MSBuildStartupDirectory)</Seen></PropertyGroup></Project>";

/// `source` evaluated as `project`, started in `startup_directory`.
fn started_in(
    project: &Path,
    source: &str,
    environment: &HashMap<String, String>,
    startup_directory: Option<&Path>,
) -> ParsedProject {
    crate::parse_fsproj_probed(
        &crate::ProjectFile::buffer(project, source)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        environment,
        None,
        None,
        startup_directory,
        None,
    )
    .expect("well-formed XML parses")
    .project
}

/// `Seen`, when the walk commits it.
fn committed_seen(result: &ParsedProject) -> Option<&str> {
    let value = result.properties.get("Seen")?;
    result
        .property("Seen")
        .untrusted_cause()
        .is_none()
        .then_some(value.as_str())
}

#[cfg(unix)]
#[test]
fn the_seed_is_the_resolved_directory_and_the_environment_does_not_displace_it() {
    let tmp = TempDir::new().unwrap();
    let project = write_at(tmp.path(), "proj/App.proj", COPY);
    let start = tmp.path().join("start");
    std::fs::create_dir_all(&start).unwrap();
    let expected = canon(&start);
    // MSBuild filters a reserved name out of the environment.
    let spoofed = HashMap::from([(
        "MSBuildStartupDirectory".to_string(),
        "/spoofed".to_string(),
    )]);
    for environment in [HashMap::new(), spoofed] {
        let result = started_in(&project, COPY, &environment, Some(&start));
        assert_eq!(
            committed_seen(&result),
            Some(expected.to_str().unwrap()),
            "{environment:?}"
        );
    }
}

#[test]
fn without_a_startup_directory_the_name_stays_unset() {
    let tmp = TempDir::new().unwrap();
    let project = write_at(tmp.path(), "proj/App.proj", COPY);
    let spoofed = HashMap::from([(
        "MSBuildStartupDirectory".to_string(),
        "/spoofed".to_string(),
    )]);
    for environment in [HashMap::new(), spoofed] {
        let result = started_in(&project, COPY, &environment, None);
        assert_eq!(committed_seen(&result), None, "{environment:?}");
    }
}

#[test]
fn a_directory_the_walk_cannot_resolve_seeds_nothing() {
    let tmp = TempDir::new().unwrap();
    let project = write_at(tmp.path(), "proj/App.proj", COPY);
    for dir in [
        tmp.path().join("missing"),
        // Relative to this process's working directory, which is not the
        // launched process's.
        PathBuf::from("proj"),
    ] {
        let result = started_in(&project, COPY, &HashMap::new(), Some(&dir));
        assert_eq!(committed_seen(&result), None, "{}", dir.display());
    }
}

/// The startup directory reached through a link: retargeting the link moves
/// what the evaluation seeds, so the link's resolution must be in the read
/// set, or the sweep panics.
#[cfg(unix)]
#[test]
fn retargeting_the_startup_directory_s_link_invalidates_the_evaluation() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let project = write_at(&root, "proj/App.proj", COPY);
    std::fs::create_dir_all(root.join("one")).unwrap();
    std::fs::create_dir_all(root.join("two")).unwrap();
    let start = root.join("start");
    std::os::unix::fs::symlink(root.join("one"), &start).unwrap();
    // A second link for the sweep to retarget the first to.
    std::os::unix::fs::symlink(root.join("two"), root.join("other")).unwrap();
    let evaluate = || started_in(&project, COPY, &HashMap::new(), Some(&start));
    assert_eq!(
        committed_seen(&evaluate()),
        Some(root.join("one").to_str().unwrap())
    );
    let tally = sweep(&root, &evaluate, &[]);
    assert!(tally.moved(Why::Relink) > 0, "{tally:?}");
}

/// An import the startup directory selects, then the self-default idiom over
/// a name the imported file writes. MSBuild started beside the file reads the
/// file's value and skips the default, and started anywhere else takes the
/// default (`fsproj_global_perturbation_diff`'s `startup-selected-self-default`
/// holds both to the oracle). So a served evaluation, which has no startup
/// directory, cannot know which branch the default takes, while one started in
/// a directory commits what MSBuild reads there.
#[cfg(unix)]
#[test]
fn a_self_default_after_an_import_the_startup_directory_selects_commits_only_with_the_directory() {
    const SOURCE: &str = "<Project>\n  \
        <Import Project=\"$(MSBuildStartupDirectory)/x.props\" \
        Condition=\"Exists('$(MSBuildStartupDirectory)/x.props')\" />\n  \
        <PropertyGroup><Seen Condition=\"'$(Seen)' == ''\">default</Seen></PropertyGroup>\n\
        </Project>";
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let project = write_at(&root, "proj/App.proj", SOURCE);
    write_at(
        &root,
        "beside/x.props",
        "<Project><PropertyGroup><Seen>imported</Seen></PropertyGroup></Project>",
    );
    std::fs::create_dir_all(root.join("elsewhere")).unwrap();
    let served = started_in(&project, SOURCE, &HashMap::new(), None);
    assert_eq!(committed_seen(&served), None, "{:?}", served.diagnostics);
    let beside = started_in(
        &project,
        SOURCE,
        &HashMap::new(),
        Some(&root.join("beside")),
    );
    assert_eq!(committed_seen(&beside), Some("imported"));
    let elsewhere = started_in(
        &project,
        SOURCE,
        &HashMap::new(),
        Some(&root.join("elsewhere")),
    );
    assert_eq!(committed_seen(&elsewhere), Some("default"));
}

/// A `<Choose>` whose first `<When>` the walk cannot decide (MSBuild compares
/// `É` and `Ê` as different; the walk does not model the fold), and whose
/// second compares `obj\$(N)` with `obj/obj`, with an `obj/` folder beside the
/// project. The walk decides the second gate with no file system, and nothing
/// says what MSBuild's working directory holds: MSBuild started in the
/// project's folder takes the branch, and started elsewhere does not. So
/// `branch`, written in it, leaves what it writes undecided.
#[cfg(unix)]
fn after_an_undecided_when(branch: &str) -> ParsedProject {
    let source = format!(
        "<Project>\n  <PropertyGroup><N>obj</N><R>before</R></PropertyGroup>\n  <Choose>\n    \
         <When Condition=\"'É' == 'Ê'\" />\n    \
         <When Condition=\"'obj\\$(N)' == 'obj/obj'\">\n      {branch}\n    </When>\n  \
         </Choose>\n</Project>"
    );
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let project = write_at(&root, "proj/App.fsproj", &source);
    std::fs::create_dir_all(root.join("proj/obj")).unwrap();
    parse(&project, &source)
}

#[cfg(unix)]
#[test]
fn a_when_after_an_undecided_one_on_a_relative_backslash_leaves_its_write_undecided() {
    let result = after_an_undecided_when("<PropertyGroup><R>taken</R></PropertyGroup>");
    assert!(
        matches!(
            result.property("R"),
            PropertyRead::Untrusted(_) | PropertyRead::UnsetInexact(_)
        ),
        "R is {:?}",
        result.property("R")
    );
}

#[cfg(unix)]
#[test]
fn a_when_after_an_undecided_one_on_a_relative_backslash_leaves_the_target_name_unknown() {
    let result = after_an_undecided_when(
        "<PropertyGroup><AssemblyName>Taken</AssemblyName></PropertyGroup>",
    );
    assert_eq!(result.target_name, ItemMetadataValue::Unknown);
}

#[cfg(unix)]
#[test]
fn a_when_after_an_undecided_one_on_a_relative_backslash_leaves_the_references_uncertain() {
    let result = after_an_undecided_when(
        "<ItemGroup><ProjectReference Include=\"../Lib/Lib.fsproj\" /></ItemGroup>",
    );
    assert!(
        matches!(
            result.project_references(),
            borzoi_verdict::Verdict::Unknown(_)
        ),
        "{:?}",
        result.project_references()
    );
}

/// #993's third row: a relative `obj\` in project text, compared in a
/// condition. A build started in the project's folder, which holds `obj/`,
/// stores `obj/` and takes the condition; the walk asks there.
const COMPARED: &str = "<Project><PropertyGroup><P>obj\\</P><R>FALSE</R>\
     <R Condition=\"'$(P)'=='obj/'\">TRUE</R></PropertyGroup></Project>";

/// `P` and `R` of [`COMPARED`] in `proj/`, which holds `obj/` when `obj` is
/// set, and the evaluation.
fn compared(obj: bool) -> (TempDir, PathBuf, ParsedProject) {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let project = write_at(&root, "proj/App.proj", COMPARED);
    if obj {
        std::fs::create_dir_all(root.join("proj/obj")).unwrap();
    }
    let result = parse(&project, COMPARED);
    (tmp, root, result)
}

#[cfg(unix)]
#[test]
fn a_relative_backslash_is_looked_for_in_the_project_s_folder() {
    let (_tmp, _, result) = compared(true);
    assert_eq!(result.property("P"), PropertyRead::Value("obj/".to_owned()));
    assert_eq!(result.property("R"), PropertyRead::Value("TRUE".to_owned()));
}

#[cfg(unix)]
#[test]
fn a_relative_backslash_with_no_such_folder_is_kept_until_the_folder_appears() {
    let (_tmp, root, result) = compared(false);
    assert_eq!(
        result.property("P"),
        PropertyRead::Value("obj\\".to_owned())
    );
    assert_eq!(
        result.property("R"),
        PropertyRead::Value("FALSE".to_owned())
    );
    assert!(result.read_set.first_stale().is_none());
    // The sweep's own rules create a file where a folder is missing, which
    // would not move the value: its extra perturbation creates the folder.
    let project = root.join("proj/App.proj");
    let creates_obj = crate::observed::soundness::Perturbation {
        why: Why::Extra,
        edits: vec![crate::observed::soundness::Edit::Write(
            root.join("proj/obj/created"),
            Vec::new(),
        )],
    };
    let tally = sweep(
        &root,
        &|| started_in(&project, COMPARED, &HashMap::new(), None),
        &[creates_obj],
    );
    assert!(tally.moved(Why::Extra) > 0, "{tally:?}");
    std::fs::create_dir_all(root.join("proj/obj")).unwrap();
    assert!(
        result.read_set.first_stale().is_some(),
        "creating `obj/` beside the project moves the evaluation"
    );
}

/// A global's relative `\`, which MSBuild stores unadjusted and adjusts where
/// it is read, is asked in the project's folder too.
#[cfg(unix)]
#[test]
fn a_global_s_relative_backslash_is_looked_for_in_the_project_s_folder() {
    const READ: &str = "<Project><PropertyGroup><Seen>$(G)</Seen></PropertyGroup></Project>";
    for (obj, expected) in [(true, "obj/x"), (false, "obj\\x")] {
        let tmp = TempDir::new().unwrap();
        let root = canon(tmp.path());
        let project = write_at(&root, "proj/App.proj", READ);
        if obj {
            std::fs::create_dir_all(root.join("proj/obj")).unwrap();
        }
        let result = parse_with_extras(
            &project,
            READ,
            HashMap::from([("G".to_owned(), "obj\\x".to_owned())]),
        );
        assert_eq!(
            result.property("Seen"),
            PropertyRead::Value(expected.to_owned()),
            "obj/ beside the project: {obj}"
        );
    }
}

/// What a condition decided with no file system decides
/// ([`crate::condition::decide_without`]) is also its value in a build
/// started in a folder holding neither `obj` nor `seg`, either, or both: S3's
/// declines and this stage's answers agree wherever both answer. Over every
/// comparison of the operands below, and every conjunction and disjunction of
/// two.
#[cfg(unix)]
#[test]
fn a_condition_decided_with_no_file_system_holds_in_every_start() {
    use crate::condition::{Decision, Outcome, Probes, Site, decide_without, evaluate_at};
    let lhs = [
        "obj\\$(N)",
        "seg\\$(S)",
        "$(N)\\x",
        "$(S)\\$(N)",
        "obj\\x",
        "obj",
    ];
    let rhs = [
        "obj/obj", "obj\\obj", "seg/seg", "seg\\seg", "obj/x", "obj\\x", "seg/obj",
    ];
    let mut atoms = Vec::new();
    for l in lhs {
        for r in rhs {
            for op in ["==", "!="] {
                atoms.push(format!("'{l}' {op} '{r}'"));
            }
        }
    }
    let mut conditions = atoms.clone();
    for a in &atoms {
        for b in &atoms {
            for join in ["And", "Or"] {
                conditions.push(format!("{a} {join} {b}"));
            }
        }
    }
    let mut props = crate::properties::PropertyMap::new();
    let written = |value: &str| crate::properties::escaping::Escaped::from_xml(value.to_owned());
    props.insert_expanded("N", written("obj"));
    props.insert_expanded("S", written("seg"));
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let starts: Vec<PathBuf> = [&[][..], &["obj"], &["seg"], &["obj", "seg"]]
        .iter()
        .enumerate()
        .map(|(i, held)| {
            let dir = root.join(format!("start{i}"));
            std::fs::create_dir_all(&dir).unwrap();
            for name in *held {
                std::fs::create_dir_all(dir.join(name)).unwrap();
            }
            dir
        })
        .collect();
    let (mut decided, mut moved) = (0usize, 0usize);
    for condition in &conditions {
        let answers: Vec<Outcome> = starts
            .iter()
            .map(|start| {
                let observer = crate::observed::Observer::new().started_in(start);
                let exists =
                    |path: &str| crate::evaluator::condition_exists(&observer, path, start);
                let probes = Probes {
                    exists: &exists,
                    observer: &observer,
                };
                evaluate_at(condition, &props, Some(probes), Site::PropertyPass).outcome
            })
            .collect();
        moved += usize::from(answers.iter().any(|answer| *answer != answers[0]));
        if let Decision::Decided(value) =
            decide_without(condition, &props, None, Site::PropertyPass, &|_| false)
        {
            decided += 1;
            let expected = if value { Outcome::True } else { Outcome::False };
            assert!(
                answers.iter().all(|answer| *answer == expected),
                "{condition}: decided {value} with no file system, but {answers:?} by start"
            );
        }
    }
    assert!(
        decided > 0 && moved > 0 && decided < conditions.len(),
        "{decided} of {} decided, {moved} moved",
        conditions.len()
    );
}
