//! Whether the mount that holds a device is *known*: whether its file system
//! is one whose stamps show every change to a file (D1 of
//! `docs/incremental-lsp-plan.md`), so that what is cached of it needs no
//! watch event to be right.
//!
//! The lists, `LINUX` and `MACOS`, are closed. A file system on neither,
//! any on another platform, and every failure to find out, is unknown.
//!
//! **overlayfs** is on the list at an accepted risk. Its own stamps move:
//! a copy-up gives the file a new change time. But `statfs` reports overlayfs
//! whatever lies beneath, the kernel takes some remote file systems as its
//! upper layer, and a process in a container has no way to tell. An overlay on
//! remote storage is therefore known, though its stamps may miss a change. A
//! container's `/` is overlayfs, and every path is walked from there, so
//! were it unknown, nothing cached in a container would be known.
//!
//! The `unsafe` is `fstatfs`, which `std` does not offer.

use std::fs::File;
use std::path::Path;

/// The Linux file systems whose mounts are known, by `statfs`'s `f_type`,
/// which is 32 bits of whatever type the target gives it.
#[cfg(any(target_os = "linux", test))]
const LINUX: [u32; 5] = [
    // ext2, ext3 and ext4.
    0xEF53,
    // XFS.
    0x5846_5342,
    // btrfs.
    0x9123_683E,
    // tmpfs.
    0x0102_1994,
    // overlayfs, whatever is beneath it (the module's docs).
    0x794C_7630,
];

/// The macOS file systems whose mounts are known if they are local, by
/// `statfs`'s `f_fstypename`.
#[cfg(any(target_os = "macos", test))]
const MACOS: [&[u8]; 2] = [b"apfs", b"hfs"];

/// Whether `f_type` is on [`LINUX`]: by its low 32 bits, since a target whose
/// field is signed, or wider, may hold a value with its top bit set extended.
#[cfg(any(target_os = "linux", test))]
fn known_on_linux(f_type: i64) -> bool {
    LINUX.contains(&(f_type as u32))
}

/// Whether a mount whose `f_fstypename` is `name` and whose `f_flags` are
/// `flags` is on [`MACOS`], and local.
#[cfg(any(target_os = "macos", test))]
fn known_on_macos(name: &[u8], flags: u32) -> bool {
    let name = std::ffi::CStr::from_bytes_until_nul(name);
    name.is_ok_and(|name| MACOS.contains(&name.to_bytes())) && flags & MNT_LOCAL != 0
}

/// `MNT_LOCAL` of macOS's `sys/mount.h`: the file system is stored locally.
#[cfg(any(target_os = "macos", test))]
const MNT_LOCAL: u32 = 0x1000;

/// The mount something was found on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mount {
    /// The device `stat` gives what was found.
    pub dev: u64,
    pub known: bool,
}

/// What to look at, at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// What the path leads to, links followed.
    Followed,
    /// The link there, if it is one.
    Link,
}

/// Whether the mount holding `dev` is known, `path` having been found on it:
/// what `look` finds at `path`, or at its parent if that is gone or on another
/// device by now. If neither is on `dev`, nothing is known of it.
///
/// What was found may be the link at `path`, which can be on neither device: an
/// overlay gives a link the device of its layer, and each directory its own.
pub(crate) fn is_known(path: &Path, dev: u64, look: impl Fn(&Path, Look) -> Option<Mount>) -> bool {
    let parent = path.parent().map(|parent| (parent, Look::Followed));
    [
        Some((path, Look::Followed)),
        Some((path, Look::Link)),
        parent,
    ]
    .into_iter()
    .flatten()
    .filter_map(|(path, at)| look(path, at))
    .find(|mount| mount.dev == dev)
    .is_some_and(|mount| mount.known)
}

/// Whether the mount the open `file` is on is known.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn class_of(file: &File) -> bool {
    use std::os::fd::AsRawFd as _;
    let mut answer = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: the descriptor is open while `file` is borrowed, and `answer` a
    // buffer of the type written, which outlives the call.
    if unsafe { libc::fstatfs(file.as_raw_fd(), answer.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: a zeroed `statfs` is a value of its type, and the call wrote it.
    let answer = unsafe { answer.assume_init() };
    #[cfg(target_os = "linux")]
    return known_on_linux(answer.f_type as _);
    #[cfg(target_os = "macos")]
    return known_on_macos(&answer.f_fstypename.map(i8::cast_unsigned), answer.f_flags);
}

/// What `at` says of `path`, opened only to be asked about: with
/// `O_PATH`, which opens nothing itself, so needs no permission to read it,
/// waits for no peer of a FIFO, and does nothing to a device.
#[cfg(target_os = "linux")]
#[allow(clippy::disallowed_methods)]
fn open(path: &Path, at: Look) -> Option<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let follow = match at {
        Look::Followed => 0,
        Look::Link => libc::O_NOFOLLOW,
    };
    let mut options = File::options();
    options.read(true).custom_flags(libc::O_PATH | follow);
    options.open(path).ok()
}

