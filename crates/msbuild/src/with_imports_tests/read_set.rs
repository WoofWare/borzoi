//! The read-set soundness oracle ([`crate::observed::soundness`]) over
//! generated worlds that reach every kind of query an evaluation makes:
//! SDK resolution against a dotnet root (its version listing and `Sdk.props`
//! probes), the `Directory.Build.*` walk, `Exists()` conditions, a
//! conditional and a wildcard `<Import>`, `GetDirectoryNameOfFileAbove`, a
//! Compile glob, and the `@(ProjectReference->Exists())` item function.
//!
//! Every helper in [`super`] runs the same sweep over its test's tree; this
//! module adds the worlds those trees never build, and the non-vacuity
//! check that the perturbations of each rule moved some evaluation.

use proptest::prelude::*;
use proptest::strategy::ValueTree as _;
use tempfile::TempDir;

use super::*;
use crate::observed::soundness::{Edit, Perturbation, Tally, Why, sweep};
use crate::observed::{Observation, Observer, ReadSet, TextDigest};
use crate::{resolve_sdk, workloads};

/// Which optional parts of the world exist.
#[derive(Clone, Debug)]
struct World {
    /// The SDK versions installed under `dotnet/sdk`.
    sdk_versions: Vec<&'static str>,
    /// Whether the project names the SDK.
    uses_sdk: bool,
    repo_props: bool,
    src_props: bool,
    src_targets: bool,
    shared_props: bool,
    /// Files under `src/imports`, which the wildcard import takes.
    imports: Vec<&'static str>,
    marker_in_repo: bool,
    marker_in_app: bool,
    /// Source files beside the project and below it.
    sources: Vec<&'static str>,
    lib_project: bool,
}

fn world() -> impl Strategy<Value = World> {
    (
        proptest::sample::subsequence(vec!["8.0.100", "9.0.200", "10.0.100"], 0..=3),
        any::<bool>(),
        any::<(bool, bool, bool, bool)>(),
        proptest::sample::subsequence(vec!["a.props", "b.props"], 0..=2),
        any::<(bool, bool)>(),
        proptest::sample::subsequence(vec!["A.fs", "sub/C.fs", "sub/deep/D.fs"], 0..=3),
        any::<bool>(),
    )
        .prop_map(
            |(
                sdk_versions,
                uses_sdk,
                (repo_props, src_props, src_targets, shared_props),
                imports,
                (marker_in_repo, marker_in_app),
                sources,
                lib_project,
            )| World {
                sdk_versions,
                uses_sdk,
                repo_props,
                src_props,
                src_targets,
                shared_props,
                imports,
                marker_in_repo,
                marker_in_app,
                sources,
                lib_project,
            },
        )
}

/// An MSBuild file that writes `name` = `value`.
fn writes(name: &str, value: &str) -> String {
    format!("<Project><PropertyGroup><{name}>{value}</{name}></PropertyGroup></Project>\n")
}

fn sdk_files(root: &Path, version: &str) -> Vec<(PathBuf, String)> {
    let sdk = root.join(format!("dotnet/sdk/{version}/Sdks/Fake.Sdk/Sdk"));
    vec![
        // The entry assemblies the .NET host requires before it counts the
        // version and a build starts from
        // (`crate::test_support::install_host_sdk_dir`).
        (
            root.join(format!("dotnet/sdk/{version}/dotnet.dll")),
            String::new(),
        ),
        (
            root.join(format!("dotnet/sdk/{version}/MSBuild.dll")),
            String::new(),
        ),
        (
            sdk.join("Sdk.props"),
            format!(
                "<Project><PropertyGroup><SdkSeen>{version}</SdkSeen></PropertyGroup>\
                 <Import Project=\"$(MSBuildThisFileDirectory)extra.props\" \
                 Condition=\"Exists('$(MSBuildThisFileDirectory)extra.props')\" /></Project>\n"
            ),
        ),
        (sdk.join("Sdk.targets"), writes("SdkTargets", version)),
    ]
}

const PROJECT: &str = r#"<Project{SDK}>
  <PropertyGroup>
    <MarkerDir>$([MSBuild]::GetDirectoryNameOfFileAbove($(MSBuildProjectDirectory), marker.txt))</MarkerDir>
  </PropertyGroup>
  <Import Project="../shared.props" Condition="Exists('../shared.props')" />
  <Import Project="../imports/*.props" />
  <ItemGroup>
    <Compile Include="A.fs" Condition="Exists('A.fs')" />
    <Compile Include="sub/**/*.fs" />
    <ProjectReference Include="../Lib/Lib.fsproj;../Missing/Missing.fsproj" />
    <ProjectReferenceNonExistent Include="@(ProjectReference)" Exclude="@(ProjectReference->Exists())" />
    <ProjectReference Remove="@(ProjectReferenceNonExistent)" />
  </ItemGroup>
</Project>
"#;

