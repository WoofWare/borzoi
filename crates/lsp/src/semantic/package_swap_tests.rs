//! Whether an env outlives the package directories it was read from, where
//! another directory stands at a package's path for part of the time.
//!
//! A project's packages are laid down twice, as A, which NuGet committed, and
//! B, whose DLLs are other assemblies. A cell swaps the two at some of the
//! points of an env's life: before its references are resolved, between that
//! and its DLLs' reads, before each read, after the last and before the
//! checks made of them ([`build_points`]), and before each of the next two
//! generations. The cells cross every set of such points up to a size with
//! what is swapped and how ([`Op`]), whether B has a commit marker, and how
//! the DLLs are found ([`Kind`]). No watch event is delivered.
//!
//! In each later generation, all that is served must be what a fresh server
//! serves ([`twin`]): the DLLs the env holds, in order, each by its path and the
//! assembly it was; the DLLs that could not be read, in order; whether the env is
//! marked incomplete, and its [`ReferenceShortfall`]; and the readers that recorded
//! nothing, though no cell runs one ([`Contents`]). What the build itself serves is
//! held to less: a read answers what stands on disk when it is made, so it must be
//! what comes of the DLLs the build read, each as it stood at its path then.
//!
//! Each cell is run with no assembly cache; with one that a server which saw A
//! alone has filled; and with one filled from B ([`Warm`]). What is served in each
//! generation, the build's own included, is the same in all three ([`AllServed`]).
//! Not every cell takes a package's DLL from its cache: how many are taken is held
//! to a floor over all the cells of a swap together. Every DLL of the fixture has
//! one size and one modification time, so only its device, inode and change time
//! tell an entry's file from another. And whichever it is, a build records of each
//! DLL it reads the read of what stood at its path, stamp and digest, and gives the
//! env of those files.
//!
//! Beside a swap, a cell can finish the extraction of a version in place, or
//! lead the same directory's path by a way so long that the kernel finds no DLL
//! by it: none at all, so that one DLL there speaks for the rest. How many links
//! are too many is the kernel's to say on macOS, and the test's own on Linux,
//! where no path near the kernel's limit resolves every time ([`Means`]). A
//! finish is made at one point only. On macOS, so are a way too long by its
//! length, which Linux has not, and one too long by the test's own limit: their
//! cells share the names of those too long by the kernel's, and must be served
//! alike in each generation, so the manifests are the ones Linux runs.
//! These cells, and those of a framework package whose list of DLLs alone changes,
//! are the ones [`vouching_cells`] names, and are crossed with no more than it says.
//!
//! The manifests hold each cell served wrongly, by its name, with what was served
//! and what a fresh server served in each generation where the two differ; and how
//! many names of cells there are of each kind and op, so a change in that is seen;
//! those too long by length are not counted apart. Which kinds and ops have cells
//! served wrongly is a table ([`MAY_BE_WRONG`]): a wrong answer of any other kind
//! and op fails, whatever the manifests say. The defects are #1800 and #1951, and
//! each has a test of its own that names cells served wrongly, and controls served
//! rightly.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use borzoi_msbuild::observed::{Observation, link_limit};
use borzoi_oracle_harness::manifest::{self, Manifest};
use borzoi_sema::AssemblyEnv;
use tempfile::TempDir;

use super::build_points::{self, BuildPoint};
use super::{CachedAssemblyEnv, EnvReads, ReferenceShortfall, SemanticState};
use crate::assembly_cache::AssemblyCache;
use crate::sdk_discovery::SdkDiscoveryEnv;
use crate::vfs::Nanos;
use crate::workspace::Workspace;

const TFM: &str = "net10.0";

/// The framework's only DLL, where there's one, under the dotnet root.
const PACK_DLL: &str = "packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0/Fwk.dll";

/// Which references the project has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// Two packages of two DLLs each, named by the assets file.
    Packages,
    /// A framework package, whose DLLs the resolution lists.
    Framework,
    /// A framework package the assets file names as a package too, so that each
    /// of its DLLs is listed twice. The build reads it once. Both sides hold
    /// DLLs of the same names.
    Twice,
    /// A framework package whose B holds A's DLLs, the very files by hard link,
    /// and one more: nothing but the list of them tells the sides apart.
    Listed,
}

/// What changes hands at a swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Level {
    Version,
    Id,
    Folder,
}

/// How.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Op {
    /// The directory itself is moved away and the other moved in.
    Rename(Level),
    /// The directory is a link, led to the other.
    Relink(Level),
    /// The package folder is spelt `link/../nuget`, and `link` led elsewhere.
    /// By name it is a third directory, which holds a committed copy of A.
    DotDot,
    /// No directory changes: the DLLs of the version are rewritten in place
    /// with the other's bytes. Their stamps are always racy (their
    /// modification time is ahead), so none speaks for a DLL's bytes.
    RewriteRacy,
    /// No directory changes: A is a version whose extraction has yet to write
    /// its last DLL and its commit marker, and a swap writes them, in place.
    Finish(Place),
    /// Both sides are one directory. A link above it leads there at first by a
    /// short way, and then by so long a one that the kernel still resolves all
    /// that is below it but the DLLs, and none of those.
    Longer(Above),
}

impl Means {
    /// The most links in one path, where that is not the kernel's to say.
    fn limit(self) -> Option<usize> {
        let own = match self {
            Means::Links => cfg!(target_os = "linux"),
            Means::OwnLimit => true,
            Means::Length => false,
        };
        own.then_some(OWN_LIMIT)
    }
}

/// The most links one path leads through where the limit is the test's own:
/// under half the kernel's, so that what is within it always resolves.
const OWN_LIMIT: usize = 16;

/// [`std::fs::read`], under the test's own limit where there is one.
fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    link_limit::check(path)?;
    crate::observed::host_fs::read(path)
}

/// Where the package folder is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Place {
    /// Beside the dotnet root.
    Beside,
    /// Inside an SDK of the dotnet root's, whose contents are trusted with no
    /// marker.
    InSdk,
    /// Inside a version of one of the dotnet root's packs, whose contents are too.
    InPack,
    /// Inside that SDK, and spelt through a link to it from beside the root.
    LinkedInSdk,
    /// Inside that pack's version, and spelt so.
    LinkedInPack,
    /// Inside a committed package version of another package folder of the
    /// project's, whether the project names that one first or last.
    InPackage { outer_first: bool },
    /// The dotnet root's `packs`, whose layout is a package folder's with a name
    /// more.
    InPacks,
}

/// What a longer way leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Above {
    PackageFolder,
    DotnetRoot,
}

/// What makes a way too long for a DLL's path ([`Op::Longer`]). Which there are
/// is the kernel's, so it is no part of a cell's name: a cell is served alike,
/// whatever the means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Means {
    /// More links than the kernel follows in one path, with those the DLLs are
    /// behind. On Linux the limit is the test's own, below the kernel's: no path
    /// near that one resolves every time ([`link_limit`]).
    Links,
    /// The same with the test's own limit, where [`Means::Links`] is the
    /// kernel's: so that what the two refuse is held to be the same.
    OwnLimit,
    /// A link's target and what follows it longer together than a path may be:
    /// macOS alone holds them to one limit.
    Length,
}

const OPS: [Op; 8] = [
    Op::Rename(Level::Version),
    Op::Rename(Level::Id),
    Op::Rename(Level::Folder),
    Op::Relink(Level::Version),
    Op::Relink(Level::Id),
    Op::Relink(Level::Folder),
    Op::DotDot,
    Op::RewriteRacy,
];

/// When a swap is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Point {
    BeforeResolution,
    Resolved,
    /// Before the directory of the version at this index is opened.
    BeforeLook(usize),
    BeforeRead(usize),
    ContentsRead,
    /// Before that directory is opened again.
    BeforeLookAgain(usize),
    /// When a version's directory is open and nothing of it read, for the
    /// time this many before it. Not one of [`Kind::points`].
    Opened(usize),
    /// Before the second, or the third, generation.
    BeforeGeneration(usize),
}

impl Op {
    /// Whether the package folder's spelling has a `..`, so that a version's
    /// directory is never opened, and no DLL's contents are trusted.
    fn has_dotdot(self) -> bool {
        self == Op::DotDot
    }
}

impl Kind {
    /// The places of the packages' DLLs in the list that a build reads, as the
    /// compiler's order has them, and the place of the pack's, if there's one.
    fn reads(self) -> (Vec<usize>, Option<usize>) {
        let pack = PathBuf::from(format!("/{PACK_DLL}"));
        let (packages, packs): (&[&str], _) = match self {
            Kind::Packages => (&["bar0", "bar1", "foo0", "foo1"], Some(pack.clone())),
            Kind::Framework | Kind::Twice | Kind::Listed => (&["R0", "R1"], None),
        };
        let mut dlls: Vec<PathBuf> = packages
            .iter()
            .map(|name| PathBuf::from(format!("/folder/{name}.dll")))
            .chain(packs)
            .collect();
        let observer = crate::observed::Unobserved::Harness.msbuild_observer();
        let doubt = crate::compiler_order::sort(&mut dlls, &Default::default(), &observer);
        assert_eq!(doubt, None, "precondition: {dlls:?}");
        let (pack, packages) = (0..dlls.len()).partition(|&place| dlls[place] == pack);
        let pack: Vec<usize> = pack;
        (packages, pack.first().copied())
    }

    /// The place of the DLL that B lists alone ([`Kind::Listed`]): after the rest.
    fn listed_alone(self) -> usize {
        self.reads().0.len()
    }

    /// The versions whose directory's opening is a point. A framework package's
    /// is not: a swap there is one between the listing of its DLLs and their
    /// reads, which [`Point::Resolved`] is.
    fn versions(self, op: Op) -> usize {
        match self {
            _ if op.has_dotdot() => 0,
            Kind::Packages => 2,
            Kind::Framework | Kind::Listed => 0,
            Kind::Twice => 1,
        }
    }

    /// The points a swap of `op` can be made at.
    fn points(self, op: Op) -> Vec<Point> {
        let (mut reads, pack) = self.reads();
        match (self, op) {
            (Kind::Listed, _) => reads.push(self.listed_alone()),
            // The pack's is what a longer way to it is to.
            (_, Op::Longer(Above::DotnetRoot)) => reads.extend(pack),
            _ => {}
        }
        reads.sort_unstable();
        let mut points = vec![Point::BeforeResolution, Point::Resolved];
        points.extend((0..self.versions(op)).map(Point::BeforeLook));
        points.extend(reads.into_iter().map(Point::BeforeRead));
        points.push(Point::ContentsRead);
        points.extend((0..self.versions(op)).map(Point::BeforeLookAgain));
        points.extend([Point::BeforeGeneration(2), Point::BeforeGeneration(3)]);
        points
    }
}

#[derive(Clone, Debug)]
pub(super) struct Cell {
    pub(super) kind: Kind,
    op: Op,
    /// Whether B has a commit marker.
    b_committed: bool,
    means: Means,
    swaps: Vec<Point>,
}

impl Cell {
    fn kind_and_op(&self) -> String {
        let kind = match self.kind {
            Kind::Packages => "packages",
            Kind::Framework => "framework",
            Kind::Twice => "twice",
            Kind::Listed => "listed",
        };
        format!("{kind} {}", self.op)
    }

