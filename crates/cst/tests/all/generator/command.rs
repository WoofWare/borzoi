//! The command that generates a project's files (`borzoi_generate::execute`), on a disk.
//!
//! A project's generated files are there or not, right or wrong, before the command is run; and
//! each file and directory that it looks at is in every state of `hostile::fs`. Whatever is
//! there, a run is held to the same few laws ([`OnDisk::refused`], [`OnDisk::done`]). Another
//! run is made between any two times that one touches the disk.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use borzoi_generate::{
    Arguments, BadArguments, Done, Run, SourcePath, execute, execute_among_others,
};
use borzoi_oracle_harness::hostile::fs::{HostileFs, State};
use borzoi_oracle_harness::hostile::name::Rendered;
use borzoi_oracle_harness::hostile::{coverage, name};
use proptest::prelude::*;

use super::generate::{FILES, FIXTURE, SOURCES, output, project};

const MANIFEST: &str = "P.fsproj.doggerel.toml";

/// A project on disk, in `project` of a tree of its own.
struct OnDisk {
    fs: HostileFs,
    manifest: PathBuf,
}

impl OnDisk {
    /// A project of the manifest `text`, with what it is generated from, and nothing generated.
    fn new(text: &str) -> OnDisk {
        let on_disk = OnDisk::without(text, None);
        on_disk.expect("nothing is hostile")
    }

    /// The same, with one of its files in a state of its own. `None` if the platform has none.
    fn without(
        text: &str,
        hostile: Option<(&str, State)>,
    ) -> Result<OnDisk, borzoi_oracle_harness::hostile::fs::Unmakeable> {
        let fs = HostileFs::new();
        fs::create_dir(fs.tree().join("project")).unwrap();
        let manifest = fs.tree().join("project").join(MANIFEST);
        let on_disk = OnDisk { fs, manifest };
        let own = [(MANIFEST, text.as_bytes()), ("g.wasm", &FIXTURE[..])];
        let sources = SOURCES.iter().map(|(path, text)| (*path, text.as_bytes()));
        for (path, contents) in own.into_iter().chain(sources) {
            match hostile {
                Some((name, state)) if name == path => {
                    on_disk.place(name, state, contents)?;
                }
                _ => on_disk.put(path, contents),
            }
        }
        Ok(on_disk)
    }

    fn place(
        &self,
        path: &str,
        state: State,
        contents: &[u8],
    ) -> Result<(), borzoi_oracle_harness::hostile::fs::Unmakeable> {
        let path = Path::new("project").join(path);
        let name = path.file_name().unwrap().to_str().unwrap();
        let name = Rendered::from_bytes(name);
        self.fs
            .place(path.parent().unwrap(), &name, state, contents)?;
        Ok(())
    }

    fn path(&self, path: &str) -> PathBuf {
        self.fs.tree().join("project").join(path)
    }

    fn put(&self, path: &str, contents: &[u8]) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn allow(&self, path: &str, mode: u32) {
        fs::set_permissions(self.path(path), fs::Permissions::from_mode(mode)).unwrap();
    }

    fn run(&self, check: bool) -> Done {
        let manifest = self.manifest.clone();
        execute(&Run { check, manifest })
    }

    /// The errors of a run, each without the manifest that starts it.
    fn errors(&self, done: &Done) -> Vec<String> {
        let start = format!("{}: error: ", self.manifest.display());
        let mut errors: Vec<String> = Vec::new();
        for line in done.errors.lines() {
            match line.strip_prefix(&start) {
                Some(error) => errors.push(error.to_owned()),
                // What is no TOML is shown beneath its error.
                None => {
                    let error = errors.last_mut().expect(line);
                    error.push('\n');
                    error.push_str(line);
                }
            }
        }
        errors
    }

    /// The errors of a run that has some, each without the manifest that starts it. Nothing on
    /// disk is changed by it, nor made and removed again.
    fn refused(&self, check: bool) -> Vec<String> {
        let before = self.everything();
        let done = self.run(check);
        assert_eq!(done.said, "", "{}", done.errors);
        assert!(self.everything() == before, "changed: {}", done.errors);
        let errors = self.errors(&done);
        assert!(!errors.is_empty());
        errors
    }

    /// Generates, which is to succeed. What is said to be written is what was, and all is as
    /// [`is_done`](Self::is_done) has it. Gives what was said.
    fn done(&self) -> Vec<String> {
        let before = self.everything();
        let done = self.run(false);
        assert_eq!(done.errors, "");
        let after = self.everything();
        let mut said = BTreeSet::new();
        for line in done.said.lines() {
            let file = self.path(line.strip_prefix("wrote ").expect(line));
            assert!(said.insert(file), "{line} twice");
        }
        let changed = after
            .iter()
            .filter(|(path, now)| before.get(*path) != Some(*now));
        let changed = changed.filter(|(_, now)| now.kind != Kind::Directory);
        assert_eq!(
            changed
                .map(|(path, _)| path.clone())
                .collect::<BTreeSet<_>>(),
            said
        );
        assert!(
            before.keys().all(|path| after.contains_key(path)),
            "something is gone"
        );
        self.is_done();
        done.said.lines().map(str::to_owned).collect()
    }

    /// There is nothing to do: a check passes, and generating changes nothing. And the names on
    /// disk are the manifest's, letter for letter, with nothing beside them.
    fn is_done(&self) {
        let before = self.everything();
        for check in [true, false] {
            assert_eq!(self.run(check), Done::default());
        }
        assert!(self.everything() == before, "written again");
        let Ok(manifest) =
            borzoi_generate::Manifest::read(&fs::read_to_string(&self.manifest).unwrap())
        else {
            panic!("it was read");
        };
        let directory = manifest.directory().as_str();
        let names = |path: &Path| -> BTreeSet<String> {
            let names = fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name());
            let names = names.filter(|name| !name.as_encoded_bytes().starts_with(b"."));
            names
                .map(|name| name.to_string_lossy().into_owned())
                .collect()
        };
        let outputs = manifest
            .outputs()
            .iter()
            .map(|output| output.file.as_str().to_owned());
        let outputs: BTreeSet<String> = outputs.collect();
        if !outputs.is_empty() {
            let mut parent = self.path("");
            for component in directory.split('/') {
                assert!(names(&parent).contains(component), "{component}");
                parent.push(component);
            }
            assert_eq!(names(&parent), outputs);
        }
    }

    /// Everything in the tree and beside it, following no link and reading what can be.
    fn everything(&self) -> BTreeMap<PathBuf, Entry> {
        let mut all = BTreeMap::new();
        let mut left = vec![self.fs.tree().to_owned(), self.fs.aside().to_owned()];
        while let Some(directory) = left.pop() {
            // One that cannot be listed is still an entry of the one above it.
            for entry in fs::read_dir(directory).into_iter().flatten() {
                let path = entry.unwrap().path();
                // In a directory that can only be listed, nothing more is known.
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                let kind = if metadata.is_dir() {
                    left.push(path.clone());
                    Kind::Directory
                } else if metadata.is_file() {
                    Kind::File(fs::read(&path).ok())
                } else if metadata.is_symlink() {
                    Kind::Link(fs::read_link(&path).unwrap())
                } else {
                    Kind::Other
                };
                let entry = Entry {
                    kind,
                    inode: metadata.ino(),
                    mode: metadata.mode(),
                    modified: metadata.modified().unwrap(),
                };
                all.insert(path, entry);
            }
        }
        all
    }
}

/// What is at a path. That of a directory is modified when something in it is made, renamed or
/// removed.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    inode: u64,
    mode: u32,
    modified: SystemTime,
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// With what it holds, if it can be read.
    File(Option<Vec<u8>>),
    Directory,
    /// With where it leads.
    Link(PathBuf),
    Other,
}

/// What an output is before the command is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    Missing,
    /// It has a line more.
    Longer,
    /// It has another first character, and the length that it is to have.
    Another,
    Right,
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// The command's life. A check says which outputs are not as they are to be, and writes
    /// nothing; generating writes those and touches no other file; and then a check passes
    /// and generating again does nothing.
    #[test]
    fn what_is_written_is_what_differed(
        project in project(),
        before in prop::array::uniform4(prop::sample::select(vec![
            Before::Missing,
            Before::Longer,
            Before::Another,
            Before::Right,
        ])),
    ) {
        let on_disk = OnDisk::new(&project.manifest(0));
        let count = project.made_from.len();
        let mut wanted = BTreeMap::new();
        let mut differ = Vec::new();
        for i in 0..count {
            let (file, text) = (format!("Gen/{}", FILES[i]), project.expected(i));
            match before[i] {
                Before::Missing => differ.push(format!("{file} is not generated yet")),
                Before::Longer | Before::Another => {
                    let wrong = if before[i] == Before::Longer {
                        format!("{text}\n")
                    } else {
                        format!("?{}", &text[1..])
                    };
                    on_disk.put(&file, wrong.as_bytes());
                    differ.push(format!("{file} is out of date"));
                }
                Before::Right => on_disk.put(&file, text.as_bytes()),
            }
            wanted.insert(on_disk.path(&file), text);
        }
        differ.sort();
        if !differ.is_empty() {
            prop_assert_eq!(&on_disk.refused(true), &differ);
        }

        let written = differ.iter().map(|line| format!("wrote {}", line.split(' ').next().unwrap()));
        prop_assert_eq!(on_disk.done(), written.collect::<Vec<_>>());
        for (path, text) in wanted {
            prop_assert_eq!(fs::read_to_string(path).unwrap(), text);
        }
    }
}

