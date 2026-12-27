//! The package versions an env build reads DLLs of, each read through a handle
//! on its version's directory ([`PackageDirs`]).
//!
//! A DLL's contents are trusted without being confirmed (D3's axiom) only as
//! those of a version NuGet had finished extracting. The commit marker that
//! says so is found by a path, as the DLL is, and between any two looks at one
//! path another directory can be put there: renamed in, at the version or
//! above it, or led to by a link. So whether the path stayed the same is not
//! asked. A version's directory is opened, and stamped, before any read; each
//! DLL is opened relative to a handle on a directory with that stamp, and so is
//! the marker, before the reads and after them. A DLL so opened is read only
//! if its own path, as the build's list spells it, then leads to it: to a file
//! with its stamp. Any other read is one of a file at a path, which is
//! confirmed by its contents.
//!
//! It rests on two things: a live directory or file has a device and inode of
//! its own, and a directory made after the reads began has a change time later
//! than a stamp settled before them. What lies below a version's directory is
//! the axiom's.
//!
//! An entry made in the version's own directory moves its stamp, though what
//! was read of it stands: that costs the version its trust until the env is
//! built again.
//!
//! Whether a DLL's own path leads to it is asked when it is read, and not again:
//! a later generation looks at its version's directory alone (#1951).
//!
//! A DLL whose path has a `..` is read by its path, and confirmed by its
//! contents ([`split`]). A reference pack under a dotnet root has no commit
//! marker, and is not one of these.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use borzoi_msbuild::observed::{
    self as msbuild_observed, FileStamp, Observer, OpenedFile, WholeRead,
};

use super::{Layout, VersionDirs};
use crate::observed::{Calls, Directory, HostDisk, stamp_of};
#[cfg(test)]
use crate::semantic::build_points::{self, BuildPoint};
use crate::vfs::{Disk as _, Nanos, Stamp};

/// NuGet's commit marker, which it writes last.
const MARKER: &str = ".nupkg.metadata";

/// A version directory seen committed before the reads began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Committed {
    directory: Stamp,
    marker: Stamp,
}

impl Committed {
    /// What the directory at `path` shows now: its stamp, and its marker's,
    /// a regular file's.
    fn at(path: &Path, calls: &mut Calls) -> Option<Committed> {
        let directory = Directory::open(path, calls)?;
        #[cfg(test)]
        build_points::at(BuildPoint::DirectoryOpened);
        Some(Committed {
            directory: directory.stamp(),
            marker: directory.regular_stamp(Path::new(MARKER), calls)?,
        })
    }
}

/// The package version each DLL of an env build lies in, and what each
/// version's directory showed before any was read. Plain data, which the
/// build's threads share.
#[derive(Debug, Default)]
pub struct PackageDirs {
    /// Each version's directory and what it showed;
    /// `None` where that is no version committed before the reads began.
    versions: Vec<(PathBuf, Option<Committed>)>,
    /// Each DLL, by its spelling: its version among `versions`, and its path
    /// below that directory.
    dlls: HashMap<OsString, (usize, PathBuf)>,
}

/// What an env build read through handles on package versions' directories, and
/// what the assembly cache served it.
#[derive(Debug, Default)]
pub struct ReadThrough {
    /// The DLLs some read of was made so, or served from the assembly cache in
    /// the place of one.
    dlls: HashSet<OsString>,
    /// The DLLs of a package version some read of was not. The build's list can
    /// name one twice (a framework package the assets file names as a package
    /// too), and one read of it say nothing of the other.
    by_path: HashSet<OsString>,
    /// Those of `dlls`, and of the reference packs' DLLs, that the assembly cache
    /// served: no byte of one was looked at.
    served: HashSet<OsString>,
    /// What that cost beyond the opens of the DLLs read whole, which their
    /// observer counts.
    pub(super) calls: Calls,
}

impl ReadThrough {
    /// Whether every read of `dll` was made through a handle, and some was.
    pub(super) fn holds(&self, dll: &Path) -> bool {
        self.dlls.contains(dll.as_os_str()) && !self.by_path.contains(dll.as_os_str())
    }