    /// The points its build and its later generations reach.
    fn points(&self) -> Vec<Point> {
        let mut points = self.kind.points(self.op);
        if self.kind == Kind::Listed && !self.swaps.contains(&Point::BeforeResolution) {
            // A's list, which is one shorter.
            points.retain(|point| *point != Point::BeforeRead(self.kind.listed_alone()));
        }
        points
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Point::BeforeResolution => write!(f, "before-resolution"),
            Point::Resolved => write!(f, "resolved"),
            Point::BeforeLook(i) => write!(f, "look-{i}"),
            Point::Opened(i) => write!(f, "opened-{i}"),
            Point::BeforeLookAgain(i) => write!(f, "look-again-{i}"),
            Point::BeforeRead(i) => write!(f, "read-{i}"),
            Point::ContentsRead => write!(f, "contents-read"),
            Point::BeforeGeneration(n) => write!(f, "generation-{n}"),
        }
    }
}

impl std::fmt::Display for Op {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let level = |level: &Level| match level {
            Level::Version => "version",
            Level::Id => "id",
            Level::Folder => "folder",
        };
        match self {
            Op::Rename(at) => write!(f, "rename-{}", level(at)),
            Op::Relink(at) => write!(f, "relink-{}", level(at)),
            Op::DotDot => write!(f, "link-dotdot"),
            Op::RewriteRacy => write!(f, "rewrite-racy"),
            Op::Finish(Place::Beside) => write!(f, "finish"),
            Op::Finish(Place::InSdk) => write!(f, "finish-in-sdk"),
            Op::Finish(Place::InPack) => write!(f, "finish-in-pack"),
            Op::Finish(Place::LinkedInSdk) => write!(f, "finish-linked-in-sdk"),
            Op::Finish(Place::LinkedInPack) => write!(f, "finish-linked-in-pack"),
            Op::Finish(Place::InPackage { outer_first }) => {
                let first = if *outer_first { "outer" } else { "inner" };
                write!(f, "finish-in-package-{first}-first")
            }
            Op::Finish(Place::InPacks) => write!(f, "finish-in-packs"),
            Op::Longer(Above::PackageFolder) => write!(f, "longer-to-folder"),
            Op::Longer(Above::DotnetRoot) => write!(f, "longer-to-dotnet"),
        }
    }
}

impl std::fmt::Display for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let marked = if self.b_committed { "marked" } else { "bare" };
        write!(f, "{} b-{marked}", self.kind_and_op())?;
        for (i, point) in self.swaps.iter().enumerate() {
            write!(f, "{}{point}", if i == 0 { " " } else { "," })?;
        }
        Ok(())
    }
}

/// Every set of at most `most` of `points`, in order.
fn schedules(points: &[Point], most: usize) -> Vec<Vec<Point>> {
    let mut all = vec![Vec::new()];
    for &point in points {
        let longer: Vec<Vec<Point>> = all
            .iter()
            .filter(|schedule| schedule.len() < most)
            .map(|schedule| {
                let mut schedule = schedule.clone();
                schedule.push(point);
                schedule
            })
            .collect();
        all.extend(longer);
    }
    all
}

pub(super) fn cells(most: usize) -> Vec<Cell> {
    let mut cells = Vec::new();
    for kind in [Kind::Packages, Kind::Framework, Kind::Twice] {
        for op in OPS {
            let schedules = schedules(&kind.points(op), most);
            for b_committed in [true, false] {
                if op == Op::RewriteRacy && !b_committed {
                    // The version's marker is A's throughout.
                    continue;
                }
                cells.extend(schedules.iter().map(|swaps| Cell {
                    kind,
                    op,
                    b_committed,
                    means: Means::Links,
                    swaps: swaps.clone(),
                }));
            }
        }
    }
    cells.extend(vouching_cells(most));
    cells
}

/// The cells of which directory vouches for a read: of a package folder where
/// another layout is, of one whose list of DLLs alone changes, and of one
/// reached by a longer way.
fn vouching_cells(most: usize) -> Vec<Cell> {
    let mut cells = Vec::new();
    let mut add = |kind: Kind, op: Op, b_committed: bool, means: Means, most: usize| {
        let schedules = schedules(&kind.points(op), most);
        let of = |swaps| Cell {
            kind,
            op,
            b_committed,
            means,
            swaps,
        };
        let made = |cell: &Cell| cell.swaps.iter().all(|swap| cell.points().contains(swap));
        cells.extend(schedules.into_iter().map(of).filter(made));
    };
    for op in [Op::Relink(Level::Folder), Op::DotDot] {
        for b_committed in [true, false] {
            add(Kind::Listed, op, b_committed, Means::Links, most);
        }
    }
    // An extraction is finished once.
    for (kind, place) in [
        (Kind::Packages, Place::Beside),
        (Kind::Packages, Place::InSdk),
        (Kind::Packages, Place::InPack),
        (Kind::Packages, Place::LinkedInSdk),
        (Kind::Packages, Place::LinkedInPack),
        (Kind::Packages, Place::InPackage { outer_first: true }),
        (Kind::Packages, Place::InPackage { outer_first: false }),
        (Kind::Packages, Place::InPacks),
        (Kind::Framework, Place::Beside),
        (Kind::Framework, Place::InSdk),
        (Kind::Framework, Place::InPack),
        (Kind::Framework, Place::LinkedInSdk),
        (Kind::Framework, Place::LinkedInPack),
        (Kind::Framework, Place::InPackage { outer_first: true }),
        (Kind::Framework, Place::InPackage { outer_first: false }),
    ] {
        add(kind, Op::Finish(place), true, Means::Links, most.min(1));
    }
    for (kind, above) in [
        (Kind::Packages, Above::PackageFolder),
        (Kind::Framework, Above::PackageFolder),
        (Kind::Packages, Above::DotnetRoot),
    ] {
        add(kind, Op::Longer(above), true, Means::Links, most);
        if cfg!(target_os = "macos") {
            add(kind, Op::Longer(above), true, Means::Length, most.min(1));
            add(kind, Op::Longer(above), true, Means::OwnLimit, most.min(1));
        }
    }
    cells
}

/// A real assembly of one type, whose assembly's and type's names end in
/// `tag`.
pub(super) fn assembly(template: &[u8], tag: &str) -> Vec<u8> {
    assert_eq!(tag.len(), 4);
    let name = b"FileVersionInfo";
    let mut bytes = template.to_vec();
    let mut renamed = 0;
    for at in 0..bytes.len() - name.len() {
        if bytes[at..].starts_with(name) {
            bytes[at + 11..at + 15].copy_from_slice(tag.as_bytes());
            renamed += 1;
        }
    }
    assert!(renamed > 0, "precondition: the assembly names its type");
    bytes
}

pub(super) fn template() -> Vec<u8> {
    use crate::observed::host_fs::HostPath as _;
    let root = std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT unset: run under `nix develop`");
    let packs = PathBuf::from(root).join("packs/Microsoft.NETCore.App.Ref");
    let dll = crate::observed::host_fs::read_dir(&packs)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| {
            entry
                .path()
                .join("ref/net10.0/System.Diagnostics.FileVersionInfo.dll")
        })
        .find(|dll| dll.host_exists())
        .expect("a net10.0 System.Diagnostics.FileVersionInfo.dll in an installed ref pack");
    crate::observed::host_fs::read(dll).unwrap()
}

/// The tag of the assembly at `path` now, or `None` where there is none.
fn tag_at(path: &Path) -> Option<String> {
    let bytes = read(path).ok()?;
    let name = b"System.Diagnostics.FileVersion";
    let at = bytes
        .windows(name.len())
        .position(|window| window == name)
        .expect("one of the fixture's assemblies");
    Some(String::from_utf8(bytes[at + name.len()..at + name.len() + 4].to_vec()).unwrap())
}

pub(super) fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// [`write`], with the one modification time every DLL here has, as an archive
/// gives its files theirs.
pub(super) fn write_dll(path: &Path, bytes: &[u8]) {
    write(path, bytes);
    crate::observed::host_fs::open_with(std::fs::File::options().write(true), path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
        .unwrap();
}

/// The packages of a folder, on side `side` (`A` or `B`).
fn lay_folder(folder: &Path, kind: Kind, side: char, committed: bool, template: &[u8]) {
    let dll = |path: PathBuf, tag: &str| write_dll(&folder.join(path), &assembly(template, tag));
    let version = |id: &str| PathBuf::from(id).join("1.0.0");
    let ids: &[&str] = match kind {
        Kind::Packages => {
            for (p, id) in ["bar", "foo"].into_iter().enumerate() {
                for i in 0..2 {
                    dll(
                        version(id).join(format!("lib/{TFM}/{id}{i}.dll")),
                        &format!("{side}{p}{i}x"),
                    );
                }
            }
            &["bar", "foo"]
        }
        Kind::Framework | Kind::Listed => {
            let names = if side == 'A' {
                ["R0", "R1"]
            } else {
                ["R1", "R2"]
            };
            for name in names {
                dll(
                    version("microsoft.netcore.app.ref").join(format!("ref/{TFM}/{name}.dll")),
                    &format!("{side}{name}x"),
                );
            }
            &["microsoft.netcore.app.ref"]
        }
        Kind::Twice => {
            for name in ["R0", "R1"] {
                dll(
                    version("microsoft.netcore.app.ref").join(format!("ref/{TFM}/{name}.dll")),
                    &format!("{side}{name}x"),
                );
            }
            &["microsoft.netcore.app.ref"]
        }
    };
    if committed {
        for id in ids {
            write(&folder.join(version(id)).join(".nupkg.metadata"), b"{}");
        }
    }
}

#[derive(Clone)]
pub(super) struct Fixture {
    pub(super) root: PathBuf,
    /// The package folder as the assets file spells it.
    pub(super) folder: PathBuf,
    /// The directory of its project, whose name is the project's.
    project: &'static str,
    /// What a swap exchanges: the path that leads to a side, and where the
    /// other side waits. For a link, the sides it leads to.
    live: PathBuf,
    sides: [PathBuf; 2],
    /// What finishing a version writes, and where: [`Op::Finish`]'s.
    unwritten: Vec<(PathBuf, Vec<u8>)>,
    /// The project's other package folders, and whether it names each before the
    /// one its packages are in.
    others: Vec<(PathBuf, bool)>,
    /// How many links a path below its root may lead through, where that is the
    /// test's to say ([`Means::limit`]).
    limit: Option<Arc<link_limit::LinkLimit>>,
}

/// The package a swap below the folder is of: the last the build reads.
fn target(kind: Kind) -> &'static str {
    match kind {
        Kind::Packages => "foo",
        Kind::Framework | Kind::Twice | Kind::Listed => "microsoft.netcore.app.ref",
    }
}

/// Set the modification time of the file or directory at `path` ahead, so that
/// its stamp is racy for as long as a test runs.
fn never_settle(path: &Path) {
    crate::observed::host_fs::open_with(std::fs::File::options().read(true), path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(3600))
        .unwrap();
}