fn one_output() -> String {
    one_output_in("Gen")
}

fn one_output_in(directory: &str) -> String {
    format!(
        "version = 1\ndirectory = {directory:?}\n{}",
        output("A.fs", &[("a", "one.fs")])
    )
}

/// The directories of the outputs that the tests of the disk use: one beside the manifest, and one
/// that others lead to.
const DIRECTORIES: [&str; 2] = ["Gen", "obj/Mid/Gen"];

/// Each directory on the way to `directory`, from the manifest's, and then it.
fn on_the_way(directory: &str) -> Vec<&str> {
    let ends = directory.match_indices('/').map(|(i, _)| i);
    let ends = ends.chain([directory.len()]);
    ends.map(|end| &directory[..end]).collect()
}

/// Whether `error` is about `path`, and says `why`.
fn is_of(on_disk: &OnDisk, error: &str, path: &str, why: &str) -> bool {
    let path = on_disk.path(path);
    error.contains(path.to_str().unwrap()) && error.contains(why)
}

/// Every file and directory that the command looks at, in every state that one can be in: the
/// command does what the document says, or refuses it by name and changes nothing. And the
/// directory of the outputs may hold something of any name, and the manifest be of any.
#[test]
fn every_state_of_every_file_is_answered() {
    const REMOVED: &str = "";
    let census = coverage::open(file!(), "generate_command", &[]);
    let text = one_output();
    let right = OnDisk::new(&text);
    assert_eq!(right.done(), ["wrote Gen/A.fs"]);
    let right = fs::read(right.path("Gen/A.fs")).unwrap();
    census.reached(&BTreeSet::new(), "written");

    let places = DIRECTORIES.into_iter().flat_map(|directory| {
        let sources = [MANIFEST, "g.wasm", "one.fs"].map(str::to_owned);
        let leading = on_the_way(directory).into_iter().map(str::to_owned);
        let places = sources.into_iter().chain(leading);
        let places = places.chain([format!("{directory}/A.fs")]);
        places.map(move |place| (directory, place))
    });
    for (directory, place) in places {
        let (place, file) = (&*place, &*format!("{directory}/A.fs"));
        let text = one_output_in(directory);
        for &state in State::ALL {
            let is_directory = on_the_way(directory).contains(&place);
            let is_ours = !is_directory && place != file;
            let on_disk = OnDisk::without(&text, is_ours.then_some((place, state)));
            let on_disk = on_disk.and_then(|on_disk| {
                if !is_ours {
                    on_disk.place(place, state, &right)?;
                }
                Ok(on_disk)
            });
            let on_disk = match on_disk {
                Ok(on_disk) => on_disk,
                Err(why) => {
                    census.unmakeable(&why);
                    continue;
                }
            };
            // What is said of it, or that it is no error.
            let leads_to_it = matches!(
                state,
                State::Regular | State::ReadOnly | State::Symlink | State::SymlinkOutOfTree
            );
            let wrong = match (place, state) {
                (_, State::Directory | State::Missing) if is_directory => None,
                (_, _) if is_directory => Some("is no directory"),
                (_, State::Regular | State::ReadOnly) if place == file => Some(REMOVED),
                (_, State::Empty | State::Missing) if place == file => None,
                (_, State::Unreadable) if place == file => Some("cannot read"),
                (_, _) if place == file => Some("is no ordinary file"),
                (_, _) if leads_to_it => None,
                (MANIFEST, State::Empty) => Some("missing field `version`"),
                ("g.wasm", State::Empty) => Some("is not generated by g.wasm"),
                // An empty file is one of F#.
                ("one.fs", State::Empty) => None,
                (_, _) => Some("cannot read"),
            };
            let outcome = match wrong {
                Some(REMOVED) => {
                    on_disk.is_done();
                    "right"
                }
                None => {
                    let differs = if (place, state) == (file, State::Empty) {
                        format!("{file} is out of date")
                    } else {
                        format!("{file} is not generated yet")
                    };
                    assert_eq!(on_disk.refused(true), [differs], "{place} {state:?}");
                    let wrote = format!("wrote {file}");
                    assert_eq!(on_disk.done(), [wrote], "{place} {state:?}");
                    let is_right = fs::read(on_disk.path(file)).unwrap() == right;
                    assert!(is_right || (place, state) == ("one.fs", State::Empty));
                    "written"
                }
                Some(why) => {
                    for check in [true, false] {
                        let errors = on_disk.refused(check);
                        assert_eq!(errors.len(), 1, "{place} {state:?}: {errors:?}");
                        let is_said = errors[0].contains(why);
                        assert!(is_said, "{place} {state:?}: {errors:?}");
                        if why.starts_with("is no") || why == "cannot read" {
                            let is_named = is_of(&on_disk, &errors[0], place, why);
                            assert!(is_named || why.starts_with("is not"), "{errors:?}");
                        }
                    }
                    "refused"
                }
            };
            census.reached(&BTreeSet::from([state.dimension()]), outcome);
        }
    }

    // What is said of each name, but for where the project is.
    let mut said: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for entry in name::alphabet().entries() {
        if !entry.value.varies("A", ".fs") {
            continue;
        }
        let dimension = BTreeSet::from([entry.dimension]);
        let name = entry.value.render("A", ".fs");
        // As something in the directory.
        let on_disk = OnDisk::new(&text);
        match on_disk.fs.place("project/Gen", &name, State::Regular, b"") {
            Err(why) => census.unmakeable(&why),
            Ok(placed) => {
                let is_hidden = name.bytes().starts_with(b".");
                if is_hidden {
                    on_disk.done();
                } else {
                    for check in [true, false] {
                        let errors = on_disk.refused(check);
                        let is_said = errors[0].contains("is in the directory");
                        assert!(is_said, "{placed:?}: {errors:?}");
                        assert_eq!(errors.len(), 1 + usize::from(check), "{errors:?}");
                        let (_, of) = errors[0].split_once("project/Gen/").unwrap();
                        let other = said.insert(of.to_owned(), name.bytes().to_owned());
                        assert!(
                            other.is_none_or(|other| other == name.bytes()),
                            "{errors:?}"
                        );
                    }
                }
                census.reached(&dimension, if is_hidden { "ignored" } else { "refused" });
            }
        }
        // As something beside a directory on the way, where it is no one's concern.
        let on_disk = OnDisk::new(&one_output_in("obj/Gen"));
        match on_disk.fs.place("project/obj", &name, State::Regular, b"") {
            Err(why) => census.unmakeable(&why),
            Ok(_) => {
                assert_eq!(on_disk.done(), ["wrote obj/Gen/A.fs"]);
                census.reached(&dimension, "beside a directory on the way");
            }
        }
        // As the manifest.
        let mut on_disk = OnDisk::new(&text);
        fs::remove_file(&on_disk.manifest).unwrap();
        let name = entry.value.render("P", ".toml");
        match on_disk
            .fs
            .place("project", &name, State::Regular, text.as_bytes())
        {
            Err(why) => census.unmakeable(&why),
            Ok(placed) => {
                on_disk.manifest = placed.path;
                assert_eq!(on_disk.done(), ["wrote Gen/A.fs"]);
                census.reached(&dimension, "written");
            }
        }
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all \
         generator::command::",
    );
}