/// Materialise `world` under `root`; returns the project's path and source.
fn build(root: &Path, world: &World) -> (PathBuf, String) {
    for version in &world.sdk_versions {
        for (path, text) in sdk_files(root, version) {
            write_at(
                root,
                path.strip_prefix(root).unwrap().to_str().unwrap(),
                &text,
            );
        }
    }
    let repo = root.join("repo");
    let optional = [
        (
            world.repo_props,
            "Directory.Build.props",
            writes("RepoProp", "1"),
        ),
        (
            world.src_props,
            "src/Directory.Build.props",
            writes("SrcProp", "1"),
        ),
        (
            world.src_targets,
            "src/Directory.Build.targets",
            writes("SrcTargets", "1"),
        ),
        (
            world.shared_props,
            "src/shared.props",
            writes("Shared", "1"),
        ),
        (world.marker_in_repo, "marker.txt", String::new()),
        (world.marker_in_app, "src/App/marker.txt", String::new()),
        (
            world.lib_project,
            "src/Lib/Lib.fsproj",
            "<Project />".to_string(),
        ),
    ];
    for (present, name, text) in optional {
        if present {
            write_at(&repo, name, &text);
        }
    }
    for name in &world.imports {
        write_at(
            &repo,
            &format!("src/imports/{name}"),
            &writes("Imported", name),
        );
    }
    for name in &world.sources {
        write_at(&repo, &format!("src/App/{name}"), "module M\n");
    }
    let source = PROJECT.replace(
        "{SDK}",
        if world.uses_sdk {
            " Sdk=\"Fake.Sdk\""
        } else {
            ""
        },
    );
    let project = write_at(&repo, "src/App/App.fsproj", &source);
    (canon(&project), source)
}

/// The world's own perturbations: a newer SDK installed, and an `extra.props`
/// beside every installed SDK's `Sdk.props`.
fn extras(root: &Path, world: &World) -> Vec<Perturbation> {
    let mut out = vec![Perturbation {
        why: Why::Extra,
        edits: sdk_files(root, "11.0.100")
            .into_iter()
            .map(|(path, text)| Edit::Write(path, text.into_bytes()))
            .collect(),
    }];
    for version in &world.sdk_versions {
        out.push(Perturbation {
            why: Why::Extra,
            edits: vec![Edit::Write(
                root.join(format!(
                    "dotnet/sdk/{version}/Sdks/Fake.Sdk/Sdk/extra.props"
                )),
                writes("Extra", version).into_bytes(),
            )],
        });
    }
    out
}

fn evaluate(root: &Path, project: &Path, source: &str, through: Through<'_>) -> ParsedProject {
    let dotnet = root.join("dotnet");
    let resolver = |name: &str, observer: &Observer| {
        resolve_sdk(
            &dotnet,
            None,
            name,
            None,
            None,
            &workloads::WorkloadEnvironment {
                user_dotnet_root: None,
                overrides_present: false,
                global_json: Default::default(),
                process_architecture: None,
            },
            observer,
        )
    };
    let glob: &GlobResolver<'_> = &crate::glob_resolver::resolve;
    through
        .evaluate(
            source,
            project,
            &HashMap::new(),
            &HashMap::new(),
            Some(&resolver),
            Some(glob),
        )
        .expect("well-formed XML parses")
}

/// The sweep over `world`, with the reused entry point held to the reference
/// at every step, as every helper's is ([`super::sound`]).
fn sweep_world(world: &World) -> Tally {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let (project, source) = build(&root, world);
    let documents = RefCell::new(ImportDocuments::default());
    let read_a_file = std::cell::Cell::new(false);
    let fifo = Fifo::new();
    let mut extra = extras(&root, world);
    if let Some(fifo) = &fifo {
        extra.extend(crate::observed::soundness::fifo_perturbations(
            &root, &fifo.path,
        ));
    }
    let tally = sweep(
        &root,
        &|| {
            let reused = same_as_reference(
                evaluate(&root, &project, &source, Through::Reference),
                evaluate(&root, &project, &source, Through::Reusing(&documents)),
            );
            // The world holds no workload manifests, so every file an
            // evaluation reads whole is an MSBuild file it reads through
            // `read_document`, and every one is well-formed: each is kept,
            // parsed from the bytes its read records.
            let documents = documents.borrow();
            for read in reused.read_set.reads() {
                if let Observation::Text(Ok(digest)) = &read.observation {
                    read_a_file.set(true);
                    assert_eq!(
                        documents.kept_digest(&read.path),
                        Some(*digest),
                        "{} is not kept as it was read",
                        read.path.display()
                    );
                }
            }
            reused
        },
        &extra,
    );
    // The sweep evaluates the world many times over a tree it changes one
    // file at a time, so once any evaluation reads a file the comparison is
    // vacuous unless some later one reused its document.
    let documents = documents.into_inner();
    if read_a_file.get() {
        assert!(
            documents.reused() > 0,
            "the sweep's evaluations reused no document: {documents:?}"
        );
    }
    tally
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 16,
        .. ProptestConfig::default()
    })]

    /// Sound, and (the world spelling each file one way) precise.
    #[test]
    fn an_evaluation_whose_read_set_stands_is_unchanged(world in world()) {
        let tally = sweep_world(&world);
        prop_assert_eq!(tally.imprecise, 0, "{:#?}", tally);
    }
}

