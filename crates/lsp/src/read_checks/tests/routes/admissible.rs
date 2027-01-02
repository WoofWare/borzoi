//! Which runs of the model the properties of [`super`] speak of: those in which what
//! `docs/incremental-lsp-plan.md` takes for granted holds ([`admissible`]).

use super::*;

/// What a run does that the plan doesn't cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LeftOut {
    /// An installed version changed in place (D3).
    InPlace,
    /// What a link in a version leads to, outside it, changed ("Not covered").
    Outside,
    /// Something changed on a mount whose stamps don't show it, and no event came (D1).
    Untold,
    /// On a mount that's known, a file took the place of a DLL that was read, with its whole
    /// stamp and other bytes (D1).
    SameStamp,
    /// A file system was mounted ("Not covered").
    Mounted,
}

/// What an entry is: which one, whether links in it can be followed, and what it holds. Its
/// device and inode don't say which one it is, as a new entry can have a dead one's.
type What = (u64, bool, Node);

/// An installed version, as it was when it was read.
#[derive(Clone, Debug)]
pub(super) struct Installed {
    /// Its directory ([`Entry::born`]), wherever that is now.
    pub(super) directory: u64,
    /// Everything in it, by its path from there.
    inside: BTreeMap<PathBuf, What>,
    /// For each link in it whose way isn't all in it, or on the way to [`Installed::name`]:
    /// the rest of that way, and everything where it ends. A directory that it only passes
    /// through counts for which one it is, and not for its entries.
    outside: BTreeMap<PathBuf, BTreeMap<PathBuf, Option<What>>>,
    /// The path that the version is read by.
    name: PathBuf,
    /// For each file that was read as a DLL, by its path below the version, its stamp and its
    /// bytes. A link in the version may lead to it.
    dlls: BTreeMap<PathBuf, (Stamp, Vec<u8>)>,
}

/// The paths of the entries looked up to resolve `path`, and where it ends, if it's followed
/// to its end.
fn way(model: &Model, path: &Path) -> (Vec<PathBuf>, Option<PathBuf>) {
    let segments = |path: &Path| -> Vec<std::ffi::OsString> {
        let names = path.components().rev();
        let names = names.filter(|name| *name != std::path::Component::RootDir);
        names.map(|name| name.as_os_str().to_os_string()).collect()
    };
    let mut passed = vec![PathBuf::from("/")];
    let mut current = PathBuf::from("/");
    let mut rest = segments(path);
    let mut links = 0;
    while let Some(name) = rest.pop() {
        if name == ".." {
            current.pop();
            continue;
        }
        let next = current.join(&name);
        passed.push(next.clone());
        match model.entries.get(&next).map(|entry| &entry.node) {
            // More than the model follows.
            Some(Node::Link(_)) if links == 8 => return (passed, None),
            Some(Node::Link(target)) => {
                links += 1;
                rest.extend(segments(target));
                if target.is_absolute() {
                    current = PathBuf::from("/");
                }
            }
            Some(_) => current = next,
            None => return (passed, None),
        }
    }
    (passed, Some(current))
}

fn what(entry: &Entry) -> What {
    (entry.born, entry.protected, entry.node.clone())
}

impl Installed {
    /// The version that `name` leads to. `None` if it leads to no directory.
    pub(super) fn at(model: &Model, name: &Path) -> Option<Installed> {
        let at = model.resolve(name, true).ok()?;
        let entry = &model.entries[&at];
        matches!(entry.node, Node::Dir).then(|| Installed::of(model, entry.born, name))?
    }

    /// The version whose directory is `directory`. `None` if it's gone.
    fn of(model: &Model, directory: u64, name: &Path) -> Option<Installed> {
        let mut entries = model.entries.iter();
        let (at, _) = entries.find(|(_, entry)| entry.born == directory)?;
        let (to_it, _) = way(model, name);
        let mut inside = BTreeMap::new();
        let mut outside = BTreeMap::new();
        for (path, entry) in &model.entries {
            let Ok(below) = path.strip_prefix(at) else {
                continue;
            };
            inside.insert(below.to_path_buf(), what(entry));
            if matches!(entry.node, Node::Link(_)) {
                let mut reached = BTreeMap::new();
                let elsewhere = |path: &Path| !path.starts_with(at);
                let passed = |path: &Path| to_it.iter().any(|step| step == path);
                let mut links = vec![path.clone()];
                while let Some(link) = links.pop() {
                    let (steps, end) = way(model, &link);
                    for step in steps {
                        if elsewhere(&step) && !passed(&step) && !reached.contains_key(&step) {
                            let entry = model.entries.get(&step);
                            let which = entry.map(|entry| match what(entry) {
                                (born, protected, Node::File(_)) => (born, protected, Node::Dir),
                                what => what,
                            });
                            reached.insert(step, which);
                        }
                    }
                    let Some(end) = end.filter(|end| elsewhere(end)) else {
                        continue;
                    };
                    for (path, entry) in &model.entries {
                        if path.starts_with(&end) && elsewhere(path) {
                            let known = reached.insert(path.clone(), Some(what(entry)));
                            if known.is_none() && matches!(entry.node, Node::Link(_)) {
                                links.push(path.clone());
                            }
                        }
                    }
                }
                if !reached.is_empty() {
                    outside.insert(below.to_path_buf(), reached);
                }
            }
        }
        Some(Installed {
            directory,
            inside,
            outside,
            name: name.to_path_buf(),
            dlls: BTreeMap::new(),
        })
    }