/// Two outputs, each in any state, and something else beside them: a check names each that is
/// wrong, and generating names what is in the way or puts all right.
#[test]
fn each_output_that_is_wrong_is_told() {
    let outputs = [output("A.fs", &[]), output("B.fs", &[])].concat();
    let text = format!("version = 1\ndirectory = \"Gen\"\n{outputs}");
    let right = OnDisk::new(&text);
    right.done();
    let right = ["Gen/A.fs", "Gen/B.fs"].map(|file| fs::read(right.path(file)).unwrap());
    for &a in State::ALL {
        for &b in State::ALL {
            for stray in [None, Some("Gen/0.fs"), Some("Gen/a.txt")] {
                let on_disk = OnDisk::new(&text);
                let states = [("Gen/A.fs", a, &right[0]), ("Gen/B.fs", b, &right[1])];
                let made = states.map(|(file, state, right)| on_disk.place(file, state, right));
                if made.iter().any(Result::is_err) {
                    // The test of one state at a time says so.
                    continue;
                }
                if let Some(stray) = stray {
                    on_disk.put(stray, b"");
                }
                let mut in_the_way: Vec<(&str, &str)> = Vec::new();
                in_the_way.extend(stray.map(|stray| (stray, "is not one of them")));
                let mut differ = Vec::new();
                let mut unreadable = None;
                for (file, state, _) in states {
                    match state {
                        State::Regular | State::ReadOnly => {}
                        State::Empty => differ.push(format!("{file} is out of date")),
                        State::Missing => differ.push(format!("{file} is not generated yet")),
                        State::Unreadable => unreadable = unreadable.or(Some(file)),
                        _ => in_the_way.push((file, "is no ordinary file")),
                    }
                }
                in_the_way.sort();
                if let Some(file) = unreadable {
                    for check in [true, false] {
                        let errors = on_disk.refused(check);
                        assert_eq!(errors.len(), 1, "{errors:?}");
                        assert!(
                            is_of(&on_disk, &errors[0], file, "cannot read"),
                            "{errors:?}"
                        );
                    }
                    continue;
                }
                if in_the_way.is_empty() && differ.is_empty() {
                    on_disk.is_done();
                    continue;
                }
                let errors = on_disk.refused(true);
                assert_eq!(errors.len(), in_the_way.len() + differ.len(), "{errors:?}");
                for (error, (file, why)) in errors.iter().zip(&in_the_way) {
                    assert!(is_of(&on_disk, error, file, why), "{errors:?}");
                }
                assert_eq!(errors[in_the_way.len()..], differ);
                if in_the_way.is_empty() {
                    assert_eq!(on_disk.done().len(), differ.len());
                } else {
                    assert_eq!(on_disk.refused(false), errors[..in_the_way.len()]);
                }
            }
        }
    }
}

/// Each directory on the way with every mode of its owner's, and by another spelling: a run that
/// succeeds is one that a check then passes, and any other changes nothing.
#[test]
fn a_run_that_succeeds_is_one_that_a_check_passes() {
    for (directory, spellings) in [
        ("Gen", &["", "Gen", "GEN", "gen"][..]),
        (
            "obj/Gen",
            &["", "obj", "OBJ", "obj/Gen", "OBJ/Gen", "obj/GEN", "OBJ/gen"],
        ),
    ] {
        let text = one_output_in(directory);
        let mut refused = 0;
        for &is_there in spellings {
            // Those that there are, and the one that the manifest is in.
            let places = on_the_way(is_there).into_iter().filter(|p| !p.is_empty());
            for (place, bits) in std::iter::once("")
                .chain(places)
                .flat_map(|place| (0..8).map(move |bits| (place, bits)))
            {
                let on_disk = OnDisk::new(&text);
                fs::create_dir_all(on_disk.path(is_there)).unwrap();
                on_disk.allow(place, bits << 6);
                let done = on_disk.run(false);
                let check = on_disk.run(true);
                on_disk.allow(place, 0o755);
                let what = format!("{is_there:?} {place:?} {bits}");
                if done.errors.is_empty() {
                    assert_eq!(check, Done::default(), "{what}");
                    on_disk.is_done();
                    continue;
                }
                refused += 1;
                assert_eq!(done.said, "", "{what}");
                assert!(!on_disk.path(directory).join("A.fs").exists(), "{what}");
                let errors = on_disk.errors(&done);
                assert_eq!(errors.len(), 1, "{what}");
                if bits == 7 {
                    // Only the spelling is wrong, and the first that is gets the error.
                    let wanted = on_the_way(directory);
                    let mut pairs = wanted.iter().zip(on_the_way(is_there));
                    let (wrong, _) = pairs.find(|(wanted, there)| *wanted != there).unwrap();
                    let kind = if *wrong == directory { "output " } else { "" };
                    let says = format!(
                        "the {kind}directory {} has a different spelling on disk. ",
                        on_disk.path(wrong).display()
                    );
                    assert!(errors[0].starts_with(&says), "{errors:?}");
                }
                // Nothing is made, by any spelling.
                let mut parent = on_disk.path("");
                for component in is_there.split('/').chain([""]) {
                    let names = fs::read_dir(&parent).unwrap();
                    let names = names.map(|entry| entry.unwrap().file_name());
                    let made = names
                        .filter_map(|name| name.into_string().ok())
                        .filter(|name| matches!(&*name.to_lowercase(), "obj" | "gen"));
                    let expected = (!component.is_empty()).then(|| component.to_owned());
                    let expected: Vec<String> = expected.into_iter().collect();
                    assert_eq!(made.collect::<Vec<_>>(), expected, "{what}");
                    if component.is_empty() {
                        break;
                    }
                    parent.push(component);
                }
            }
        }
        assert!(refused > 10, "{refused}");
    }
}

/// A link to a directory is refused at each place on the way, wherever it leads, and even if the
/// outputs are right in what it leads to.
#[test]
fn a_link_on_the_way_is_refused() {
    for directory in DIRECTORIES {
        for place in on_the_way(directory) {
            for target in ["elsewhere", "../elsewhere"] {
                for is_generated in [false, true] {
                    let on_disk = OnDisk::new(&one_output_in(directory));
                    if is_generated {
                        on_disk.done();
                        fs::rename(on_disk.path(place), on_disk.path(target)).unwrap();
                    } else {
                        fs::create_dir(on_disk.path(target)).unwrap();
                        let parent = on_disk.path(place);
                        fs::create_dir_all(parent.parent().unwrap()).unwrap();
                    }
                    symlink(on_disk.path(target), on_disk.path(place)).unwrap();
                    for check in [true, false] {
                        let errors = on_disk.refused(check);
                        assert_eq!(errors.len(), 1, "{errors:?}");
                        let is_said = is_of(&on_disk, &errors[0], place, "is no directory");
                        assert!(is_said, "{errors:?}");
                    }
                }
            }
        }
    }
}

/// What else is in a directory on the way is other programs' own. It may be in any state, and may
/// come and go while the command runs.
#[test]
fn what_is_beside_a_directory_on_the_way_is_left_alone() {
    let text = one_output_in("obj/Mid/Gen");
    for parent in ["obj", "obj/Mid"] {
        let beside = format!("{parent}/0.fs");
        for &state in State::ALL {
            let on_disk = OnDisk::new(&text);
            if on_disk.place(&beside, state, b"theirs").is_ok() {
                assert_eq!(on_disk.done(), ["wrote obj/Mid/Gen/A.fs"], "{state:?}");
            }
        }
        // One that cannot be listed.
        let on_disk = OnDisk::new(&text);
        fs::create_dir_all(on_disk.path(&beside)).unwrap();
        on_disk.allow(&beside, 0);
        assert_eq!(on_disk.done(), ["wrote obj/Mid/Gen/A.fs"]);
        on_disk.allow(&beside, 0o755);

        let on_disk = OnDisk::new(&text);
        on_disk.put(&beside, b"");
        let theirs = on_disk.path(&beside);
        let comes_and_goes = || {
            if fs::remove_file(&theirs).is_err() {
                fs::write(&theirs, "").unwrap();
            }
        };
        for check in [false, true] {
            let manifest = on_disk.manifest.clone();
            let done = execute_among_others(&Run { check, manifest }, &comes_and_goes);
            assert_eq!(done.errors, "");
        }
    }
}

/// Another run between any two times that one touches the disk, from the start, with some of
/// the directories there, and with some of the outputs: both succeed, and all is right after. A
/// check that starts after it passes, and one that ends before it fails, and in between it is
/// either.
#[test]
fn another_run_at_any_moment_is_no_error() {
    // One generator is a file, and the other comes from a package.
    let with_a_package = |directory: &str| {
        let text = from_packages(&["A.fs"], &["Some.Plugin"]) + &output("B.fs", &[("a", "one.fs")]);
        text.replace("\"Gen\"", &format!("{directory:?}"))
    };
    // What there is of each before, which is a directory or an output that is out of date. A
    // package needs `obj`, so what makes that has no package.
    let cases = [
        (with_a_package("Gen"), vec!["", "Gen/A.fs"]),
        (
            with_a_package("obj/Mid/Gen"),
            vec!["", "obj/Mid", "obj/Mid/Gen", "obj/Mid/Gen/A.fs"],
        ),
        (
            one_output_in("obj/Mid/Gen") + &output("B.fs", &[]),
            vec!["", "obj"],
        ),
    ];
    let mut most = 0;
    for (text, befores) in &cases {
        for (check, before) in befores
            .iter()
            .flat_map(|before| [(true, before), (false, before)])
        {
            for at in 0.. {
                let on_disk = OnDisk::new(text);
                if text.contains("package") {
                    install(&on_disk, "../packages", "Some.Plugin/1.0.0", &FIXTURE);
                    let (project, folder) = (on_disk.path("P.fsproj"), on_disk.path("../packages"));
                    on_disk.put(
                        ASSETS,
                        &assets(&project, &[&folder], &["Some.Plugin/1.0.0"]),
                    );
                }
                if before.ends_with(".fs") {
                    on_disk.put(before, b"old");
                } else {
                    fs::create_dir_all(on_disk.path(before)).unwrap();
                }
                let times = Cell::new(0);
                let other = || {
                    if times.replace(times.get() + 1) == at {
                        assert_eq!(on_disk.run(false).errors, "");
                    }
                };
                let manifest = on_disk.manifest.clone();
                let done = execute_among_others(&Run { check, manifest }, &other);
                let is_over = times.get() <= at;
                if !check || at == 0 {
                    assert_eq!(done.errors, "", "at {at} from {before:?}");
                } else if is_over {
                    assert_eq!(on_disk.errors(&done).len(), 2, "{done:?}");
                }
                if is_over {
                    most = most.max(at);
                    break;
                }
                on_disk.is_done();
            }
        }
    }
    assert!(most > 20, "{most}");
}