/// Every rule of the sweep moves some evaluation over a fixed sample of
/// worlds, so none of them is vacuous: a rewrite, a same-size rewrite and a
/// delete of an imported file, a created file where the read set recorded an
/// absence, a new entry in a listed directory, a newly installed SDK, and an
/// imported file made a link to a FIFO.
#[test]
fn every_perturbation_rule_moves_some_evaluation() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut total = Tally::default();
    for _ in 0..8 {
        let world = world().new_tree(&mut runner).unwrap().current();
        total.absorb(&sweep_world(&world));
    }
    for why in [
        Why::Rewrite,
        Why::RewriteSameSize,
        Why::Delete,
        Why::CreateAbsent,
        Why::GrowListing,
        Why::Extra,
        #[cfg(unix)]
        Why::Fifo,
    ] {
        assert!(
            total.moved(why) > 0,
            "no {why:?} moved an evaluation: {total:#?}"
        );
    }
    assert!(
        total.untouched > 0,
        "no perturbation left the read set untouched, so precision was never checked: {total:#?}"
    );
    assert_eq!(
        total.imprecise, 0,
        "a change the read set does not name moved one of its answers: {total:#?}"
    );
}

/// The read set of a world with everything in it holds a query of every
/// kind, absences included.
#[test]
fn a_full_world_records_every_kind_of_query() {
    let world = World {
        sdk_versions: vec!["9.0.200", "10.0.100"],
        uses_sdk: true,
        repo_props: true,
        src_props: true,
        src_targets: true,
        shared_props: false,
        imports: vec!["a.props"],
        marker_in_repo: true,
        marker_in_app: false,
        sources: vec!["A.fs", "sub/C.fs"],
        lib_project: true,
    };
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let (project, source) = build(&root, &world);
    let parsed = evaluate(
        &root,
        &project,
        &source,
        Through::Reusing(&RefCell::default()),
    );
    // The world's SDK must resolve, or its reads are not in the set.
    assert!(
        !parsed.diagnostics.iter().any(|d| matches!(
            d.kind,
            DiagnosticKind::SdkNotFound { .. }
                | DiagnosticKind::SdkVersionNotSatisfied { .. }
                | DiagnosticKind::SdkResolutionUnsupported { .. }
        )),
        "the world's SDK did not resolve: {:#?}",
        parsed.diagnostics
    );
    let read_set: &ReadSet = &parsed.read_set;
    let has =
        |pred: &dyn Fn(&Observation) -> bool| read_set.reads().iter().any(|r| pred(&r.observation));
    assert!(has(&|o| matches!(o, Observation::Text(Ok(_)))));
    assert!(has(&|o| matches!(o, Observation::Kind(Ok(_)))));
    assert!(has(
        &|o| matches!(o, Observation::Kind(Err(f)) if f.is_absent())
    ));
    assert!(has(&|o| matches!(o, Observation::LinkKind(_))));
    assert!(has(&|o| matches!(o, Observation::Listing(Ok(_)))));
    assert!(has(&|o| matches!(o, Observation::Canonical(Ok(_)))));
    let counts = parsed.read_counts;
    assert!(
        counts.opens > 0 && counts.stats > 0 && counts.listings > 0 && counts.canonicalizations > 0
    );
    assert!(
        read_set.len() as u64
            <= counts.opens + counts.stats + counts.listings + counts.canonicalizations,
        "the read set holds distinct queries, never more than were made"
    );
}