/// Rewrite each DLL below `version` in place as side `side`'s, its
/// modification time ahead, so that its stamp is racy whenever it is taken.
fn rewrite_racy(version: &Path, side: u8) {
    for entry in crate::observed::host_fs::read_dir(version).unwrap() {
        let path = entry.unwrap().path();
        if crate::observed::host_fs::HostPath::host_is_dir(path.as_path()) {
            rewrite_racy(&path, side);
        } else if path.extension().is_some_and(|extension| extension == "dll") {
            let mut bytes = crate::observed::host_fs::read(&path).unwrap();
            let name = b"FileVersion";
            for at in 0..bytes.len() - name.len() - 4 {
                // The fixture's tags end in `x`.
                if bytes[at..].starts_with(name) && bytes[at + name.len() + 3] == b'x' {
                    bytes[at + name.len()] = side;
                }
            }
            std::fs::write(&path, bytes).unwrap();
            never_settle(&path);
        }
    }
}

/// Everything below the directory at `at`.
fn below(at: &Path) -> Vec<PathBuf> {
    use crate::observed::host_fs::HostPath as _;
    let mut paths = Vec::new();
    for entry in crate::observed::host_fs::read_dir(at).unwrap() {
        let path = entry.unwrap().path();
        if path.host_is_dir() {
            paths.extend(below(&path));
        }
        paths.push(path);
    }
    paths
}

fn link(to: &Path, at: &Path) {
    let new = at.with_extension("new-link");
    std::os::unix::fs::symlink(to, &new).unwrap();
    std::fs::rename(&new, at).unwrap();
}

impl Fixture {
    pub(super) fn lay(root: &Path, cell: &Cell, template: &[u8]) -> Fixture {
        let a = match cell.op {
            Op::Finish(Place::InSdk | Place::LinkedInSdk) => {
                root.join("dotnet/sdk/9.0.100/packages")
            }
            Op::Finish(Place::InPack | Place::LinkedInPack) => {
                root.join("dotnet/packs/Some.Pack/1.0.0/packages")
            }
            Op::Finish(Place::InPackage { .. }) => root.join("outer/pkg/2.0.0/packages"),
            Op::Finish(Place::InPacks) => root.join("dotnet/packs"),
            _ => root.join("a/nuget"),
        };
        let b = root.join("b/nuget");
        lay_folder(&a, cell.kind, 'A', true, template);
        lay_folder(&b, cell.kind, 'B', cell.b_committed, template);
        if cell.kind == Kind::Listed {
            let dlls = |side: &Path| side.join(format!("{}/1.0.0/ref/{TFM}", target(cell.kind)));
            std::fs::remove_file(dlls(&b).join("R1.dll")).unwrap();
            for name in ["R0.dll", "R1.dll"] {
                std::fs::hard_link(dlls(&a).join(name), dlls(&b).join(name)).unwrap();
            }
        }
        let mut unwritten = Vec::new();
        let mut others = Vec::new();
        let below = |level: Level| match level {
            Level::Version => PathBuf::from(target(cell.kind)).join("1.0.0"),
            Level::Id => PathBuf::from(target(cell.kind)),
            Level::Folder => PathBuf::new(),
        };
        let (folder, live, sides) = match cell.op {
            Op::Rename(level) => {
                let at = |side: &Path| match level {
                    Level::Folder => side.to_path_buf(),
                    Level::Version | Level::Id => side.join(below(level)),
                };
                (a.clone(), at(&a), [root.join("aside"), at(&b)])
            }
            Op::Relink(level) => {
                let folder = root.join("folder");
                let live = match level {
                    Level::Folder => folder.clone(),
                    Level::Version | Level::Id => {
                        // Everything but the target stays A's.
                        std::fs::rename(&a, &folder).unwrap();
                        std::fs::create_dir_all(&a).unwrap();
                        let live = folder.join(below(level));
                        std::fs::create_dir_all(a.join(below(level)).parent().unwrap()).unwrap();
                        std::fs::rename(&live, a.join(below(level))).unwrap();
                        live
                    }
                };
                let at = |side: &Path| match level {
                    Level::Folder => side.to_path_buf(),
                    Level::Version | Level::Id => side.join(below(level)),
                };
                link(&at(&a), &live);
                (folder, live, [at(&a), at(&b)])
            }
            Op::RewriteRacy => {
                let version = a.join(below(Level::Version));
                rewrite_racy(&version, b'A');
                (a.clone(), version, [PathBuf::new(), PathBuf::new()])
            }
            Op::DotDot => {
                lay_folder(&root.join("named/nuget"), cell.kind, 'A', true, template);
                for side in ["a", "b"] {
                    std::fs::create_dir(root.join(side).join("sub")).unwrap();
                }
                let live = root.join("named/link");
                link(&root.join("a/sub"), &live);
                (
                    live.join("../nuget"),
                    live,
                    [root.join("a/sub"), root.join("b/sub")],
                )
            }
            Op::Finish(place) => {
                let version = a.join(below(Level::Version));
                let marker = version.join(".nupkg.metadata");
                std::fs::remove_file(&marker).unwrap();
                let last = match cell.kind {
                    Kind::Packages => {
                        let last = version.join(format!("lib/{TFM}/foo1.dll"));
                        std::fs::remove_file(&last).unwrap();
                        (last, assembly(template, "A11x"))
                    }
                    _ => {
                        let last = version.join(format!("ref/{TFM}/R2.dll"));
                        (last, assembly(template, "AR2x"))
                    }
                };
                unwritten.extend([last, (marker, b"{}".to_vec())]);
                let folder = match place {
                    Place::LinkedInSdk | Place::LinkedInPack => {
                        link(&a, &root.join("linked"));
                        root.join("linked")
                    }
                    Place::InPackage { outer_first } => {
                        write(&root.join("outer/pkg/2.0.0/.nupkg.metadata"), b"{}");
                        others = vec![(root.join("outer"), outer_first)];
                        a.clone()
                    }
                    Place::Beside | Place::InSdk | Place::InPack | Place::InPacks => a.clone(),
                };
                (folder, version, [PathBuf::new(), PathBuf::new()])
            }
            // The ways are laid once everything they lead to is.
            Op::Longer(Above::PackageFolder) => {
                let folder = root.join("folder");
                (folder.clone(), folder, [a.clone(), PathBuf::new()])
            }
            Op::Longer(Above::DotnetRoot) => {
                let installed = root.join("installed");
                (a.clone(), root.join("dotnet"), [installed, PathBuf::new()])
            }
        };
        let mut fixture = Fixture {
            root: root.to_path_buf(),
            folder,
            project: "App",
            live,
            sides,
            unwritten,
            others,
            limit: None,
        };
        fixture.lay_project(cell.kind, template);
        if let Op::Longer(above) = cell.op {
            fixture.lay_ways(above, cell.means);
        }
        fixture
    }

    /// Lay the two ways of [`Op::Longer`], and put the short one in place.
    fn lay_ways(&mut self, above: Above, means: Means) {
        let real = self.sides[0].clone();
        if above == Above::DotnetRoot {
            std::fs::rename(&self.live, &real).unwrap();
        }
        let (dlls, others): (Vec<PathBuf>, Vec<PathBuf>) = below(&real)
            .iter()
            .map(|path| path.strip_prefix(&real).unwrap().to_path_buf())
            .partition(|path| path.extension().is_some_and(|extension| extension == "dll"));
        assert!(!dlls.is_empty());
        if means != Means::Length {
            let aside = self.root.join("behind-links");
            std::fs::create_dir(&aside).unwrap();
            for (i, dll) in dlls.iter().enumerate() {
                let to = aside.join(i.to_string());
                std::fs::rename(real.join(dll), &to).unwrap();
                chain(&to, &real.join(dll), 5);
            }
        }
        // The longest way by which the kernel resolves everything else there.
        // Asked of the kernel: its limits are not the same everywhere.
        let ways = self.root.join("ways");
        std::fs::create_dir(&ways).unwrap();
        let way = |length: usize| match means {
            Means::Links | Means::OwnLimit => ways.join(length.to_string()),
            Means::Length => PathBuf::from(format!("{}{}", real.display(), "/.".repeat(length))),
        };
        if means != Means::Length {
            link(&real, &way(0));
            for length in 1..64 {
                link(&way(length - 1), &way(length));
            }
        }
        self.limit = means
            .limit()
            .map(|most| Arc::new(link_limit::limit_links_below(&self.root, most)));
        let resolves = |length: usize| {
            use crate::observed::host_fs::HostPath as _;
            link(&way(length), &self.live);
            others.iter().all(|path| {
                let path = self.live.join(path);
                link_limit::check(&path).is_ok() && path.host_exists()
            })
        };
        let longest = match means {
            Means::Links | Means::OwnLimit => (0..64).rev().find(|length| resolves(*length)),
            Means::Length => (0..512)
                .rev()
                .find(|length| way(*length).as_os_str().len() < 1024 && resolves(*length)),
        }
        .expect("it is all there by the shortest way");
        assert!(resolves(longest));
        let kernels = cfg!(target_os = "macos") && means != Means::OwnLimit;
        assert!(
            kernels || longest <= OWN_LIMIT,
            "the longer way, of {longest} links, resolves every time"
        );
        for dll in &dlls {
            let dll = self.live.join(dll);
            let error = read(&dll).unwrap_err().raw_os_error();
            let expected = match means {
                Means::Links | Means::OwnLimit => libc::ELOOP,
                Means::Length => libc::ENAMETOOLONG,
            };
            assert_eq!(error, Some(expected), "{}", dll.display());
        }
        self.sides = [real.clone(), way(longest)];
        link(&real, &self.live);
    }

    fn app(&self) -> PathBuf {
        let project = self.root.join(self.project);
        project.join(format!("{}.fsproj", self.project))
    }

    /// This fixture as another project of it sees it, laid down here, which has
    /// the same references.
    pub(super) fn with_another_project(&self) -> Fixture {
        let other = Fixture {
            project: "Other",
            ..self.clone()
        };
        other.lay_project(Kind::Packages, &template());
        other
    }

    fn lay_project(&self, kind: Kind, template: &[u8]) {
        std::fs::create_dir_all(self.root.join("home")).unwrap();
        if kind == Kind::Packages {
            write_dll(
                &self.root.join("dotnet").join(PACK_DLL),
                &assembly(template, "FwkP"),
            );
        } else {
            std::fs::create_dir_all(self.root.join("dotnet")).unwrap();
        }
        write(
            &self.app(),
            format!("<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework></PropertyGroup></Project>\n")
                .as_bytes(),
        );
        let (mut targets, mut libraries) = (serde_json::Map::new(), serde_json::Map::new());
        if kind == Kind::Packages {
            for id in ["bar", "foo"] {
                targets.insert(
                    format!("{id}/1.0.0"),
                    serde_json::json!({ "type": "package", "compile": {
                        format!("lib/{TFM}/{id}0.dll"): {},
                        format!("lib/{TFM}/{id}1.dll"): {},
                    } }),
                );
                libraries.insert(
                    format!("{id}/1.0.0"),
                    serde_json::json!({ "type": "package", "path": format!("{id}/1.0.0") }),
                );
            }
        }
        if kind == Kind::Twice {
            let id = "Microsoft.NETCore.App.Ref/10.0.0";
            targets.insert(
                id.to_string(),
                serde_json::json!({ "type": "package", "compile": {
                    format!("ref/{TFM}/R0.dll"): {},
                    format!("ref/{TFM}/R1.dll"): {},
                } }),
            );
            libraries.insert(
                id.to_string(),
                serde_json::json!({
                    "type": "package",
                    "path": format!("{}/1.0.0", target(kind)),
                }),
            );
        }
        // In the order NuGet would write them, which a map here does not keep.
        let other = |first: bool| {
            let others = self
                .others
                .iter()
                .filter(move |(_, before)| *before == first);
            others.map(|(folder, _)| folder)
        };
        let folders: Vec<String> = other(true)
            .chain([&self.folder])
            .chain(other(false))
            .map(|folder| format!("{}: {{}}", serde_json::json!(folder)))
            .collect();
        let folders = format!("{{ {} }}", folders.join(", "));
        write(
            &self.root.join(self.project).join("obj/project.assets.json"),
            serde_json::json!({
                "version": 3,
                "targets": { TFM: targets },
                "libraries": libraries,
                "packageFolders": "THE FOLDERS",
                "project": { "frameworks": { TFM: {
                    "frameworkReferences": { "Microsoft.NETCore.App": {} }
                } } },
            })
            .to_string()
            .replace("\"THE FOLDERS\"", &folders)
            .as_bytes(),
        );
    }