/// Another program can make any directory on the way at any moment, and it can be anything: under
/// another spelling, with any permissions, or not a directory at all. If the run succeeds all the
/// same, then a check passes.
#[test]
fn a_directory_that_another_program_makes_is_checked() {
    #[derive(Debug, Clone, Copy)]
    enum Made {
        Directory(u32),
        InCapitals,
        File,
        Link,
        DanglingLink,
    }
    let made = (0..8).map(Made::Directory);
    let made = made.chain([Made::InCapitals, Made::File, Made::Link, Made::DanglingLink]);
    let places = DIRECTORIES.into_iter().flat_map(|directory| {
        let places = on_the_way(directory).into_iter();
        places.map(move |place| (directory, place))
    });
    // How many runs succeeded and failed after something was made.
    let (mut succeeded, mut refused) = (0, 0);
    for ((directory, place), made) in places.flat_map(|p| made.clone().map(move |m| (p, m))) {
        for at in 0.. {
            let on_disk = OnDisk::new(&one_output_in(directory));
            on_disk.put("elsewhere/.keep", b"");
            let path = on_disk.path(place);
            let times = Cell::new(0);
            let is_made = Cell::new(false);
            let other = || {
                if times.replace(times.get() + 1) != at || path.symlink_metadata().is_ok() {
                    return;
                }
                let parent = path.parent().unwrap();
                fs::create_dir_all(parent).unwrap();
                match made {
                    Made::Directory(bits) => {
                        fs::create_dir(&path).unwrap();
                        on_disk.allow(place, bits << 6);
                    }
                    Made::InCapitals => {
                        let name = path.file_name().unwrap().to_ascii_uppercase();
                        fs::create_dir(parent.join(name)).unwrap();
                    }
                    Made::File => fs::write(&path, b"").unwrap(),
                    Made::Link => symlink(on_disk.path("elsewhere"), &path).unwrap(),
                    Made::DanglingLink => symlink("nowhere", &path).unwrap(),
                }
                is_made.set(true);
            };
            let manifest = on_disk.manifest.clone();
            let check = false;
            let done = execute_among_others(&Run { check, manifest }, &other);
            let what = format!("{made:?} at {place} of {directory}, {at}: {done:?}");
            if done.errors.is_empty() {
                assert_eq!(on_disk.run(true), Done::default(), "{what}");
                assert_eq!(fs::read_dir(on_disk.path("elsewhere")).unwrap().count(), 1);
                succeeded += usize::from(is_made.get());
            } else {
                assert_eq!(done.said, "", "{what}");
                refused += 1;
            }
            if let (Made::Directory(_), true) = (made, is_made.get()) {
                on_disk.allow(place, 0o755);
            }
            if times.get() <= at {
                break;
            }
        }
    }
    assert!(succeeded > 20 && refused > 20, "{succeeded} {refused}");
}

/// Two manifests can share the directories that lead to their outputs. A run of the other one at any
/// moment is no error, and both are up to date afterwards.
#[test]
fn a_run_of_another_manifest_can_share_directories() {
    let mut most = 0;
    for before in ["", "obj"] {
        for at in 0.. {
            let on_disk = OnDisk::new(&one_output_in("obj/Mid/Gen"));
            let other_manifest = on_disk.path("Q.fsproj.doggerel.toml");
            fs::write(&other_manifest, one_output_in("obj/Mid/Other")).unwrap();
            fs::create_dir_all(on_disk.path(before)).unwrap();
            let run_other = |check| {
                let manifest = other_manifest.clone();
                execute(&Run { check, manifest })
            };
            let times = Cell::new(0);
            let other = || {
                if times.replace(times.get() + 1) == at {
                    assert_eq!(run_other(false).errors, "");
                }
            };
            let manifest = on_disk.manifest.clone();
            let check = false;
            let done = execute_among_others(&Run { check, manifest }, &other);
            assert_eq!(done.errors, "", "at {at} from {before:?}");
            if times.get() <= at {
                most = most.max(at);
                break;
            }
            on_disk.is_done();
            assert_eq!(run_other(true), Done::default());
        }
    }
    assert!(most > 10, "{most}");
}

/// A disk that fails at any moment leaves each output whole, old or new; those said to be
/// written are; and running again writes the rest.
#[test]
fn what_is_written_before_an_error_is_said() {
    let outputs = ["A.fs", "B.fs", "C.fs"]
        .map(|file| output(file, &[]))
        .concat();
    let text = format!("version = 1\ndirectory = \"Gen\"\n{outputs}");
    let mut partial = 0;
    for at in 0.. {
        let on_disk = OnDisk::new(&text);
        for file in ["Gen/A.fs", "Gen/B.fs", "Gen/C.fs"] {
            on_disk.put(file, b"old");
        }
        let times = Cell::new(0);
        let fail = || {
            if times.replace(times.get() + 1) == at {
                on_disk.allow("Gen", 0o555);
            }
        };
        let manifest = on_disk.manifest.clone();
        let done = execute_among_others(
            &Run {
                check: false,
                manifest,
            },
            &fail,
        );
        if times.get() <= at {
            break;
        }
        if fs::write(on_disk.path("Gen/.probe"), "").is_ok() {
            eprintln!("not tested: who runs this may write anywhere, as in some containers");
            return;
        }
        on_disk.allow("Gen", 0o755);
        let mut written = Vec::new();
        for file in ["Gen/A.fs", "Gen/B.fs", "Gen/C.fs"] {
            if fs::read(on_disk.path(file)).unwrap() != b"old" {
                written.push(format!("wrote {file}"));
            }
        }
        assert_eq!(done.said.lines().collect::<Vec<_>>(), written);
        if written.len() < 3 {
            let errors = on_disk.errors(&done);
            assert_eq!(errors.len(), 1);
            assert!(errors[0].starts_with("cannot write "), "{errors:?}");
            partial += usize::from(!written.is_empty());
            assert_eq!(on_disk.run(false).said.lines().count(), 3 - written.len());
        }
        // A temporary file may be left, since nothing in the directory could be removed.
        on_disk.is_done();
    }
    assert!(partial > 2, "{partial}");
}

/// A file or a directory that a program makes has the mode that its umask leaves it, which may
/// be any. Its owner may use what the command makes all the same, and no one else is let.
///
/// A umask is the whole test binary's, so the mode is taken from each as it is made.
#[test]
fn its_owner_may_use_what_is_made() {
    let modes = (0..8).flat_map(|file| (0..8).map(move |directory| (file, directory)));
    // The outputs' directory, and how many of the directories on the way to it are there.
    let there = DIRECTORIES.into_iter().flat_map(|outputs| {
        let count = on_the_way(outputs).len();
        (0..=count).map(move |there| (outputs, there))
    });
    let cases = modes.flat_map(|modes| there.clone().map(move |there| (modes, there)));
    for ((file, directory), (outputs, there)) in cases {
        let on_disk = OnDisk::new(&one_output_in(outputs));
        let places = on_the_way(outputs);
        for place in &places[..there] {
            fs::create_dir(on_disk.path(place)).unwrap();
        }
        let made = Cell::new(there);
        let beside = Cell::new(false);
        let umask = || {
            if let Some(next) = places.get(made.get())
                && on_disk.path(next).exists()
            {
                made.set(made.get() + 1);
                on_disk.allow(next, directory << 6);
            }
            let names = fs::read_dir(on_disk.path(outputs)).into_iter().flatten();
            for name in names.map(|entry| entry.unwrap().file_name()) {
                if name.as_encoded_bytes().starts_with(b".doggerel-") && !beside.replace(true) {
                    on_disk.allow(&format!("{outputs}/{}", name.to_str().unwrap()), file << 6);
                }
            }
        };
        let manifest = on_disk.manifest.clone();
        let done = execute_among_others(
            &Run {
                check: false,
                manifest,
            },
            &umask,
        );
        assert_eq!(done.errors, "");
        on_disk.is_done();
        assert!(beside.get());
        let mode = |path: &str| {
            let metadata = fs::metadata(on_disk.path(path)).unwrap();
            metadata.permissions().mode() & 0o777
        };
        assert_eq!(mode(&format!("{outputs}/A.fs")), 0o600 | file << 6);
        assert_eq!(made.get(), places.len());
        for place in &places[there..] {
            assert_eq!(mode(place), 0o700, "{place}");
        }
    }
}