/// What `path` leads to, links followed, if that is a file or directory that
/// can be read. Nothing else is opened: macOS has no `O_PATH`, and to open a
/// FIFO lets its writer go, and to open a device can do anything. One put
/// there between the look and the open is opened, without waiting for a peer.
/// Nor is a link: it is on its directory's device here.
#[cfg(target_os = "macos")]
#[allow(clippy::disallowed_methods)]
fn open(path: &Path, at: Look) -> Option<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let meta = std::fs::metadata(path).ok()?;
    if at == Look::Link || !meta.is_file() && !meta.is_dir() {
        return None;
    }
    let mut options = File::options();
    options.read(true).custom_flags(libc::O_NONBLOCK);
    options.open(path).ok()
}

/// The mount of what `at` says of `path` on the host: its device
/// and its class are asked of one descriptor, so they are of one mount. `None`
/// where there is nothing, or nothing that can be asked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn look(path: &Path, at: Look) -> Option<Mount> {
    let file = open(path, at)?;
    Some(Mount {
        dev: super::stamp_of(&file.metadata().ok()?).dev,
        known: class_of(&file),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Each file system on the lists, written out again: what is known is
    /// decided here and there, or nowhere.
    const EXT4: u32 = 0xEF53;
    const XFS: u32 = 0x5846_5342;
    const BTRFS: u32 = 0x9123_683E;
    const TMPFS: u32 = 0x0102_1994;
    const OVERLAYFS: u32 = 0x794C_7630;

    /// `f_type` as a target whose field is each of these types hands it over.
    fn in_every_width(f_type: u32) -> [i64; 4] {
        [
            // `u32` (s390x), and `u64` (musl).
            i64::from(f_type),
            i64::from_ne_bytes(u64::from(f_type).to_ne_bytes()),
            // `i32`, and the same extended to `i64`.
            i64::from(f_type.cast_signed()),
            i64::from(f_type.cast_signed()) & 0xFFFF_FFFF,
        ]
    }

    /// The listed values are known, and no other is: not one near a listed
    /// one, by distance or by bits, nor one of 4 million spread over all.
    #[test]
    fn a_linux_file_system_is_known_only_if_listed() {
        let listed = [EXT4, XFS, BTRFS, TMPFS, OVERLAYFS];
        let near = listed.into_iter().flat_map(|value| {
            let bits = (0..32).flat_map(move |i| (0..32).map(move |j| value ^ (1 << i) ^ (1 << j)));
            let one_bit = (0..32).map(move |i| value ^ (1 << i));
            let distance = (0..=0x1_0000)
                .flat_map(move |by: u32| [value.wrapping_add(by), value.wrapping_sub(by)]);
            // As another width or byte order would have it.
            let mangled = [
                value & 0xFFFF,
                value << 16,
                value >> 16,
                value.swap_bytes(),
                !value,
            ];
            bits.chain(one_bit).chain(distance).chain(mangled)
        });
        let spread = (0..=u32::MAX).step_by(1021);
        for f_type in near.chain(spread) {
            let known = listed.contains(&f_type);
            for given in in_every_width(f_type) {
                assert_eq!(
                    known_on_linux(given),
                    known,
                    "{f_type:#x}, given as {given:#x}"
                );
            }
        }
    }

    /// Some of the file systems that are not on the list, by
    /// `linux/magic.h` or their own headers: the remote ones, FUSE, and those
    /// of the kernel's that answer from memory.
    #[test]
    fn a_remote_or_virtual_linux_file_system_is_not_listed() {
        for (name, f_type) in [
            ("nfs", 0x6969),
            ("smb", 0x517B),
            ("smb2", 0xFE53_4D42_u32),
            ("cifs", 0xFF53_4D42),
            ("9p", 0x0102_1997),
            ("ceph", 0x00C3_6400),
            ("afs", 0x5346_414F),
            ("fuse", 0x6573_5546),
            ("vboxsf", 0x786F_4256),
            ("autofs", 0x0187),
            ("ramfs", 0x8584_58F6),
            ("proc", 0x9FA0),
            ("sysfs", 0x6265_6572),
        ] {
            for given in in_every_width(f_type) {
                assert!(!known_on_linux(given), "{name}");
            }
        }
    }

    /// `name` as `statfs` holds it: ended by a NUL, in a field of 16 bytes,
    /// whose rest is `rest`.
    fn field(name: &[u8], rest: u8) -> [u8; 16] {
        let mut field = [rest; 16];
        field[..name.len()].copy_from_slice(name);
        if let Some(end) = field.get_mut(name.len()) {
            *end = 0;
        }
        field
    }

    /// `apfs` and `hfs` are known where they are local, and no other name is,
    /// however near: every name of one edit from a listed one, and what macOS
    /// mounts besides.
    #[test]
    fn a_macos_file_system_is_known_only_if_listed_and_local() {
        let listed: [&[u8]; 2] = [b"apfs", b"hfs"];
        let mut names: BTreeSet<Vec<u8>> = [
            "",
            "nfs",
            "smbfs",
            "afpfs",
            "webdav",
            "ftp",
            "cifs",
            "msdos",
            "exfat",
            "ntfs",
            "macfuse",
            "osxfuse",
            "lifs",
            "devfs",
            "autofs",
            "synthfs",
            "nullfs",
            "bindfs",
            "union",
            "udf",
            "cd9660",
            "apfs.local",
            "APFS",
            "HFS",
            "abcdefghijklmnop",
        ]
        .into_iter()
        .map(|name| name.as_bytes().to_vec())
        .collect();
        for name in listed {
            names.insert(name.to_vec());
            for i in 0..=name.len() {
                for byte in 1..=u8::MAX {
                    names.insert([&name[..i], &[byte], &name[i..]].concat());
                    if i < name.len() {
                        names.insert([&name[..i], &[byte], &name[i + 1..]].concat());
                    }
                }
                if i < name.len() {
                    names.insert([&name[..i], &name[i + 1..]].concat());
                }
            }
        }
        let flags = (0..32).map(|bit| 1u32 << bit).chain([0, u32::MAX, !0x1000]);
        for flags in flags {
            for name in &names {
                let known = listed.contains(&name.as_slice()) && flags & 0x1000 != 0;
                for rest in [0, b'x'] {
                    assert_eq!(
                        known_on_macos(&field(name, rest), flags),
                        known,
                        "{}, {flags:#x}",
                        name.escape_ascii()
                    );
                }
            }
        }
        // A field that no NUL ends holds no name.
        assert!(!known_on_macos(b"apfs", 0x1000));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_flag_is_the_hosts() {
        assert_eq!(MNT_LOCAL, u32::try_from(libc::MNT_LOCAL).unwrap());
    }

    /// Everything a look can find at a path, of a link there, at its parent and
    /// above that: the first of the three on the device decides, and is the last
    /// asked.
    #[test]
    fn the_path_decides_or_else_its_parent() {
        let found = || {
            let mounts = [(1, true), (1, false), (2, true), (2, false)];
            let mounts = mounts.map(|(dev, known)| Some(Mount { dev, known }));
            mounts.into_iter().chain([None])
        };
        for (at_path, at_link) in found().flat_map(|path| found().map(move |link| (path, link))) {
            for at_parent in found() {
                for above in found() {
                    let asked = std::cell::RefCell::new(Vec::new());
                    let look = |path: &Path, at| {
                        asked.borrow_mut().push((path.to_path_buf(), at));
                        match (path.to_str().unwrap(), at) {
                            ("/w/a/x", Look::Followed) => at_path,
                            ("/w/a/x", Look::Link) => at_link,
                            ("/w/a", Look::Followed) => at_parent,
                            _ => above,
                        }
                    };
                    let known = is_known(Path::new("/w/a/x"), 1, look);
                    let on_it = |mount: Option<Mount>| mount.filter(|mount| mount.dev == 1);
                    let first = [at_path, at_link, at_parent]
                        .into_iter()
                        .position(|mount| on_it(mount).is_some());
                    let expected = match first {
                        Some(0) => at_path.unwrap().known,
                        Some(1) => at_link.unwrap().known,
                        Some(_) => at_parent.unwrap().known,
                        None => false,
                    };
                    let asks = [
                        ("/w/a/x", Look::Followed),
                        ("/w/a/x", Look::Link),
                        ("/w/a", Look::Followed),
                    ];
                    let asks = &asks[..first.map_or(3, |first| first + 1)];
                    let case = format!("{at_path:?}, {at_link:?}, {at_parent:?}, {above:?}");
                    assert_eq!(known, expected, "{case}");
                    let asks = asks
                        .iter()
                        .map(|(path, at)| (std::path::PathBuf::from(path), *at));
                    let asks: Vec<_> = asks.collect();
                    assert_eq!(asked.into_inner(), asks, "{case}");
                }
            }
        }
        // `/` has no parent.
        assert!(!is_known(Path::new("/"), 1, |_, _| None));
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod host_tests {
    use super::*;
    use crate::observed::{HostDisk, host_fs};
    use crate::vfs::Disk as _;

    /// Where a file system of the kernel's own is mounted, and a path directly
    /// in it. (A container may have `/dev` on the same mount as `/`.)
    const VIRTUAL: (&str, &str) = if cfg!(target_os = "linux") {
        ("/proc", "/proc/version")
    } else {
        ("/dev", "/dev/null")
    };

    fn dev(path: &Path) -> u64 {
        HostDisk.stat(path).unwrap().dev
    }

    /// The type of the file system at `path`, and its mount's options, from
    /// the kernel's table of mounts and not `statfs`: the last mounted at the
    /// longest path above it.
    #[cfg(target_os = "linux")]
    fn independently_known(path: &Path) -> bool {
        use std::os::unix::ffi::OsStringExt as _;
        use std::path::PathBuf;
        let path = host_fs::canonicalize(path).unwrap();
        let table = host_fs::read_to_string("/proc/self/mountinfo").unwrap();
        // `36 35 98:0 /root /mount/point rw,noatime master:1 - ext3 /dev/x rw`
        let mounts = table.lines().map(|line| {
            let (before, after) = line.split_once(" - ").unwrap();
            let escaped = before.split(' ').nth(4).unwrap().as_bytes();
            let mut point = Vec::new();
            let mut i = 0;
            while i < escaped.len() {
                if escaped[i] == b'\\' {
                    let octal = std::str::from_utf8(&escaped[i + 1..i + 4]).unwrap();
                    point.push(u8::from_str_radix(octal, 8).unwrap());
                    i += 4;
                } else {
                    point.push(escaped[i]);
                    i += 1;
                }
            }
            let point = PathBuf::from(std::ffi::OsString::from_vec(point));
            (point, after.split(' ').next().unwrap())
        });
        let above = mounts.filter(|(point, _)| path.starts_with(point));
        let (_, name) = above
            .max_by_key(|(point, _)| point.components().count())
            .unwrap();
        ["ext2", "ext3", "ext4", "xfs", "btrfs", "tmpfs", "overlay"].contains(&name)
    }

    /// The type of the file system at `path`, and whether it is local, as
    /// `mount` prints them for the mount on `path`'s device. (The longest path
    /// above it need not be its mount: `/private` lies on the data volume, by
    /// no mount there.)
    #[cfg(target_os = "macos")]
    fn independently_known(path: &Path) -> bool {
        let table = borzoi_spawn::BoundedCommand::new(std::process::Command::new("/sbin/mount"))
            .timeout(std::time::Duration::from_secs(30))
            .run_ok(format_args!("mount"));
        let table = String::from_utf8(table.stdout).unwrap();
        // `/dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled)`
        let options = table
            .lines()
            .find_map(|line| {
                let (point, options) = line.rsplit_once(" (").unwrap();
                let (_, point) = point.split_once(" on ").unwrap();
                let there = HostDisk.stat(Path::new(point)).ok()?;
                (there.dev == dev(path)).then(|| options.trim_end_matches(')'))
            })
            .unwrap();
        let options: Vec<&str> = options.split(", ").collect();
        ["apfs", "hfs"].contains(&options[0]) && options.contains(&"local")
    }

    /// The class of the file systems the tests run on is what the system's
    /// own table of mounts makes it, whatever that is.
    #[test]
    fn a_mounts_class_is_what_the_table_of_mounts_makes_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("file"), "").unwrap();
        for path in [
            tmp.path(),
            &tmp.path().join("file"),
            Path::new("/"),
            Path::new(env!("CARGO_MANIFEST_DIR")),
        ] {
            let found = Mount {
                dev: dev(path),
                known: independently_known(path),
            };
            assert_eq!(
                look(path, Look::Followed),
                Some(found),
                "{}",
                path.display()
            );
            assert_eq!(HostDisk.mount_is_known(path, found.dev), found.known);
        }
    }

    /// A file system of the kernel's own is looked at, and is unknown.
    #[test]
    fn a_virtual_file_system_is_unknown() {
        let path = Path::new(VIRTUAL.0);
        let dev = dev(path);
        assert_eq!(
            look(path, Look::Followed),
            Some(Mount { dev, known: false })
        );
        assert!(!HostDisk.mount_is_known(path, dev));
    }

    /// Where the path cannot say, its parent does; and where neither is on the
    /// device, or can be asked, nothing is known.
    #[test]
    fn what_cannot_be_looked_at_leaves_it_to_the_parent() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let tmp = tempfile::TempDir::new().unwrap();
        let tmp = host_fs::canonicalize(tmp.path()).unwrap();
        let (dev, known) = (dev(&tmp), look(&tmp, Look::Followed).unwrap().known);
        let at = |name: &str| tmp.join(name);
        std::fs::write(at("file"), "").unwrap();
        std::fs::create_dir(at("dir")).unwrap();
        std::fs::write(at("dir/file"), "").unwrap();
        symlink(at("loop"), at("loop")).unwrap();
        symlink(VIRTUAL.0, at("elsewhere")).unwrap();
        // On an overlay, its device needn't be its directory's.
        #[cfg(target_os = "linux")]
        {
            use crate::read_checks::Probe as _;
            let link = HostDisk.lstat(&at("elsewhere")).unwrap().stamp;
            assert_eq!(
                look(&at("elsewhere"), Look::Link),
                Some(Mount {
                    dev: link.dev,
                    known
                }),
                "a link is on its own mount, and not on that of what it leads to"
            );
        }
        host_fs::make_fifo(&at("fifo"));
        for name in ["file", "dir"] {
            let none = std::fs::Permissions::from_mode(0o000);
            std::fs::set_permissions(at(name), none).unwrap();
        }
        let is_known = |name: &str, dev| HostDisk.mount_is_known(&at(name), dev);
        for name in ["file", "dir", "gone", "loop", "elsewhere", "fifo"] {
            assert_eq!(is_known(name, dev), known, "{name}");
        }
        // Nor can the parent of what is in a directory of no permissions be
        // opened to read; Linux needs no permission to.
        // SAFETY: the call has no precondition.
        let root = unsafe { libc::geteuid() } == 0;
        let parent_says = known && (root || cfg!(target_os = "linux"));
        assert_eq!(is_known("dir/file", dev), parent_says);
        assert!(!is_known("gone/file", dev));
        // A device that nothing is on.
        for name in ["file", "dir", "gone", "fifo"] {
            assert!(!is_known(name, u64::MAX), "{name}");
        }
        assert!(!HostDisk.mount_is_known(Path::new(VIRTUAL.1), dev));
        let all = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(at("dir"), all).unwrap();
    }

    /// `fstatfs` fails at a pipe on macOS, and answers with a file system that
    /// is not listed on Linux.
    #[test]
    fn a_descriptor_on_no_mount_is_unknown() {
        let (reader, _writer) = std::io::pipe().unwrap();
        assert!(!class_of(&File::from(std::os::fd::OwnedFd::from(reader))));
    }

    /// A FIFO is not opened to read, which would let its writer go, nor is a
    /// device: Linux's descriptor is one that opens nothing (`O_PATH`), and
    /// macOS has none.
    #[test]
    fn a_fifo_or_a_device_is_not_opened() {
        let fifo = host_fs::Fifo::new();
        for path in [&*fifo.path, Path::new("/dev/null")] {
            let opened = open(path, Look::Followed);
            #[cfg(target_os = "linux")]
            {
                use std::os::fd::AsRawFd as _;
                let file = opened.unwrap();
                // SAFETY: the descriptor is open while `file` is, and the call
                // reads no further argument.
                let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
                assert!(flags >= 0 && flags & libc::O_PATH != 0, "{flags:#o}");
            }
            #[cfg(target_os = "macos")]
            assert!(opened.is_none(), "{}", path.display());
        }
    }
}