    /// `path` as the root has it.
    fn below_root(&self, path: &Path) -> PathBuf {
        let below = path.strip_prefix(&self.root);
        below.expect("every DLL is the fixture's").to_path_buf()
    }

    /// Put the other side at the package's path. `to_b`: which side that is.
    fn swap(&self, op: Op, to_b: bool) {
        let [a, b] = &self.sides;
        let (from, to) = if to_b { (a, b) } else { (b, a) };
        match op {
            Op::Rename(_) => {
                std::fs::rename(&self.live, from).unwrap();
                std::fs::rename(to, &self.live).unwrap();
            }
            Op::Relink(_) | Op::DotDot | Op::Longer(_) => link(to, &self.live),
            Op::Finish(_) => {
                for (path, bytes) in &self.unwritten {
                    if !to_b {
                        std::fs::remove_file(path).unwrap();
                    } else if path.extension().is_some_and(|extension| extension == "dll") {
                        write_dll(path, bytes);
                    } else {
                        write(path, bytes);
                    }
                }
            }
            Op::RewriteRacy => rewrite_racy(&self.live, if to_b { b'B' } else { b'A' }),
        }
    }

    /// Where its assembly cache is.
    pub(super) fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }

    fn workspace(&self) -> Workspace {
        Workspace::with_env(crate::sdk_host::hosted::checked(SdkDiscoveryEnv {
            dotnet_root: Some(self.root.join("dotnet")),
            nuget_packages_dir: Some(self.root.join("global-packages")),
            home_dir: Some(self.root.join("home")),
            ..SdkDiscoveryEnv::default()
        }))
    }
}

fn now() -> Nanos {
    Nanos::of(std::time::SystemTime::now())
}

/// All that a server serves in one generation: what its cache entry hands to
/// those that ask for the env, the reads the env was built from aside, which are
/// how it came to be and no answer.
///
/// Of the [`AssemblyEnv`] itself, the fields that are not here are determined by
/// the ones that are: it is built of its DLLs' projections, in order, and of
/// whether any is missing (`build_env`), and a projection is a function of the
/// DLL's bytes (`project_dll`), which here the tag of its assembly names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Contents {
    /// The DLLs the env holds, in order: each by its path below the fixture's
    /// root, with the tag of the assembly it was.
    dlls: Vec<(PathBuf, String)>,
    /// The DLLs that could not be read, in order. Why each could not is left out:
    /// it is the text of an error, for a line of the log, and rightly differs
    /// between two [`Means`], and between two kernels.
    unread: Vec<PathBuf>,
    /// [`AssemblyEnv::identities_incomplete`].
    incomplete: bool,
    shortfall: Option<ReferenceShortfall>,
    /// [`EnvReads::unrecorded`]: none in any cell, which runs no such reader.
    unrecorded: Vec<&'static str>,
}

impl Contents {
    fn of(server: &Server, env: &Arc<AssemblyEnv>, fixture: &Fixture) -> Contents {
        let entry = server
            .state
            .assembly_envs
            .values()
            .find(|entry| Arc::ptr_eq(&entry.cached.env, env))
            .expect("the env served is cached");
        let CachedAssemblyEnv {
            env,
            shortfall,
            dlls: paths,
            unread_dlls,
            reads,
        } = &entry.cached;
        let EnvReads {
            reads: _,
            unrecorded,
        } = &**reads;
        let mut dlls: Vec<(PathBuf, String)> = env
            .all_handles()
            .map(|handle| {
                let name = &env.entity(handle).assembly.name;
                let tag = name
                    .strip_prefix("System.Diagnostics.FileVersion")
                    .unwrap_or_else(|| panic!("{name} is none of the fixture's"));
                let path = env.assembly_path(handle).expect("it was read from a DLL");
                (fixture.below_root(path), tag.to_string())
            })
            .collect();
        // An assembly's entities are together.
        dlls.dedup();
        assert!(
            dlls.iter().map(|(path, _)| path).eq(&paths
                .iter()
                .map(|path| fixture.below_root(path))
                .collect::<Vec<_>>()),
            "the DLLs an env is said to hold are the ones it does: {dlls:?}, {paths:?}"
        );
        Contents {
            dlls,
            unread: unread_dlls
                .iter()
                .map(|(path, _why)| fixture.below_root(path))
                .collect(),
            incomplete: env.identities_incomplete(),
            shortfall: *shortfall,
            unrecorded: unrecorded.clone(),
        }
    }

    /// The paths of the DLLs the env holds.
    pub(super) fn paths(&self, fixture: &Fixture) -> Vec<PathBuf> {
        let path = |(path, _): &(PathBuf, String)| fixture.root.join(path);
        self.dlls.iter().map(path).collect()
    }

    /// Whether some DLL the env holds was the assembly of this tag.
    pub(super) fn holds(&self, tag: &str) -> bool {
        self.dlls.iter().any(|(_, held)| held == tag)
    }
}

impl std::fmt::Display for Contents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Contents {
            dlls,
            unread,
            incomplete,
            shortfall,
            unrecorded,
        } = self;
        let mut words: Vec<String> = Vec::new();
        for (path, tag) in dlls {
            words.push(format!("{}={tag}", path.display()));
        }
        for path in unread {
            words.push(format!("{}=unread", path.display()));
        }
        if words.is_empty() {
            words.push("no DLL".to_string());
        }
        if *incomplete {
            words.push("incomplete".to_string());
        }
        if let Some(shortfall) = shortfall {
            words.push(format!("{shortfall:?}"));
        }
        if !unrecorded.is_empty() {
            words.push(format!("unrecorded {unrecorded:?}"));
        }
        write!(f, "{}", words.join(" "))
    }
}

/// What an assembly cache holds when a cell begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Warm {
    /// There is none.
    Off,
    /// The entries of a server's build with A at the packages' paths.
    WithA,
    /// Those of one with B there.
    WithB,
}

/// One server's state over a fixture.
pub(super) struct Server {
    pub(super) workspace: Workspace,
    pub(super) state: SemanticState,
}

impl Server {
    pub(super) fn new(fixture: &Fixture) -> Server {
        Server {
            workspace: fixture.workspace(),
            state: SemanticState::new(),
        }
    }

    /// One with the fixture's assembly cache.
    pub(super) fn cached(fixture: &Fixture) -> Server {
        let mut server = Server::new(fixture);
        server
            .state
            .set_assembly_cache(AssemblyCache::at(fixture.cache()));
        server
    }

    /// The env served in one generation, `first` run before it is asked for,
    /// and the points of a build of it told to `hook`.
    pub(super) fn generation(
        &mut self,
        fixture: &Fixture,
        first: impl FnOnce(),
        hook: impl FnMut(BuildPoint<'_>) + 'static,
        pooled: bool,
    ) -> (Arc<AssemblyEnv>, Contents, u64) {
        self.workspace.begin_generation(now());
        self.state.begin_generation();
        let root = self.workspace.dotnet_root_for_project(&fixture.app());
        let tfm = self.workspace.served_tfm_for_project(&fixture.app());
        first();
        let mut serve = || {
            self.state.assembly_env_for_project(
                &fixture.app(),
                root.as_deref(),
                &tfm,
                &self.workspace,
            )
        };
        let env = if pooled {
            serve()
        } else {
            build_points::with(hook, serve)
        };
        let contents = Contents::of(self, &env, fixture);
        let built = self.state.end_generation().envs_built;
        self.workspace.end_generation();
        (env, contents, built)
    }

    /// The reads the one env cached was built from.
    fn contents_reads(&self) -> BTreeSet<(PathBuf, Observation)> {
        let entry = self.state.assembly_envs.values().next().expect("one env");
        entry
            .contents_reads
            .reads()
            .iter()
            .map(|read| (read.path.clone(), read.observation.clone()))
            .collect()
    }

    /// The reads the one env cached trusts.
    fn trusted(&self) -> Trusted {
        let entry = self.state.assembly_envs.values().next().expect("one env");
        let sorted = |checks: &crate::workspace::EnvChecks| {
            let mut paths: Vec<PathBuf> = checks.exempt_paths().collect();
            paths.sort();
            paths
        };
        Trusted {
            contents: sorted(&entry.contents),
            resolution: sorted(&entry.resolution),
        }
    }
}

/// The paths of the reads an env trusts without confirming them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Trusted {
    /// Of the reads of its DLLs.
    contents: Vec<PathBuf>,
    /// Of the reads that found them, some at a DLL's own path.
    resolution: Vec<PathBuf>,
}

pub(super) fn twin(fixture: &Fixture) -> Contents {
    Server::new(fixture)
        .generation(fixture, || {}, |_| {}, false)
        .1
}

/// What a server serves in a generation after the build's, beside what a fresh
/// server, its [`twin`], serves in it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Later {
    served: Contents,
    fresh: Contents,
}

/// The later generations.
const LATER: [usize; 2] = [2, 3];

/// Those of [`LATER`] in which a server served other than a fresh one.
fn differing(later: &[Later; 2]) -> Vec<usize> {
    let differs = |(_, later): &(usize, &Later)| later.served != later.fresh;
    let generations = LATER.into_iter().zip(later).filter(differs);
    generations.map(|(generation, _)| generation).collect()
}

/// What was served in each generation that differs, and what a fresh server
/// served, as a manifest has it.
fn spelt(later: &[Later; 2]) -> String {
    let differing = differing(later);
    let generations = LATER.into_iter().zip(later);
    let lines: Vec<String> = generations
        .filter(|(generation, _)| differing.contains(generation))
        .map(|(generation, Later { served, fresh })| {
            format!("generation-{generation} served {served}; fresh {fresh}")
        })
        .collect();
    lines.join(" | ")
}

#[derive(Debug)]
struct Outcome {
    later: [Later; 2],
    /// Whether the env returned is of what stood at each DLL's path at its read.
    returned_stood: bool,
    /// Whether what the build recorded is, of each DLL, a read of what stood
    /// there then.
    recorded_stood: bool,
    /// How many DLLs the assembly cache served, over the three generations.
    served: usize,
    /// What the build served.
    returned: Contents,
    /// What the env served in each generation trusts.
    trusted: Vec<Trusted>,
    /// Envs built over the three generations.
    built: u64,
    /// The points reached, [`Kind::points`]' alone.
    reached: Vec<Point>,
    /// Every point reached, in order.
    trace: Vec<Point>,
}