/// Whatever is wrong with a generator or an input, its path is said as no other's is, with
/// nothing in it that is not seen: over the names of the hostile alphabet that a manifest may
/// write, each at every error that says such a path.
#[test]
fn a_path_of_the_manifest_is_said_as_no_other_is() {
    // What is at the path, whether as a generator, and what is said.
    let not_utf8: &[u8] = b"\xff";
    let cases: [(&str, &str, Option<&[u8]>, &str); 7] = [
        ("generator", ".wasm", None, "cannot read "),
        (
            "generator",
            ".wasm",
            Some(b"no module"),
            "is not generated by ",
        ),
        ("input", ".fs", None, "cannot read "),
        ("input", ".json", Some(b"{}"), "which is no F# file"),
        ("input", ".fs", Some(not_utf8), "which is not UTF-8"),
        ("input", ".fs", Some(b"let = 1\n"), "(it is "),
        (
            "link",
            ".fs",
            Some(b""),
            "in the directory of the generated files",
        ),
    ];
    for (kind, ext, contents, says) in cases {
        let mut said: BTreeMap<String, String> = BTreeMap::new();
        let on_disk = OnDisk::new("");
        on_disk.put("Gen/A.fs", b"");
        let plain = [("A".to_owned() + ext, true)];
        let hostile = name::as_text("A", ext).into_iter();
        // Only a name that ends as an F# file's does is one, and only then is it read as one.
        let hostile = hostile.map(|entry| (entry.value.clone(), entry.value.ends_with(ext)));
        for (name, is_of_the_kind) in plain.into_iter().chain(hostile) {
            let is_path = SourcePath::new(&name).is_ok() && !name.contains('/');
            if !is_path || !is_of_the_kind {
                continue;
            }
            // Not every name can be made, and then it is not there.
            let path = on_disk.path(&name);
            let is_made = match (kind, contents) {
                (_, None) => true,
                ("link", _) => symlink(on_disk.path("Gen/A.fs"), &path).is_ok(),
                (_, Some(contents)) => !path.exists() && fs::write(&path, contents).is_ok(),
            };
            if !is_made {
                continue;
            }
            let outputs = if kind == "generator" {
                let generator = serde_json::to_string(&name).unwrap();
                format!("[[output]]\nfile = \"A.fs\"\ngenerator = {generator}\n")
            } else {
                // Written as TOML escapes it, which is not as Rust does.
                let input = serde_json::to_string(&name).unwrap();
                output("A.fs", &[("a", "INPUT")]).replace("\"INPUT\"", &input)
            };
            let manifest = format!("version = 1\ndirectory = \"Gen\"\n{outputs}");
            on_disk.put(MANIFEST, manifest.as_bytes());
            let errors = on_disk.refused(true);
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains(says), "{says}: {errors:?}");
            // A path has no end of a line, and what a library says of a module may.
            let is_seen = errors[0].chars().all(|c| {
                let escaped = c.escape_debug().count();
                escaped == 1 || matches!(c, '\\' | '\'' | '"' | '\n')
            });
            assert!(is_seen, "{errors:?}");
            let other = said.insert(errors[0].clone(), name.clone());
            assert!(other.is_none_or(|other| other == name), "{errors:?}");
            if contents.is_some() {
                fs::remove_file(&path).unwrap();
            }
        }
        assert!(said.len() > 20, "{kind} {says}: {}", said.len());
    }
}

/// An output is given to a new file, and what was there is let go and not written to: its other
/// names keep what it held, and that no one may write to it does not matter.
#[test]
fn what_was_there_is_not_written_to() {
    let on_disk = OnDisk::new(&one_output());
    on_disk.put("Gen/A.fs", b"old");
    on_disk.put("../elsewhere/.keep", b"");
    let other = on_disk.path("../elsewhere/Other.fs");
    fs::hard_link(on_disk.path("Gen/A.fs"), &other).unwrap();
    on_disk.allow("Gen/A.fs", 0o444);
    // That no other file is changed is held there.
    assert_eq!(on_disk.done(), ["wrote Gen/A.fs"]);
    assert_eq!(fs::read(&other).unwrap(), b"old");
}

/// An output that cannot take its place leaves nothing beside it.
#[test]
fn a_failed_write_leaves_nothing_beside_it() {
    let mut failed = 0;
    for at in 0.. {
        let on_disk = OnDisk::new(&one_output());
        fs::create_dir(on_disk.path("Gen")).unwrap();
        let times = Cell::new(0);
        let in_its_place = || {
            if times.replace(times.get() + 1) == at {
                // If it is not there already.
                let _ = fs::create_dir(on_disk.path("Gen/A.fs"));
            }
        };
        let manifest = on_disk.manifest.clone();
        let done = execute_among_others(
            &Run {
                check: false,
                manifest,
            },
            &in_its_place,
        );
        if times.get() <= at {
            break;
        }
        let names = fs::read_dir(on_disk.path("Gen")).unwrap();
        let names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, ["A.fs"], "{done:?}");
        failed += usize::from(done.errors.contains("cannot write "));
    }
    assert!(failed > 0);
}

/// The steps, in order: the errors of the first that has any are those that are told, and all
/// of an input's or a generator's are.
#[test]
fn the_first_step_that_fails_is_told() {
    let outputs = [
        output("A.fs", &[("a", "one.fs")]),
        output("B.fs", &[("a", "bad.fs")]),
        output("C.fs", &[("a", "x.json"), ("b", "y.fs")]),
    ];
    let manifest = format!("version = 1\ndirectory = \"Gen\"\n{}", outputs.concat());
    let on_disk = OnDisk::new("version = 2");
    // What is wrong at every step but the last, put right one step at a time.
    on_disk.put("bad.fs", b"let = 1\n");
    on_disk.put("Gen", b"");
    let told = |says: &[&str]| {
        for check in [true, false] {
            let errors = on_disk.refused(check);
            assert_eq!(errors.len(), says.len(), "{errors:?}");
            for (error, say) in errors.iter().zip(says) {
                assert!(error.contains(say), "{errors:?}");
            }
        }
    };
    told(&["version 2"]);
    on_disk.put(MANIFEST, b"\xff");
    told(&["not UTF-8"]);
    on_disk.put(MANIFEST, manifest.as_bytes());
    told(&["is no directory"]);
    fs::remove_file(on_disk.path("Gen")).unwrap();
    on_disk.put("Gen/Stray.fs", b"");
    told(&["x.json", "y.fs"]);
    on_disk.put("x.json", b"{}");
    on_disk.put("y.fs", b"");
    told(&["B.fs is not generated", "C.fs is not generated"]);
}

/// The file that `dotnet restore` writes, relative to the project's directory.
const ASSETS: &str = "obj/project.assets.json";

/// Creates the part of `project.assets.json` that Doggerel reads, for the project file `project`.
/// Each package is written as `name/version`.
fn assets(project: &Path, folders: &[&Path], packages: &[&str]) -> Vec<u8> {
    let libraries = packages.iter().map(|package| {
        let library = serde_json::json!({
            "type": "package",
            "path": package.to_ascii_lowercase(),
        });
        ((*package).to_owned(), library)
    });
    let libraries: serde_json::Map<_, _> = libraries.collect();
    // `serde_json` sorts the keys of an object, so write this one by hand to keep its order.
    let folders = folders.iter().map(|folder| {
        let folder = serde_json::json!(format!("{}/", folder.display()));
        format!("{folder}: {{}}")
    });
    let folders = folders.collect::<Vec<_>>().join(", ");
    let libraries = serde_json::Value::Object(libraries);
    let project = serde_json::json!({"restore": {"projectPath": project}});
    format!(
        "{{\"version\": 3, \"libraries\": {libraries}, \"packageFolders\": {{{folders}}}, \
         \"project\": {project}}}"
    )
    .into_bytes()
}

/// Installs a package, written as `name/version`, in a package folder. It contains `generator`.
fn install(on_disk: &OnDisk, folder: &str, package: &str, generator: &[u8]) {
    let package = package.to_ascii_lowercase();
    let directory = format!("{folder}/{package}");
    on_disk.put(&format!("{directory}/doggerel/generator.wasm"), generator);
    on_disk.put(&format!("{directory}/.nupkg.metadata"), b"{}");
}

