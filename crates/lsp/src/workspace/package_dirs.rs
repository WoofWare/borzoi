//! The package versions an env build reads DLLs of, each read through a handle
//! on its version's directory ([`PackageDirs`]).
//!
//! A DLL's contents are trusted without being confirmed (D3's axiom) only as
//! those of a version NuGet had finished extracting. The commit marker that
//! says so is found by a path, as the DLL is, and between any two looks at one
//! path another directory can be put there: renamed in, at the version or
//! above it, or led to by a link. So whether the path stayed the same is not
//! asked. A version's directory is opened, and stamped, before any read; each
//! DLL is read relative to a handle on a directory with that stamp, and so is
//! the marker, before the reads and after them. While the path leads to another
//! directory, the handle opened there has another stamp, and the read is one
//! of a file at a path, which is confirmed by its contents.
//!
//! It rests on two things: a live directory has a device and inode of its own,
//! and one made after the reads began has a change time later than a stamp
//! settled before them. What lies below a version's directory is the axiom's.
//!
//! An entry made in the version's own directory moves its stamp, though what
//! was read of it stands: that costs the version its trust until the env is
//! built again.
//!
//! A reference pack under a dotnet root has no commit marker, and is not one
//! of these.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use borzoi_msbuild::observed::{self as msbuild_observed, Observer};

use super::VersionDirs;
use crate::observed::{Calls, Directory, HostDisk};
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
    /// Each version's directory, as the DLLs spell it, and what it showed;
    /// `None` where that is no version committed before the reads began.
    versions: Vec<(PathBuf, Option<Committed>)>,
    /// Each DLL, by its spelling: its version among `versions`, and its path
    /// below that directory.
    dlls: HashMap<OsString, (usize, PathBuf)>,
}

/// What an env build read through handles on package versions' directories.
#[derive(Debug, Default)]
pub struct ReadThrough {
    /// The DLLs some read of was made so.
    dlls: HashSet<OsString>,
    /// The DLLs of a package version some read of was not. The build's list can
    /// name one twice (a framework package the assets file names as a package
    /// too), and one read of it say nothing of the other.
    by_path: HashSet<OsString>,
    /// What that cost beyond the opens of the DLLs read, which their observer
    /// counts.
    pub(super) calls: Calls,
}

impl ReadThrough {
    /// Whether every read of `dll` was made through a handle, and some was.
    pub(super) fn holds(&self, dll: &Path) -> bool {
        self.dlls.contains(dll.as_os_str()) && !self.by_path.contains(dll.as_os_str())
    }

    /// Another thread's reads, or another part of the list's, as this one's.
    pub fn absorb(&mut self, other: ReadThrough) {
        self.dlls.extend(other.dlls);
        self.by_path.extend(other.by_path);
        self.calls += other.calls;
    }
}