impl Outcome {
    /// Assert that a fresh server's was served in each later generation.
    fn assert_right(&self, context: &str) {
        assert!(
            differing(&self.later).is_empty(),
            "{context}: {}",
            spelt(&self.later)
        );
    }
}

/// A DLL as it stood at its path at one moment.
struct Stood {
    path: PathBuf,
    /// What a read of the path records.
    read: Observation,
    /// The tag of the assembly there, or `None` where there is none.
    tag: Option<String>,
}

impl Stood {
    fn now(path: &Path) -> Stood {
        Stood {
            path: path.to_path_buf(),
            read: borzoi_msbuild::observed::read_stamped_now(path),
            tag: tag_at(path),
        }
    }
}

fn run(fixture: &Fixture, cell: &Cell, pooled: bool) -> Outcome {
    run_warm(fixture, cell, pooled, Warm::Off)
}

/// [`run`], by a server whose assembly cache [`warm_all`] has filled so.
fn run_warm(fixture: &Fixture, cell: &Cell, pooled: bool, warm: Warm) -> Outcome {
    let op = cell.op;
    let server = match warm {
        Warm::Off => Server::new(fixture),
        Warm::WithA | Warm::WithB => Server::cached(fixture),
    };
    run_server(server, fixture, cell, pooled, move |fixture, to_b| {
        fixture.swap(op, to_b);
    })
}

/// A server's three generations over `fixture`, `act` run at each of `cell`'s
/// points, and told whether it is an odd one.
fn run_with(
    fixture: &Fixture,
    cell: &Cell,
    pooled: bool,
    act: impl Fn(&Fixture, bool) + 'static,
) -> Outcome {
    run_server(Server::new(fixture), fixture, cell, pooled, act)
}

/// [`run_with`], by `server`, which has served nothing yet.
fn run_server(
    mut server: Server,
    fixture: &Fixture,
    cell: &Cell,
    pooled: bool,
    act: impl Fn(&Fixture, bool) + 'static,
) -> Outcome {
    let fixture = Rc::new(fixture.clone());
    let reached = Rc::new(RefCell::new(Vec::new()));
    let on_b = Rc::new(RefCell::new(false));
    let at = {
        let (fixture, swaps, reached) =
            (Rc::clone(&fixture), cell.swaps.clone(), Rc::clone(&reached));
        Rc::new(move |point: Point| {
            reached.borrow_mut().push(point);
            if swaps.contains(&point) {
                let mut on_b = on_b.borrow_mut();
                *on_b = !*on_b;
                act(&fixture, *on_b);
            }
        })
    };
    // Each DLL as it was read, or served: what a read of its path would have
    // recorded then, and which assembly it was.
    let stood: Rc<RefCell<Vec<Stood>>> = Rc::default();
    let served = Rc::new(std::cell::Cell::new(0));
    let count_served = {
        let served = Rc::clone(&served);
        move |point: BuildPoint<'_>| {
            if matches!(point, BuildPoint::Served(_)) {
                served.set(served.get() + 1);
            }
        }
    };
    let hook = {
        let (at, stood) = (Rc::clone(&at), Rc::clone(&stood));
        let versions = cell.kind.versions(cell.op);
        let swappable = cell.points();
        let count_served = count_served.clone();
        let mut opened = 0;
        // The DLL being read.
        let mut reading: Option<PathBuf> = None;
        move |point: BuildPoint<'_>| match point {
            BuildPoint::Resolved => at(Point::Resolved),
            BuildPoint::BeforeRead(i, path) => {
                if swappable.contains(&Point::BeforeRead(i)) {
                    at(Point::BeforeRead(i));
                }
                stood.borrow_mut().push(Stood::now(path));
                reading = Some(path.to_path_buf());
            }
            BuildPoint::BeforeLook(i) if i < versions => at(Point::BeforeLook(i)),
            BuildPoint::BeforeLookAgain(i) if i < versions => at(Point::BeforeLookAgain(i)),
            BuildPoint::BeforeLook(_) | BuildPoint::BeforeLookAgain(_) => {}
            BuildPoint::DirectoryOpened => {
                at(Point::Opened(opened));
                opened += 1;
                // Nothing of the DLL is read yet: what it is, is what stands
                // there now.
                if let Some(path) = &reading {
                    *stood.borrow_mut().last_mut().unwrap() = Stood::now(path);
                }
            }
            BuildPoint::Served(_) => count_served(point),
            BuildPoint::ContentsRead => {
                reading = None;
                at(Point::ContentsRead);
            }
            // Points of a cached env's confirmation and of judging an F#
            // library's build: the swaps here are at the points of a build.
            BuildPoint::ContentsConfirmed | BuildPoint::Judged(_) | BuildPoint::ResolvedAgain => {}
        }
    };
    let (_, returned, mut built) =
        server.generation(&fixture, || at(Point::BeforeResolution), hook, pooled);
    let (returned_stood, recorded_stood) = {
        let stood = stood.borrow();
        let mut then = Contents {
            dlls: Vec::new(),
            unread: Vec::new(),
            incomplete: false,
            shortfall: None,
            unrecorded: Vec::new(),
        };
        for dll in stood.iter() {
            let path = fixture.below_root(&dll.path);
            match &dll.tag {
                Some(tag) => then.dlls.push((path, tag.clone())),
                None => {
                    then.unread.push(path);
                    then.incomplete = true;
                    then.shortfall = Some(ReferenceShortfall::Unread);
                }
            }
        }
        (
            returned == then,
            server.contents_reads()
                == stood
                    .iter()
                    .map(|dll| (dll.path.clone(), dll.read.clone()))
                    .collect(),
        )
    };
    let mut trusted = vec![server.trusted()];
    let later = LATER.map(|generation| {
        at(Point::BeforeGeneration(generation));
        let fresh = twin(&fixture);
        let (_, served, again) = server.generation(&fixture, || {}, count_served.clone(), pooled);
        built += again;
        trusted.push(server.trusted());
        Later { served, fresh }
    });
    let trace = reached.borrow().clone();
    assert!(
        cell.swaps.iter().all(|swap| trace.contains(swap)),
        "a swap was never made: {trace:?}; {cell}"
    );
    let mut reached = trace.clone();
    reached.retain(|point| !matches!(point, Point::Opened(_)));
    Outcome {
        later,
        returned_stood,
        recorded_stood,
        served: served.get(),
        returned,
        trusted,
        built,
        reached,
        trace,
    }
}

/// `each` of `items` on worker threads, in order.
pub(super) fn on_threads<T: Sync, U: Send>(
    items: &[T],
    each: impl Fn(usize, &T) -> U + Sync,
) -> Vec<U> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut done: Vec<(usize, U)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(i) else { break };
                        mine.push((i, each(i, item)));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| match handle.join() {
                Ok(mine) => mine,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    });
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, out)| out).collect()
}

/// A fixture for each of `cells`, every file of it settled, so that a marker
/// shows its version committed before the build began.
fn lay_all(root: &Path, cells: &[Cell]) -> Vec<Fixture> {
    let template = template();
    let fixtures = on_threads(cells, |i, cell| {
        // Under a directory of its own, so that the four above a version
        // are no other fixture's.
        Fixture::lay(&root.join(i.to_string()).join("in"), cell, &template)
    });
    settle();
    fixtures
}

/// Sleep until every file written so far has settled.
pub(super) fn settle() {
    std::thread::sleep(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
    );
}

/// Fill the assembly cache of each of `fixtures` as `warm` says, by a server of
/// its own, and leave everything else as it was, and settled.
fn warm_all(fixtures: &[Fixture], cells: &[Cell], warm: Warm) {
    let swap = |to_b: bool| {
        // DLLs always racy have no entry, whichever side's they are.
        if warm == Warm::WithB {
            on_threads(cells, |i, cell| {
                if cell.op != Op::RewriteRacy {
                    fixtures[i].swap(cell.op, to_b);
                }
            });
            settle();
        }
    };
    if warm == Warm::Off {
        return;
    }
    swap(true);
    on_threads(fixtures, |_, fixture| {
        Server::cached(fixture).generation(fixture, || {}, |_| {}, false);
    });
    swap(false);
}

pub(super) fn temporary() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    (tmp, root)
}

/// Everything one cell was served over its three generations: what any claim that
/// two runs were served alike is of.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AllServed {
    /// By the build.
    returned: Contents,
    later: [Later; 2],
}

impl AllServed {
    fn of(outcome: &Outcome) -> AllServed {
        let Outcome {
            later,
            returned,
            // Verdicts on the build, of `returned` and of the reads it recorded.
            returned_stood: _,
            recorded_stood: _,
            // Where the DLLs came from, which is what differs with a cache.
            served: _,
            // What need not be asked again, which no one is handed: a wrong one
            // shows in what a later generation serves.
            trusted: _,
            // What serving cost.
            built: _,
            // When the fixture was acted on.
            reached: _,
            trace: _,
        } = outcome;
        AllServed {
            returned: returned.clone(),
            later: later.clone(),
        }
    }
}

/// What each cell was served, by the cell's name.
type Served = BTreeMap<String, AllServed>;

/// The cells that `warm`, with an assembly cache, was served otherwise than
/// `cold`, with none, or is without.
fn served_apart<'a>(cold: &'a Served, warm: &Served) -> Vec<&'a String> {
    let apart = |cell: &&String| warm.get(*cell) != cold.get(*cell);
    cold.keys().filter(apart).collect()
}

/// All that differs between `cold` and `warm`, what one cell was served with no
/// assembly cache and with one.
fn spelt_apart(cold: &AllServed, warm: Option<&AllServed>) -> String {
    let Some(warm) = warm else {
        return "not run with the cache".to_string();
    };
    let parts = |all: &AllServed| {
        let AllServed { returned, later } = all;
        let mut parts = vec![("the build served".to_string(), returned.clone())];
        for (generation, Later { served, fresh }) in LATER.into_iter().zip(later) {
            parts.push((format!("generation-{generation} served"), served.clone()));
            parts.push((
                format!("generation-{generation}'s fresh server served"),
                fresh.clone(),
            ));
        }
        parts
    };
    let differing: Vec<String> = parts(cold)
        .into_iter()
        .zip(parts(warm))
        .filter(|(cold, warm)| cold != warm)
        .map(|((what, cold), (_, warm))| format!("{what} {cold} with none; {warm} with the cache"))
        .collect();
    differing.join(" | ")
}

/// The kinds and ops with a cell served wrongly today. A cell of any other pair
/// served wrongly fails, whatever the manifest says. So does a pair here with
/// cells among those run and none of them served wrongly: a fix takes its pair
/// out. Within a pair, the manifest's lines are the pin.
const MAY_BE_WRONG: [(Kind, Op); 10] = [
    (Kind::Framework, Op::Rename(Level::Version)),
    (Kind::Framework, Op::Rename(Level::Id)),
    (Kind::Framework, Op::Rename(Level::Folder)),
    (Kind::Framework, Op::Relink(Level::Version)),
    (Kind::Framework, Op::Relink(Level::Id)),
    (Kind::Framework, Op::Relink(Level::Folder)),
    (Kind::Listed, Op::Relink(Level::Folder)),
    (Kind::Packages, Op::Longer(Above::PackageFolder)),
    (Kind::Framework, Op::Longer(Above::PackageFolder)),
    (Kind::Packages, Op::Longer(Above::DotnetRoot)),
];

