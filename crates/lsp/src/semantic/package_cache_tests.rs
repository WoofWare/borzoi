//! What the assembly cache serves of a package's DLL, and of a pack's, once a
//! server has reason to doubt the entry, and once the DLL is another file.
//!
//! Over [`package_swap_tests`](super::package_swap_tests)' fixture: two packages
//! of two DLLs each and a pack of one. A DLL whose bytes changed under a stamp
//! that did not move cannot be made on demand, so its entry is planted instead:
//! an entry under the DLL's present stamp, of another assembly ([`plant`]). What
//! is served is right when it is what a server with no cache gives.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::build_points::BuildPoint;
use super::package_swap_tests::{
    Cell, Contents, Fixture, Kind, Server, assembly, cells, on_threads, settle, template,
    temporary, twin, write, write_dll,
};
use super::project_dll;
use crate::assembly_cache::{AssemblyCache, ComputedFrom};
use crate::observed::Unobserved;
use crate::observed::host_fs;

/// The tag of an assembly no fixture lays down.
const PLANTED: &str = "OLDx";

/// Every DLL's file name, the pack's first.
const DLLS: [&str; 5] = ["Fwk.dll", "bar0.dll", "bar1.dll", "foo0.dll", "foo1.dll"];

fn lay(root: &Path) -> Fixture {
    let cell: Cell = cells(0)
        .into_iter()
        .find(|cell| cell.kind == Kind::Packages)
        .unwrap();
    Fixture::lay(&root.join("in"), &cell, &template())
}

/// The path of the DLL called `name`, as an env of the fixture spells it.
fn dll(fixture: &Fixture, name: &str) -> PathBuf {
    let (dlls, _) = twin(fixture);
    dlls.into_iter()
        .find(|dll| dll.file_name().unwrap() == name)
        .unwrap_or_else(|| panic!("the env has no {name}"))
}

/// The version directory `dll`, a package's, lies in.
fn version(dll: &Path) -> &Path {
    dll.ancestors().nth(3).unwrap()
}

/// Put an entry under `dll`'s present stamp of the assembly [`PLANTED`], in
/// place of the entry it has.
fn plant(fixture: &Fixture, dll: &Path) {
    let stamp = borzoi_msbuild::observed::stat(&Unobserved::Harness.msbuild_observer(), dll);
    let stamp = stamp.unwrap();
    assert!(!stamp.racy, "precondition: {} has settled", dll.display());
    let bytes = assembly(&template(), PLANTED);
    let planted = AssemblyCache::at(fixture.cache()).populate(dll, || {
        Some(ComputedFrom {
            value: project_dll(dll, &bytes).unwrap(),
            stamp,
            digest: borzoi_msbuild::observed::bytes_digest(&bytes),
        })
    });
    assert!(planted.is_some());
}

/// One generation of `server`: its env, and the names of the DLLs the assembly
/// cache served building it. `at` is told each point of the build.
fn generation(
    server: &mut Server,
    fixture: &Fixture,
    mut at: impl FnMut(BuildPoint<'_>) + 'static,
) -> (Contents, Vec<String>) {
    let served: Rc<RefCell<Vec<String>>> = Rc::default();
    let hook = {
        let served = Rc::clone(&served);
        move |point: BuildPoint<'_>| {
            if let BuildPoint::Served(dll) = point {
                let name = dll.file_name().unwrap().to_str().unwrap();
                served.borrow_mut().push(name.to_string());
            }
            at(point);
        }
    };
    let (_, contents, _) = server.generation(fixture, || {}, hook, false);
    let mut served = served.take();
    served.sort();
    (contents, served)
}

/// A watch event naming `path` reaches `server`, as
/// `State::apply_watched_changes` hands one on.
fn event(server: &mut Server, path: &Path) {
    let event = server.workspace.watch_event();
    server.workspace.hint(&event, [path]);
    server.state.hint_assembly_paths(&[path.to_path_buf()]);
}

/// Every DLL but `name`, sorted as [`generation`] sorts them.
fn all_but(name: &str) -> Vec<&str> {
    DLLS.into_iter().filter(|dll| *dll != name).collect()
}

