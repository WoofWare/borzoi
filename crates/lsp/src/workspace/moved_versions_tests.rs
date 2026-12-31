//! What a cached evaluation serves once the path to an installed version leads
//! somewhere else.
//!
//! An evaluation trusts what it read inside an installed version. Here a folder on
//! the way to that version changes hands while the workspace holds the evaluation,
//! and in each later generation the workspace must give what a fresh one gives.
//!
//! The cells cross which folder changes hands ([`Folder`]), how ([`Move`]), whether
//! what then stands there is a finished install ([`Other`]), whether a link lies
//! below the version ([`Inside`]), how often the evaluation was served first, what
//! the client reports ([`Told`]), and whether the stamps are old enough to rely on.

use std::collections::{BTreeMap, HashSet};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{Observation, link_limit, read_stamped};
use tempfile::TempDir;

use super::{CheckedReads, ReadsBegan, Workspace, evaluate_project, nuget_committed_before};
use crate::observed::held_still::{hold_ancestors_still, hold_every_mount};
use crate::observed::host_fs;
use crate::sdk_discovery::SdkDiscoveryEnv;
use crate::semantic::ProjectId;
use crate::vfs::{Nanos, RACY_WINDOW, Vfs};

/// The folder that changes hands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Folder {
    /// `nuget/pkg/1.0.0`
    PackageVersion,
    /// `nuget/pkg`
    Package,
    /// `nuget`
    Packages,
    /// `dotnet/packs/Pack/1.0.0`
    PackVersion,
    /// `dotnet/packs/Pack`
    Pack,
    /// `dotnet/sdk/10.0.100`
    SdkVersion,
    /// `dotnet`
    DotnetRoot,
}

const FOLDERS: [Folder; 7] = [
    Folder::PackageVersion,
    Folder::Package,
    Folder::Packages,
    Folder::PackVersion,
    Folder::Pack,
    Folder::SdkVersion,
    Folder::DotnetRoot,
];

impl Folder {
    fn path(self) -> &'static str {
        match self {
            Folder::PackageVersion => "nuget/pkg/1.0.0",
            Folder::Package => "nuget/pkg",
            Folder::Packages => "nuget",
            Folder::PackVersion => "dotnet/packs/Pack/1.0.0",
            Folder::Pack => "dotnet/packs/Pack",
            Folder::SdkVersion => "dotnet/sdk/10.0.100",
            Folder::DotnetRoot => "dotnet",
        }
    }

    fn holds_packages(self) -> bool {
        matches!(
            self,
            Folder::PackageVersion | Folder::Package | Folder::Packages
        )
    }
}

/// How it changes hands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Move {
    /// The other folder is renamed into its place.
    Rename,
    /// A link to the other folder takes its place.
    Link,
    /// It was a link all along, and is led to the other folder.
    Relink,
    /// The folder itself is moved away, and a link to it left behind.
    LeaveLink,
    /// The folder itself is moved away, and led to through so many links that no
    /// more can be followed below it.
    LongWay,
}

const MOVES: [Move; 5] = [
    Move::Rename,
    Move::Link,
    Move::Relink,
    Move::LeaveLink,
    Move::LongWay,
];

/// What then stands there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Other {
    Finished,
    /// A package still being extracted, with no commit marker.
    Unfinished,
}

/// Where the imports lie in a version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Inside {
    Plain,
    /// In a folder that a link in the version leads to.
    BehindLink,
}

