//! Which DLLs an env build may serve from the assembly cache
//! ([`cache_eligible`]), and by which version, held to a naive reference
//! over path components. A DLL is eligible only if its path is its
//! components joined by single separators, none of them `.` or `..`. One
//! that lies strictly inside `packs/<pack>/<version>` of the dotnet root, matched exactly, is a
//! reference pack's if its case-folded path lies under no package folder's.
//! One in none of the dotnet root's layouts, strictly inside
//! `<id>/<version>` of a package folder, is that package version's if its
//! case-folded path lies under no other folder's. Each such DLL's read is
//! exempt ([`partition_reads`]) with no package verdict asked but its own
//! version's, which is what keeps the cache-hit assert of
//! [`Workspace::contents_checks`] coherent. No package marker is on disk
//! here, so [`Workspace::installed_dlls`] vouches for the packs' alone
//! (`semantic::commit_marker_tests` holds its verdict on the markers).
//!
//! The dimensions, crossed exhaustively: where the package folder lies
//! relative to the dotnet root (a sibling, the root itself, an ancestor,
//! inside the root outside any version, `packs`, `packs/<pack>`, inside each
//! of the three version layouts at depth one to three, and a dotnet root
//! inside a package version); how the root, the folder and the DLL are each
//! spelt (as they are, through `.` or `..`, with a doubled or trailing
//! separator, in another case); and
//! where the DLL lies (in a pack version at each depth, in a package
//! version under the folder, or in neither). Then every ordered pair of
//! package folders, one inside another's version included, and one folder
//! spelt twice.
//!
//! Where dotnet roots overlap (one inside another's layouts, in either
//! order, or one root spelt twice), which version a path lies in is
//! whichever the partition chooses, so there the grader asks only that the
//! two agree: every cached DLL's read is exempt with no verdict asked but
//! its package version's, and lies strictly inside the version the partition
//! chose, a `packs/<pack>/<version>` of one of the roots or an
//! `<id>/<version>` of a package folder.
//!
//! Where any dotnet root or package folder is not absolute, nothing is
//! cached: which DLLs a relative folder holds is not said by the paths
//! alone. That is asked of [`EnvRoots::new`]'s raw inputs, since the roots it
//! builds leave a relative package folder out.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{FileStamp, Observation, Read, ReadStamp, StampedRead};

use super::{
    Eligible, EnvRoots, ImmutableRoots, Workspace, cache_eligible, lexically_normalize,
    partition_reads,
};
use crate::semantic::ProjectId;

const ROOT: &str = "/r/dotnet";
/// A dotnet root inside a package version of [`NESTING_FOLDER`].
const NESTED_ROOT: &str = "/r/nuget/pkg/1.0.0/dotnet";
const NESTING_FOLDER: &str = "/r/nuget";

/// Where a package folder lies, relative to the dotnet root `root`.
fn folder_positions(root: &str) -> Vec<String> {
    let mut folders = vec![
        "/r/nuget".to_string(),
        root.to_string(),
        "/r".to_string(),
        format!("{root}/other"),
        format!("{root}/packs"),
        format!("{root}/packs/P.Ref"),
    ];
    for version in [
        format!("{root}/packs/P.Ref/1.0.0"),
        format!("{root}/sdk/1.0.100"),
        format!("{root}/sdk-manifests/m/x/1.0.0"),
    ] {
        for depth in ["a", "a/b", "a/b/c"] {
            folders.push(format!("{version}/{depth}"));
        }
    }
    folders
}

/// The DLLs one build reads: in a pack version at each depth, in a package
/// version of `folder`, and in neither (outside the root, in the SDK's own
/// version, in `packs` outside a version, a version directory itself, a
/// pack directory whose version is no version).
fn dll_positions(root: &str, folder: &str) -> Vec<String> {
    let folder = folder.trim_end_matches('/');
    vec![
        format!("{root}/packs/P.Ref/1.0.0/ref/net10.0/A.dll"),
        format!("{root}/packs/P.Ref/1.0.0/a/B.dll"),
        format!("{root}/packs/P.Ref/1.0.0/a/b/C.dll"),
        format!("{root}/packs/P.Ref/1.0.0/a/b/c/D.dll"),
        format!("{folder}/pkg/2.0.0/lib/net10.0/E.dll"),
        "/elsewhere/F.dll".to_string(),
        format!("{root}/sdk/1.0.100/FSharp/G.dll"),
        format!("{root}/packs/H.dll"),
        format!("{root}/packs/P.Ref/1.0.0"),
        format!("{root}/packs/P.Ref/latest/I.dll"),
    ]
}