impl PackageDirs {
    /// Of `dlls`, those that lie in a package version, by `versions` and
    /// `is_package`; and what each version's directory shows now, before any
    /// of them is read. `began` is when the reads began, or `None` outside a
    /// generation, where nothing is trusted.
    pub(super) fn look(
        dlls: &[PathBuf],
        versions: &VersionDirs<'_>,
        is_package: impl Fn(&Path) -> bool,
        began: Option<Nanos>,
        calls: &mut Calls,
    ) -> PackageDirs {
        let mut dirs = PackageDirs::default();
        let Some(began) = began else {
            return dirs;
        };
        let mut index: HashMap<OsString, usize> = HashMap::new();
        for dll in dlls {
            let Some(version) = versions.containing(dll).filter(|v| is_package(v)) else {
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
/// DLL of the same version, and before each looks whether the path still leads
/// to a directory with its stamp. That is as sound as opening the directory
/// again: the handle stays on the directory whose stamp was compared, wherever
/// its path leads by then, so every DLL read through it is that directory's;
/// and the look after the last read (`PackageDirs::standing`) refuses the
/// version if that directory has changed since or its path leads elsewhere.
/// The look before each DLL is what makes the env built hold the DLL that is
/// at the path, and not the directory's that was there before.
#[derive(Debug)]
pub struct PackageReader<'d> {
    dirs: &'d PackageDirs,
    /// The directory last opened, and which version's it is.
    held: Option<(usize, Directory)>,
    through: ReadThrough,
}

impl PackageReader<'_> {
    /// `dll` read relative to a handle on its version's directory, recorded in
    /// `observer` as a read of its path, if that directory is the one seen
    /// before the reads: its bytes and their digest. `None`, recording
    /// nothing, where it is not or `dll` is in no such version.
    pub fn read(&mut self, dll: &Path, observer: &Observer) -> Option<(Vec<u8>, u128)> {
        let dirs = self.dirs;
        let (at, below) = dirs.dlls.get(dll.as_os_str())?;
        let read = self.read_below(*at, below, dll, observer);
        let reads = if read.is_some() {
            &mut self.through.dlls
        } else {
            &mut self.through.by_path
        };
        reads.insert(dll.as_os_str().to_owned());
        read
    }

    /// [`Self::read`] of `dll`, which lies at `below` in the directory of the
    /// version at `at`.
    fn read_below(
        &mut self,
        at: usize,
        below: &Path,
        dll: &Path,
        observer: &Observer,
    ) -> Option<(Vec<u8>, u128)> {
        let (path, committed) = &self.dirs.versions[at];
        let committed = committed.as_ref()?;
        let held = self.held.as_ref().is_some_and(|(held, _)| *held == at);
        let calls = &mut self.through.calls;
        calls.stats += u64::from(held);
        if !held || HostDisk.stat(path).ok() != Some(committed.directory) {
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
        let file = handle.open_regular(below, calls)?;
        let read = msbuild_observed::read_opened_digest(observer, dll, file)?;
        // Counted by `observer`, which has recorded the read.
        calls.opens -= 1;
        Some(read)
    }

    /// Which DLLs were read so.
    pub fn finish(self) -> ReadThrough {
        self.through
    }
}

/// `dll` as its version's directory, spelt as `dll` spells it, and its path
/// below that, given the directory's normal spelling `version`. `None` where
/// the directory is not spelt by its own name, or what follows it is not names
/// alone: a `..` there could leave it, and a separator at the end asks for a
/// directory. One before it is the kernel's to follow, to the directory whose
/// marker and DLLs are read.
fn split(dll: &Path, version: &Path) -> Option<(PathBuf, PathBuf)> {
    let normal = super::lexically_normalize(dll);
    let below = normal.strip_prefix(version).ok()?.components().count();
    let mut directory: Vec<Component<'_>> = dll.components().collect();
    let names = directory.split_off(directory.len().checked_sub(below)?);
    let named = |part: &Component<'_>| matches!(part, Component::Normal(_));
    let by_name = directory.last().is_some_and(named);
    let names_alone = !names.is_empty() && names.iter().all(named);
    let below: PathBuf = names.iter().collect();
    let spelt = |path: &Path| path.as_os_str().as_encoded_bytes().to_vec();
    let to_the_end = spelt(dll).ends_with(&spelt(&below));
    (by_name && names_alone && to_the_end).then(|| (directory.iter().collect(), below))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::host_fs::HostPath as _;

    /// A DLL is split where its version's directory ends, as it is spelt; not
    /// at all where a name after that is no name.
    #[test]
    fn a_dll_is_split_after_its_version_directory_as_spelt() {
        let version = Path::new("/p/nuget/foo/1.0.0");
        for (dll, expected) in [
            (
                "/p/nuget/foo/1.0.0/lib/net10.0/F.dll",
                Some(("/p/nuget/foo/1.0.0", "lib/net10.0/F.dll")),
            ),
            (
                "/p/link/../nuget/foo/1.0.0/lib/F.dll",
                Some(("/p/link/../nuget/foo/1.0.0", "lib/F.dll")),
            ),
            (
                "/p/nuget/bar/../foo/1.0.0/F.dll",
                Some(("/p/nuget/bar/../foo/1.0.0", "F.dll")),
            ),
            (
                "/p//nuget/./foo/1.0.0/lib/F.dll",
                Some(("/p/nuget/foo/1.0.0", "lib/F.dll")),
            ),
            // The kernel refuses these where `F.dll` is a file.
            ("/p/nuget/foo/1.0.0/lib/F.dll/", None),
            ("/p/nuget/foo/1.0.0/lib/F.dll/.", None),
            ("/p/nuget/foo/1.0.0/lib/F.dll//", None),
            ("/p/nuget/foo/1.0.0/lib/../F.dll", None),
            ("/p/nuget/foo/1.0.0/x/../lib/F.dll", None),
            ("/p/nuget/foo/1.0.0/lib/x/../F.dll", None),
            (
                "/p/nuget/foo/1.0.0/x/../../1.0.0/F.dll",
                Some(("/p/nuget/foo/1.0.0/x/../../1.0.0", "F.dll")),
            ),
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

    fn now() -> Nanos {
        Nanos::of(std::time::SystemTime::now())
    }

    fn settle() {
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
            |version| roots.is_package(version),
            began,
            &mut Calls::default(),
        )
    }

    fn read(dirs: &PackageDirs, at: &Path) -> Option<Vec<u8>> {
        let mut reader = dirs.reader();
        let read = reader.read(&at.join("F.dll"), &Observer::new());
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
            |version| roots.is_package(version),
            Some(now()),
            &mut Calls::default(),
        );
        for (order, opened) in [([0, 1, 2, 3], 2), ([0, 2, 1, 3], 4), ([3, 2, 0, 1], 2)] {
            let mut reader = dirs.reader();
            for i in order {
                let (dll, bytes) = &dlls[i];
                let read = reader.read(dll, &Observer::new()).map(|(read, _)| read);
                assert_eq!(read.as_deref(), Some(bytes.as_bytes()), "{order:?}");
            }
            let through = reader.finish();
            assert_eq!(through.dlls.len(), 4, "{order:?}");
            // A look at each DLL's kind, and one at the path of a directory
            // still held.
            let stats = 4 + (4 - opened);
            let calls = Calls {
                opens: opened,
                stats,
            };
            assert_eq!(through.calls, calls, "{order:?}");
        }
    }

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
        let edits: [fn(&mut Stamp); 5] = [
            |stamp| stamp.dev += 1,
            |stamp| stamp.ino += 1,
            |stamp| stamp.size += 1,
            |stamp| stamp.mtime.0 += 1,
            |stamp| stamp.ctime.as_mut().unwrap().0 += 1,
        ];
        for (i, edit) in edits.into_iter().enumerate() {
            let mut other = look(&at, Some(now()));
            edit(&mut other.versions[0].1.as_mut().unwrap().directory);
            assert_eq!(read(&other, &at), None, "field {i}");
        }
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
        // Looked at, then gone: its kind is asked for, and it is not opened.
        let dirs = look(&version("good"), Some(now()));
        let mut reader = dirs.reader();
        let dll = version("good").join("F.dll");
        assert!(reader.read(&dll, &Observer::new()).is_some());
        std::fs::write(folder.join("kept"), b"").unwrap();
        reader.through.calls = Calls::default();
        std::fs::remove_file(&dll).unwrap();
        assert!(reader.read(&dll, &Observer::new()).is_none());
        // The directory's stamp moved with the DLL's going: the path is looked
        // at, and the directory opened again and refused.
        assert_eq!(reader.through.calls, Calls { opens: 1, stats: 1 });
    }
}