/// Assert that `cells`, served so, are wrong only as [`MAY_BE_WRONG`] says.
fn assert_wrong_as_known(cells: &[Cell], served: &Served) {
    let mut wrong: BTreeMap<(Kind, Op), usize> = BTreeMap::new();
    for cell in cells {
        let later = &served[&cell.to_string()].later;
        let pair = (cell.kind, cell.op);
        let wrongs = wrong.entry(pair).or_default();
        if !differing(later).is_empty() {
            assert!(
                MAY_BE_WRONG.contains(&pair),
                "served wrongly for no known reason: {cell}: {}",
                spelt(later)
            );
            *wrongs += 1;
        }
    }
    for pair in MAY_BE_WRONG {
        assert_ne!(
            wrong.get(&pair),
            Some(&0),
            "no cell of {pair:?} is wrong: it goes from `MAY_BE_WRONG`"
        );
    }
}

/// Run `cells` with each cache, and hold those served wrongly with none, and how
/// many cells there are of each kind and op, to the manifest `name`; and what is
/// served with a cache to what is with none.
fn assert_cells_are_pinned(cells: &[Cell], name: &str, test: &str) {
    let cold = served(cells, Warm::Off);
    // First, as a manifest regenerated takes whatever it is given.
    assert_wrong_as_known(cells, &cold);
    let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for cell in cells {
        names
            .entry(cell.kind_and_op())
            .or_default()
            .insert(cell.to_string());
    }
    let counts = names
        .iter()
        .map(|(kind_and_op, cells)| (kind_and_op.clone(), format!("{} cells", cells.len())));
    let wrong = cold
        .iter()
        .filter(|(_, served)| !differing(&served.later).is_empty())
        .map(|(cell, served)| (cell.clone(), spelt(&served.later)));
    manifest::check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests")
            .join(name),
        &Manifest::from_keyed(counts.chain(wrong)).unwrap(),
        &format!(
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
             package_swap_tests::{test} -- --include-ignored"
        ),
    );
    for warm in [Warm::WithA, Warm::WithB] {
        let warmed = served(cells, warm);
        let apart: Vec<String> = served_apart(&cold, &warmed)
            .into_iter()
            .map(|cell| format!("{cell}: {}", spelt_apart(&cold[cell], warmed.get(cell))))
            .collect();
        assert!(
            apart.is_empty(),
            "served otherwise with {warm:?}:\n{}",
            apart.join("\n")
        );
    }
}

/// What a server with this cache serves of each of `cells`.
fn served(cells: &[Cell], warm: Warm) -> Served {
    let (_tmp, root) = temporary();
    let fixtures = lay_all(&root, cells);
    warm_all(&fixtures, cells, warm);
    let outcomes = on_threads(cells, |i, cell| run_warm(&fixtures[i], cell, false, warm));
    for (cell, outcome) in cells.iter().zip(&outcomes) {
        assert_eq!(
            outcome.reached,
            cell.points(),
            "points reached; {warm:?} {cell}"
        );
        assert!(
            outcome.returned_stood,
            "the env returned is not of what stood at each DLL's path at its read; \
             {warm:?} {cell}"
        );
        assert!(
            outcome.recorded_stood,
            "a build recorded other than a read of what stood at each path; {warm:?} {cell}"
        );
    }
    // How often the cache serves a DLL, in the cells of a swap. Three of the four
    // DLLs of a cell's packages come from it, on average. A cell with one
    // framework package has two, and rarely a chance to.
    let swapped = |cell: &Cell| !matches!(cell.op, Op::Finish(_) | Op::Longer(_));
    let mut hits: BTreeMap<Kind, (usize, usize)> = BTreeMap::new();
    for (cell, outcome) in cells
        .iter()
        .zip(&outcomes)
        .filter(|(cell, _)| swapped(cell))
    {
        let (cells, hits) = hits.entry(cell.kind).or_default();
        *cells += 1;
        *hits += outcome.served;
    }
    println!(
        "{warm:?}: {} cells; swapped cells and hits: {hits:?}",
        cells.len()
    );
    if warm == Warm::Off {
        assert!(outcomes.iter().all(|outcome| outcome.served == 0));
    } else {
        for (kind, (cells, hits)) in hits {
            let alive = match kind {
                Kind::Packages => hits > 3 * cells,
                Kind::Framework | Kind::Twice | Kind::Listed => 4 * hits > cells,
            };
            assert!(alive, "{warm:?} {kind:?}: {hits} hits in {cells} cells");
        }
    }
    let mut served = Served::new();
    for (cell, outcome) in cells.iter().zip(&outcomes) {
        let all = AllServed::of(outcome);
        let other = served.insert(cell.to_string(), all.clone());
        assert!(
            other.as_ref().is_none_or(|other| *other == all),
            "{cell} is served otherwise by another means than {:?}: {all:?}, {other:?}",
            cell.means
        );
    }
    served
}

/// Every cell of at most two swaps.
#[test]
fn an_env_served_later_is_the_one_a_fresh_server_gives() {
    let cells = cells(2);
    let run = |pair: &(Kind, Op)| cells.iter().any(|cell| (cell.kind, cell.op) == *pair);
    assert!(MAY_BE_WRONG.iter().all(run), "a pair with no cell");
    assert_cells_are_pinned(
        &cells,
        "package_swaps.txt",
        "an_env_served_later_is_the_one_a_fresh_server_gives",
    );
}

/// Assert in which of its later generations each cell so named is served other
/// than a fresh server serves.
fn assert_differing(expected: &[(&str, &[usize])]) {
    let named: Vec<(Cell, &[usize])> = expected
        .iter()
        .flat_map(|(name, differing)| cells_named(name).into_iter().map(|cell| (cell, *differing)))
        .collect();
    let cells: Vec<Cell> = named.iter().map(|(cell, _)| cell.clone()).collect();
    let (_tmp, root) = temporary();
    let fixtures = lay_all(&root, &cells);
    on_threads(&named, |i, (cell, expected)| {
        let later = run(&fixtures[i], cell, false).later;
        assert_eq!(differing(&later), *expected, "{cell}: {}", spelt(&later));
    });
}

/// The cells of this name: one for each means there is.
fn cells_named(name: &str) -> Vec<Cell> {
    let mut cells = cells(2);
    cells.retain(|cell| cell.to_string() == name);
    assert!(!cells.is_empty(), "no cell is named {name}");
    cells
}

/// Served rightly.
const RIGHT: &[usize] = &[];
/// Served wrongly in both of the later generations.
const WRONG: &[usize] = &LATER;

/// An env does not outlive the finishing of a package it read, wherever the package
/// folder is: beside the dotnet root, at its `packs`, inside an SDK or a pack's
/// version, spelt so or through a link to there (#1771), and inside a committed
/// package of another of the project's folders, whichever it names first.
#[test]
fn a_package_finished_is_seen_wherever_its_folder_is() {
    assert_differing(&[
        ("packages finish-in-sdk b-marked generation-2", RIGHT),
        ("framework finish-in-sdk b-marked resolved", RIGHT),
        ("packages finish-in-pack b-marked generation-2", RIGHT),
        ("framework finish-in-pack b-marked resolved", RIGHT),
        ("packages finish-linked-in-sdk b-marked generation-2", RIGHT),
        ("framework finish-linked-in-pack b-marked resolved", RIGHT),
        (
            "packages finish-in-package-outer-first b-marked generation-2",
            RIGHT,
        ),
        (
            "framework finish-in-package-outer-first b-marked resolved",
            RIGHT,
        ),
        (
            "packages finish-in-package-inner-first b-marked generation-2",
            RIGHT,
        ),
        ("packages finish b-marked generation-2", RIGHT),
        ("framework finish b-marked resolved", RIGHT),
        ("packages finish-in-packs b-marked generation-2", RIGHT),
    ]);
}

/// An env does not outlive a swap of a framework package whose folder is spelt with
/// a `..` after a link (#1798), any more than with the folder spelt with none.
#[test]
fn a_framework_package_swapped_through_dotdot_is_seen() {
    assert_differing(&[
        ("listed link-dotdot b-marked generation-2", RIGHT),
        ("framework link-dotdot b-bare resolved", RIGHT),
        (
            "listed link-dotdot b-bare before-resolution,resolved",
            RIGHT,
        ),
        ("listed relink-folder b-marked generation-2", RIGHT),
        ("framework relink-folder b-bare resolved", RIGHT),
    ]);
}

/// #1800: an env outlives a swap of a framework package made between finding its
/// DLLs and the end of the build, where the side put there has a commit marker. In
/// the last wrong one the env holds the DLLs a fresh server's does, and is marked
/// incomplete for one that side lacks: it only withholds answers. Controls: a side
/// with no marker, and packages the assets file names.
#[test]
fn a_framework_package_swapped_for_a_committed_one_is_not_seen() {
    assert_differing(&[
        ("framework rename-version b-marked resolved", WRONG),
        ("listed relink-folder b-marked contents-read", WRONG),
        (
            "listed relink-folder b-marked before-resolution,resolved",
            WRONG,
        ),
        ("framework rename-version b-bare resolved", RIGHT),
        ("packages rename-version b-marked resolved", RIGHT),
    ]);
}

/// #1951: an env outlives its DLLs' paths, which a longer way to the package folder
/// or to the dotnet root puts out of the kernel's reach. Controls: the longer way
/// taken before the build, and not at all.
#[test]
fn a_dll_out_of_reach_of_its_path_is_still_served() {
    assert_differing(&[
        ("packages longer-to-folder b-marked generation-2", WRONG),
        ("packages longer-to-dotnet b-marked generation-2", WRONG),
        (
            "packages longer-to-folder b-marked before-resolution",
            RIGHT,
        ),
        ("packages longer-to-dotnet b-marked", RIGHT),
    ]);
}

/// What is pinned of a cell is all that is served, as it is.
#[test]
fn a_cell_served_wrongly_is_pinned_by_what_was_served() {
    let name = "listed relink-folder b-marked before-resolution,resolved";
    let cells = cells_named(name);
    let served = served(&cells, Warm::Off);
    let at = |name: &str| format!("folder/microsoft.netcore.app.ref/1.0.0/ref/{TFM}/{name}.dll");
    let (r0, r1, r2) = (at("R0"), at("R1"), at("R2"));
    let generation = |generation: usize| {
        format!(
            "generation-{generation} served {r0}=AR0x {r1}=AR1x {r2}=unread incomplete Unread; \
             fresh {r0}=AR0x {r1}=AR1x"
        )
    };
    let both = format!("{} | {}", generation(2), generation(3));
    assert_eq!(spelt(&served[name].later), both);
}