/// An evaluation that reads one file as text and as XML reads it once: the
/// workload locator reads the SDK's `KnownWorkloadManifests.txt` as text, and
/// a project that imports the same file reads it as XML, before the locator or
/// after it. [`super::sound`] holds each to the reference, which asks every
/// time, and to one query per read; the known list is empty (no XML) or an
/// empty `<Project />` (no manifest id).
#[test]
fn a_file_read_as_text_and_as_xml_is_read_once() {
    const LOCATOR: &str = r#"<Import Project="WorkloadManifest.targets" Sdk="Microsoft.NET.SDK.WorkloadManifestTargetsLocator" />"#;
    for known in ["", "<Project />"] {
        for locator_first in [true, false] {
            let tmp = TempDir::new().unwrap();
            let root = canon(tmp.path());
            let dotnet = root.join("dotnet");
            let list = write_at(&dotnet, "sdk/10.0.100/KnownWorkloadManifests.txt", known);
            crate::test_support::install_host_sdk_dir(&dotnet.join("sdk/10.0.100"));
            let import = format!(r#"<Import Project="{}" />"#, list.display());
            let (first, second) = if locator_first {
                (LOCATOR, import.as_str())
            } else {
                (import.as_str(), LOCATOR)
            };
            let source = format!("<Project>\n  {first}\n  {second}\n</Project>\n");
            let project = canon(&write_at(&root, "proj/Demo.fsproj", &source));
            let resolver = |name: &str, observer: &Observer| {
                resolve_sdk(
                    &dotnet,
                    None,
                    name,
                    None,
                    None,
                    &workloads::WorkloadEnvironment {
                        user_dotnet_root: None,
                        overrides_present: false,
                        global_json: Default::default(),
                        process_architecture: None,
                    },
                    observer,
                )
            };
            let parsed = sound(&project, |through| {
                through
                    .evaluate(
                        &source,
                        &project,
                        &HashMap::new(),
                        &HashMap::new(),
                        Some(&resolver),
                        None,
                    )
                    .expect("well-formed XML parses")
            });
            let case = format!("known list {known:?}, locator first: {locator_first}");
            // The locator must find its host SDK, or the text read this test
            // is about never happens. (It may decline after the read: a known
            // list of `<Project />` names an id it does not certify.)
            assert!(
                !parsed.diagnostics.iter().any(|d| matches!(
                    d.kind,
                    DiagnosticKind::SdkNotFound { .. }
                        | DiagnosticKind::SdkVersionNotSatisfied { .. }
                )),
                "{case}: the locator found no host SDK: {:#?}",
                parsed.diagnostics
            );
            let texts_of_list: Vec<_> = parsed
                .read_set
                .reads()
                .iter()
                .filter(|read| {
                    read.path == list && matches!(read.observation, Observation::Text(_))
                })
                .collect();
            assert!(
                matches!(
                    texts_of_list[..],
                    [read] if read.observation == Observation::Text(Ok(TextDigest::of(known)))
                ),
                "{case}: {texts_of_list:#?}"
            );
            let malformed = parsed.diagnostics.iter().any(|d| {
                matches!(
                    &d.kind,
                    DiagnosticKind::ImportFailed {
                        reason: ImportFailReason::MalformedXml { .. },
                        ..
                    }
                )
            });
            assert_eq!(
                malformed,
                known.is_empty(),
                "{case}: {:#?}",
                parsed.diagnostics
            );
        }
    }
}

/// A project behind `Exists('alias')`, where `alias` is a symlink to
/// `target`; `target_exists` decides whether the link dangles. The sweep must
/// accept both: deleting or creating `target` moves the answer about `alias`,
/// which the precision check has to see as touching it, and a dangling link
/// is not an absent path to create a file at. Deleting the link, dangling
/// it, or creating a dangling link's target moves the answer too, and must
/// leave a read stale.
#[cfg(unix)]
fn sweep_symlinked_exists(target_exists: bool) {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    if target_exists {
        write_at(&root, "proj/target", "x");
    }
    std::os::unix::fs::symlink(root.join("proj/target"), {
        std::fs::create_dir_all(root.join("proj")).unwrap();
        root.join("proj/alias")
    })
    .unwrap();
    let source = r#"<Project>
  <PropertyGroup Condition="Exists('alias')"><Linked>yes</Linked></PropertyGroup>
</Project>"#;
    let project = write_at(&root, "proj/Demo.fsproj", source);
    let evaluate = || {
        parse_fsproj_with_imports(
            &crate::ProjectFile::buffer(&project, source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
            None,
            None,
        )
        .expect("well-formed XML parses")
    };
    let tally = sweep(&root, &evaluate, &[]);
    assert!(tally.moved(Why::Relink) > 0, "{tally:?}");
}

#[cfg(unix)]
#[test]
fn a_symlink_whose_target_moves_is_swept() {
    sweep_symlinked_exists(true);
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_swept() {
    sweep_symlinked_exists(false);
}

/// The directories a generated link tree holds, each with a file `f` whose
/// text is the directory's name.
#[cfg(unix)]
const LINK_TREE_DIRS: [&str; 4] = ["", "a", "b", "a/sub"];

/// What a generated link's target names, before it is spelt.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum LinkTarget {
    /// A directory's file `f`.
    File(usize),
    /// A directory.
    Dir(usize),
    /// Another generated link (or the link itself).
    Link(usize),
    /// A missing name in a directory that exists.
    Missing(usize),
    /// A missing name in a directory that does not exist.
    MissingParent,
    /// `hop/../f`, through the tree's `hop` link (to `a/sub`): the file
    /// system takes the `..` from `a/sub`, naming `a/f`, where a lexical
    /// reading names the root's `f`.
    Through,
}

#[cfg(unix)]
#[derive(Clone, Debug)]
struct LinkSpec {
    /// The directory the link lies in.
    dir: usize,
    target: LinkTarget,
    /// Whether the target is spelt absolute, rather than relative to the
    /// link's directory.
    absolute: bool,
}

#[cfg(unix)]
fn link_spec(links: usize) -> impl Strategy<Value = LinkSpec> {
    let dirs = LINK_TREE_DIRS.len();
    let target = prop_oneof![
        (0..dirs).prop_map(LinkTarget::File),
        (0..dirs).prop_map(LinkTarget::Dir),
        (0..links).prop_map(LinkTarget::Link),
        (0..dirs).prop_map(LinkTarget::Missing),
        Just(LinkTarget::MissingParent),
        Just(LinkTarget::Through),
    ];
    (0..dirs, target, any::<bool>()).prop_map(|(dir, target, absolute)| LinkSpec {
        dir,
        target,
        absolute,
    })
}

#[cfg(unix)]
fn link_tree() -> impl Strategy<Value = Vec<LinkSpec>> {
    (1usize..=5).prop_flat_map(|n| prop::collection::vec(link_spec(n), n))
}

/// Lay the tree down under `root`; every link's path, `hop` first.
#[cfg(unix)]
fn lay_link_tree(root: &Path, specs: &[LinkSpec]) -> Vec<PathBuf> {
    for dir in LINK_TREE_DIRS {
        write_at(
            &root.join(dir),
            "f",
            if dir.is_empty() { "root" } else { dir },
        );
    }
    std::os::unix::fs::symlink("a/sub", root.join("hop")).unwrap();
    let path_of = |i: usize| {
        root.join(LINK_TREE_DIRS[specs[i].dir])
            .join(format!("l{i}"))
    };
    // A relative spelling descends from the link's directory where the
    // target lies below it (so links in two directories can spell different
    // targets alike), and otherwise climbs to the root (no directory on the
    // way is a link) and descends from there.
    let spell = |spec: &LinkSpec, from_root: &str| {
        let below = LINK_TREE_DIRS[spec.dir];
        if spec.absolute {
            root.join(from_root)
        } else if below.is_empty() {
            // An empty target is no path (Linux refuses it): the root is `.`.
            PathBuf::from(if from_root.is_empty() { "." } else { from_root })
        } else if let Some(local) = from_root.strip_prefix(&format!("{below}/")) {
            PathBuf::from(local)
        } else {
            let up = LINK_TREE_DIRS[spec.dir]
                .split('/')
                .filter(|part| !part.is_empty())
                .map(|_| "..")
                .collect::<Vec<_>>()
                .join("/");
            PathBuf::from(if up.is_empty() { "." } else { &up }).join(from_root)
        }
    };
    let mut links = vec![root.join("hop")];
    for (i, spec) in specs.iter().enumerate() {
        let dir = |d: usize| LINK_TREE_DIRS[d].to_string();
        let from_root = match spec.target {
            LinkTarget::File(d) => Path::new(&dir(d)).join("f"),
            LinkTarget::Dir(d) => PathBuf::from(dir(d)),
            LinkTarget::Link(j) => Path::new(LINK_TREE_DIRS[specs[j].dir]).join(format!("l{j}")),
            LinkTarget::Missing(d) => Path::new(&dir(d)).join("missing"),
            LinkTarget::MissingParent => PathBuf::from("nodir/sub/missing"),
            LinkTarget::Through => PathBuf::from("hop/../f"),
        };
        let from_root = from_root
            .to_str()
            .unwrap()
            .trim_start_matches('/')
            .to_string();
        std::os::unix::fs::symlink(spell(spec, &from_root), path_of(i)).unwrap();
        links.push(path_of(i));
    }
    links
}

/// Every entry under `root`, with its kind and its text or target.
#[cfg(unix)]
fn link_tree_snapshot(root: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in host_fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = host_fs::symlink_metadata(&path).unwrap();
            let what = if meta.file_type().is_symlink() {
                format!("link {:?}", host_fs::read_link(&path).unwrap())
            } else if meta.is_dir() {
                stack.push(path.clone());
                "dir".to_string()
            } else {
                format!("file {:?}", host_fs::read_to_string(&path).ok())
            };
            out.push((path, what));
        }
    }
    out.sort();
    out
}