/// What the client reports of the move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Told {
    Nothing,
    /// An event that names some other file, a source.
    OtherFile,
    /// The same, of a kind that has every evaluation confirmed in full.
    Structural,
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    folder: Folder,
    how: Move,
    other: Other,
    inside: Inside,
    served_before: usize,
    told: Told,
    settled: bool,
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for folder in FOLDERS {
        for how in MOVES {
            for other in [Other::Finished, Other::Unfinished] {
                for inside in [Inside::Plain, Inside::BehindLink] {
                    // An install of .NET has no marker, and the same folder led to
                    // another way is as finished as it was.
                    let same = matches!(how, Move::LeaveLink | Move::LongWay);
                    if other == Other::Unfinished && (same || !folder.holds_packages()) {
                        continue;
                    }
                    for served_before in 1..=3 {
                        for told in [Told::Nothing, Told::OtherFile, Told::Structural] {
                            for settled in [true, false] {
                                // One that is asked for in every generation needs no
                                // more than a look.
                                if !settled && (served_before != 2 || told != Told::Nothing) {
                                    continue;
                                }
                                cells.push(Cell {
                                    folder,
                                    how,
                                    other,
                                    inside,
                                    served_before,
                                    told,
                                    settled,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    cells
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn defining(symbol: &str) -> String {
    format!(
        "<PropertyGroup><DefineConstants>$(DefineConstants);{symbol}</DefineConstants></PropertyGroup>"
    )
}

/// A file that defines `symbol`, and imports `extra.props` from beside it if that is
/// there.
fn props(symbol: &str) -> String {
    format!(
        "<Project>{}<Import Project=\"extra.props\" Condition=\"Exists('extra.props')\" /></Project>",
        defining(symbol)
    )
}

/// Lay a dotnet root and a package folder down below `root`, whose files define
/// symbols that end in `side`. Side `B` also has the `extra.props` that `A` lacks.
fn lay(root: &Path, side: &str, inside: Inside) {
    let sdk = root.join("dotnet/sdk/10.0.100/Sdks/Microsoft.NET.Sdk/Sdk");
    std::fs::create_dir_all(&sdk).unwrap();
    crate::sdk_host::hosted::install_sdk_of(&sdk);
    let package = root.join("nuget/pkg/1.0.0");
    let pack = root.join("dotnet/packs/Pack/1.0.0");
    write(&package.join(".nupkg.metadata"), "{}");
    let mut files = vec![(sdk, "Sdk.props", "SDK")];
    for (version, name, symbol) in [
        (package, "pkg.props", "PACKAGE"),
        (pack, "pack.props", "PACK"),
    ] {
        let build = version.join("build");
        if inside == Inside::BehindLink {
            std::fs::create_dir_all(version.join("real")).unwrap();
            symlink("real", &build).unwrap();
        }
        files.push((build, name, symbol));
    }
    for (dir, name, symbol) in files {
        write(&dir.join(name), &props(&format!("{symbol}_{side}")));
        if side == "B" {
            let extra = format!(
                "<Project>{}</Project>",
                defining(&format!("{symbol}_EXTRA"))
            );
            write(&dir.join("extra.props"), &extra);
        }
        if symbol == "SDK" {
            write(&dir.join("Sdk.targets"), "<Project />");
        }
    }
}

struct World {
    _tmp: Option<TempDir>,
    root: PathBuf,
    source: PathBuf,
    env: SdkDiscoveryEnv,
    at: i128,
    settled: bool,
}

impl World {
    /// A project that imports a file from its SDK, one from a pack and one from a
    /// package, each if it is there. Below `other` lies another install of all
    /// three.
    fn new(inside: Inside, settled: bool) -> World {
        let tmp = TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        World {
            _tmp: Some(tmp),
            ..World::at(root, inside, settled)
        }
    }

    /// [`Self::new`], in the directory `root`.
    fn at(root: PathBuf, inside: Inside, settled: bool) -> World {
        lay(&root, "A", inside);
        lay(&root.join("other"), "B", inside);
        write(
            &root.join("home/.nuget/NuGet/NuGet.Config"),
            "<configuration />",
        );
        let import = |path: &str| {
            let path = root.join(path);
            let path = path.display();
            format!("<Import Project=\"{path}\" Condition=\"Exists('{path}')\" />")
        };
        write(
            &root.join("repo/App/App.fsproj"),
            &format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">{}{}\
                 <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup></Project>",
                import("nuget/pkg/1.0.0/build/pkg.props"),
                import("dotnet/packs/Pack/1.0.0/build/pack.props"),
            ),
        );
        let source = root.join("repo/App/A.fs");
        write(&source, "module A\n");
        let env = crate::sdk_host::hosted::checked(SdkDiscoveryEnv {
            dotnet_root: Some(root.join("dotnet")),
            nuget_packages_dir: Some(root.join("nuget")),
            home_dir: Some(root.join("home")),
            ..SdkDiscoveryEnv::default()
        });
        World {
            _tmp: None,
            root,
            source,
            env,
            at: 0,
            settled,
        }
    }

    fn workspace(&self) -> Workspace {
        Workspace::with_env(self.env.clone()).with_ownership_ceiling(&self.root)
    }

    /// Give the workspace one generation: the symbols that it parses the source
    /// under, and how many evaluations it ran.
    fn serve(&mut self, ws: &mut Workspace) -> (HashSet<String>, u64) {
        self.at += 1;
        let now = if self.settled {
            Nanos(i128::MAX / 2 + self.at)
        } else {
            Nanos::of(std::time::SystemTime::now())
        };
        ws.begin_generation(now);
        let symbols = ws.symbols_for(&self.source);
        (symbols, ws.end_generation().evaluations.evaluated)
    }

    /// Assert that `ws` gives what a fresh workspace gives, and return that; and that
    /// everything the evaluation it serves read, what it trusts included, would be
    /// answered alike now.
    fn assert_fresh(&mut self, ws: &mut Workspace, what: &str) -> (HashSet<String>, u64) {
        let (served, evaluated) = self.serve(ws);
        let mut fresh = self.workspace();
        let (wanted, _) = self.serve(&mut fresh);
        assert_eq!(sorted(&served), sorted(&wanted), "{what}");
        for cached in ws.projects.values() {
            for read in cached.reads.reads().reads().reads() {
                // Which SDK hostfxr picks is no look at a path.
                let looked = !matches!(read.observation, Observation::Hostfxr { .. });
                assert!(!looked || read.still_holds(), "{what}: stale: {read:?}");
            }
        }
        (served, evaluated)
    }

    fn tell(&self, ws: &mut Workspace, told: Told) {
        if told == Told::Nothing {
            return;
        }
        let event = ws.watch_event(&Vfs::default());
        ws.hint(&event, [self.source.as_path()]);
        if told == Told::Structural {
            ws.note_structural_event();
        }
    }

    /// Have `folder` led to by a link from the start.
    fn link(&self, folder: Folder) {
        let at = self.root.join(folder.path());
        let real = self.away("first", folder);
        std::fs::rename(&at, &real).unwrap();
        symlink(&real, &at).unwrap();
    }

    /// Where `folder` goes below `to`. A build takes an SDK's version from the name
    /// of its real directory, so each keeps its name.
    fn away(&self, to: &str, folder: Folder) -> PathBuf {
        let away = self.root.join(to).join(folder.path());
        std::fs::create_dir_all(away.parent().unwrap()).unwrap();
        away
    }

    fn change(&self, folder: Folder, how: Move) {
        let at = self.root.join(folder.path());
        let other = self.root.join("other").join(folder.path());
        let away = self.away("away", folder);
        match how {
            Move::Relink => std::fs::remove_file(&at).unwrap(),
            _ => std::fs::rename(&at, &away).unwrap(),
        }
        match how {
            Move::Rename => std::fs::rename(&other, &at).unwrap(),
            Move::Link | Move::Relink => symlink(&other, &at).unwrap(),
            Move::LeaveLink => symlink(&away, &at).unwrap(),
            Move::LongWay => {
                let mut to = away;
                for i in 1..LINKS {
                    let next = self.root.join(format!("way{i}"));
                    symlink(&to, &next).unwrap();
                    to = next;
                }
                symlink(&to, &at).unwrap();
            }
        }
    }
}

/// How many links a test's path may lead through. The kernel's own limit can't be
/// used: near it, not every look answers alike ([`link_limit`]).
const LINKS: usize = 8;

fn sorted(symbols: &HashSet<String>) -> Vec<&str> {
    let mut symbols: Vec<&str> = symbols.iter().map(String::as_str).collect();
    symbols.sort_unstable();
    symbols
}

const THREADS: usize = 8;

/// What `run` returns, or what it panicked with.
fn caught<T>(run: impl FnOnce() -> T + std::panic::UnwindSafe) -> Result<T, String> {
    std::panic::catch_unwind(run).map_err(|error| {
        let text = error.downcast_ref::<&str>().map(|text| (*text).to_string());
        let text = text.or_else(|| error.downcast_ref::<String>().cloned());
        text.unwrap_or_default()
    })
}

#[test]
fn a_moved_version_is_read_again() {
    let cells = cells();
    // On several threads, as most of a cell is waiting for the file system.
    let ran: Vec<(Cell, Result<Ran, String>)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|first| {
                let cells = cells.iter().skip(first).step_by(THREADS);
                scope.spawn(move || {
                    let _quiet = borzoi_oracle_harness::panic_silence::silence_panics_here();
                    let ran = cells.map(|cell| (*cell, caught(|| run(*cell))));
                    ran.collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    let mut wrong = Vec::new();
    let mut moved: BTreeMap<(Folder, Move), usize> = BTreeMap::new();
    for (cell, result) in ran {
        match result {
            Ok(ran) => {
                *moved.entry((cell.folder, cell.how)).or_default() += usize::from(ran.changed);
                let expected = cell.settled && cell.served_before > 1;
                if ran.trusted != expected {
                    wrong.push(format!(
                        "{cell:?}: trusted before the move: {}",
                        ran.trusted
                    ));
                }
            }
            Err(why) => wrong.push(format!("{cell:?}: {why}")),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cells are wrong:\n{}",
        wrong.len(),
        cells.len(),
        wrong.join("\n")
    );
    for ((folder, how), moved) in moved {
        // The same folder by another way gives the same answer, unless no file is
        // found by it.
        let changes = match how {
            Move::Rename | Move::Link | Move::Relink => true,
            Move::LeaveLink | Move::LongWay => continue,
        };
        assert_eq!(moved > 0, changes, "{folder:?} {how:?}");
    }
}

/// What a run of one cell shows.
struct Ran {
    /// Whether the move changed the answer.
    changed: bool,
    /// Whether the server trusted a version that the move gives another way to, by the old way
    /// and with nothing asked again, right before the move.
    trusted: bool,
}

fn run(cell: Cell) -> Ran {
    let mut world = World::new(cell.inside, cell.settled);
    // Nothing above it moves, whatever the other threads make there. So the server comes to
    // trust the versions.
    let _still = cell.settled.then(|| hold_ancestors_still(&world.root));
    let _limit = link_limit::limit_links_below(&world.root, LINKS);
    if cell.how == Move::Relink {
        world.link(cell.folder);
    }
    let marker = world.root.join("other/nuget/pkg/1.0.0/.nupkg.metadata");
    if cell.other == Other::Unfinished {
        std::fs::remove_file(&marker).unwrap();
    }
    let mut ws = world.workspace();
    let mut before = HashSet::new();
    let mut asked_again = true;
    for _ in 0..cell.served_before {
        let asked = ws.checker.asked_again();
        before = world.assert_fresh(&mut ws, "before the move").0;
        asked_again = ws.checker.asked_again() != asked;
    }
    let folder = world.root.join(cell.folder.path());
    let versions = ws
        .projects
        .values()
        .flat_map(|cached| cached.reads.versions());
    let moved = versions
        .filter(|version| version.starts_with(&folder))
        .count();
    assert!(before.contains("PACKAGE_A") && before.contains("PACK_A") && before.contains("SDK_A"));
    world.change(cell.folder, cell.how);
    world.tell(&mut ws, cell.told);
    let (after, _) = world.assert_fresh(&mut ws, "after the move");
    if cell.other == Other::Unfinished {
        // The rest of the extraction, in place.
        let build = world.root.join("nuget/pkg/1.0.0/build/pkg.props");
        write(&build, &props("PACKAGE_REST"));
        let (rest, _) = world.assert_fresh(&mut ws, "after the rest is extracted");
        assert!(rest.contains("PACKAGE_REST"));
    }
    world.assert_fresh(&mut ws, "a generation later");
    Ran {
        changed: before != after,
        // The generation that evaluates doesn't trust anything yet.
        trusted: moved > 0 && !asked_again && cell.served_before > 1,
    }
}

/// A folder on the way to a version changes hands while a project is evaluated, once its
/// files have been read and before anything says what to trust of them (#1819). It's seen
/// though another project, asked for just before, had the server look at that folder, and
/// not at the version.
#[test]
fn a_version_moved_during_an_evaluation_is_read_again() {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    // Other tests make folders beside this one. That alone would have it all read again.
    let _still = hold_ancestors_still(&root);
    let mut cases = Vec::new();
    for folder in FOLDERS {
        for how in [Move::Rename, Move::Link, Move::Relink] {
            for looked_before in [false, true] {
                // A version that the other project doesn't use.
                let unused = match folder {
                    Folder::Packages => Some("nuget/two/1.0.0/build"),
                    Folder::DotnetRoot => Some("dotnet/packs/Two/1.0.0/build"),
                    _ => None,
                };
                for build in [None].into_iter().chain(unused.map(Some)) {
                    let root = root.join(cases.len().to_string());
                    let world = World::at(root, Inside::Plain, true);
                    let mut project = world.root.join("repo/App/App.fsproj");
                    if let Some(build) = build {
                        let other = world.root.join("other").join(build);
                        write(&other.join("extra.props"), "<Project />");
                        let build = world.root.join(build);
                        for build in [&build, &other] {
                            write(&build.join("two.props"), "<Project />");
                            let version = build.parent().unwrap();
                            write(&version.join(".nupkg.metadata"), "{}");
                        }
                        let asks = ["two", "extra"].map(|name| {
                            let file = build.join(name);
                            let when =
                                format!(" Condition=\"Exists('{}.props')\">", file.display());
                            defining(name).replacen('>', &when, 1)
                        });
                        project = world.root.join("repo/Asking/Asking.fsproj");
                        write(&project, &format!("<Project>{}</Project>", asks.concat()));
                    }
                    if how == Move::Relink {
                        world.link(folder);
                    }
                    cases.push((folder, how, looked_before, project, world));
                }
            }
        }
    }
    // So that nothing is too recent to rely on but the move.
    std::thread::sleep(RACY_WINDOW + std::time::Duration::from_millis(200));
    for (folder, how, looked_before, project, world) in cases {
        let case = format!("{folder:?} {how:?} {looked_before} {}", project.display());
        let mut ws = world.workspace();
        ws.begin_generation(Nanos::of(std::time::SystemTime::now()));
        if looked_before {
            ws.symbols_for(&world.source);
        }
        let project = ProjectId::new(&project);
        let began = ReadsBegan::now(&ws.checker);
        let evaluation = evaluate_project(
            project.as_path(),
            &ws.env,
            &ws.extra_build_properties,
            &ws.evaluated,
            &ws.documents,
            began,
        );
        world.change(folder, how);
        let checks = evaluation.checks_and_exempt(&ws.checker, |version| {
            nuget_committed_before(&ws.checker, version, began.time())
        });
        let mut reads = CheckedReads::new(evaluation.reads, &ws.checker, checks);
        ws.end_generation();
        for later in 0..2 {
            ws.begin_generation(Nanos(i128::MAX / 2 + later));
            let stale = reads.reads().reads().first_stale().cloned();
            let held = reads.confirm(&ws.checker, false);
            assert!(!held, "{case}: held, with {stale:?} stale");
            ws.end_generation();
        }
    }
}

/// Changes beside a version, or in its directory but not to what was read there, leave
/// its path leading where it did, and nothing is evaluated again.
#[test]
fn a_change_beside_a_version_costs_no_evaluation() {
    for inside in [Inside::Plain, Inside::BehindLink] {
        for beside in [
            "nuget/pkg/2.0.0/build/pkg.props",
            "nuget/other/1.0.0/build/other.props",
            "dotnet/packs/Pack/2.0.0/build/pack.props",
        ] {
            let mut world = World::new(inside, true);
            let mut ws = world.workspace();
            for _ in 0..3 {
                world.serve(&mut ws);
            }
            write(&world.root.join(beside), "<Project />");
            for _ in 0..2 {
                let (_, evaluated) = world.assert_fresh(&mut ws, "after the change");
                assert_eq!(evaluated, 0, "{beside} {inside:?}");
            }
        }
    }
}

/// A file of an installed version is rewritten where the mount's stamps may not show
/// it: any event has the evaluation look again, whether the version was always there
/// or was moved there. On a mount whose stamps show every change, no event does, but
/// a structural one.
#[test]
fn an_event_has_a_version_on_an_unknown_mount_read_again() {
    for known in [true, false] {
        let _mounts = hold_every_mount(known);
        for moved in [None, Some(Move::Rename), Some(Move::Link)] {
            for told in [Told::Nothing, Told::OtherFile, Told::Structural] {
                for (file, folder) in [
                    ("nuget/pkg/1.0.0/build/pkg.props", Folder::Packages),
                    (
                        "dotnet/packs/Pack/1.0.0/build/pack.props",
                        Folder::DotnetRoot,
                    ),
                ] {
                    let mut world = World::new(Inside::Plain, true);
                    let _still = hold_ancestors_still(&world.root);
                    let mut ws = world.workspace();
                    for _ in 0..3 {
                        world.serve(&mut ws);
                    }
                    if let Some(how) = moved {
                        world.change(folder, how);
                        // One reads it, and the next finds that nothing moved meanwhile.
                        world.serve(&mut ws);
                        world.serve(&mut ws);
                    }
                    world.tell(&mut ws, Told::OtherFile);
                    world.assert_fresh(&mut ws, "before the rewrite");
                    write(&world.root.join(file), &props("REWRITTEN"));
                    world.tell(&mut ws, told);
                    let seen = world.serve(&mut ws).0.contains("REWRITTEN");
                    // What an evaluation imports through a link, it reads by its real
                    // path. A package's lies under no package folder then, and is
                    // trusted no more than any other file.
                    let linked = moved == Some(Move::Link) && folder.holds_packages();
                    let trusted = !linked;
                    let expected = match told {
                        Told::Nothing => !trusted,
                        Told::OtherFile => !trusted || !known,
                        Told::Structural => true,
                    };
                    assert_eq!(
                        seen, expected,
                        "{file}, known {known}, moved {moved:?}, told {told:?}"
                    );
                }
            }
        }
    }
}

/// Trusting a version costs a generation one look at the disk, however much was read there.
/// So a project with a hundred more packages has a hundred more looks, and no more opens.
#[test]
fn a_trusted_package_costs_one_look() {
    let steady = |packages: usize| {
        let mut world = World::new(Inside::Plain, true);
        let imports: String = (0..packages)
            .map(|i| {
                let build = format!("nuget/more{i}/1.0.0/build");
                let build = world.root.join(build);
                write(&build.join("more.props"), &props(&format!("MORE{i}")));
                write(&build.with_file_name(".nupkg.metadata"), "{}");
                format!(
                    "<Import Project=\"{}\" />",
                    build.join("more.props").display()
                )
            })
            .collect();
        let project = world.root.join("repo/App/App.fsproj");
        let text = host_fs::read_to_string(&project).unwrap();
        write(
            &project,
            &text.replace("<ItemGroup>", &format!("{imports}<ItemGroup>")),
        );
        let _still = hold_ancestors_still(&world.root);
        let mut ws = world.workspace();
        for _ in 0..4 {
            world.serve(&mut ws);
        }
        world.at += 1;
        ws.begin_generation(Nanos(i128::MAX / 2 + world.at));
        ws.symbols_for(&world.source);
        let counts = ws.end_generation().evaluations;
        assert_eq!(counts.evaluated, 0);
        counts.validation
    };
    let (few, many) = (steady(10), steady(110));
    assert_eq!(many.stats - few.stats, 100, "{few:?}, {many:?}");
    assert_eq!((many.opens, many.listings), (few.opens, few.listings));
    assert_eq!(many.canonicalizations, few.canonicalizations);
}

/// A package gives way to one that is still being extracted, whose files so far are the same. It
/// isn't trusted until it's finished, and so its last files are seen.
#[test]
fn a_package_still_being_extracted_is_not_trusted() {
    let mut world = World::new(Inside::Plain, true);
    let _still = hold_ancestors_still(&world.root);
    let mut ws = world.workspace();
    for _ in 0..3 {
        world.serve(&mut ws);
    }
    let version = world.root.join("nuget/pkg/1.0.0");
    let file = version.join("build/pkg.props");
    let text = host_fs::read_to_string(&file).unwrap();
    std::fs::rename(&version, world.root.join("old")).unwrap();
    write(&file, &text);
    for _ in 0..4 {
        world.assert_fresh(&mut ws, "while it's extracted");
    }
    write(&file, &props("FINISHED"));
    write(&version.join(".nupkg.metadata"), "{}");
    let (symbols, _) = world.assert_fresh(&mut ws, "once it's finished");
    assert!(symbols.contains("FINISHED"));
}

/// After an event, an env asks each DLL of its packs and packages once, whether or not the way
/// to them was trusted, and one that lies in a package inside a pack no more than another. It
/// reads the files only on mounts that aren't known.
#[test]
fn an_event_has_an_env_ask_each_installed_dll_once() {
    let cost = |known: bool, trusted: bool, dlls: usize| {
        let _mounts = hold_every_mount(known);
        let tmp = TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let _still = hold_ancestors_still(&root);
        let (dotnet, folder) = (
            root.join("dotnet"),
            root.join("dotnet/packs/Ref/1.0.0/nuget"),
        );
        let package = folder.join("pkg/1.0.0");
        write(&package.join(".nupkg.metadata"), "{}");
        let mut ws = Workspace::default();
        let mut at = i128::MAX / 2;
        let mut begin = |ws: &mut Workspace| {
            at += 1;
            ws.begin_generation(Nanos(at));
        };
        begin(&mut ws);
        let reads = ws.reads_begin();
        for i in 0..dlls {
            for dir in [folder.with_file_name("ref"), package.join("lib")] {
                let dll = dir.join(format!("{i}.dll"));
                write(&dll, "dll");
                read_stamped(reads.observer(), &dll).unwrap();
            }
        }
        let (reads, _) = reads.finish();
        let project = ProjectId::new(&root.join("App/App.fsproj"));
        let checks = ws.env_checks(&project, Some(&dotnet), &[folder], &reads);
        assert_eq!(checks.exempt_paths().count(), 2 * dlls);
        ws.end_generation();
        if trusted {
            for _ in 0..3 {
                begin(&mut ws);
                assert!(ws.confirm_env(&checks, false));
                ws.end_generation();
            }
        }
        ws.hint(
            &ws.watch_event(&Vfs::default()),
            [root.join("App/A.fs").as_path()],
        );
        begin(&mut ws);
        assert!(ws.confirm_env(&checks, true));
        let cost = ws.end_generation().envs;
        (cost.stats, cost.opens)
    };
    borzoi_msbuild::test_support::with_racy_window(std::time::Duration::ZERO, || {
        for known in [true, false] {
            for trusted in [true, false] {
                let (few, many) = (cost(known, trusted, 1), cost(known, trusted, 11));
                let more = (many.0 - few.0, many.1 - few.1);
                let read = if known { 0 } else { 20 };
                assert_eq!(more, (20, read), "known {known}, trusted {trusted}");
            }
        }
    });
}

/// The version gives way to one with the same answers, whose file lies behind a link. Then
/// that one is moved away, and led to by a way on which its directory can be reached and the
/// file can't: there are too many links for both, or the link led out of the version.
#[test]
fn a_version_replaced_by_one_with_a_link_inside_is_read_again_when_it_moves() {
    for (target, how) in [("real", Move::LongWay), ("../../shared", Move::LeaveLink)] {
        for linked_from_the_start in [true, false] {
            let mut world = World::new(Inside::Plain, true);
            let _still = hold_ancestors_still(&world.root);
            let _limit = link_limit::limit_links_below(&world.root, LINKS);
            let version = world.root.join("nuget/pkg/1.0.0");
            let file = version.join("build/pkg.props");
            let there = format!(" Condition=\"Exists('{}')\">", file.display());
            let there = defining("THERE").replacen('>', &there, 1);
            write(
                &world.root.join("repo/App/App.fsproj"),
                &format!(
                    "<Project Sdk=\"Microsoft.NET.Sdk\">{there}\
                     <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup></Project>"
                ),
            );
            let new = world.root.join("new/1.0.0");
            write(&new.join(".nupkg.metadata"), "{}");
            write(&new.join("real/pkg.props"), "<Project />");
            write(&world.root.join("nuget/shared/pkg.props"), "<Project />");
            symlink(target, new.join("build")).unwrap();
            let old = world.root.join("old");
            let replace = || {
                std::fs::rename(&version, &old).unwrap();
                std::fs::rename(&new, &version).unwrap();
            };
            let serve = |world: &mut World, ws: &mut Workspace, expected: bool| {
                (0..3)
                    .map(|_| {
                        let (symbols, evaluated) = world.assert_fresh(ws, target);
                        assert_eq!(symbols.contains("THERE"), expected, "{target}");
                        evaluated
                    })
                    .sum::<u64>()
            };
            if linked_from_the_start {
                replace();
            }
            let mut ws = world.workspace();
            serve(&mut world, &mut ws, true);
            if !linked_from_the_start {
                replace();
                let evaluated = serve(&mut world, &mut ws, true);
                assert_eq!(evaluated, 0, "precondition: the answers are the same");
            }
            world.change(Folder::Package, how);
            serve(&mut world, &mut ws, false);
        }
    }
}