/// A spelling of `path`: as it is, through `..` or `.`, with a doubled or
/// trailing separator, or in another case.
#[derive(Clone, Copy, Debug)]
enum Spelling {
    Plain,
    Dotdot,
    Dot,
    DoubledSlash,
    TrailingSlash,
    Case,
}

const SPELLINGS: [Spelling; 6] = [
    Spelling::Plain,
    Spelling::Dotdot,
    Spelling::Dot,
    Spelling::DoubledSlash,
    Spelling::TrailingSlash,
    Spelling::Case,
];

fn spell(path: &str, spelling: Spelling) -> String {
    match spelling {
        Spelling::Plain => path.to_string(),
        // `/r/x/../dotnet/…`: through a sibling and back.
        Spelling::Dotdot => path.replacen("/r/", "/r/x/../", 1),
        // Before the last name, so that a DLL's version is reached plainly.
        Spelling::Dot | Spelling::DoubledSlash => {
            let (above, name) = path.rsplit_once('/').unwrap();
            let between = if matches!(spelling, Spelling::Dot) {
                "/./"
            } else {
                "//"
            };
            format!("{above}{between}{name}")
        }
        Spelling::TrailingSlash => format!("{path}/"),
        Spelling::Case => path.replace("packs", "PACKS").replace("nuget", "NuGet"),
    }
}

/// `path`'s components, `.` dropped and `..` resolved, as a naive reader
/// of the path would take them.
fn components(path: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            name => out.push(name.to_string()),
        }
    }
    out
}

/// `components`, folded as the platform folds a path's case.
fn folded(path: &str) -> Vec<String> {
    components(path)
        .into_iter()
        .map(|name| {
            if cfg!(any(windows, target_os = "macos")) {
                name.to_ascii_lowercase()
            } else {
                name
            }
        })
        .collect()
}

/// The reference ([the module's docs](self)).
fn eligible(dll: &str, root: Option<&str>, folders: &[String]) -> Option<Eligible> {
    let path = components(dll);
    if dll != format!("/{}", path.join("/")) {
        return None;
    }
    let version = |name: &String| name.starts_with(|c: char| c.is_ascii_digit());
    let holding: BTreeSet<Vec<String>> = folders
        .iter()
        .map(|folder| folded(folder))
        .filter(|folder| folded(dll).starts_with(folder))
        .collect();
    if let Some(below) = root.and_then(|root| path.strip_prefix(components(root).as_slice())) {
        match below {
            [packs, _, v, inside @ ..] if packs == "packs" && version(v) => {
                return (!inside.is_empty() && holding.is_empty()).then_some(Eligible::Pack);
            }
            [sdk, v, ..] if sdk == "sdk" && version(v) => return None,
            [manifests, _, _, v, ..] if manifests == "sdk-manifests" && version(v) => {
                return None;
            }
            _ => {}
        }
    }
    if holding.len() != 1 {
        return None;
    }
    folders.iter().find_map(|folder| {
        let folder = components(folder);
        match path.strip_prefix(folder.as_slice())? {
            [_, v, _, ..] if version(v) => {
                let version = path[..folder.len() + 2].join("/");
                Some(Eligible::Package(PathBuf::from(format!("/{version}"))))
            }
            _ => None,
        }
    })
}

/// What the reference says of `dlls`.
fn expected<'d>(
    dlls: impl IntoIterator<Item = &'d str>,
    root: Option<&str>,
    folders: &[String],
) -> BTreeMap<PathBuf, Eligible> {
    dlls.into_iter()
        .filter_map(|dll| Some((PathBuf::from(dll), eligible(dll, root, folders)?)))
        .collect()
}