/// The sweep's symlink perturbations, held to the file system's own
/// resolution over a generated link tree, with no path resolution in the
/// check. Each link must be deleted and retargeted to a missing path,
/// to every other link, and to each destination the file system resolves.
/// Even an already dangling link must see a change of spelling. A dangling
/// link writable through the file system must have its target created.
/// Every attempted edit must leave the original tree intact after undo.
#[cfg(unix)]
fn check_link_perturbations(specs: &[LinkSpec]) -> Result<(), String> {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let links = lay_link_tree(&root, specs);
    let before = link_tree_snapshot(&root);
    let planned = crate::observed::soundness::perturbations(&root, &ReadSet::default());
    check_planned_links(&root, &links, &before, &planned)
}

#[cfg(unix)]
fn check_planned_links(
    root: &Path,
    links: &[PathBuf],
    before: &[(PathBuf, String)],
    planned: &[Perturbation],
) -> Result<(), String> {
    // The sweep applies each perturbation as a unit. Splitting one
    // into separate edits would test states the sweep never sees.
    let mut edits = Vec::new();
    for p in planned.iter().filter(|p| p.why == Why::Relink) {
        let [edit] = p.edits.as_slice() else {
            return Err(format!("expected one edit per relink, got {p:?}"));
        };
        if !links
            .iter()
            .any(|link| link.as_os_str() == edit.path().as_os_str())
        {
            return Err(format!("relink outside the fixture links: {edit:?}"));
        }
        // A skipped edit never reaches the callback. Check the plan
        // even when a dangling target cannot be created on disk.
        let valid = match edit {
            Edit::Delete(_) => true,
            Edit::Link(_, target) => !target.as_os_str().is_empty(),
            Edit::CreateTarget { link, within } => {
                within.as_os_str() == root.as_os_str() && host_fs::metadata(link).is_err()
            }
            Edit::Write(..) | Edit::Retime(..) => false,
        };
        if !valid {
            return Err(format!("invalid relink edit {edit:?}"));
        }
        edits.push(edit);
    }
    for link in links {
        let original = host_fs::read_link(link).unwrap();
        let mut deleted = false;
        let mut dangled = false;
        let mut retargets = Vec::new();
        let mut created = None;
        for &edit in edits
            .iter()
            .filter(|edit| edit.path().as_os_str() == link.as_os_str())
        {
            crate::observed::soundness::with_edits(std::slice::from_ref(edit), || match edit {
                Edit::Delete(_) => {
                    deleted = host_fs::symlink_metadata(link)
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
                }
                Edit::Link(_, target) => {
                    // Path equality discards trailing separators and interior dots.
                    let target = target.as_os_str();
                    if host_fs::read_link(link).is_ok_and(|actual| actual.as_os_str() == target) {
                        let resolved = host_fs::canonicalize(link);
                        // A redirect to a dangling alias also fails to
                        // resolve, but its immediate target exists.
                        let immediate = link.parent().unwrap().join(target);
                        if target != original.as_os_str()
                            && host_fs::symlink_metadata(immediate)
                                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                            && resolved
                                .as_ref()
                                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                        {
                            dangled = true;
                        }
                        retargets.push((target, resolved.ok()));
                    }
                }
                Edit::CreateTarget { .. } => {
                    if host_fs::read_link(link)
                        .is_ok_and(|actual| actual.as_os_str() == original.as_os_str())
                    {
                        created = host_fs::canonicalize(link).ok();
                    }
                }
                Edit::Write(..) | Edit::Retime(..) => unreachable!("checked before application"),
            });
            assert_eq!(link_tree_snapshot(root), before, "{edit:?} was not undone");
        }
        if !deleted {
            return Err(format!("{link:?} is never deleted"));
        }
        if !dangled {
            return Err(format!("{link:?} is never dangled"));
        }
        for other in links
            .iter()
            .filter(|other| other.as_os_str() != link.as_os_str())
        {
            // The alias redirect applies even if the other link dangles
            // or following the redirect would close a cycle.
            if !retargets
                .iter()
                .any(|(target, _)| *target == other.as_os_str())
            {
                return Err(format!("{link:?} is never redirected to {other:?}"));
            }
            // A live link also supplies a separate, resolvable destination.
            if let Ok(names) = host_fs::canonicalize(other)
                && !retargets.iter().any(|(target, resolved)| {
                    *target == names.as_os_str() && resolved.as_ref() == Some(&names)
                })
            {
                return Err(format!(
                    "{link:?} is never made to name {names:?}, which {other:?} names"
                ));
            }
        }
        if host_fs::metadata(link).is_err() {
            // The reference: what writing through the link makes, if anything.
            let made = std::fs::write(link, "x")
                .is_ok()
                .then(|| host_fs::canonicalize(link).unwrap());
            if let Some(made) = &made {
                std::fs::remove_file(made).unwrap();
            }
            assert_eq!(link_tree_snapshot(root), before);
            if let Some(made) = made.filter(|made| made.starts_with(root))
                && created.as_ref() != Some(&made)
            {
                return Err(format!(
                    "{link:?} dangles, and {made:?}, its target, is never made"
                ));
            }
        }
    }
    Ok(())
}

