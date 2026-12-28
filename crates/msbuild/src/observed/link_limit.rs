//! A limit of a test's own on how many links one path may lead through
//! ([`limit_links_below`]).
//!
//! The kernel's limit cannot be tested near on Linux: a walk it restarts, as
//! any mount on the machine can make it do, goes on counting from where it had
//! got to, so a path of more than half as many links as it follows (20 of 40)
//! can fail at any time. So a test of a path too long by its links has a limit
//! of its own, well below that half: what is within it always resolves, and
//! what is not is refused here, with the kernel's error, before the kernel is
//! asked.
//!
//! To count a path's links is to look at each name of it from `/` down, the
//! directories above the test's own among them, and at nothing beside them.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, RwLock};

/// The error of a path that leads through too many links.
pub const ELOOP: i32 = if cfg!(target_os = "macos") { 62 } else { 40 };

static LIMITS: LazyLock<RwLock<HashMap<PathBuf, usize>>> = LazyLock::new(RwLock::default);
/// How many of [`LIMITS`] there are, so that a look where there is none takes
/// no lock.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Have every look of [`crate::observed`] at a path spelt below `root` fail with
/// [`ELOOP`], on any thread, where it leads through more than `limit` links,
/// until the guard is dropped. A look that begins at a directory held open is
/// not one of them. `root` is absolute, as every path below it then is.
pub fn limit_links_below(root: &Path, limit: usize) -> LinkLimit {
    assert!(root.is_absolute(), "{} is absolute", root.display());
    let other = LIMITS.write().unwrap().insert(root.to_path_buf(), limit);
    assert_eq!(other, None, "one limit at a time below {}", root.display());
    HELD.fetch_add(1, Ordering::SeqCst);
    LinkLimit {
        root: root.to_path_buf(),
    }
}

/// Holds a limit until it is dropped ([`limit_links_below`]).
#[must_use]
pub struct LinkLimit {
    root: PathBuf,
}