/// A settled whole-file read of `path`.
fn read_of(path: &Path) -> Read {
    Read {
        path: path.to_path_buf(),
        observation: Observation::Stamp(Ok(ReadStamp {
            stamp: FileStamp {
                dev: 1,
                ino: 2,
                len: 3,
                mtime_ns: 4,
                ctime_ns: Some(5),
                racy: false,
            },
            read: StampedRead::Bytes(6),
        })),
    }
}

/// One configuration of one dotnet root: the eligible DLLs, held to the
/// reference and to the partition ([`assert_agrees`]), of which
/// `installed_dlls` vouches for the packs'.
fn check(root: &str, folders: &[String], dlls: &[String]) -> BTreeMap<PathBuf, Eligible> {
    let ws = Workspace::default();
    let project = ProjectId::new(Path::new("/w/App/App.fsproj"));
    let folder_paths: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
    let dll_paths: Vec<PathBuf> = dlls.iter().map(PathBuf::from).collect();
    let roots = ws.env_roots(&project, Some(Path::new(root)), &folder_paths);
    let cached = assert_agrees(&roots, &dll_paths);
    assert_eq!(
        cached,
        expected(dlls.iter().map(String::as_str), Some(root), folders),
        "root {root}, folders {folders:?}, DLLs {dlls:#?}"
    );
    let installed: BTreeSet<PathBuf> = ws
        .installed_dlls(
            &project,
            Some(Path::new(root)),
            &folder_paths,
            &dll_paths,
            ws.reads_begin(),
            &HashSet::new(),
        )
        .dlls()
        .iter()
        .map(PathBuf::from)
        .collect();
    let packs: BTreeSet<PathBuf> = cached
        .iter()
        .filter(|(_, eligible)| **eligible == Eligible::Pack)
        .map(|(dll, _)| dll.clone())
        .collect();
    assert_eq!(installed, packs, "no package's marker is on disk");
    cached
}

#[test]
fn the_cache_takes_exactly_the_pack_and_package_dlls_one_version_speaks_for() {
    let mut cases = 0;
    let mut cached = 0;
    let mut siblings = Vec::new();
    for (root, positions) in [
        (ROOT, folder_positions(ROOT)),
        (NESTED_ROOT, vec![NESTING_FOLDER.to_string()]),
    ] {
        for folder in &positions {
            for root_spelling in SPELLINGS {
                for folder_spelling in SPELLINGS {
                    for dll_spelling in SPELLINGS {
                        let folders = vec![spell(folder, folder_spelling)];
                        let dlls: Vec<String> = dll_positions(root, folder)
                            .iter()
                            .map(|dll| spell(dll, dll_spelling))
                            .collect();
                        let installed = check(&spell(root, root_spelling), &folders, &dlls);
                        cases += 1;
                        cached += installed.len();
                        let same_path = |spelling| !matches!(spelling, Spelling::Case);
                        if root == ROOT
                            && folder == "/r/nuget"
                            && same_path(root_spelling)
                            && same_path(folder_spelling)
                            && matches!(dll_spelling, Spelling::Plain)
                        {
                            siblings.push((
                                (root_spelling, folder_spelling),
                                installed.into_values().collect::<Vec<_>>(),
                            ));
                        }
                    }
                }
            }
        }
    }
    // Liveness: beside a sibling package folder, every pack DLL and the
    // package's is cached, however the root and the folder are spelt: the
    // rule on spelling is about the DLL's own path.
    let package = Eligible::Package(PathBuf::from("/r/nuget/pkg/2.0.0"));
    let mut all = vec![Eligible::Pack; 4];
    all.push(package);
    assert_eq!(siblings.len(), 25);
    for (spellings, mut sibling) in siblings {
        sibling.sort_by_key(|eligible| *eligible != Eligible::Pack);
        assert_eq!(sibling, all, "(root, folder) spelt {spellings:?}");
    }
    assert!(
        cases > 3000 && cached > 1500,
        "{cases} cases, {cached} cached"
    );
}