/// Every redirect in this tree is distinct. The dangling link has a
/// writable target, so its target creation is also required.
#[cfg(unix)]
#[test]
fn each_relink_is_required_in_isolation() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let specs = [LinkTarget::Missing(0), LinkTarget::File(0)].map(|target| LinkSpec {
        dir: 0,
        target,
        absolute: false,
    });
    let links = lay_link_tree(&root, &specs);
    let before = link_tree_snapshot(&root);
    let mut planned = crate::observed::soundness::perturbations(&root, &ReadSet::default());
    planned.retain(|p| p.why == Why::Relink);
    check_planned_links(&root, &links, &before, &planned).unwrap();
    for i in 0..planned.len() {
        let mut incomplete = planned.clone();
        let omitted = incomplete.remove(i);
        assert!(
            check_planned_links(&root, &links, &before, &incomplete).is_err(),
            "accepted a plan missing {omitted:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn malformed_relinks_cannot_hide_in_a_complete_plan() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let links = lay_link_tree(
        &root,
        &[LinkSpec {
            dir: 0,
            target: LinkTarget::Missing(0),
            absolute: false,
        }],
    );
    let before = link_tree_snapshot(&root);
    let mut planned = crate::observed::soundness::perturbations(&root, &ReadSet::default());
    planned.retain(|p| p.why == Why::Relink);
    check_planned_links(&root, &links, &before, &planned).unwrap();

    let mut merged = planned.clone();
    let other = merged.pop().unwrap();
    merged[0].edits.extend(other.edits);
    assert!(check_planned_links(&root, &links, &before, &merged).is_err());

    let hop = &links[0];
    for edits in [
        vec![],
        vec![Edit::Delete(hop.join(""))],
        // Retiming a symlink is skipped before the callback runs.
        vec![Edit::Retime(hop.clone(), std::time::UNIX_EPOCH)],
        vec![Edit::Write(hop.clone(), vec![])],
        vec![Edit::Link(hop.clone(), PathBuf::new())],
        vec![Edit::CreateTarget {
            link: hop.clone(),
            within: root.clone(),
        }],
        vec![Edit::CreateTarget {
            link: links[1].clone(),
            within: root.join("a"),
        }],
    ] {
        let mut malformed = planned.clone();
        malformed.push(Perturbation {
            why: Why::Relink,
            edits,
        });
        assert!(
            check_planned_links(&root, &links, &before, &malformed).is_err(),
            "accepted an extra {:?}",
            malformed.last().unwrap()
        );
    }
}