/// A manifest with one output for each name in `files`. Its generator is the package of the same
/// index in `packages`.
fn from_packages(files: &[&str], packages: &[&str]) -> String {
    let mut text = "version = 1\ndirectory = \"Gen\"\n".to_owned();
    for (file, package) in files.iter().zip(packages) {
        let package = format!("generator = {{ package = \"{package}\" }}");
        let output = output(file, &[("a", "one.fs")]);
        text += &output.replace("generator = \"g.wasm\"", &package);
    }
    text
}

/// A generator from a package produces the same output as the same generator from a path. The case
/// of the package's name doesn't matter.
#[test]
fn a_generator_can_come_from_a_package() {
    let by_path = OnDisk::new(&one_output());
    by_path.done();
    let expected = fs::read(by_path.path("Gen/A.fs")).unwrap();
    for restored in ["Some.Plugin/1.2.3-Beta.4", "some.PLUGIN/1.2.3-Beta.4"] {
        let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
        install(&on_disk, "../packages", restored, &FIXTURE);
        let folder = on_disk.path("../packages");
        // The project's directory may have moved since the restore.
        let project = Path::new("/another/place/P.fsproj");
        let packages = [restored, "Some.Plugin.More/9.0.0", "Some/2.0.0"];
        on_disk.put(ASSETS, &assets(project, &[&folder], &packages));
        assert_eq!(on_disk.done(), ["wrote Gen/A.fs"]);
        assert_eq!(fs::read(on_disk.path("Gen/A.fs")).unwrap(), expected);
        // The outputs may be in `obj`, beside the file that names the package.
        let text = from_packages(&["A.fs"], &["Some.Plugin"]);
        let text = text.replace("\"Gen\"", "\"obj/Generated\"");
        on_disk.put(MANIFEST, text.as_bytes());
        assert_eq!(on_disk.done(), ["wrote obj/Generated/A.fs"]);
        let generated = fs::read(on_disk.path("obj/Generated/A.fs")).unwrap();
        assert_eq!(generated, expected);
    }
}

/// What a package folder contains for the package under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Installed {
    No,
    /// There is a file where the directory of the package's versions should be.
    Blocked,
    /// The package's directory is a broken link.
    BrokenLink,
    /// NuGet hasn't written `.nupkg.metadata`, so it may not have finished installing the package.
    Partly,
    Yes,
}

/// Doggerel only looks in the first folder that `project.assets.json` lists. The state of any other
/// folder makes no difference.
#[test]
fn only_the_first_package_folder_is_used() {
    use Installed::{Blocked, BrokenLink, No, Partly, Yes};
    const STATES: [Installed; 5] = [No, Blocked, BrokenLink, Partly, Yes];
    // The folders' order isn't alphabetical, because `serde_json` can sort them.
    const FIRST: &str = "../b";
    const SECOND: &str = "../a";
    // A valid generator in the second folder shows whether it was used when the first can't be. An
    // invalid one shows whether it was used when the first can be.
    let seconds = STATES
        .into_iter()
        .flat_map(|state| [(state, &FIXTURE[..]), (state, b"not a generator")]);
    for (second, second_generator) in seconds {
        for first in STATES {
            let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
            let contents = [
                (FIRST, first, &FIXTURE[..]),
                (SECOND, second, second_generator),
            ];
            for (folder, state, generator) in contents {
                match state {
                    No => {}
                    Blocked => on_disk.put(&format!("{folder}/some.plugin"), b""),
                    BrokenLink => {
                        fs::create_dir(on_disk.path(folder)).unwrap();
                        let link = on_disk.path(&format!("{folder}/some.plugin"));
                        symlink("missing", link).unwrap();
                    }
                    Partly | Yes => {
                        install(&on_disk, folder, "Some.Plugin/1.0.0", generator);
                        if state == Partly {
                            let metadata = format!("{folder}/some.plugin/1.0.0/.nupkg.metadata");
                            fs::remove_file(on_disk.path(&metadata)).unwrap();
                        }
                    }
                }
            }
            let folders = [FIRST, SECOND].map(|folder| on_disk.path(folder));
            let folders = [&*folders[0], &*folders[1]];
            let project = on_disk.path("P.fsproj");
            on_disk.put(ASSETS, &assets(&project, &folders, &["Some.Plugin/1.0.0"]));
            if first == Yes {
                assert_eq!(on_disk.done(), ["wrote Gen/A.fs"], "{second:?}");
                continue;
            }
            let says = if first == Blocked {
                "cannot read"
            } else {
                "version 1.0.0 of the package Some.Plugin is not installed"
            };
            for check in [true, false] {
                let errors = on_disk.refused(check);
                assert_eq!(errors.len(), 1, "{first:?} {second:?}: {errors:?}");
                assert!(errors[0].contains(says), "{first:?} {second:?}: {errors:?}");
            }
        }
    }
}

/// If the package folder can only be reached through the output directory, then creating that
/// directory makes the package appear. That can't turn a successful run into a failing check,
/// because Doggerel reports an error if it can't find the package.
#[test]
fn a_package_folder_may_be_reached_through_the_output_directory() {
    let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    install(&on_disk, "cache", "Some.Plugin/1.0.0", &FIXTURE);
    install(&on_disk, "fallback", "Some.Plugin/1.0.0", &FIXTURE);
    let folders = ["Gen/../cache", "fallback"].map(|folder| on_disk.path(folder));
    let folders = [&*folders[0], &*folders[1]];
    let project = on_disk.path("P.fsproj");
    on_disk.put(ASSETS, &assets(&project, &folders, &["Some.Plugin/1.0.0"]));
    for check in [true, false] {
        let errors = on_disk.refused(check);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("is not installed"), "{errors:?}");
    }
    fs::create_dir(on_disk.path("Gen")).unwrap();
    assert_eq!(on_disk.done(), ["wrote Gen/A.fs"]);
}

/// Each reason why a package's generator can't be found has its own error.
#[test]
fn a_missing_package_is_explained() {
    let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    let folder = on_disk.path("../packages");
    let project = on_disk.path("P.fsproj");
    let refused = |says: &[&str]| {
        for check in [true, false] {
            let errors = on_disk.refused(check);
            assert_eq!(errors.len(), 1, "{errors:?}");
            for say in says {
                assert!(errors[0].contains(say), "{say}: {errors:?}");
            }
        }
    };
    let restore = |project: &Path, packages: &[&str]| {
        on_disk.put(ASSETS, &assets(project, &[&folder], packages));
    };
    refused(&["obj/project.assets.json does not exist", "dotnet restore"]);
    on_disk.put(ASSETS, b"{");
    refused(&["cannot read", "obj/project.assets.json"]);
    on_disk.put(ASSETS, b"{}");
    refused(&["cannot read", "obj/project.assets.json", "missing field"]);
    restore(Path::new("/x/Other.fsproj"), &["Some.Plugin/1.0.0"]);
    refused(&["the packages of /x/Other.fsproj", "is for P.fsproj"]);
    restore(&project, &["Some/1.0.0"]);
    refused(&["not restored the package Some.Plugin", "PackageReference"]);
    restore(&project, &["Some.Plugin/1.0.0", "Some.Plugin/2.0.0"]);
    refused(&["several versions", "(1.0.0, 2.0.0)"]);
    restore(&project, &["Some.Plugin/1.0.0"]);
    refused(&["version 1.0.0", "is not installed", "dotnet restore"]);
    on_disk.put("../packages/some.plugin/1.0.0/.nupkg.metadata", b"{}");
    refused(&["does not contain a generator", "doggerel/generator.wasm"]);
    install(&on_disk, "../packages", "Some.Plugin/1.0.0", b"not wasm");
    refused(&["A.fs is not generated by the package Some.Plugin: "]);

    // `RestoreLegacyPackagesDirectory` keeps the case of the package's name in its path.
    let restored = fs::read_to_string(on_disk.path(ASSETS)).unwrap();
    let legacy = restored.replace("\"some.plugin/1.0.0\"", "\"Some.Plugin/1.0.0\"");
    assert_ne!(restored, legacy);
    on_disk.put(ASSETS, legacy.as_bytes());
    refused(&["non-standard directory", "RestoreLegacyPackagesDirectory"]);

    // A failed restore can still list packages, but they may not be the versions that the project
    // asked for. A warning is not a failure.
    for (level, is_error) in [("Error", true), ("Warning", false)] {
        let logs = format!("{{\"logs\": [{{\"code\": \"NU1603\", \"level\": \"{level}\"}}], ");
        on_disk.put(ASSETS, restored.replacen('{', &logs, 1).as_bytes());
        if is_error {
            refused(&["`dotnet restore`", "failed", "NU1603"]);
        } else {
            refused(&["A.fs is not generated by the package Some.Plugin: "]);
        }
    }
    on_disk.put(ASSETS, restored.as_bytes());

    // A reference to another project isn't a package, even if the project has the same name.
    let assets = fs::read_to_string(on_disk.path(ASSETS)).unwrap();
    let reference = assets.replace("\"type\":\"package\"", "\"type\":\"project\"");
    assert_ne!(assets, reference);
    on_disk.put(ASSETS, reference.as_bytes());
    refused(&["not restored the package Some.Plugin"]);
}