    /// The version, if each of [`PATHS`] below [`Installed::name`] where there's a file was read
    /// as a DLL.
    pub(super) fn of_dlls(mut self, model: &Model) -> Installed {
        for path in PATHS.map(Path::new) {
            if let Ok(below) = path.strip_prefix(&self.name)
                && let (Ok(stamp), Ok(bytes)) = (model.stamp(path), model.bytes(path))
            {
                self.dlls.insert(below.to_path_buf(), (stamp, bytes));
            }
        }
        self
    }

    /// Take the version's own files as they are now, if it's on a mount that isn't known. An
    /// event that comes after they change there has them read again, and so a change that an
    /// event follows is covered. What a link leads to outside the version isn't, unless it's
    /// the link that changed.
    pub(super) fn told(&mut self, model: &Model) {
        let Some(now) = Installed::of(model, self.directory, &self.name) else {
            return;
        };
        let mut entries = model.entries.values();
        let itself = entries.find(|entry| entry.born == self.directory).unwrap();
        if model.quiet.contains(&itself.dev) {
            let then = std::mem::replace(&mut self.inside, now.inside);
            let inside = &self.inside;
            self.outside
                .retain(|link, _| then.get(link) == inside.get(link));
            for (link, reached) in now.outside {
                self.outside.entry(link).or_insert(reached);
            }
        }
    }
}

/// Is this a run that the plan speaks of, as far as it has come? `installed` are the versions
/// that it has read, or trusts, and the disk is as `model` has it:
///
/// - **D1.** A change moves a stamp, or an event tells of it: [`Model::untold`]. On a mount
///   that's known, a file's whole stamp says which one it is. A text that an event names is read
///   again all the same, and so this only leaves out runs that read DLLs.
/// - **D3.** While a version's directory is there, at its place or moved away, nothing in it
///   changes, its permissions included. Another directory in its place, whatever its inode, is
///   another version.
/// - **Not covered: what a link in a version leads to outside it.** So nothing there changes
///   either.
/// - **Not covered: a mount made on the way.** Every entry is on a mount that was there.
///
/// D2 says what a value is a function of, and nothing of the disk. The plan's other exclusions
/// can't come up here: the model's real paths are spelt as they were asked for, and no env or
/// cached DLL is part of it.
pub(super) fn admissible<'a>(
    model: &Model,
    installed: impl IntoIterator<Item = &'a Installed>,
) -> Result<(), LeftOut> {
    for then in installed {
        for (below, (stamp, bytes)) in &then.dlls {
            let path = then.name.join(below);
            let same = model.stamp(&path).is_ok_and(|now| now == *stamp);
            if same
                && !model.quiet.contains(&stamp.dev)
                && !model.bytes(&path).is_ok_and(|now| now == *bytes)
            {
                return Err(LeftOut::SameStamp);
            }
        }
        let Some(now) = Installed::of(model, then.directory, &then.name) else {
            continue;
        };
        if now.inside != then.inside {
            return Err(LeftOut::InPlace);
        }
        let mut outside = then.outside.iter();
        if outside.any(|(link, reached)| now.outside.get(link) != Some(reached)) {
            return Err(LeftOut::Outside);
        }
    }
    if model.untold {
        return Err(LeftOut::Untold);
    }
    let mounted = |entry: &Entry| !model.mounts.contains(&entry.dev);
    if model.entries.values().any(mounted) {
        return Err(LeftOut::Mounted);
    }
    assert!(model.canonical_spells_as_asked);
    Ok(())
}