/// Two that differ in any one thing served are not equal, and are spelt apart.
/// And a cache that has another thing served is seen, in whichever generation it
/// is, the build's own included, and though the env is wrong without it too.
#[test]
fn what_is_served_is_compared_whole() {
    let served = |dlls: &[(&str, &str)], unread: &[&str]| Contents {
        dlls: dlls
            .iter()
            .map(|(path, tag)| (PathBuf::from(path), tag.to_string()))
            .collect(),
        unread: unread.iter().map(PathBuf::from).collect(),
        incomplete: false,
        shortfall: None,
        unrecorded: Vec::new(),
    };
    let one = served(&[("0.dll", "A000"), ("1.dll", "A001")], &[]);
    let others = [
        served(&[("0.dll", "A000"), ("1.dll", "B001")], &[]),
        served(&[("0.dll", "A000"), ("2.dll", "A001")], &[]),
        served(&[("0.dll", "A000")], &[]),
        served(&[("1.dll", "A001"), ("0.dll", "A000")], &[]),
        served(&[("0.dll", "A000"), ("1.dll", "A001")], &["2.dll"]),
        Contents {
            incomplete: true,
            ..one.clone()
        },
        Contents {
            shortfall: Some(ReferenceShortfall::Unread),
            ..one.clone()
        },
        Contents {
            shortfall: Some(ReferenceShortfall::NotBuilt),
            ..one.clone()
        },
        Contents {
            unrecorded: vec![super::UNRECORDED_RESTORE],
            ..one.clone()
        },
    ];
    let all: Vec<&Contents> = std::iter::once(&one).chain(&others).collect();
    let fresh = served(&[("9.dll", "A009")], &[]);
    // `contents` served in one generation, and `one` in the others.
    let cell = |generation: usize, contents: &Contents| {
        let [returned, second, third] =
            [1, 2, 3].map(|at| if at == generation { contents } else { &one }.clone());
        let later = [second, third].map(|served| Later {
            served,
            fresh: fresh.clone(),
        });
        let served = AllServed { returned, later };
        Served::from([("a cell".to_string(), served)])
    };
    for (i, x) in all.iter().enumerate() {
        for (j, y) in all.iter().enumerate() {
            assert_eq!(x == y, i == j, "{x} and {y}");
            assert_eq!(x.to_string() == y.to_string(), i == j, "{x} and {y}");
            for generation in [1, 2, 3] {
                let (cold, warm) = (cell(generation, x), cell(generation, y));
                let apart = served_apart(&cold, &warm).len();
                assert_eq!(apart, usize::from(i != j), "{generation}: {x} and {y}");
            }
        }
    }
}

/// Every cell of three swaps.
#[test]
#[ignore = "2,000 env builds and more; run by tools/ci/corpus-sweeps.sh"]
fn deep_an_env_served_later_is_the_one_a_fresh_server_gives() {
    let cells: Vec<Cell> = cells(3)
        .into_iter()
        .filter(|cell| cell.swaps.len() == 3)
        .collect();
    assert_cells_are_pinned(
        &cells,
        "package_swaps_deep.txt",
        "deep_an_env_served_later_is_the_one_a_fresh_server_gives",
    );
}

/// A swap can also fall between the opening of a version's directory and what
/// is read of it. Every schedule of up to two swaps with one at an opening, of
/// the version's directory and of a folder that is a link: which
/// openings there are depends on the swaps before them, so a schedule is
/// lengthened by each point that running it reached after its last. No env is
/// served wrongly, and the build's own holds the DLLs that stood at their paths
/// once the directory they were looked for in was open. With each assembly
/// cache ([`Warm`]).
#[test]
fn a_swap_once_a_directory_is_open_serves_no_wrong_env() {
    for warm in [Warm::Off, Warm::WithA, Warm::WithB] {
        assert_a_swap_at_an_opening_serves_no_wrong_env(warm);
    }
}

fn assert_a_swap_at_an_opening_serves_no_wrong_env(warm: Warm) {
    let opened = |point: &Point| matches!(point, Point::Opened(_));
    let mut cells = Vec::new();
    for op in [
        Op::Rename(Level::Version),
        Op::Relink(Level::Version),
        Op::Relink(Level::Folder),
    ] {
        for b_committed in [true, false] {
            cells.push(Cell {
                kind: Kind::Packages,
                op,
                b_committed,
                means: Means::Links,
                swaps: Vec::new(),
            });
        }
    }
    let mut at_an_opening = 0;
    for swaps in 0..=2 {
        let (_tmp, root) = temporary();
        let fixtures = lay_all(&root, &cells);
        warm_all(&fixtures, &cells, warm);
        // `run` asserts that each of a cell's swaps was made.
        let traces = on_threads(&cells, |i, cell| {
            let outcome = run_warm(&fixtures[i], cell, false, warm);
            assert!(outcome.returned_stood, "{warm:?} {cell}");
            assert!(outcome.recorded_stood, "{warm:?} {cell}");
            if cell.swaps.iter().any(opened) {
                outcome.assert_right(&format!("{warm:?} {cell}"));
            }
            outcome.trace
        });
        at_an_opening += cells
            .iter()
            .filter(|cell| cell.swaps.iter().any(opened))
            .count();
        let mut longer = Vec::new();
        for (cell, trace) in cells.iter().zip(&traces) {
            let after = cell.swaps.last().map_or(0, |last| {
                1 + trace.iter().position(|point| point == last).unwrap()
            });
            for &point in &trace[after..] {
                let mut cell = cell.clone();
                cell.swaps.push(point);
                if swaps == 0 || cell.swaps.iter().any(opened) {
                    longer.push(cell);
                }
            }
        }
        cells = longer;
    }
    assert!(at_an_opening > 500, "{at_an_opening} schedules");
}

/// A reference pack's DLLs are trusted by the rule the resolution's reads are,
/// a pack having no commit marker: the same reads are exempt, and the same
/// confirmed, in a generation and out of one, whatever the packages show.
#[test]
fn a_packs_contents_are_trusted_as_the_resolutions_reads_are() {
    let cell = &cells(0)[0];
    let (_tmp, root) = temporary();
    let fixture = &lay_all(&root, std::slice::from_ref(cell))[0];
    let dotnet = fixture.root.join("dotnet");
    let pack = dotnet.join(PACK_DLL);
    let project = super::ProjectId::new(&fixture.app());
    let folders = std::slice::from_ref(&fixture.folder);
    let dlls = [pack.clone()];
    for generation in [false, true] {
        let mut workspace = fixture.workspace();
        if generation {
            workspace.begin_generation(now());
        }
        let observer = workspace.reads_begin();
        let installed = workspace.installed_dlls(&project, Some(&dotnet), folders, &dlls);
        let packages =
            workspace.package_dirs(&project, Some(&dotnet), folders, &dlls, observer.began());
        let (.., through, _) = super::build_env_through(
            dlls.iter().map(PathBuf::as_path),
            super::DllCache::Unused,
            &packages,
            &observer,
        );
        let reads = observer.finish().0;
        let by_resolution = workspace.env_checks(&project, Some(&dotnet), folders, &reads);
        let contents = workspace.contents_checks(
            &project,
            Some(&dotnet),
            folders,
            &reads,
            &installed,
            &packages,
            &through,
        );
        let split = |checks: &crate::workspace::EnvChecks| {
            let exempt: Vec<PathBuf> = checks.exempt_paths().collect();
            let confirmed: Vec<_> = checks.reads().cloned().collect();
            (exempt, confirmed)
        };
        assert_eq!(split(&contents), split(&by_resolution), "{generation}");
        assert_eq!(split(&contents).0, dlls, "the pack's DLL is trusted");
    }
}

/// With nothing swapped, the DLLs are trusted, those with a racy stamp and
/// those spelt with a `..` apart, and the env is built once; and
/// building on one thread, as a build whose points are acted at is, trusts
/// what building on several does.
#[test]
fn an_undisturbed_env_is_built_once_and_trusts_its_packages() {
    let mut cells = cells(0);
    // One of a version yet to be finished, which is no package to trust.
    cells.retain(|cell| !matches!(cell.op, Op::Finish(_)));
    let (_tmp, root) = temporary();
    let fixtures = lay_all(&root, &cells);
    on_threads(&cells, |i, cell| {
        let [alone, pooled] = [false, true].map(|pooled| run(&fixtures[i], cell, pooled));
        assert_eq!(alone.trusted, pooled.trusted, "{cell}");
        for outcome in [&alone, &pooled] {
            assert_eq!(outcome.built, 1, "{cell}");
            outcome.assert_right(&cell.to_string());
        }
        let mut dlls = alone.returned.paths(&fixtures[i]);
        dlls.retain(|dll| dll.starts_with(&fixtures[i].folder));
        assert_eq!(
            dlls.len(),
            cell.kind.reads().0.len(),
            "precondition; {cell}"
        );
        for (generation, trusted) in alone.trusted.iter().enumerate() {
            for dll in &dlls {
                // A racy stamp speaks for no bytes.
                let racy = cell.op == Op::RewriteRacy && dll.starts_with(&fixtures[i].live);
                assert_eq!(
                    trusted.contents.contains(dll),
                    !racy && !cell.op.has_dotdot(),
                    "whether the contents of {} are trusted in generation {}; {cell}",
                    dll.display(),
                    generation + 1
                );
            }
        }
    });
}

/// A DLL of a package folder spelt `link/../nuget` is confirmed by its
/// contents, whether or not the place that leads to by name holds a committed
/// copy: so an env is not served once the DLLs' paths lead to nothing, though
/// each version's directory is at its path with the stamp it had.
#[test]
fn a_dll_spelt_through_dotdot_is_confirmed_by_its_contents() {
    for by_name in [false, true] {
        let cell = Cell {
            kind: Kind::Packages,
            op: Op::DotDot,
            b_committed: true,
            means: Means::Links,
            swaps: Vec::new(),
        };
        let (_tmp, root) = temporary();
        let fixture = Fixture::lay(&root.join("in"), &cell, &template());
        if !by_name {
            std::fs::remove_dir_all(fixture.root.join("named/nuget")).unwrap();
        }
        std::thread::sleep(crate::vfs::RACY_WINDOW + std::time::Duration::from_millis(200));
        let mut server = Server::new(&fixture);
        let (_, contents, _) = server.generation(&fixture, || {}, |_| {}, false);
        let mut dlls = contents.paths(&fixture);
        dlls.retain(|dll| dll.starts_with(&fixture.folder));
        assert_eq!(
            dlls.len(),
            cell.kind.reads().0.len(),
            "precondition; {by_name}"
        );
        let entry = server.state.assembly_envs.values().next().unwrap();
        for dll in &dlls {
            let dll = dll.as_path();
            assert!(entry.contents.exempt_paths().all(|path| path != dll));
            assert!(entry.contents.reads().any(|read| read.path == dll));
        }

        // A link's target and what follows it are together held to the length
        // of a path here, so one can be too long for a DLL and not its version.
        #[cfg(target_os = "macos")]
        {
            use crate::observed::host_fs;
            use crate::vfs::Disk as _;
            let versions = ["bar", "foo"].map(|id| fixture.folder.join(id).join("1.0.0"));
            let stamps = || {
                let stamp = |version: &PathBuf| crate::observed::HostDisk.stat(version).ok();
                versions.each_ref().map(stamp)
            };
            let before = stamps();
            assert!(before.iter().all(Option::is_some), "precondition");
            let longest = (0..512).rev().find(|pad| {
                let target = format!("{}{}", fixture.sides[0].display(), "/.".repeat(*pad));
                target.len() < 1024 && {
                    link(Path::new(&target), &fixture.live);
                    stamps() == before
                }
            });
            assert!(longest.is_some(), "the versions' directories are there");
            for dll in &dlls {
                let error = host_fs::read(dll).unwrap_err();
                assert_eq!(error.raw_os_error(), Some(libc::ENAMETOOLONG));
            }
            let (_, served, _) = server.generation(&fixture, || {}, |_| {}, false);
            assert_eq!(served, twin(&fixture), "{by_name}");
            let held = served.paths(&fixture);
            assert!(dlls.iter().all(|dll| !held.contains(dll)));
        }
    }
}