/// Doggerel builds the path of a package from what `project.assets.json` says. It checks that the
/// result can't be relative, or lead to a different package.
#[test]
fn a_package_path_with_an_unexpected_form_is_refused() {
    let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    let project = on_disk.path("P.fsproj");
    let absolute = on_disk.path("../packages");
    install(&on_disk, "../packages", "Some.Plugin/1.0.0", &FIXTURE);
    install(&on_disk, "../packages", "Other/1.0.0", &FIXTURE);
    fs::create_dir_all(on_disk.path("../packages/some.plugin/1.0.0/x")).unwrap();
    let refused = |folder: &Path, version: &str, says: &str| {
        let package = format!("Some.Plugin/{version}");
        on_disk.put(ASSETS, &assets(&project, &[folder], &[&package]));
        for check in [true, false] {
            let errors = on_disk.refused(check);
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains("cannot read"), "{errors:?}");
            assert!(
                errors[0].contains(says),
                "{folder:?} {version:?}: {errors:?}"
            );
        }
    };
    for folder in [".", "packages", "../packages"] {
        refused(Path::new(folder), "1.0.0", "not an absolute path");
    }
    for version in [
        "",
        ".",
        "..",
        "../other/1.0.0",
        "1.0.0/../../other/1.0.0",
        "1.0.0/",
        "1.0.0/x/..",
        "/1.0.0",
    ] {
        refused(&absolute, version, "invalid version");
    }
    let package = ["Some.Plugin/1.0.0"];
    on_disk.put(ASSETS, &assets(&project, &[&absolute], &package));
    on_disk.done();
}

/// If we can't look up any of the project's packages, we say so once, not once for each package. A
/// problem with a particular package is reported separately.
#[test]
fn a_failed_restore_is_reported_once() {
    let text = from_packages(&["A.fs", "B.fs"], &["Some.Plugin", "Other.Plugin"]);
    let on_disk = OnDisk::new(&text);
    let errors = on_disk.refused(false);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("does not exist"), "{errors:?}");
    let folder = on_disk.path("../packages");
    let project = on_disk.path("P.fsproj");
    on_disk.put(ASSETS, &assets(&project, &[&folder], &[]));
    let errors = on_disk.refused(false);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("Other.Plugin"), "{errors:?}");
    assert!(errors[1].contains("Some.Plugin"), "{errors:?}");
}

/// NuGet ignores the case of a package's name, so two spellings of it are one package. If there's
/// something wrong with the package, that is one error.
#[test]
fn two_spellings_of_a_package_are_one_package() {
    let text = from_packages(&["A.fs", "B.fs"], &["Some.Plugin", "SOME.PLUGIN"]);
    let on_disk = OnDisk::new(&text);
    let folder = on_disk.path("../packages");
    let project = on_disk.path("P.fsproj");
    on_disk.put(
        ASSETS,
        &assets(&project, &[&folder], &["Some.Plugin/1.0.0"]),
    );
    let errors = on_disk.refused(false);
    assert_eq!(errors.len(), 1, "{errors:?}");
    install(&on_disk, "../packages", "Some.Plugin/1.0.0", &FIXTURE);
    assert_eq!(on_disk.done(), ["wrote Gen/A.fs", "wrote Gen/B.fs"]);
}

/// If `project.assets.json` is a link to an output, then a run that used it would also overwrite
/// it, and the next run would fail.
#[test]
fn the_restored_packages_are_not_read_from_an_output() {
    for directory in ["Gen", "obj/Gen"] {
        let text = from_packages(&["A.fs"], &["Some.Plugin"]);
        let on_disk = OnDisk::new(&text.replace("\"Gen\"", &format!("{directory:?}")));
        install(&on_disk, "../packages", "Some.Plugin/1.0.0", &FIXTURE);
        let folder = on_disk.path("../packages");
        let project = on_disk.path("P.fsproj");
        let assets = assets(&project, &[&folder], &["Some.Plugin/1.0.0"]);
        let output = format!("{directory}/A.fs");
        on_disk.put(&output, &assets);
        fs::create_dir_all(on_disk.path("obj")).unwrap();
        symlink(on_disk.path(&output), on_disk.path(ASSETS)).unwrap();
        for check in [true, false] {
            let errors = on_disk.refused(check);
            assert_eq!(errors.len(), 1, "{errors:?}");
            let says = "which is in the directory of the generated files";
            assert!(errors[0].contains(says), "{errors:?}");
        }
    }
}

/// An error about a package is one line, even if the project's name contains a line break.
#[test]
fn a_projects_name_is_escaped_in_an_error_about_packages() {
    let mut on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    let manifest = on_disk.path("a\nb\\c.fsproj.doggerel.toml");
    fs::rename(&on_disk.manifest, &manifest).unwrap();
    on_disk.manifest = manifest;
    on_disk.put(
        ASSETS,
        &assets(Path::new("/x/d\ne.fsproj"), &[Path::new("/p")], &[]),
    );
    let errors = on_disk.run(true).errors;
    assert_eq!(errors.lines().count(), 1, "{errors}");
    assert!(errors.contains("/x/d\\ne.fsproj"), "{errors}");
    assert!(errors.contains("is for a\\nb\\\\c.fsproj"), "{errors}");
}

/// Doggerel uses the manifest's name to find the project. It only needs to do that if a generator
/// comes from a package.
#[test]
fn only_a_package_needs_the_manifest_to_be_named_after_a_project() {
    let mut on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    let manifest = on_disk.path("other.toml");
    fs::rename(&on_disk.manifest, &manifest).unwrap();
    on_disk.manifest = manifest;
    let errors = on_disk.refused(true);
    assert_eq!(errors.len(), 1, "{errors:?}");
    let says = "the manifest of Foo.fsproj must be called Foo.fsproj.doggerel.toml";
    assert!(errors[0].contains(says), "{errors:?}");
    on_disk.put("other.toml", one_output().as_bytes());
    on_disk.done();
}

/// Puts each file that is read for a package into every state. Doggerel either uses the package or
/// reports an error that names it, and never changes anything when it reports an error.
///
/// There is a second package folder, which also contains the package, but it's never used.
#[test]
fn every_state_of_a_packages_files_is_answered() {
    const PACKAGE: &str = "packages/some.plugin/1.0.0";
    let census = coverage::open(file!(), "generate_package", &[]);
    let generator = format!("{PACKAGE}/doggerel/generator.wasm");
    let metadata = format!("{PACKAGE}/.nupkg.metadata");
    let intact = || {
        let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
        install(&on_disk, "packages", "Some.Plugin/1.0.0", &FIXTURE);
        install(&on_disk, "fallback", "Some.Plugin/1.0.0", &FIXTURE);
        let folders = ["packages", "fallback"].map(|folder| on_disk.path(folder));
        let folders = [&*folders[0], &*folders[1]];
        let project = on_disk.path("P.fsproj");
        let assets = assets(&project, &folders, &["Some.Plugin/1.0.0"]);
        on_disk.put(ASSETS, &assets);
        on_disk
    };
    assert_eq!(intact().done(), ["wrote Gen/A.fs"]);
    census.reached(&BTreeSet::new(), "written");
    for place in [ASSETS, &generator, &metadata] {
        for &state in State::ALL {
            let on_disk = intact();
            let contents = fs::read(on_disk.path(place)).unwrap();
            fs::remove_file(on_disk.path(place)).unwrap();
            if let Err(why) = on_disk.place(place, state, &contents) {
                census.unmakeable(&why);
                continue;
            }
            let is_intact = matches!(
                state,
                State::Regular | State::ReadOnly | State::Symlink | State::SymlinkOutOfTree
            );
            let is_absent = matches!(state, State::Missing | State::DanglingSymlink);
            let not_generated = "A.fs is not generated by the package Some.Plugin";
            let wrong = if is_intact {
                None
            } else if place == ASSETS {
                Some(if is_absent {
                    "does not exist"
                } else {
                    "cannot read"
                })
            } else if place == generator {
                match state {
                    State::Empty => Some(not_generated),
                    State::Unreadable | State::SymlinkLoop => Some("cannot read"),
                    _ => Some("does not contain a generator"),
                }
            } else {
                // The contents of this file don't matter.
                match state {
                    State::Empty | State::Unreadable => None,
                    State::SymlinkLoop => Some("cannot read"),
                    _ => Some("is not installed"),
                }
            };
            match wrong {
                None => assert_eq!(on_disk.done(), ["wrote Gen/A.fs"], "{place} {state:?}"),
                Some(why) => {
                    for check in [true, false] {
                        let errors = on_disk.refused(check);
                        assert_eq!(errors.len(), 1, "{place} {state:?}: {errors:?}");
                        assert!(errors[0].contains(why), "{place} {state:?}: {errors:?}");
                    }
                }
            }
            let outcome = if wrong.is_none() {
                "written"
            } else {
                "refused"
            };
            census.reached(&BTreeSet::from([state.dimension()]), outcome);
        }
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all \
         generator::command::",
    );
}