fn has_planted((_, tags): &Contents) -> bool {
    tags.iter().any(|tag| tag == PLANTED)
}

/// A directory no file can be made in until this is dropped.
struct ReadOnly(PathBuf);

impl ReadOnly {
    fn set(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn make(dir: PathBuf) -> ReadOnly {
        let dir = ReadOnly(dir);
        dir.set(0o555);
        assert!(
            std::fs::File::create_new(dir.0.join("probe")).is_err(),
            "precondition: a file can be made in a read-only directory; run as an ordinary user"
        );
        dir
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        self.set(0o755);
    }
}

/// `path` as an event may spell it: as it is, through a `.`, and in another
/// case where the platform's paths fold case.
fn spellings(path: &Path) -> Vec<PathBuf> {
    let dotted = path
        .parent()
        .unwrap()
        .join(".")
        .join(path.file_name().unwrap());
    let mut spellings = vec![path.to_path_buf(), dotted];
    let upper = PathBuf::from(path.to_str().unwrap().to_uppercase());
    if crate::paths::paths_equal(&upper, path) {
        spellings.push(upper);
    }
    spellings
}

/// Once a watch event has named a DLL, no build takes its entry again, a
/// pack's or a package's: whether the event comes before any env has read it or
/// after, however it spells the path, and whether or not the entry can be
/// written over. Every other DLL is served from its own. A server started later
/// is served the entry the read put in the old one's place, or, where none
/// could be, the old one.
#[test]
fn a_dll_an_event_named_is_read_whatever_entry_it_has() {
    let mut cases = Vec::new();
    for name in ["Fwk.dll", "foo0.dll"] {
        for spelling in 0..spellings(Path::new("/p/F.dll")).len() {
            for built_before in [false, true] {
                for read_only in [false, true] {
                    cases.push((name, spelling, built_before, read_only));
                }
            }
        }
    }
    let (_tmp, root) = temporary();
    let fixtures = on_threads(&cases, |i, _| lay(&root.join(i.to_string())));
    settle();
    let stale: Vec<String> = on_threads(&cases, |i, case| {
        let (name, spelling, built_before, read_only) = *case;
        let fixture = &fixtures[i];
        let dll = dll(fixture, name);
        let named = spellings(&dll).swap_remove(spelling);
        let context = format!(
            "{} named, env built before: {built_before}, read-only: {read_only}",
            named.display()
        );
        let right = twin(fixture);
        generation(&mut Server::cached(fixture), fixture, |_| {});
        plant(fixture, &dll);
        let _locked = read_only.then(|| ReadOnly::make(fixture.cache()));

        let mut server = Server::cached(fixture);
        if built_before {
            let (contents, served) = generation(&mut server, fixture, |_| {});
            assert_eq!(served, DLLS, "precondition; {context}");
            assert!(has_planted(&contents), "precondition; {context}");
        }
        event(&mut server, &named);
        let mut stale = Vec::new();
        for again in [false, true] {
            if again {
                server.state.drop_every_env();
            }
            let (contents, served) = generation(&mut server, fixture, |_| {});
            if contents != right || served != all_but(name) {
                stale.push(format!(
                    "again: {again}; {context}: {:?}, served {served:?}",
                    contents.1
                ));
            }
        }
        let (contents, served) = generation(&mut Server::cached(fixture), fixture, |_| {});
        if served != DLLS || has_planted(&contents) != read_only {
            stale.push(format!(
                "a later server; {context}: {:?}, served {served:?}",
                contents.1
            ));
        }
        stale
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(stale.is_empty(), "{}", stale.join("\n"));
}

/// How an env comes to be built again after an event that did not name a DLL
/// it confirms by its bytes.
#[derive(Clone, Copy, Debug)]
enum Rebuilt {
    /// The event named a file no env reads: the env is confirmed, the DLL's
    /// bytes are not those recorded, and the env goes.
    Unconfirmed,
    /// The event named another of the env's DLLs, and the env went at once.
    OtherDllNamed,
    /// Every env was dropped before the env could be confirmed.
    EveryEnvDropped,
}

/// A DLL that an env confirms by its bytes, its version's marker having moved
/// while the env was built, is read by the env built in its place after any
/// event, whatever the event named and whyever that env went, and not served
/// from the entry the first was. (A pack's DLL is always trusted.)
#[test]
fn a_dll_confirmed_by_its_bytes_is_read_after_any_event() {
    let all = [
        Rebuilt::Unconfirmed,
        Rebuilt::OtherDllNamed,
        Rebuilt::EveryEnvDropped,
    ];
    let stale = on_threads(&all, |_, &rebuilt| {
        let (_tmp, root) = temporary();
        let fixture = &lay(&root);
        settle();
        let (dll, other) = (dll(fixture, "foo0.dll"), dll(fixture, "bar0.dll"));
        let right = twin(fixture);
        generation(&mut Server::cached(fixture), fixture, |_| {});
        plant(fixture, &dll);

        let mut server = Server::cached(fixture);
        let marker = version(&dll).join(".nupkg.metadata");
        let (contents, served) = generation(&mut server, fixture, move |point| {
            if matches!(point, BuildPoint::ContentsRead) {
                std::fs::write(&marker, b"{ }").unwrap();
            }
        });
        assert_eq!(served, DLLS, "precondition; {rebuilt:?}");
        assert!(has_planted(&contents), "precondition; {rebuilt:?}");
        let entry = server.state.assembly_envs.values().next().unwrap();
        assert!(
            entry.contents.reads().any(|read| read.path == dll)
                && entry.contents.exempt_paths().all(|path| path != dll),
            "precondition: the DLL is confirmed by its bytes; {rebuilt:?}"
        );
        // So that its version is read through a handle again.
        settle();
        match rebuilt {
            Rebuilt::Unconfirmed => event(&mut server, &fixture.root.join("elsewhere.txt")),
            Rebuilt::OtherDllNamed => event(&mut server, &other),
            Rebuilt::EveryEnvDropped => {
                event(&mut server, &fixture.root.join("elsewhere.txt"));
                server.state.drop_every_env();
            }
        }
        let (contents, served) = generation(&mut server, fixture, |_| {});
        assert!(served.contains(&"Fwk.dll".to_string()), "{rebuilt:?}");
        (contents != right || served.contains(&"foo0.dll".to_string()))
            .then(|| format!("{rebuilt:?}: {:?}, served {served:?}", contents.1))
    });
    let stale: Vec<String> = stale.into_iter().flatten().collect();
    assert!(stale.is_empty(), "{}", stale.join("\n"));
}

/// An env that confirms a DLL by its bytes has them read after an event, though
/// another project's env is served the DLL's entry in between and confirms the
/// same read: an entry was computed before the event, and shows nothing of the
/// bytes since. Neither env is served with it again.
#[test]
fn a_hit_confirms_no_read_of_another_env() {
    let (_tmp, root) = temporary();
    let fixture = &lay(&root);
    let other = &fixture.with_another_project();
    settle();
    let dll = dll(fixture, "foo0.dll");
    let right = twin(fixture);
    generation(&mut Server::cached(fixture), fixture, |_| {});
    plant(fixture, &dll);

    let mut server = Server::cached(fixture);
    let marker = version(&dll).join(".nupkg.metadata");
    let moving_the_marker = || {
        let marker = marker.clone();
        move |point: BuildPoint<'_>| {
            if matches!(point, BuildPoint::ContentsRead) {
                std::fs::write(&marker, b"{ }").unwrap();
            }
        }
    };
    let (contents, _) = generation(&mut server, fixture, moving_the_marker());
    assert!(has_planted(&contents), "precondition");
    settle();
    event(&mut server, &fixture.root.join("elsewhere.txt"));
    let (contents, served) = generation(&mut server, other, moving_the_marker());
    assert_eq!(served, DLLS, "precondition: the other env is of hits");
    assert!(has_planted(&contents), "precondition");
    let confirming = |entry: &super::EnvEntry| entry.contents.reads().any(|read| read.path == dll);
    assert_eq!(server.state.assembly_envs.len(), 2, "precondition");
    assert!(
        server.state.assembly_envs.values().all(confirming),
        "precondition: both envs confirm the DLL by its bytes"
    );
    for project in [fixture, other] {
        let (contents, _) = generation(&mut server, project, |_| {});
        assert_eq!(contents, right);
    }
}

/// A hit whose version's marker moved after it is confirmed as the read it
/// stands for: by the stamp, and by the digest, of the file at the DLL's path.
/// So an event has the DLL's bytes read once, and the env stands.
#[test]
fn a_hit_is_confirmed_as_the_read_it_stands_for() {
    let (_tmp, root) = temporary();
    let fixture = &lay(&root);
    settle();
    let dll = dll(fixture, "foo0.dll");
    generation(&mut Server::cached(fixture), fixture, |_| {});
    let mut server = Server::cached(fixture);
    let marker = version(&dll).join(".nupkg.metadata");
    let (_, served) = generation(&mut server, fixture, move |point| {
        if matches!(point, BuildPoint::ContentsRead) {
            std::fs::write(&marker, b"{ }").unwrap();
        }
    });
    assert_eq!(served, DLLS, "precondition");
    let entry = server.state.assembly_envs.values().next().unwrap();
    let confirmed: Vec<_> = entry
        .contents
        .reads()
        .filter(|read| read.path == dll)
        .map(|read| read.observation.clone())
        .collect();
    assert_eq!(
        confirmed,
        [borzoi_msbuild::observed::read_stamped_now(&dll)]
    );
    event(&mut server, &fixture.root.join("elsewhere.txt"));
    let before = server.state.assembly_envs.values().next().unwrap();
    let before = std::sync::Arc::clone(&before.cached.env);
    let (after, _, built) = server.generation(fixture, || {}, |_| {}, false);
    assert!(std::sync::Arc::ptr_eq(&before, &after));
    assert_eq!(built, 0);
}

/// A package extracted again, its DLLs of the size and modification time they
/// had, is read again by the next server (#1769): whether it was extracted once
/// the build that stored its entry was over, or its marker went during that
/// build.
#[test]
fn a_package_extracted_again_is_read_again() {
    on_threads(&[false, true], |_, &during| {
        let (_tmp, root) = temporary();
        let fixture = &lay(&root);
        settle();
        let dll = dll(fixture, "foo0.dll");
        let marker = version(&dll).join(".nupkg.metadata");
        let at = {
            let marker = marker.clone();
            move |point: BuildPoint<'_>| {
                if during && matches!(point, BuildPoint::ContentsRead) {
                    std::fs::remove_file(&marker).unwrap();
                }
            }
        };
        generation(&mut Server::cached(fixture), fixture, at);
        let (_, served) = {
            // The entry is there: under a marker as good, it is served.
            write(&marker, b"{}");
            settle();
            generation(&mut Server::cached(fixture), fixture, |_| {})
        };
        assert_eq!(served, DLLS, "precondition; {during}");

        let shape = |path: &Path| {
            let meta = host_fs::metadata(path).unwrap();
            (meta.len(), meta.modified().unwrap())
        };
        let before = shape(&dll);
        std::fs::remove_file(&marker).unwrap();
        std::fs::remove_file(&dll).unwrap();
        write_dll(&dll, &assembly(&template(), "NEWx"));
        write(&marker, b"{}");
        assert_eq!(shape(&dll), before, "precondition; {during}");
        settle();
        let right = twin(fixture);
        assert!(right.1.contains(&"NEWx".to_string()), "precondition");
        for (again, expected) in [(false, all_but("foo0.dll")), (true, DLLS.to_vec())] {
            let (contents, served) = generation(&mut Server::cached(fixture), fixture, |_| {});
            assert_eq!(contents, right, "again: {again}; {during}");
            assert_eq!(served, expected, "again: {again}; {during}");
        }
    });
}