    /// Whether the assembly cache served `dll` in the place of some read of it.
    pub(super) fn served(&self, dll: &Path) -> bool {
        self.served.contains(dll.as_os_str())
    }

    /// The assembly cache served `dll`.
    pub fn record_served(&mut self, dll: &Path) {
        self.served.insert(dll.as_os_str().to_owned());
    }

    /// Another thread's reads, or another part of the list's, as this one's.
    pub fn absorb(&mut self, other: ReadThrough) {
        self.dlls.extend(other.dlls);
        self.by_path.extend(other.by_path);
        self.served.extend(other.served);
        self.calls += other.calls;
    }
}

impl PackageDirs {
    /// Of `dlls`, those that lie in a package version, by `versions`; and what
    /// each version's directory shows now, before any of them is read. `began` is when the reads began, or `None` outside a
    /// generation, where nothing is trusted.
    pub(super) fn look(
        dlls: &[PathBuf],
        versions: &VersionDirs<'_>,
        began: Option<Nanos>,
        calls: &mut Calls,
    ) -> PackageDirs {
        let mut dirs = PackageDirs::default();
        let Some(began) = began else {
            return dirs;
        };
        let mut index: HashMap<OsString, usize> = HashMap::new();
        for dll in dlls {
            let Some((version, Some(Layout::Package))) = versions.placing(dll) else {
                continue;
            };
            let Some((directory, below)) = split(dll, &version) else {
                continue;
            };
            let at = *index
                .entry(directory.as_os_str().to_owned())
                .or_insert_with(|| {
                    let at = dirs.versions.len();
                    #[cfg(test)]
                    build_points::at(BuildPoint::BeforeLook(at));
                    let committed = Committed::at(&directory, calls).filter(|seen| {
                        !seen.directory.is_racy(began) && !seen.marker.is_racy(began)
                    });
                    dirs.versions.push((directory, committed));
                    at
                });
            dirs.dlls.insert(dll.as_os_str().to_owned(), (at, below));
        }
        dirs
    }

    /// What reads DLLs through the versions' directories on one thread.
    pub fn reader(&self) -> PackageReader<'_> {
        PackageReader {
            dirs: self,
            held: None,
            through: ReadThrough::default(),
        }
    }

    /// The versions whose directory is still at its path, with its marker, as
    /// both were before the reads: each with its directory's stamp.
    pub(super) fn standing(&self, calls: &mut Calls) -> HashMap<usize, (PathBuf, Stamp)> {
        self.versions
            .iter()
            .enumerate()
            .filter_map(|(at, (path, before))| {
                #[cfg(test)]
                build_points::at(BuildPoint::BeforeLookAgain(at));
                let before = (*before)?;
                (Committed::at(path, calls) == Some(before))
                    .then(|| (at, (path.clone(), before.directory)))
            })
            .collect()
    }

    /// The version `dll` lies in, as [`Self::standing`] names it.
    pub(super) fn version_of(&self, dll: &Path) -> Option<usize> {
        self.dlls.get(dll.as_os_str()).map(|(at, _)| *at)
    }
}

/// Reads DLLs through their versions' directories, on one thread
/// ([`PackageDirs::reader`]).
///
/// It keeps the last directory it opened, and at most that one, for the next
/// DLL of the same version. The handle stays on the directory whose stamp was
/// compared, wherever its path leads by then, so every DLL opened through it is
/// that directory's; and the look after the last read
/// (`PackageDirs::standing`) refuses the version if that directory has changed
/// since or its path leads elsewhere.
///
/// What makes the env built hold the DLL that is at the path is that each,
/// once open, is compared with what its path leads to. An open file's device
/// and inode are no other's, so if the path's are the same, that file stood at
/// that path at that moment. The path is looked up as it is spelt, by the
/// kernel, so a DLL its path does not lead to (too long, too many links, a
/// separator after its name) is not read through a handle either. A directory
/// whose DLL is not at its path is let go: its path leads elsewhere, and
/// opening it again would not change that.
#[derive(Debug)]
pub struct PackageReader<'d> {
    dirs: &'d PackageDirs,
    /// The directory last opened, and which version's it is.
    held: Option<(usize, Directory)>,
    through: ReadThrough,
}