/// The most links one path leads through: what the kernel follows, but on Linux
/// the test's own limit ([`Means::limit`]).
const MOST_LINKS: usize = if cfg!(target_os = "macos") {
    32
} else {
    OWN_LIMIT
};

/// `at` led to `target` through `links` links, itself one.
fn chain(target: &Path, at: &Path, links: usize) {
    let mut to = target.to_path_buf();
    for i in 1..links {
        let next = at.with_file_name(format!("{}-{i}", at.file_name().unwrap().display()));
        link(&to, &next);
        to = next;
    }
    link(&to, at);
}

/// A DLL of a version whose commit marker its own path does not lead to, for
/// the links on it, is confirmed by its contents, though the marker is in the
/// directory the version's path leads to: so an env is not served once the
/// DLLs' paths have more links than the kernel follows, and the versions' do
/// not.
#[test]
fn a_dll_is_confirmed_by_its_contents_where_its_versions_marker_is_out_of_reach() {
    // As many links to the folder at first and then, from a DLL and from a
    // marker: a DLL is in reach at first and not then, a marker never.
    let (first, then) = (MOST_LINKS / 2, MOST_LINKS - 2);
    let (dll_links, marker_links) = (MOST_LINKS / 4, MOST_LINKS / 2 + 2);
    let (_tmp, root) = temporary();
    let limit = Means::Links
        .limit()
        .map(|most| Arc::new(link_limit::limit_links_below(&root, most)));
    let (real, folder) = (root.join("real/nuget"), root.join("folder"));
    lay_folder(&real, Kind::Packages, 'A', true, &template());
    let aside = root.join("aside");
    std::fs::create_dir(&aside).unwrap();
    let mut moved = 0;
    let mut behind_links = |path: &Path, links: usize| {
        let to = aside.join(moved.to_string());
        moved += 1;
        std::fs::rename(path, &to).unwrap();
        chain(&to, path, links);
    };
    let mut dlls = Vec::new();
    for id in ["bar", "foo"] {
        behind_links(&real.join(id).join("1.0.0/.nupkg.metadata"), marker_links);
        for i in [0, 1] {
            let dll = format!("{id}/1.0.0/lib/{TFM}/{id}{i}.dll");
            behind_links(&real.join(&dll), dll_links);
            dlls.push(folder.join(dll));
        }
    }
    chain(&real, &folder, first);
    let fixture = Fixture {
        root: root.clone(),
        folder: folder.clone(),
        project: "App",
        live: folder.clone(),
        sides: [real.clone(), real.clone()],
        unwritten: Vec::new(),
        others: Vec::new(),
        limit,
    };
    fixture.lay_project(Kind::Packages, &template());
    std::thread::sleep(crate::vfs::RACY_WINDOW + std::time::Duration::from_millis(200));

    let mut server = Server::new(&fixture);
    let (_, contents, _) = server.generation(&fixture, || {}, |_| {}, false);
    let kept = contents.paths(&fixture);
    assert!(dlls.iter().all(|dll| kept.contains(dll)), "precondition");
    let entry = server.state.assembly_envs.values().next().unwrap();
    for dll in &dlls {
        let dll = dll.as_path();
        assert!(entry.contents.exempt_paths().all(|path| path != dll));
        assert!(entry.contents.reads().any(|read| read.path == dll));
    }

    use crate::vfs::Disk as _;
    let stamps = || {
        ["bar", "foo"].map(|id| {
            let version = folder.join(id).join("1.0.0");
            crate::observed::HostDisk.stat(&version).unwrap()
        })
    };
    let before = stamps();
    chain(&real, &folder, then);
    assert_eq!(stamps(), before, "the versions' directories are there");
    assert!(dlls.iter().all(|dll| tag_at(dll).is_none()), "precondition");
    let (_, served, _) = server.generation(&fixture, || {}, |_| {}, false);
    assert_eq!(served, twin(&fixture));
    let held = served.paths(&fixture);
    assert!(dlls.iter().all(|dll| !held.contains(dll)));
}

/// What a version's directory gives way to between generations.
#[derive(Clone, Copy, Debug)]
enum Gone {
    Nothing,
    /// A file of its name.
    File,
}

/// A version's directory taken away before a later generation, for nothing or
/// for a file, and put back or not before the next: the env served is a fresh
/// server's in each.
#[test]
fn an_env_does_not_outlive_a_version_directory_taken_away() {
    let mut rows: Vec<(Cell, Gone)> = Vec::new();
    for kind in [Kind::Packages, Kind::Framework] {
        for swaps in schedules(&[Point::BeforeGeneration(2), Point::BeforeGeneration(3)], 2) {
            for op in [Op::Rename(Level::Version), Op::Relink(Level::Version)] {
                for gone in [Gone::Nothing, Gone::File] {
                    let cell = Cell {
                        kind,
                        op,
                        b_committed: true,
                        means: Means::Links,
                        swaps: swaps.clone(),
                    };
                    rows.push((cell, gone));
                }
            }
        }
    }
    let cells: Vec<Cell> = rows.iter().map(|(cell, _)| cell.clone()).collect();
    let (_tmp, root) = temporary();
    let fixtures = lay_all(&root, &cells);
    on_threads(&rows, |i, (cell, gone)| {
        let gone = *gone;
        let outcome = run_with(&fixtures[i], cell, false, move |fixture, away| {
            let aside = fixture.root.join("taken-away");
            if away {
                std::fs::rename(&fixture.live, &aside).unwrap();
                if matches!(gone, Gone::File) {
                    new_file(&fixture.live);
                }
            } else {
                if matches!(gone, Gone::File) {
                    std::fs::remove_file(&fixture.live).unwrap();
                }
                std::fs::rename(&aside, &fixture.live).unwrap();
            }
        });
        assert_eq!(outcome.reached, cell.points(), "{cell} {gone:?}");
        outcome.assert_right(&format!("{cell} {gone:?}"));
    });
}

/// What else happens around a package's directory.
#[derive(Clone, Copy, Debug)]
enum Churn {
    /// A file made in the directory this many levels above the version's.
    FileAbove(usize),
    /// Another package's directory made.
    NewId,
    /// Another version of the package made.
    NewVersion,
    /// The directory this many levels above the version's, moved away and
    /// back.
    AwayAndBack(usize),
    /// A file made in the version's directory itself, which moves its stamp,
    /// and the directory not settled since, however long the test takes.
    FileInVersion,
}

const CHURN: [Churn; 8] = [
    Churn::FileAbove(1),
    Churn::FileAbove(2),
    Churn::FileAbove(3),
    Churn::FileAbove(4),
    Churn::NewId,
    Churn::NewVersion,
    Churn::AwayAndBack(1),
    Churn::AwayAndBack(2),
];

/// Make a file where there is none, and the directories above it.
fn new_file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create_new(path).unwrap();
}

impl Churn {
    fn make(self, fixture: &Fixture) {
        let id = fixture.folder.join(target(Kind::Packages));
        let version = id.join("1.0.0");
        let above = |levels: usize| version.ancestors().nth(levels).unwrap().to_path_buf();
        match self {
            Churn::FileAbove(levels) => new_file(&above(levels).join("a-new-file")),
            Churn::NewId => new_file(&fixture.folder.join("new/1.0.0/.nupkg.metadata")),
            Churn::NewVersion => new_file(&id.join("2.0.0/.nupkg.metadata")),
            Churn::AwayAndBack(levels) => {
                let (here, away) = (above(levels), fixture.root.join("moved-away"));
                std::fs::rename(&here, &away).unwrap();
                std::fs::rename(&away, &here).unwrap();
            }
            Churn::FileInVersion => {
                new_file(&version.join(".DS_Store"));
                never_settle(&version);
            }
        }
    }
}

/// Each of `churn` made at each point of an env's life, and what came of it,
/// beside what comes of none. Held where the package folder is a directory
/// and where it is a link.
fn on_each_churn(churns: &[Churn], assert: impl Fn(&Outcome, &Outcome, Point, &str) + Sync) {
    let mut rows: Vec<(Cell, Churn, Point)> = Vec::new();
    for op in [Op::Rename(Level::Version), Op::Relink(Level::Folder)] {
        for &churn in churns {
            for point in Kind::Packages.points(op) {
                let cell = Cell {
                    kind: Kind::Packages,
                    op,
                    b_committed: true,
                    means: Means::Links,
                    swaps: vec![point],
                };
                rows.push((cell, churn, point));
            }
        }
    }
    let cells: Vec<Cell> = rows.iter().map(|(cell, ..)| cell.clone()).collect();
    let (_tmp, root) = temporary();
    let fixtures = lay_all(&root, &cells);
    on_threads(&rows, |i, (cell, churn, point)| {
        let churn = *churn;
        let undisturbed = run_with(&fixtures[i], cell, false, |_, _| {});
        let outcome = run_with(&fixtures[i], cell, false, move |fixture, _| {
            churn.make(fixture);
        });
        let context = format!("{churn:?} at {point}, {}", cell.op);
        assert_eq!(outcome.reached, cell.points(), "{context}");
        outcome.assert_right(&context);
        assert(&outcome, &undisturbed, *point, &context);
    });
}

/// Such churn around a version's directory, at any point, costs no trust: in
/// each generation the env trusts the reads it does with none, and it is built
/// once.
#[test]
fn churn_around_a_package_costs_no_trust() {
    on_each_churn(&CHURN, |outcome, undisturbed, _, context| {
        assert_eq!(outcome.built, 1, "{context}");
        assert_eq!(outcome.trusted, undisturbed.trusted, "{context}");
    });
}

/// An entry made in a version's directory itself moves its stamp, which costs
/// the version its trust while the directory has not settled: made before a
/// generation, the env is built again in it; made as the env is built, the
/// version's DLLs are confirmed by their contents and the env is kept. No other
/// version loses any.
#[test]
fn a_file_made_in_a_version_directory_costs_that_version_its_trust() {
    on_each_churn(
        &[Churn::FileInVersion],
        |outcome, undisturbed, point, context| {
            let foo = |dll: &PathBuf| dll.ends_with("foo0.dll") || dll.ends_with("foo1.dll");
            let mut without = undisturbed.trusted[0].contents.clone();
            without.retain(|dll| !foo(dll));
            assert_eq!(undisturbed.trusted[0].contents.len(), without.len() + 2);
            let (built, moved_in) = match point {
                Point::BeforeGeneration(generation) => (2, generation),
                _ => (1, 1),
            };
            assert_eq!(outcome.built, built, "{context}");
            for (i, trusted) in outcome.trusted.iter().enumerate() {
                let expected = if i + 1 < moved_in {
                    &undisturbed.trusted[0].contents
                } else {
                    &without
                };
                assert_eq!(
                    &trusted.contents,
                    expected,
                    "generation {}; {context}",
                    i + 1
                );
            }
        },
    );
}