impl Drop for LinkLimit {
    fn drop(&mut self) {
        LIMITS.write().unwrap().remove(&self.root);
        HELD.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `Err` where a test's limit refuses `path`, its last name followed, as
/// `stat` and `open` follow it.
pub fn check(path: &Path) -> io::Result<()> {
    check_links(path, true)
}

/// `Err` where a test's limit refuses the entry at `path`, its last name not
/// followed, as `lstat` and `readlink` do not: unless a separator or a `.` comes
/// after it, for which they do.
pub fn check_entry(path: &Path) -> io::Result<()> {
    let path_bytes = path.as_os_str().as_encoded_bytes();
    let last = path_bytes.rsplit(|&byte| byte == b'/').next();
    check_links(path, matches!(last, Some(b"" | b".")))
}

fn check_links(path: &Path, follow: bool) -> io::Result<()> {
    if HELD.load(Ordering::SeqCst) == 0 {
        return Ok(());
    }
    let limit = {
        let limits = LIMITS.read().unwrap();
        path.ancestors().find_map(|root| limits.get(root).copied())
    };
    match limit {
        Some(limit) if leads_through_more_than(path, follow, limit) => {
            Err(io::Error::from_raw_os_error(ELOOP))
        }
        _ => Ok(()),
    }
}

/// Whether the kernel, looking the absolute `path` up, would follow more than
/// `limit` links before it came to the end, the last name followed if `follow`,
/// or to a name it cannot pass.
#[allow(clippy::disallowed_methods)]
fn leads_through_more_than(path: &Path, follow: bool, limit: usize) -> bool {
    let names = |path: &Path| -> Vec<OsString> {
        let names = path.components().filter(|name| *name != Component::RootDir);
        names.map(|name| name.as_os_str().to_owned()).collect()
    };
    let mut todo: VecDeque<OsString> = names(path).into();
    let mut at = PathBuf::from("/");
    let mut links = 0;
    while let Some(name) = todo.pop_front() {
        if name == ".." {
            at.pop();
            continue;
        }
        let next = at.join(name);
        let Ok(meta) = std::fs::symlink_metadata(&next) else {
            return false;
        };
        if !meta.is_symlink() {
            if !meta.is_dir() {
                return false;
            }
            at = next;
            continue;
        }
        if todo.is_empty() && !follow {
            return false;
        }
        links += 1;
        if links > limit {
            return true;
        }
        let Ok(target) = std::fs::read_link(&next) else {
            return false;
        };
        if target.is_absolute() {
            at = PathBuf::from("/");
        }
        for name in names(&target).into_iter().rev() {
            todo.push_front(name);
        }
    }
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::*;
    use super::*;
    use crate::observed::host_fs;
    use std::collections::BTreeSet;

    /// Past what either kernel follows (32 on macOS, 40 on Linux), whatever a
    /// walk does.
    const PAST_THE_KERNEL: usize = 45;
    /// The test's own limit.
    const OWN: usize = 8;

    /// `root/way`, which leads through `links` links to a directory of a file
    /// `file`, a directory `dir` and a link `link` to the file.
    fn lay(root: &Path, links: usize) -> PathBuf {
        use std::os::unix::fs::symlink;
        let real = root.join("real");
        std::fs::create_dir_all(real.join("dir")).unwrap();
        std::fs::write(real.join("file"), "<A/>").unwrap();
        symlink(real.join("file"), real.join("link")).unwrap();
        let mut to = real;
        for i in 1..=links {
            let next = root.join(format!("way{i}"));
            symlink(&to, &next).unwrap();
            to = next;
        }
        std::fs::rename(&to, root.join("way")).unwrap();
        root.join("way")
    }

    /// What one entry point answers for a path, as text.
    type Asked = fn(&Observer, &Path) -> String;

    /// Every function of [`crate::observed`] that looks a path up, by name.
    const ENTRY_POINTS: [(&str, Asked); 20] = [
        ("read_to_string", |o, p| {
            format!("{:?}", read_to_string(o, p))
        }),
        ("read_document", |o, p| {
            format!("{:?}", read_document(o, p).map(|parsed| parsed.is_ok()))
        }),
        ("kind", |o, p| format!("{:?}", kind(o, p))),
        ("link_kind", |o, p| format!("{:?}", link_kind(o, p))),
        ("is_file", |o, p| is_file(o, p).to_string()),
        ("is_dir", |o, p| is_dir(o, p).to_string()),
        ("exists", |o, p| exists(o, p).to_string()),
        ("read_dir", |o, p| format!("{:?}", read_dir(o, p))),
        ("canonicalize", |o, p| format!("{:?}", canonicalize(o, p))),
        ("identity", |o, p| format!("{:?}", identity(o, p))),
        ("modified_at", |o, p| format!("{:?}", modified_at(o, p))),
        ("modified_after", |o, p| {
            format!("{:?}", modified_after(o, p, 0))
        }),
        ("stat", |o, p| format!("{:?}", stat(o, p))),
        ("stat_for_cache", |o, p| {
            format!("{:?}", stat_for_cache(o, p).map(|stat| *stat.stamp()))
        }),
        ("read_stamped", |o, p| format!("{:?}", read_stamped(o, p))),
        ("read_stamped_whole", |o, p| {
            format!("{:?}", read_stamped_whole(o, p))
        }),
        ("read_prefix", |o, p| format!("{:?}", read_prefix(o, p, 2))),
        ("read_stamped_now", |_, p| {
            format!("{:?}", read_stamped_now(p))
        }),
        ("racy_content_now", |_, p| {
            format!("{:?}", racy_content_now(p, bytes_digest(b"<A/>")))
        }),
        ("open_regular", |_, p| {
            let opened = open_regular(p).map(|(_, meta)| meta.len());
            format!("{:?}", opened.map_err(|error| error.raw_os_error()))
        }),
    ];

    /// Those that look no path up themselves, or are what the others are asked
    /// again through, which the test asks of each read recorded.
    const OTHERS: [&str; 4] = [
        // Given the file open.
        "opened_for_cache",
        // Given the answer by its caller.
        "hostfxr",
        // `stat`'s, uncounted.
        "stamp_now",
        "answer_now",
    ];

    /// Every entry point refuses a path that leads through one link more than a
    /// test's own limit just as it does one past the kernel's: with the same
    /// answer, and the same reads recorded, which a later look answers alike. A
    /// path at the limit is answered as with no limit.
    #[test]
    fn every_entry_point_refuses_past_the_limit_as_past_the_kernels() {
        let source = include_str!("../observed.rs");
        let named: BTreeSet<&str> = source
            .split("\npub fn ")
            .skip(1)
            .filter(|function| {
                let signature = function.split('{').next().unwrap();
                signature.contains("&Path") || signature.contains("&'a Path")
            })
            .map(|function| function.split(['(', '<']).next().unwrap())
            .collect();
        let asked = ENTRY_POINTS.iter().map(|(name, _)| *name);
        assert_eq!(named, asked.chain(OTHERS).collect(), "a function is missed");

        let tmp = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let laid = |name: &str, links: usize| {
            let root = root.join(name);
            std::fs::create_dir(&root).unwrap();
            let way = lay(&root, links);
            (root, way)
        };
        let (_, past_kernel) = laid("past-the-kernel", PAST_THE_KERNEL);
        let (past, past_own) = laid("past", OWN + 1);
        let (at, at_own) = laid("at", OWN);
        // A stamp is racy until it settles, however long the test takes.
        let shown = |text: String| text.replace("racy: true", "racy: false");
        let asked = |name: &str, ask: Asked, path: &Path| {
            let observer = Observer::new();
            let answer = ask(&observer, path);
            let reads = observer.finish().0;
            for read in reads.reads() {
                let again = answer_now(&read.path, &read.observation);
                let recorded = shown(format!("{:?}", Some(&read.observation)));
                assert_eq!(shown(format!("{again:?}")), recorded, "{name}, again");
            }
            let recorded: Vec<&Observation> =
                reads.reads().iter().map(|read| &read.observation).collect();
            (shown(answer), shown(format!("{recorded:?}")))
        };
        let unlimited: Vec<_> = ENTRY_POINTS
            .iter()
            .flat_map(|(name, ask)| ["file", "dir"].map(|end| asked(name, *ask, &at_own.join(end))))
            .collect();
        let _limits = [limit_links_below(&past, OWN), limit_links_below(&at, OWN)];
        let mut unlimited = unlimited.into_iter();
        for (name, ask) in ENTRY_POINTS {
            let mut found = false;
            for end in ["file", "dir"] {
                let refused = asked(name, ask, &past_own.join(end));
                let kernels = asked(name, ask, &past_kernel.join(end));
                assert_eq!(refused, kernels, "{name} of a {end}, past the limit");
                let within = asked(name, ask, &at_own.join(end));
                assert_eq!(
                    Some(&within),
                    unlimited.next().as_ref(),
                    "{name} of a {end}"
                );
                found |= within != refused;
            }
            assert!(found, "{name} is told of nothing at the limit");
        }
        assert_eq!(
            stamp_now(&past_own.join("file")),
            stamp_now(&past_kernel.join("file"))
        );
        // The last name's own link counts only where it is followed.
        let link = at_own.join("link");
        assert_eq!(link_kind(&Observer::new(), &link), Ok(EntryKind::Symlink));
        assert_eq!(
            kind(&Observer::new(), &link),
            kind(&Observer::new(), &past_kernel.join("file"))
        );
    }

    /// A limit is of the paths below its root, and is let go with its guard.
    #[test]
    fn a_limit_is_held_below_its_root_until_it_is_dropped() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let ways = ["a", "b"].map(|name| {
            std::fs::create_dir(root.join(name)).unwrap();
            lay(&root.join(name), 1)
        });
        let refused = || ways.each_ref().map(|way| check(way).is_err());
        let a = limit_links_below(&root.join("a"), 0);
        assert_eq!(refused(), [true, false]);
        let _b = limit_links_below(&root.join("b"), 0);
        assert_eq!(refused(), [true, true]);
        drop(a);
        assert_eq!(refused(), [false, true]);
    }

    #[test]
    #[should_panic(expected = "demo is absolute")]
    fn a_limit_is_below_an_absolute_root() {
        let _limit = limit_links_below(Path::new("demo"), 0);
    }

    /// The names of [`tree`], one that is in none, and what else a path can have
    /// for a name.
    const NAMES: [&str; 8] = ["dir", "file", "to-dir", "to-file", "missing", "..", ".", ""];

    /// A directory at `root`, and one in it, each of a directory, a file, and a
    /// link to either, one relative and one absolute. Each link is a chain of
    /// `links`.
    fn tree(root: &Path, links: usize) {
        use std::os::unix::fs::symlink;
        for dir in [root.to_path_buf(), root.join("dir")] {
            std::fs::create_dir_all(dir.join("dir")).unwrap();
            std::fs::write(dir.join("file"), "").unwrap();
            for (name, target) in [
                ("to-dir", PathBuf::from("dir")),
                ("to-file", root.join("file")),
            ] {
                let mut to = target;
                for i in 1..links {
                    let next = format!("{name}-{i}");
                    symlink(&to, dir.join(&next)).unwrap();
                    to = PathBuf::from(next);
                }
                symlink(&to, dir.join(name)).unwrap();
            }
        }
    }

    /// Which links a look follows is the kernel's, for every path of up to four
    /// [`NAMES`]. With a limit of none, a path is refused if it follows any: as
    /// the kernel refuses the same path of a tree each of whose links is a chain
    /// too long for it.
    ///
    /// No path leaves the test's own directory, so what else is in the one that
    /// holds it decides nothing. Of the directories above it, a look asks only
    /// what each on its own path is.
    #[test]
    fn a_look_follows_the_links_the_kernel_does() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        // As far down as a path has names, each of which can be `..`.
        let [one, chains] = ["one/1/2/3", "chains/1/2/3"].map(|tree| root.join(tree));
        let mut paths = vec![String::new()];
        for from in [0, 1, 9, 73] {
            let longer: Vec<String> = paths[from..]
                .iter()
                .flat_map(|path| NAMES.map(|name| format!("{path}/{name}")))
                .collect();
            paths.extend(longer);
        }
        assert_eq!(paths.len(), 1 + 8 + 64 + 512 + 4096);
        // By the names alone, before anything is looked at. A link here leads to
        // what is beside it, so it goes one down as any other name does; or to
        // a file, which nothing comes after.
        for (tree, path) in [&one, &chains]
            .into_iter()
            .flat_map(|t| paths.iter().map(move |p| (t, p)))
        {
            let mut depth = tree.strip_prefix(&root).unwrap().components().count();
            for name in path.split('/') {
                depth = match name {
                    "" | "." => Some(depth),
                    ".." => depth.checked_sub(1),
                    _ => Some(depth + 1),
                }
                .unwrap_or_else(|| panic!("{path:?} leaves the test's directory"));
            }
        }
        tree(&one, 1);
        tree(&chains, PAST_THE_KERNEL);
        let _limit = limit_links_below(&root.join("one"), 0);
        let (mut refused, mut passed) = (0, 0);
        for path in &paths {
            let at = |root: &Path| PathBuf::from(format!("{}{path}", root.display()));
            let too_many = |looked: io::Result<std::fs::Metadata>| {
                looked.is_err_and(|error| error.raw_os_error() == Some(ELOOP))
            };
            let kernels = [
                too_many(host_fs::metadata(at(&chains))),
                too_many(host_fs::symlink_metadata(at(&chains))),
            ];
            let ours = [check(&at(&one)).is_err(), check_entry(&at(&one)).is_err()];
            assert_eq!(ours, kernels, "stat and lstat of {path:?}");
            refused += usize::from(ours[0]);
            passed += usize::from(!ours[0]);
        }
        assert!(refused > 1000 && passed > 1000, "{refused}, {passed}");
    }
}