/// Every ordered pair of package folders, where one may hold the other,
/// inside a package version of it included, or be another spelling of it.
/// A DLL two folders hold is no package's to the cache: the version the
/// partition chose, by the folders' order, is not the only one whose marker
/// could speak for it.
#[test]
fn a_dll_two_package_folders_hold_is_not_cached() {
    let mut folders = folder_positions(ROOT);
    folders.push("/r/nuget/pkg/2.0.0/inner".to_string());
    folders.push("/r/nuget/pkg".to_string());
    folders.push("/r/x/../nuget".to_string());
    folders.push("/r/NuGet".to_string());
    let (mut packages, mut held_twice) = (0, 0);
    for first in &folders {
        for second in &folders {
            let pair = vec![first.clone(), second.clone()];
            let mut dlls = dll_positions(ROOT, first);
            dlls.push(format!("{second}/pkg/3.0.0/lib/net10.0/J.dll"));
            let cached = check(ROOT, &pair, &dlls);
            packages += cached
                .values()
                .filter(|eligible| matches!(eligible, Eligible::Package(_)))
                .count();
            held_twice += dlls
                .iter()
                .filter(|dll| {
                    let one = |folder: &String| {
                        let alone = eligible(dll, Some(ROOT), std::slice::from_ref(folder));
                        matches!(alone, Some(Eligible::Package(_)))
                    };
                    one(first) && one(second) && !cached.contains_key(Path::new(dll))
                })
                .count();
        }
    }
    assert!(
        packages > 100 && held_twice >= 4,
        "{packages} cached, {held_twice} a package's under each folder alone"
    );
}

/// Symlinks are not followed: the verdict is the paths' as spelt. A pack
/// DLL whose version a package folder links to is cached by its own
/// spelling and not by the link's; a DLL spelt through a link to the
/// dotnet root is not under the root, so is not cached.
#[test]
fn symlinks_leave_the_verdict_lexical() {
    let tmp = tempfile::TempDir::new().unwrap();
    let base = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let root = base.join("dotnet");
    let version = root.join("packs/P.Ref/1.0.0");
    std::fs::create_dir_all(version.join("ref")).unwrap();
    std::fs::write(version.join("ref/A.dll"), b"x").unwrap();
    let folder = base.join("nuget");
    std::os::unix::fs::symlink(&version, &folder).unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    let dlls = [
        version.join("ref/A.dll"),
        folder.join("ref/A.dll"),
        link.join("packs/P.Ref/1.0.0/ref/A.dll"),
    ];
    for dll in &dlls {
        assert!(
            crate::observed::host_fs::metadata(dll).is_ok(),
            "precondition: {} leads to the DLL",
            dll.display()
        );
    }
    let as_str = |path: &Path| path.to_str().unwrap().to_string();
    let installed = check(
        &as_str(&root),
        &[as_str(&folder)],
        &dlls.iter().map(|dll| as_str(dll)).collect::<Vec<_>>(),
    );
    assert_eq!(
        installed,
        BTreeMap::from([(dlls[0].clone(), Eligible::Pack)])
    );
}