/// A DLL opened through a handle on its version's directory
/// ([`PackageReader::open`]), of which nothing is recorded yet.
#[derive(Debug)]
pub struct OpenedDll<'r, 'o> {
    file: OpenedFile<'o>,
    dll: &'o Path,
    through: &'r mut ReadThrough,
}

impl OpenedDll<'_, '_> {
    /// The stamp of the file opened, which its path led to once it was open.
    pub fn stamp(&self) -> &FileStamp {
        self.file.stamp()
    }

    /// The DLL read whole, recorded as a read of its path. `None`, recording
    /// nothing, where it cannot be: what is then read is the file at its path.
    pub fn read(self) -> Option<WholeRead> {
        let read = self.file.read();
        if read.is_some() {
            // Counted by the observer, which has recorded the read.
            self.through.calls.opens -= 1;
            self.through.dlls.insert(self.dll.as_os_str().to_owned());
        } else {
            self.through.by_path.insert(self.dll.as_os_str().to_owned());
        }
        read
    }

    /// The DLL served from a cache of what a read of it computed, of bytes
    /// whose digest is `digest`: recorded as that read.
    pub fn record_cached_read(self, digest: u128) {
        self.file.record_cached_read(digest);
        self.through.dlls.insert(self.dll.as_os_str().to_owned());
        self.through.record_served(self.dll);
    }
}

impl PackageReader<'_> {
    /// What the build has read, to note in it what else served a DLL.
    pub fn through(&mut self) -> &mut ReadThrough {
        &mut self.through
    }

    /// `dll` opened relative to a handle on its version's directory, to be
    /// recorded in `observer` as a read of its path, if that directory is the
    /// one seen before the reads and `dll` leads to the file opened. `None`
    /// where either is not so or `dll` is in no such version.
    pub fn open<'o>(&mut self, dll: &'o Path, observer: &'o Observer) -> Option<OpenedDll<'_, 'o>> {
        let dirs = self.dirs;
        let (at, below) = dirs.dlls.get(dll.as_os_str())?;
        let file = self
            .open_below(*at, below, dll)
            .and_then(|opened| msbuild_observed::opened_for_cache(observer, dll, opened));
        let through = &mut self.through;
        match file {
            Some(file) => Some(OpenedDll { file, dll, through }),
            None => {
                through.by_path.insert(dll.as_os_str().to_owned());
                None
            }
        }
    }

    /// The file [`Self::open`] opens for `dll`, which lies at `below` in the
    /// directory of the version at `at`, with its metadata.
    fn open_below(
        &mut self,
        at: usize,
        below: &Path,
        dll: &Path,
    ) -> Option<(std::fs::File, std::fs::Metadata)> {
        let (path, committed) = &self.dirs.versions[at];
        let committed = committed.as_ref()?;
        let calls = &mut self.through.calls;
        if !self.held.as_ref().is_some_and(|(held, _)| *held == at) {
            self.held = None;
            let handle = Directory::open(path, calls)?;
            #[cfg(test)]
            build_points::at(BuildPoint::DirectoryOpened);
            if handle.stamp() != committed.directory {
                return None;
            }
            self.held = Some((at, handle));
        }
        let (_, handle) = self.held.as_ref()?;
        let (file, meta) = handle.open_regular(below, calls)?;
        if !leads_to(dll, stamp_of(&meta), calls) {
            self.held = None;
            return None;
        }
        Some((file, meta))
    }

    /// [`Self::open`], and [`OpenedDll::read`]: its bytes and their digest.
    #[cfg(test)]
    fn read(&mut self, dll: &Path, observer: &Observer) -> Option<(Vec<u8>, u128)> {
        let read = self.open(dll, observer)?.read()?;
        Some((read.bytes, read.digest))
    }

    /// Which DLLs were read so.
    pub fn finish(self) -> ReadThrough {
        self.through
    }
}