/// Each condition, by changes that keep it and changes that don't.
#[test]
fn what_is_left_out_is_what_the_plan_leaves_out() {
    use LeftOut::{InPlace, Outside};
    let quietly = |op| Op::Stealth(Box::new(op), Report::PLAIN);
    // `/w/a` is the version, `/w/a/b/x` is a file in it, and `/w/c/a` a link to it.
    let (version, b, c, x, in_it, y, link, z) = (1, 2, 3, 4, 6, 8, 9, 12);
    /// Its name, the changes before the version is read, those after, and if it's left out.
    type Case = (&'static str, Vec<Op>, Vec<Op>, Result<(), LeftOut>);
    let cases: Vec<Case> = vec![
        ("nothing", vec![], vec![], Ok(())),
        ("a file", vec![], vec![Op::Write(in_it)], Err(InPlace)),
        ("one less", vec![], vec![Op::Remove(in_it)], Err(InPlace)),
        ("one more", vec![], vec![Op::File(5)], Err(InPlace)),
        (
            "its permissions",
            vec![],
            vec![Op::Protect(2, true)],
            Err(InPlace),
        ),
        (
            "silently",
            vec![],
            vec![quietly(Op::Write(in_it))],
            Err(InPlace),
        ),
        (
            "moved away, and changed there",
            vec![],
            vec![Op::MoveAndLink(version), Op::WriteThrough(in_it)],
            Err(InPlace),
        ),
        ("moved away", vec![], vec![Op::MoveAndLink(version)], Ok(())),
        ("gone", vec![], vec![Op::Remove(version)], Ok(())),
        (
            "another in its place, with its inodes",
            vec![Op::ReuseInodes],
            vec![Op::ReplaceRewritten(version, in_it)],
            Ok(()),
        ),
        (
            "a folder in it replaced, with its inode",
            vec![Op::ReuseInodes],
            vec![Op::Remove(b), Op::Dir(b), Op::File(in_it)],
            Err(InPlace),
        ),
        (
            "beside it",
            vec![],
            vec![Op::Write(x), Op::Remove(c)],
            Ok(()),
        ),
        (
            "what a link in it leads to",
            vec![Op::Link(y, x)],
            vec![Op::Write(x)],
            Err(Outside),
        ),
        (
            "what's in the folder that a link in it leads to",
            vec![Op::File(7), Op::Link(y, c)],
            vec![Op::Write(7)],
            Err(Outside),
        ),
        (
            "what comes to be where a link in it leads",
            vec![Op::Link(y, z)],
            vec![Op::File(z)],
            Err(Outside),
        ),
        (
            "a link outside it, that one in it passes through",
            vec![Op::Link(y, link)],
            vec![Op::Relink(link, x)],
            Err(Outside),
        ),
        (
            "beside what a link in it leads to",
            vec![Op::File(7), Op::Link(y, 7)],
            vec![Op::Remove(link)],
            Ok(()),
        ),
        (
            "moved away, with a link to a folder in it",
            vec![Op::Link(y, b)],
            vec![Op::MoveAndLink(version)],
            Ok(()),
        ),
    ];
    for (case, before, after, expected) in cases {
        let mut model = Model::new(1);
        for op in base_tree().iter().chain(&before) {
            model.apply(op);
        }
        let installed = Installed::at(&model, Path::new(VERSION)).unwrap();
        assert_eq!(admissible(&model, [&installed]), Ok(()), "{case}, before");
        for op in &after {
            model.apply(op);
        }
        // An event comes.
        model.untold = false;
        assert_eq!(admissible(&model, [&installed]), expected, "{case}");
    }

    let mut model = Model::new(1);
    base_tree().iter().for_each(|op| model.apply(op));
    place(&mut model, Place::Mounted);
    let mut installed = Installed::at(&model, Path::new(VERSION)).unwrap();
    model.apply(&Op::Write(in_it));
    assert_eq!(admissible(&model, [&installed]), Err(InPlace));
    installed.told(&model);
    assert_eq!(admissible(&model, [&installed]), Err(LeftOut::Untold));
    model.untold = false;
    assert_eq!(admissible(&model, [&installed]), Ok(()));
    // A link in it that leads outside goes, and then one is there that leads outside.
    for (op, outside) in [
        (Op::Link(y, x), Ok(())),
        (Op::Write(x), Err(Outside)),
        (Op::Write(x), Ok(())),
        (Op::Remove(y), Ok(())),
        (Op::Link(y, link), Ok(())),
        (Op::Relink(link, x), Err(Outside)),
    ] {
        model.apply(&op);
        installed.told(&model);
        model.untold = false;
        assert_eq!(admissible(&model, [&installed]), outside, "{op:?}");
    }
    // Another file, with the stamp of the one that was read.
    for (quiet, dlls, expected) in [
        (false, false, Ok(())),
        (false, true, Err(LeftOut::SameStamp)),
        (true, true, Ok(())),
    ] {
        let mut model = Model::new(1);
        base_tree().iter().for_each(|op| model.apply(op));
        if quiet {
            model.quiet.insert(1);
        }
        // The file is one that a link in the version leads to.
        model.apply(&Op::ReuseInodes);
        model.apply(&Op::MoveAndLink(b));
        let mut installed = Installed::at(&model, Path::new(VERSION)).unwrap();
        if dlls {
            installed = installed.of_dlls(&model);
        }
        let file = path(in_it);
        let stamp = model.stamp(&file).unwrap();
        model.apply(&Op::Replace(version, x));
        model.apply(&quietly(Op::WriteThrough(in_it)));
        model.untold = false;
        assert_eq!(model.stamp(&file).unwrap(), stamp);
        assert_eq!(
            admissible(&model, [&installed]),
            expected,
            "{quiet}, {dlls}"
        );
    }
    let installed = Installed::at(&model, Path::new(VERSION)).unwrap();
    model.entries.get_mut(Path::new("/w")).unwrap().dev = 3;
    assert_eq!(admissible(&model, [&installed]), Err(LeftOut::Mounted));
}