/// Each cached DLL agrees with the partition: its read is exempt with no
/// package verdict asked but its own version's, and the version the
/// partition places it in, which holds it strictly, is a
/// `packs/<pack>/<version>` of one of the roots or the package version the
/// DLL is eligible by.
fn assert_agrees(roots: &EnvRoots, dlls: &[PathBuf]) -> BTreeMap<PathBuf, Eligible> {
    let cached: BTreeMap<PathBuf, Eligible> = cache_eligible(roots, dlls).into_iter().collect();
    let immutable = &roots.immutable;
    let reads: Vec<Read> = cached.keys().map(|dll| read_of(dll)).collect();
    let partition = partition_reads(&reads, immutable, |version| {
        assert!(
            cached
                .values()
                .any(|eligible| *eligible == Eligible::Package(version.to_path_buf())),
            "a package verdict was asked for {}, which no cached DLL is eligible by; \
             {immutable:?}",
            version.display()
        );
        true
    });
    assert_eq!(
        partition.exempt.len(),
        reads.len(),
        "a cached DLL's read is confirmed by content; {immutable:?}: {:?}",
        partition.confirmed
    );
    let versions = immutable.versions(&reads);
    let under = |roots: &[PathBuf], path: &[String]| {
        roots
            .iter()
            .any(|root| components(root.to_str().unwrap()) == path)
    };
    for (dll, eligible) in &cached {
        let place = versions.containing(dll).unwrap_or_else(|| {
            panic!(
                "{} is cached, and the partition places it in no version; {immutable:?}",
                dll.display()
            )
        });
        let version = components(place.to_str().unwrap());
        let dll_components = components(dll.to_str().unwrap());
        let n = version.len();
        let shaped = match eligible {
            Eligible::Pack => {
                n >= 3
                    && version[n - 3] == "packs"
                    && under(&immutable.dotnet, &version[..n - 3])
                    && !immutable.is_package(&place)
            }
            Eligible::Package(own) => {
                n >= 2 && *own == *place && under(&immutable.nuget, &version[..n - 2])
            }
        };
        assert!(
            shaped
                && dll_components.len() > n
                && dll_components.starts_with(&version)
                && version[n - 1].starts_with(|c: char| c.is_ascii_digit()),
            "{} is cached as {eligible:?} in {version:?}, no such version of a root holding it; \
             {immutable:?}",
            dll.display()
        );
    }
    cached
}

/// The roots of one overlapping configuration: a second dotnet root inside
/// each of the first's layouts and outside them, in both orders, and one
/// root spelt twice, through `.` or `..`.
fn overlapping_roots() -> Vec<Vec<String>> {
    let inner = [
        format!("{ROOT}/packs/P.Ref/1.0.0/Lib/bin"),
        format!("{ROOT}/packs/P.Ref/1.0.0"),
        format!("{ROOT}/packs/P.Ref"),
        format!("{ROOT}/packs"),
        format!("{ROOT}/sdk/1.0.100/x"),
        format!("{ROOT}/sdk-manifests/m/x/1.0.0/y"),
        format!("{ROOT}/other"),
    ];
    let mut configurations = Vec::new();
    for second in inner {
        configurations.push(vec![ROOT.to_string(), second.clone()]);
        configurations.push(vec![second, ROOT.to_string()]);
    }
    configurations.push(vec![format!("{ROOT}/."), ROOT.to_string()]);
    configurations.push(vec![ROOT.to_string(), format!("{ROOT}/./")]);
    configurations.push(vec!["/r/x/../dotnet".to_string(), ROOT.to_string()]);
    configurations
}

#[test]
fn where_dotnet_roots_overlap_the_cache_agrees_with_the_partition() {
    let mut cached = 0;
    for roots in overlapping_roots() {
        let mut dlls: Vec<PathBuf> = dll_positions(ROOT, "/r/nuget")
            .into_iter()
            .map(PathBuf::from)
            .collect();
        for root in &roots {
            for below in [
                "packs/net8.0/2.dll",
                "packs/Q.Ref/2.0.0/ref/net8.0/X.dll",
                "packs/Q.Ref/2.0.0/2.dll",
            ] {
                dlls.push(lexically_normalize(&Path::new(root).join(below)));
            }
        }
        // An evaluation's roots are kept as it spelt them, the env's own
        // are lexically normal ([`Workspace::env_roots`]).
        let as_spelt: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        let normal = as_spelt
            .iter()
            .map(|root| lexically_normalize(root))
            .collect();
        for dotnet in [as_spelt, normal] {
            let evaluation = ImmutableRoots {
                dotnet,
                nuget: vec![PathBuf::from("/r/nuget")],
            };
            let env = EnvRoots::new(evaluation, None, &[]);
            let here = assert_agrees(&env, &dlls).len();
            assert!(here > 0, "nothing is cached under {env:?}");
            cached += here;
        }
    }
    assert!(cached > 200, "{cached} cached");
}