/// A trailing separator on a regular file makes the alias unusable,
/// even when the separate redirect to its resolved destination works.
#[cfg(unix)]
#[test]
fn a_misspelt_alias_redirect_does_not_count() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let links = lay_link_tree(
        &root,
        &[LinkSpec {
            dir: 0,
            target: LinkTarget::File(0),
            absolute: false,
        }],
    );
    let before = link_tree_snapshot(&root);
    let mut planned = crate::observed::soundness::perturbations(&root, &ReadSet::default());
    check_planned_links(&root, &links, &before, &planned).unwrap();
    for edit in planned.iter_mut().flat_map(|p| &mut p.edits) {
        if let Edit::Link(link, target) = edit
            && link.as_os_str() == links[0].as_os_str()
            && target.as_os_str() == links[1].as_os_str()
        {
            target.push("");
        }
    }
    assert!(check_planned_links(&root, &links, &before, &planned).is_err());
}

/// A dangling link and a self-cycle have no resolved destination,
/// but each must still receive a redirect from `hop`.
#[cfg(unix)]
#[test]
fn a_redirect_to_an_unresolved_link_is_required() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let specs = [LinkTarget::MissingParent, LinkTarget::Link(1)].map(|target| LinkSpec {
        dir: 0,
        target,
        absolute: false,
    });
    let links = lay_link_tree(&root, &specs);
    let before = link_tree_snapshot(&root);
    let planned = crate::observed::soundness::perturbations(&root, &ReadSet::default());
    check_planned_links(&root, &links, &before, &planned).unwrap();
    for other in &links[1..] {
        assert!(host_fs::canonicalize(other).is_err());
        let mut incomplete = planned.clone();
        incomplete.retain(|p| {
            !matches!(p.edits.as_slice(),
                [Edit::Link(link, target)]
                    if link.as_os_str() == links[0].as_os_str()
                        && target.as_os_str() == other.as_os_str()
            )
        });
        assert!(
            check_planned_links(&root, &links, &before, &incomplete).is_err(),
            "accepted a plan missing the redirect to {other:?}"
        );
    }
}

#[cfg(unix)]
proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    #[test]
    fn the_sweep_perturbs_every_link_as_the_file_system_resolves_it(specs in link_tree()) {
        check_link_perturbations(&specs).map_err(TestCaseError::fail)?;
    }
}

/// The trees the planner's earlier versions got wrong, pinned: two links in
/// different directories whose relative targets are spelt alike; a target
/// through a link (`hop/..`); and a dangling link whose target's directory
/// does not exist. And a link in the root to the root, whose relative target
/// is spelt `.`, an empty target being no path.
#[cfg(unix)]
#[test]
fn the_sweep_perturbs_the_pinned_link_trees() {
    let spec = |dir, target, absolute| LinkSpec {
        dir,
        target,
        absolute,
    };
    for specs in [
        vec![
            spec(1, LinkTarget::File(1), false),
            spec(2, LinkTarget::File(2), false),
        ],
        vec![
            spec(0, LinkTarget::Through, false),
            spec(2, LinkTarget::File(2), false),
        ],
        vec![
            spec(1, LinkTarget::File(1), false),
            spec(2, LinkTarget::File(1), true),
        ],
        vec![
            spec(0, LinkTarget::Link(1), false),
            spec(0, LinkTarget::File(0), true),
        ],
        vec![spec(1, LinkTarget::MissingParent, false)],
        vec![spec(0, LinkTarget::Dir(0), false)],
    ] {
        if let Err(why) = check_link_perturbations(&specs) {
            panic!("{specs:?}: {why}");
        }
    }
}