/// A manifest that is a link to an output is refused, and not written over.
#[test]
fn a_manifest_that_is_an_output_is_refused() {
    for directory in DIRECTORIES {
        let on_disk = OnDisk::new("");
        let output = format!("{directory}/A.fs");
        on_disk.put(&output, one_output_in(directory).as_bytes());
        fs::remove_file(&on_disk.manifest).unwrap();
        symlink(on_disk.path(&output), &on_disk.manifest).unwrap();
        let errors = on_disk.refused(false);
        let is_said = errors[0].ends_with("in the directory of the generated files");
        assert!(is_said, "{errors:?}");
    }
}

/// A manifest is found by a path of any kind, and what it names from where it is.
#[test]
fn a_manifest_is_found_by_a_relative_path() {
    let mut on_disk = OnDisk::new(&one_output());
    // As far as the root, and back down.
    let here = std::env::current_dir().unwrap();
    let up = "../".repeat(here.components().count());
    let whole = on_disk.manifest.to_str().unwrap().trim_start_matches('/');
    on_disk.manifest = PathBuf::from(format!("{up}{whole}"));
    assert_eq!(on_disk.done(), ["wrote Gen/A.fs"]);
}

/// A name is said on one line, whatever is in it, and as no other is.
#[test]
fn a_name_starts_no_line() {
    let on_disk = OnDisk::new(&one_output());
    on_disk.done();
    on_disk.put("Gen/x\n\u{1b}[31my", b"");
    let errors = on_disk.refused(true);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains(r"Gen/x\n\u{1b}[31my is in the"),
        "{errors:?}"
    );
    on_disk.put(r"Gen/x\n\u{1b}[31my", b"");
    let errors = on_disk.refused(true);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert_ne!(errors[0], errors[1]);
    // Not every system has a file of such a name, but any program may be given one.
    for (name, said) in [(b"\xff", r"\xff: error: "), (b"\xfe", r"\xfe: error: ")] {
        let manifest = PathBuf::from(OsStr::from_bytes(name));
        let done = execute(&Run {
            check: true,
            manifest,
        });
        assert!(done.errors.starts_with(said), "{done:?}");
    }
}

/// An input that leads into the directory by another way than its path says is refused: what
/// is there may be old. So is a generator that does.
#[test]
fn an_input_that_leads_into_the_directory_is_refused() {
    for directory in DIRECTORIES {
        let parent = Path::new(directory).parent().unwrap().to_str().unwrap();
        // The last three are the directory itself where the system takes them for its name.
        for input in [
            &format!("../project/{directory}/A.fs"),
            "link.fs",
            "links/A.fs",
            "root/A.fs",
            &format!("up/{directory}/A.fs"),
            &format!("{}/A.fs", directory.to_lowercase()),
            &format!("{}/A.fs", directory.to_uppercase()),
            &format!("{parent}{}/A.fs", directory[parent.len()..].to_uppercase()),
        ] {
            let of_an_input = [output("A.fs", &[]), output("B.fs", &[("a", input)])].concat();
            let of_a_generator = format!("[[output]]\nfile = \"A.fs\"\ngenerator = {input:?}\n");
            for outputs in [of_an_input, of_a_generator] {
                let on_disk = OnDisk::new(&format!(
                    "version = 1\ndirectory = {directory:?}\n{outputs}"
                ));
                on_disk.put(&format!("{directory}/A.fs"), b"module Old\n");
                for (link, target) in [
                    ("link.fs", &*format!("{directory}/A.fs")),
                    ("links", directory),
                    // The link itself is beside the directory.
                    (&format!("{directory}-link"), directory),
                    ("root", &format!("{directory}-link")),
                    ("up", ""),
                ] {
                    symlink(on_disk.path(target), on_disk.path(link)).unwrap();
                }
                let errors = on_disk.refused(false);
                let start = if on_disk.path(input).exists() {
                    format!("{input} is ")
                } else {
                    "cannot read ".to_owned()
                };
                assert!(errors[0].starts_with(&start), "{errors:?}");
            }
        }
    }
}

/// A generator or an input may be anywhere on the way to the directory, as long as it isn't in it.
#[test]
fn an_input_may_be_beside_the_directory() {
    let source = [
        "obj/one.fs",
        "obj/Mid/Gen.fs",
        "obj/Mid/Gen2/A.fs",
        "Mid/Gen/A.fs",
    ];
    for (input, generator) in source
        .into_iter()
        .zip(["obj/Mid/g.wasm", "g.wasm"].iter().cycle())
    {
        let output = output("A.fs", &[("a", input)]).replace("g.wasm", generator);
        let on_disk = OnDisk::new(&format!(
            "version = 1\ndirectory = \"obj/Mid/Gen\"\n{output}"
        ));
        on_disk.put(input, b"module A\nlet x = 1\n");
        on_disk.put(generator, &FIXTURE);
        assert_eq!(on_disk.done(), ["wrote obj/Mid/Gen/A.fs"], "{input}");
    }
}

/// An input in a directory that this system takes for that of the outputs, by a character
/// that is not ASCII, is refused: over every character of the basic plane, and directories
/// named by a letter or by a few that one character may be written for.
///
/// The system is asked, so this says little on Linux, where each name is its own.
#[test]
fn a_directory_by_another_spelling_is_the_directory() {
    let probe = tempfile::tempdir().unwrap();
    let letters = ('a'..='z').map(String::from);
    let several = [
        "ff", "fi", "fl", "ffi", "ffl", "st", "ss", "ij", "dz", "lj", "nj",
    ];
    for name in letters.chain(several.map(str::to_owned)) {
        fs::create_dir(probe.path().join(&name)).unwrap();
        fs::write(probe.path().join(&name).join("name"), name).unwrap();
    }
    let mut found = 0;
    for c in ('\u{80}'..='\u{ffff}').map(String::from) {
        // Most are the name of nothing here.
        let Ok(name) = fs::read_to_string(probe.path().join(&c).join("name")) else {
            continue;
        };
        found += 1;
        let input = format!("{c}/A.fs");
        let outputs = [output("A.fs", &[]), output("B.fs", &[("a", &input)])].concat();
        let on_disk = OnDisk::new(&format!("version = 1\ndirectory = {name:?}\n{outputs}"));
        on_disk.put(&format!("{name}/A.fs"), b"module Old\n");
        let errors = on_disk.refused(false);
        assert!(errors[0].starts_with(&format!("{input} is ")), "{errors:?}");
    }
    // A volume of macOS may tell a letter from its capital, and then has none of these.
    if cfg!(target_os = "macos") && probe.path().join("SS").exists() {
        assert!(found > 5, "{found}");
    }
}

/// An output is a file as any other that a program makes, and nothing is left beside it.
#[test]
fn an_output_is_an_ordinary_file() {
    let on_disk = OnDisk::new(&one_output());
    assert_eq!(on_disk.run(false).errors, "");
    let mode = |path: &str| {
        fs::metadata(on_disk.path(path))
            .unwrap()
            .permissions()
            .mode()
    };
    assert_eq!(mode("Gen/A.fs"), mode("one.fs"));
    assert_eq!(fs::read_dir(on_disk.path("Gen")).unwrap().count(), 1);
}

#[test]
fn arguments_are_read() {
    let parse = |arguments: &[&str]| Arguments::parse(arguments.iter().map(Into::into));
    let run = |check, manifest: &str| {
        let manifest = PathBuf::from(manifest);
        Ok(Arguments::Run(Run { check, manifest }))
    };
    assert_eq!(parse(&["a"]), run(false, "a"));
    assert_eq!(parse(&["a", "--check"]), run(true, "a"));
    assert_eq!(parse(&["--check", "a"]), run(true, "a"));
    assert_eq!(parse(&["--", "--check"]), run(false, "--check"));
    assert_eq!(parse(&["--help", "--no"]), Ok(Arguments::Help));
    assert_eq!(parse(&[]), Err(BadArguments::NoManifest));
    assert_eq!(parse(&["--check"]), Err(BadArguments::NoManifest));
    assert_eq!(
        parse(&["a", "b"]),
        Err(BadArguments::AnotherManifest("b".into()))
    );
    assert_eq!(
        parse(&["--chekc", "a"]),
        Err(BadArguments::NoOption("--chekc".into()))
    );
}