/// Whether `path`, as it is spelt, leads to the open file whose stamp is
/// `opened`, a regular file: whether what it leads to has that stamp, all of it.
fn leads_to(path: &Path, opened: Stamp, calls: &mut Calls) -> bool {
    calls.stats += 1;
    HostDisk.stat(path).ok() == Some(opened)
}

/// `dll` as its version's directory `version` and its path below that. `None`
/// where a `..` stands anywhere in it. The version is found by the names alone,
/// and the kernel's `..` leads out of what a link led to, so the DLL can lie in
/// another directory than the version whose name it was found under; such a DLL
/// is confirmed by its contents.
fn split(dll: &Path, version: &Path) -> Option<(PathBuf, PathBuf)> {
    if dll.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let below: PathBuf = dll.strip_prefix(version).ok()?.components().collect();
    (!below.as_os_str().is_empty()).then(|| (version.to_path_buf(), below))
}

#[cfg(all(test, unix))]
mod spelling_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::Unobserved;
    use crate::observed::host_fs::HostPath as _;

    /// A DLL is split where its version's directory ends; not at all where a
    /// `..` stands anywhere in it.
    #[test]
    fn a_dll_is_split_after_its_version_directory() {
        let version = Path::new("/p/nuget/foo/1.0.0");
        for (dll, expected) in [
            (
                "/p/nuget/foo/1.0.0/lib/net10.0/F.dll",
                Some(("/p/nuget/foo/1.0.0", "lib/net10.0/F.dll")),
            ),
            ("/p/link/../nuget/foo/1.0.0/lib/F.dll", None),
            ("/p/nuget/bar/../foo/1.0.0/F.dll", None),
            (
                "/p//nuget/./foo/1.0.0/lib/F.dll",
                Some(("/p/nuget/foo/1.0.0", "lib/F.dll")),
            ),
            // Where `F.dll` is a file, the kernel refuses these, and so does
            // `PackageReader::read` (`a_dll_its_path_does_not_lead_to`).
            (
                "/p/nuget/foo/1.0.0/lib/F.dll/",
                Some(("/p/nuget/foo/1.0.0", "lib/F.dll")),
            ),
            (
                "/p/nuget/foo/1.0.0/lib/F.dll/.",
                Some(("/p/nuget/foo/1.0.0", "lib/F.dll")),
            ),
            (
                "/p/nuget/foo/1.0.0/lib//F.dll",
                Some(("/p/nuget/foo/1.0.0", "lib/F.dll")),
            ),
            ("/p/nuget/foo/1.0.0/lib/../F.dll", None),
            ("/p/nuget/foo/1.0.0/x/../lib/F.dll", None),
            ("/p/nuget/foo/1.0.0/lib/x/../F.dll", None),
            ("/p/nuget/foo/1.0.0/x/../../1.0.0/F.dll", None),
            ("/p/nuget/foo/1.0.0", None),
            ("/p/nuget/bar/1.0.0/F.dll", None),
        ] {
            assert_eq!(
                split(Path::new(dll), version),
                expected.map(|(directory, below)| (directory.into(), below.into())),
                "{dll}"
            );
        }
    }

    pub(super) fn now() -> Nanos {
        Nanos::of(std::time::SystemTime::now())
    }

    pub(super) fn settle() {
        std::thread::sleep(crate::vfs::RACY_WINDOW + std::time::Duration::from_millis(200));
    }

    /// A version directory at `at` holding one DLL.
    fn lay_version(at: &Path) {
        std::fs::create_dir_all(at).unwrap();
        std::fs::write(at.join("F.dll"), b"bytes").unwrap();
    }

    /// `at` looked at as the version `F.dll` is in, for reads begun at `began`.
    fn look(at: &Path, began: Option<Nanos>) -> PackageDirs {
        let roots = super::super::ImmutableRoots {
            dotnet: Vec::new(),
            nuget: vec![at.parent().unwrap().parent().unwrap().to_path_buf()],
        };
        PackageDirs::look(
            &[at.join("F.dll")],
            &roots.versions(std::iter::empty()),
            began,
            &mut Calls::default(),
        )
    }

    fn read(dirs: &PackageDirs, at: &Path) -> Option<Vec<u8>> {
        let mut reader = dirs.reader();
        let read = reader.read(&at.join("F.dll"), &Unobserved::Harness.msbuild_observer());
        assert_eq!(read.is_some(), reader.finish().holds(&at.join("F.dll")));
        read.map(|(bytes, _)| bytes)
    }

    /// A DLL is read through its version's directory only where that was seen
    /// committed before the reads began: with a marker, a regular file, which
    /// had settled, in a directory that had, in a generation.
    #[test]
    fn a_version_is_read_through_only_if_seen_committed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let folder = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let version = |id: &str| folder.join(id).join("1.0.0");
        let ids = ["good", "bare", "directory", "rewritten", "entered"];
        for id in ids {
            lay_version(&version(id));
            let marker = version(id).join(MARKER);
            match id {
                "bare" => {}
                "directory" => std::fs::create_dir(marker).unwrap(),
                _ => std::fs::write(marker, b"{}").unwrap(),
            }
        }
        settle();
        // In place, which moves the marker's stamp and not the directory's.
        std::fs::write(version("rewritten").join(MARKER), b"{ }").unwrap();
        // Another entry, which moves the directory's and not the marker's.
        std::fs::write(version("entered").join("new"), b"").unwrap();
        for id in ids {
            let at = version(id);
            let through = read(&look(&at, Some(now())), &at);
            assert_eq!(through.is_some(), id == "good", "{id}");
            assert_eq!(read(&look(&at, None), &at), None, "{id}, in no generation");
        }
    }

    /// The marker is the opened directory's own, not one at its path by then:
    /// a bare version is not committed by the marker of the one that takes its
    /// place once it is open.
    #[test]
    fn the_marker_is_the_opened_directorys() {
        let tmp = tempfile::TempDir::new().unwrap();
        let folder = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let (at, committed) = (folder.join("foo/1.0.0"), folder.join("committed"));
        lay_version(&at);
        lay_version(&committed);
        std::fs::write(committed.join(MARKER), b"{}").unwrap();
        settle();
        let seen = build_points::with(
            {
                let (at, aside) = (at.clone(), folder.join("aside"));
                move |point| {
                    if matches!(point, BuildPoint::DirectoryOpened) && !aside.host_exists() {
                        std::fs::rename(&at, &aside).unwrap();
                        std::fs::rename(&committed, &at).unwrap();
                    }
                }
            },
            || look(&at, Some(now())),
        );
        assert!(at.join(MARKER).host_exists(), "precondition: swapped");
        assert_eq!(seen.versions, [(at, None)]);
    }

    /// A version stands after the reads only with the directory and the marker it
    /// had: not once its marker is rewritten in place, which its directory's
    /// stamp does not show, nor once another entry is made beside it.
    #[test]
    fn a_version_stands_only_as_it_was() {
        let tmp = tempfile::TempDir::new().unwrap();
        let folder = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let version = |id: &str| folder.join(id).join("1.0.0");
        let ids = ["kept", "rewritten", "entered"];
        for id in ids {
            lay_version(&version(id));
            std::fs::write(version(id).join(MARKER), b"{}").unwrap();
        }
        settle();
        let seen = ids.map(|id| look(&version(id), Some(now())));
        std::fs::write(version("rewritten").join(MARKER), b"{ }").unwrap();
        std::fs::write(version("entered").join("new"), b"").unwrap();
        for (id, dirs) in ids.iter().zip(&seen) {
            assert!(dirs.versions[0].1.is_some(), "precondition; {id}");
            let standing = dirs.standing(&mut Calls::default());
            assert_eq!(standing.contains_key(&0), *id == "kept", "{id}");
        }
    }

    /// One reader over DLLs of two versions, each a file of one name with bytes
    /// of its own, reads each through its own version's directory, and opens
    /// a directory only when the version changes.
    #[test]
    fn a_reader_keeps_a_directory_for_its_own_version_alone() {
        let tmp = tempfile::TempDir::new().unwrap();
        let folder = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let mut dlls = Vec::new();
        for id in ["bar", "foo"] {
            let version = folder.join(id).join("1.0.0");
            std::fs::create_dir_all(&version).unwrap();
            for name in ["A.dll", "B.dll"] {
                std::fs::write(version.join(name), format!("{id} {name}")).unwrap();
                dlls.push((version.join(name), format!("{id} {name}")));
            }
            std::fs::write(version.join(MARKER), b"{}").unwrap();
        }
        settle();
        let roots = super::super::ImmutableRoots {
            dotnet: Vec::new(),
            nuget: vec![folder],
        };
        let paths: Vec<PathBuf> = dlls.iter().map(|(dll, _)| dll.clone()).collect();
        let dirs = PackageDirs::look(
            &paths,
            &roots.versions(std::iter::empty()),
            Some(now()),
            &mut Calls::default(),
        );
        for (order, opened) in [([0, 1, 2, 3], 2), ([0, 2, 1, 3], 4), ([3, 2, 0, 1], 2)] {
            let mut reader = dirs.reader();
            for i in order {
                let (dll, bytes) = &dlls[i];
                let read = reader
                    .read(dll, &Unobserved::Harness.msbuild_observer())
                    .map(|(read, _)| read);
                assert_eq!(read.as_deref(), Some(bytes.as_bytes()), "{order:?}");
            }
            let through = reader.finish();
            assert_eq!(through.dlls.len(), 4, "{order:?}");
            // Two looks at each DLL: at its kind, and at its path.
            let calls = Calls {
                opens: opened,
                stats: 2 * 4,
            };
            assert_eq!(through.calls, calls, "{order:?}");
        }
    }

    /// An edit to each part of a stamp.
    const EDITS: [fn(&mut Stamp); 5] = [
        |stamp| stamp.dev += 1,
        |stamp| stamp.ino += 1,
        |stamp| stamp.size += 1,
        |stamp| stamp.mtime.0 += 1,
        |stamp| stamp.ctime.as_mut().unwrap().0 += 1,
    ];

    /// A directory that differs from the one looked at in any part of its
    /// stamp is not read through.
    #[test]
    fn any_part_of_a_directorys_stamp_refuses_a_read() {
        let tmp = tempfile::TempDir::new().unwrap();
        let folder = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let at = folder.join("foo/1.0.0");
        lay_version(&at);
        std::fs::write(at.join(MARKER), b"{}").unwrap();
        settle();
        let dirs = look(&at, Some(now()));
        assert_eq!(read(&dirs, &at).as_deref(), Some(&b"bytes"[..]));
        for (i, edit) in EDITS.into_iter().enumerate() {
            let mut other = look(&at, Some(now()));
            edit(&mut other.versions[0].1.as_mut().unwrap().directory);
            assert_eq!(read(&other, &at), None, "field {i}");
        }
    }

    /// A DLL is not read through its version's directory where its path does
    /// not lead to it, though that directory holds one: asked for as a
    /// directory is, or while another version stands at the path. The
    /// directory is let go then, and opened again for the next DLL.
    #[test]
    fn a_dll_its_path_does_not_lead_to_is_not_read_through_a_handle() {
        let tmp = tempfile::TempDir::new().unwrap();
        let folder = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let (at, aside) = (folder.join("foo/1.0.0"), folder.join("aside"));
        for version in [&at, &aside] {
            lay_version(version);
            std::fs::write(version.join(MARKER), b"{}").unwrap();
        }
        settle();
        let roots = super::super::ImmutableRoots {
            dotnet: Vec::new(),
            nuget: vec![folder.clone()],
        };
        let plain = at.join("F.dll");
        let spelt = |end: &str| {
            let mut dll = plain.clone().into_os_string();
            dll.push(end);
            PathBuf::from(dll)
        };
        let dlls = [plain.clone(), spelt("/"), spelt("/."), spelt("//")];
        let dirs = PackageDirs::look(
            &dlls,
            &roots.versions(std::iter::empty()),
            Some(now()),
            &mut Calls::default(),
        );
        assert_eq!(dirs.dlls.len(), dlls.len(), "each lies in the version");
        let mut reader = dirs.reader();
        let mut opens_for = |dll: &Path, read: bool| {
            let before = reader.through.calls.opens;
            let bytes = reader.read(dll, &Unobserved::Harness.msbuild_observer());
            assert_eq!(bytes.is_some(), read, "{}", dll.display());
            reader.through.calls.opens - before
        };
        assert_eq!(opens_for(&plain, true), 1, "the directory");
        for dll in &dlls[1..] {
            // The DLL alone, the first time; the directory too, let go since.
            opens_for(dll, false);
            assert_eq!(opens_for(&plain, true), 1, "the directory, let go");
        }
        let gone = folder.join("gone");
        std::fs::rename(&at, &gone).unwrap();
        std::fs::rename(&aside, &at).unwrap();
        assert_eq!(
            opens_for(&plain, false),
            1,
            "the DLL, by the directory held"
        );
        // Refused each time: a DLL there is at its path, and is not the version's.
        for _ in 0..2 {
            assert_eq!(opens_for(&plain, false), 1, "the directory now at the path");
        }
        std::fs::rename(&at, &aside).unwrap();
        std::fs::rename(&gone, &at).unwrap();
        // A rename moves a directory's change time on some file systems.
        let unmoved = HostDisk.stat(&at).ok() == dirs.versions[0].1.map(|seen| seen.directory);
        assert_eq!(opens_for(&plain, unmoved), 1);
        assert!(
            !reader.finish().holds(&plain),
            "some read of it was by path"
        );
    }

    /// A path leads to an open file only if every part of the stamp of what it
    /// leads to is the file's.
    #[test]
    fn a_path_leads_to_a_file_by_its_whole_stamp() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("F.dll");
        std::fs::write(&path, b"bytes").unwrap();
        let stamp = HostDisk.stat(&path).unwrap();
        let calls = &mut Calls::default();
        assert!(leads_to(&path, stamp, calls));
        for (i, edit) in EDITS.into_iter().enumerate() {
            let mut other = stamp;
            edit(&mut other);
            assert!(!leads_to(&path, other, calls), "field {i}");
        }
        assert!(!leads_to(&tmp.path().join("none"), stamp, calls));
    }

    /// The calls counted are those made: none past the one that failed.
    #[test]
    fn calls_are_counted_where_they_are_made() {
        let tmp = tempfile::TempDir::new().unwrap();
        let folder = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let version = |id: &str| folder.join(id).join("1.0.0");
        for id in ["good", "bare"] {
            lay_version(&version(id));
        }
        std::fs::write(version("good").join(MARKER), b"{}").unwrap();
        for (id, opens, stats) in [("good", 2, 1), ("bare", 1, 1), ("missing", 1, 0)] {
            let mut calls = Calls::default();
            Committed::at(&version(id), &mut calls);
            assert_eq!(calls, Calls { opens, stats }, "{id}");
        }
        settle();
        // Read, then gone: its kind is asked for in the directory still held,
        // and it is not opened.
        let dirs = look(&version("good"), Some(now()));
        let mut reader = dirs.reader();
        let dll = version("good").join("F.dll");
        assert!(
            reader
                .read(&dll, &Unobserved::Harness.msbuild_observer())
                .is_some()
        );
        reader.through.calls = Calls::default();
        std::fs::remove_file(&dll).unwrap();
        assert!(
            reader
                .read(&dll, &Unobserved::Harness.msbuild_observer())
                .is_none()
        );
        assert_eq!(reader.through.calls, Calls { opens: 0, stats: 1 });
    }
}