/// One relative root inside another, `.`, in both orders: a DLL that one
/// root holds in a pack and the other names as a version is not cached.
/// (Review finding P2 of round 11.)
#[test]
fn overlapping_relative_roots_cache_nothing() {
    let inner = PathBuf::from("packs/P/1/Lib/bin");
    let dll = PathBuf::from("packs/P/1/Lib/bin/packs/net8.0/2.dll");
    for dot in [".", ""] {
        let dot = PathBuf::from(dot);
        for dotnet in [[inner.clone(), dot.clone()], [dot, inner.clone()]] {
            let evaluation = ImmutableRoots {
                dotnet: dotnet.to_vec(),
                nuget: Vec::new(),
            };
            let env = EnvRoots::new(evaluation, None, &[]);
            assert_eq!(
                assert_agrees(&env, std::slice::from_ref(&dll)),
                BTreeMap::new(),
                "{env:?}"
            );
        }
    }
}

/// How one of the inputs to [`EnvRoots::new`] is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Given {
    Absent,
    Absolute,
    Relative,
}

const GIVEN: [Given; 3] = [Given::Absent, Given::Absolute, Given::Relative];

/// `path` as `given`: relative, it is spelt from `/r`.
fn give(path: &str, given: Given) -> Option<PathBuf> {
    match given {
        Given::Absent => None,
        Given::Absolute => Some(PathBuf::from(path)),
        Given::Relative => Some(match path.strip_prefix("/r/") {
            Some(rest) => PathBuf::from(rest),
            None => PathBuf::from("."),
        }),
    }
}

/// Each root and folder an env is built from, the evaluation's and its own,
/// absent, absolute or relative, crossed with where the folder lies: with
/// any one relative nothing is cached, and with none the reference's DLLs
/// are. The DLLs are spelt both ways, as a root or folder of either kind
/// would spell them.
#[test]
fn a_relative_root_or_folder_caches_nothing() {
    let (mut relative, mut cached) = (0, 0);
    for folder in folder_positions(ROOT) {
        let absolute = dll_positions(ROOT, &folder);
        let mut dlls: Vec<PathBuf> = absolute.iter().map(PathBuf::from).collect();
        dlls.push(PathBuf::from(format!(
            "{ROOT}/packs/pkg/1.0/lib/net10.0/A.dll"
        )));
        let spelt_relative: Vec<PathBuf> = dlls
            .iter()
            .filter_map(|dll| Some(dll.strip_prefix("/r").ok()?.to_path_buf()))
            .collect();
        dlls.extend(spelt_relative);
        for eval_root in GIVEN {
            for eval_folder in GIVEN {
                for env_root in GIVEN {
                    for env_folder in GIVEN {
                        let evaluation = ImmutableRoots {
                            dotnet: give(ROOT, eval_root).into_iter().collect(),
                            nuget: give(&folder, eval_folder).into_iter().collect(),
                        };
                        let folders: Vec<PathBuf> = give(&folder, env_folder).into_iter().collect();
                        let root = give(ROOT, env_root);
                        let env = EnvRoots::new(evaluation, root.as_deref(), &folders);
                        let inputs = [eval_root, eval_folder, env_root, env_folder];
                        let installed = assert_agrees(&env, &dlls);
                        if inputs.contains(&Given::Relative) {
                            relative += 1;
                            assert_eq!(
                                installed,
                                BTreeMap::new(),
                                "cached though an input is relative: folder {folder}, \
                                 [evaluation's root, its folder, env's root, its folder] \
                                 {inputs:?}"
                            );
                            continue;
                        }
                        let rooted = [eval_root, env_root].contains(&Given::Absolute);
                        let foldered = [eval_folder, env_folder].contains(&Given::Absolute);
                        let folders = if foldered {
                            vec![folder.clone()]
                        } else {
                            vec![]
                        };
                        let absolute = dlls
                            .iter()
                            .filter(|dll| dll.is_absolute())
                            .map(|dll| dll.to_str().unwrap());
                        let expected = expected(absolute, rooted.then_some(ROOT), &folders);
                        assert_eq!(installed, expected, "folder {folder}, {inputs:?}");
                        cached += installed.len();
                    }
                }
            }
        }
    }
    // Every case with an input given relative, and enough with none.
    assert_eq!(relative, folder_positions(ROOT).len() * (81 - 16));
    assert!(cached > 200, "{cached} cached");
}