/// A query that climbs out of the swept root (`Exists('../outside/…')`) is
/// recorded, but the sweep plans no change outside its root.
#[test]
fn the_sweep_writes_only_under_its_root() {
    let tmp = TempDir::new().unwrap();
    let base = canon(tmp.path());
    let root = base.join("root");
    let source = r#"<Project>
  <PropertyGroup Condition="Exists('../outside/marker.props')"><Out>yes</Out></PropertyGroup>
</Project>"#;
    let project = write_at(&root, "Demo.fsproj", source);
    let evaluate = || {
        parse_fsproj_with_imports(
            &crate::ProjectFile::buffer(&project, source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
            None,
            None,
        )
        .expect("well-formed XML parses")
    };
    assert!(
        evaluate()
            .read_set
            .reads()
            .iter()
            .any(|read| read.path.ends_with("outside/marker.props"))
    );
    let planned = crate::observed::soundness::perturbations(&root, &evaluate().read_set);
    for perturbation in &planned {
        for edit in &perturbation.edits {
            let path = edit.path();
            let lexical: PathBuf = path.components().fold(PathBuf::new(), |mut out, c| {
                match c {
                    std::path::Component::ParentDir => {
                        out.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => out.push(other),
                }
                out
            });
            assert!(
                lexical.starts_with(&root),
                "{perturbation:?} leaves the root"
            );
        }
    }
    sweep(&root, &evaluate, &[]);
}

/// An unreadable import is left alone, and a read-only one is put back with
/// its permissions.
#[cfg(unix)]
#[test]
fn the_sweep_keeps_permissions() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let unreadable = write_at(&root, "proj/unreadable.props", &writes("U", "1"));
    let read_only = write_at(&root, "proj/read_only.props", &writes("R", "1"));
    let mode = |path: &Path| {
        crate::observed::host_fs::metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o444)).unwrap();
    let source = r#"<Project>
  <Import Project="unreadable.props" />
  <Import Project="read_only.props" />
</Project>"#;
    let project = write_at(&root, "proj/Demo.fsproj", source);
    let evaluate = || {
        parse_fsproj_with_imports(
            &crate::ProjectFile::buffer(&project, source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
            None,
            None,
        )
        .expect("well-formed XML parses")
    };
    sweep(&root, &evaluate, &[]);
    assert_eq!(mode(&unreadable), 0o000);
    assert_eq!(mode(&read_only), 0o444);
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// Every file name the evaluator probes in a directory above the tree of
/// either of two fixture projects is one `borzoi_oracle_harness::temp_root`
/// checks a test's temporary directory for (#1441): an entry of any other name
/// there could change the answers of tests whose trees sit below it, and no
/// sentinel would name it. A name that a project's own
/// `GetDirectoryNameOfFileAbove` or `GetPathOfFileAbove` call supplies is not
/// claimed, and neither project file holds one. The project is two directories into its tree, on an SDK holding the
/// `Directory.Build.*` import blocks, and breaks a rule a parse configuration
/// may relax (MSB4066), so the evaluator also looks for a
/// `Directory.Parse.config` in every directory above it. The SDK is laid out
/// twice: beside nothing, and in a dotnet root's `sdk/<version>/Sdks/` layout,
/// whose version directory is the MSBuild that reads `Directory.Build.rsp`
/// files above the project. A read whose parent is above the tree's root is a
/// probe above the tree, unless the read is of one of the root's own
/// ancestors (a listing or a stat of the directory itself), which names no
/// file a tool searches for.
#[test]
fn every_name_probed_above_the_tree_is_a_searched_name() {
    let searched: std::collections::BTreeSet<&str> =
        borzoi_oracle_harness::temp_root::SEARCHED_NAMES
            .iter()
            .map(|(name, _)| *name)
            .collect();
    for (layout, expected) in [
        (
            None,
            &["Directory.Build.props", "Directory.Parse.config"][..],
        ),
        (
            Some("sdk/1.0.100/Sdks/Std/Sdk"),
            &[
                "Directory.Build.props",
                "Directory.Parse.config",
                "Directory.Build.rsp",
            ][..],
        ),
    ] {
        let sdk = TempDir::new().unwrap();
        let std = match layout {
            None => write_standard_sdk(&canon(sdk.path())),
            Some(relative) => {
                let root = canon(sdk.path()).join(relative);
                SdkPaths {
                    props: write_at(
                        &root,
                        "Sdk.props",
                        &format!("<Project>\n{COMMON_PROPS_BLOCK}</Project>\n"),
                    ),
                    targets: write_at(
                        &root,
                        "Sdk.targets",
                        &format!("<Project>\n{COMMON_TARGETS_BLOCK}</Project>\n"),
                    ),
                    root,
                }
            }
        };
        let tmp = TempDir::new().unwrap();
        let tree = canon(tmp.path());
        let project = write_at(
            &tree,
            "a/b/p.fsproj",
            "<Project Sdk=\"Std\">\n  <PropertyGroup X=\"1\"><R>x</R></PropertyGroup>\n  \
             <ItemGroup><Compile Include=\"body.fs\" /></ItemGroup>\n</Project>\n",
        );
        let parsed = parse_file_with_sdk(&project, |name| {
            if name == "Std" {
                Ok(std.clone())
            } else {
                Err(SdkResolveError::NotFound)
            }
        });
        let probed: std::collections::BTreeSet<String> = parsed
            .read_set
            .reads()
            .iter()
            .filter(|read| {
                read.path
                    .parent()
                    .is_some_and(|parent| tree.starts_with(parent) && parent != tree)
                    && !tree.starts_with(&read.path)
            })
            .filter_map(|read| read.path.file_name()?.to_str().map(str::to_owned))
            .collect();
        for name in expected {
            assert!(
                probed.contains(*name),
                "{layout:?}: the evaluation probed no {name} above the tree, so this shows \
                 nothing: {probed:?}"
            );
        }
        let unlisted: Vec<&String> = probed
            .iter()
            .filter(|name| !searched.contains(name.as_str()))
            .collect();
        assert!(
            unlisted.is_empty(),
            "{layout:?}: the evaluator probes {unlisted:?} above a project's tree, which \
             temp_root::SEARCHED_NAMES does not list"
        );
    }
}
