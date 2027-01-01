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
use crate::uri::UriExt as _;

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
    let dlls = twin(fixture).paths(fixture);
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
    plant_as(fixture, dll, &assembly(&template(), PLANTED));
}

/// Put an entry under `dll`'s present stamp that holds the projection of [`PLANTED`], and says
/// that it's of `read`.
fn plant_as(fixture: &Fixture, dll: &Path, read: &[u8]) {
    let stamp = borzoi_msbuild::observed::stat(&Unobserved::Harness.msbuild_observer(), dll);
    let stamp = stamp.unwrap();
    assert!(!stamp.racy, "precondition: {} has settled", dll.display());
    let bytes = assembly(&template(), PLANTED);
    let planted = AssemblyCache::at(fixture.cache()).populate(dll, || {
        Some(ComputedFrom {
            value: project_dll(dll, &bytes).unwrap(),
            stamp,
            digest: borzoi_msbuild::observed::bytes_digest(read),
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

/// A watch event naming `path` reaches `server`.
fn event(server: &mut Server, path: &Path) {
    let uri = lsp_types::Uri::from_file_path(path).unwrap();
    notify(
        server,
        serde_json::json!([{ "uri": uri.as_str(), "type": 2 }]),
    );
}

/// A watched-files notification of `changes` reaches `server` through the
/// language server's own handler.
fn notify(server: &mut Server, changes: serde_json::Value) {
    let mut state = crate::server::State::default();
    let swap = |state: &mut crate::server::State, server: &mut Server| {
        std::mem::swap(&mut state.workspace, &mut server.workspace);
        std::mem::swap(&mut state.semantic, &mut server.state);
    };
    swap(&mut state, server);
    let (connection, _client) = lsp_server::Connection::memory();
    let params = serde_json::json!({ "changes": changes });
    let method = "workspace/didChangeWatchedFiles".to_string();
    crate::server::handle_notification(
        &mut state,
        &connection,
        lsp_server::Notification { method, params },
    );
    swap(&mut state, server);
}

/// Every DLL but `name`, sorted as [`generation`] sorts them.
fn all_but(name: &str) -> Vec<&str> {
    DLLS.into_iter().filter(|dll| *dll != name).collect()
}

fn has_planted(contents: &Contents) -> bool {
    contents.holds(PLANTED)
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
/// after, by the DLL's path as the env has it, through a `.` or in another case,
/// and whether or not the entry can be written over. Every other DLL is served
/// from its own. A server started later is served the entry the read put in the
/// old one's place, or, where none could be, the old one.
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
                    "again: {again}; {context}: {contents}, served {served:?}"
                ));
            }
        }
        let (contents, served) = generation(&mut Server::cached(fixture), fixture, |_| {});
        if served != DLLS || has_planted(&contents) != read_only {
            stale.push(format!(
                "a later server; {context}: {contents}, served {served:?}"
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
    /// The event came before the env was built, and none since: the DLL's bytes
    /// are read all the same, are not those recorded, and the env goes.
    EventBefore,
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
        Rebuilt::EventBefore,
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
        if matches!(rebuilt, Rebuilt::EventBefore) {
            event(&mut server, &fixture.root.join("elsewhere.txt"));
        }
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
            Rebuilt::EventBefore => {}
        }
        let (contents, served) = generation(&mut server, fixture, |_| {});
        assert!(served.contains(&"Fwk.dll".to_string()), "{rebuilt:?}");
        (contents != right || served.contains(&"foo0.dll".to_string()))
            .then(|| format!("{rebuilt:?}: {contents}, served {served:?}"))
    });
    let stale: Vec<String> = stale.into_iter().flatten().collect();
    assert!(stale.is_empty(), "{}", stale.join("\n"));
}

/// A DLL that one project's env confirms by its bytes is read, after any event,
/// by an env built for another project before the first is asked for again, and
/// not served from the entry the first was: that env could trust the DLL by
/// now, and would never ask after its bytes. Both envs are right at once.
#[test]
fn a_dll_one_env_confirms_is_read_by_another_after_an_event() {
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
    let (contents, _) = generation(&mut server, fixture, move |point| {
        if matches!(point, BuildPoint::ContentsRead) {
            std::fs::write(&marker, b"{ }").unwrap();
        }
    });
    assert!(has_planted(&contents), "precondition");
    settle();
    event(&mut server, &fixture.root.join("elsewhere.txt"));
    let (contents, served) = generation(&mut server, other, |_| {});
    let trusted = server
        .state
        .assembly_envs
        .values()
        .any(|entry| entry.contents.exempt_paths().any(|path| path == dll));
    assert!(trusted, "precondition: the other env trusts the DLL");
    assert_eq!(contents, right);
    // The first env confirms both DLLs of the version by their bytes.
    assert_eq!(served, ["Fwk.dll", "bar0.dll", "bar1.dll"]);
    let (contents, _) = generation(&mut server, fixture, |_| {});
    assert_eq!(contents, right);
}

/// How an env that trusts a pack's DLL goes, once an event has come on a mount whose stamps
/// can miss a change.
#[derive(Clone, Copy, Debug)]
enum Gone {
    /// The DLL's bytes are not those recorded.
    Unconfirmed,
    /// The event named another of the env's DLLs, and the env went at once.
    OtherDllNamed,
    /// It was dropped before it could be confirmed.
    Dropped,
    /// It's still there: another project's env is built before it's asked for again.
    NotYet,
}

/// A pack's DLL is trusted, but on a mount whose stamps can miss a change, an event has its
/// bytes asked for. Where they've changed, no env built from then on is served the DLL's entry,
/// however the env that trusted it goes, or if it hasn't gone yet. Where a mount's stamps show
/// every change, the entry is served as ever.
#[test]
fn a_trusted_dll_whose_bytes_changed_is_not_served_from_its_entry() {
    let gone = [
        Gone::Unconfirmed,
        Gone::OtherDllNamed,
        Gone::Dropped,
        Gone::NotYet,
    ];
    let cases: Vec<(Gone, bool, bool)> = gone
        .into_iter()
        .flat_map(|gone| {
            [
                (gone, true, false),
                (gone, false, false),
                (gone, true, true),
            ]
        })
        .collect();
    let (_tmp, root) = temporary();
    let fixtures = on_threads(&cases, |i, _| lay(&root.join(i.to_string())));
    let others: Vec<Fixture> = fixtures.iter().map(Fixture::with_another_project).collect();
    settle();
    let stale = on_threads(&cases, |i, &(gone, changed, known)| {
        let (fixture, other) = (&fixtures[i], &others[i]);
        let _mounts = crate::observed::held_still::hold_every_mount(known);
        let _still = crate::observed::held_still::hold_ancestors_still(&fixture.root);
        let dll = dll(fixture, "Fwk.dll");
        let right = twin(fixture);
        generation(&mut Server::cached(fixture), fixture, |_| {});
        if changed {
            plant(fixture, &dll);
        }
        // Nothing is trusted by a way that has just changed, and the cache lies beside it.
        settle();
        let mut server = Server::cached(fixture);
        for _ in 0..3 {
            let (contents, _) = generation(&mut server, fixture, |_| {});
            assert_eq!(has_planted(&contents), changed, "precondition; {gone:?}");
        }
        let entry = server.state.assembly_envs.values().next().unwrap();
        let trusted = entry.contents.exempt_paths().any(|path| path == dll);
        assert!(trusted, "precondition: the env trusts the DLL; {gone:?}");

        let elsewhere = fixture.root.join("elsewhere.txt");
        let named = self::dll(fixture, "bar0.dll");
        match gone {
            Gone::OtherDllNamed => event(&mut server, &named),
            Gone::Unconfirmed | Gone::Dropped | Gone::NotYet => event(&mut server, &elsewhere),
        }
        if matches!(gone, Gone::Dropped) {
            server.state.drop_every_env();
        }
        let asked = if matches!(gone, Gone::NotYet) {
            other
        } else {
            fixture
        };
        let (contents, served) = generation(&mut server, asked, |_| {});
        let from_entry = served.iter().any(|served| served == "Fwk.dll");
        // Where no stamp can miss a change, the planted entry stands for one that can't be.
        let fault = match changed && !known {
            true => contents != right || from_entry,
            false => has_planted(&contents) != changed || (!served.is_empty() && !from_entry),
        };
        fault.then(|| {
            format!("{gone:?}, changed {changed}, known {known}: {contents}, served {served:?}")
        })
    });
    let stale: Vec<String> = stale.into_iter().flatten().collect();
    assert!(stale.is_empty(), "{}", stale.join("\n"));
}

/// A check by contents that is no env's, a PDB image's say, has the DLL's bytes
/// read after an event, though an env is served the DLL's entry in between and
/// confirms the same read: an entry was computed before the event, and shows
/// nothing of the bytes since.
#[test]
fn a_hit_confirms_no_other_holders_read() {
    let (_tmp, root) = temporary();
    let fixture = &lay(&root);
    settle();
    let dll = dll(fixture, "foo0.dll");
    generation(&mut Server::cached(fixture), fixture, |_| {});
    plant(fixture, &dll);

    let mut server = Server::cached(fixture);
    // A read of the DLL as it was, of which the planted entry is.
    let digest = borzoi_msbuild::observed::bytes_digest(&assembly(&template(), PLANTED));
    let began = server.workspace.reads_begin().began();
    let observer = began.observer();
    borzoi_msbuild::observed::stat_for_cache(observer.observer(), &dll)
        .unwrap()
        .record_cached_read(digest);
    let held = server.workspace.cache_checks(&observer.finish().0);
    assert!(server.workspace.confirm_cache(&held), "precondition");
    event(&mut server, &fixture.root.join("elsewhere.txt"));
    let marker = version(&dll).join(".nupkg.metadata");
    let (_, served) = generation(&mut server, fixture, move |point| {
        if matches!(point, BuildPoint::ContentsRead) {
            std::fs::write(&marker, b"{ }").unwrap();
        }
    });
    assert_eq!(served, DLLS, "precondition: the env is of hits");
    let entry = server.state.assembly_envs.values().next().unwrap();
    assert!(
        entry.contents.reads().any(|read| read.path == dll),
        "precondition: the env confirms the DLL by its bytes"
    );
    assert!(!server.workspace.confirm_cache(&held));
}

/// Where a notification's paths cannot all be read, any DLL may be among them,
/// and none is served from its entry again: one URI the parser rejects fails
/// the whole batch, and one that names no file of this machine is a path not
/// known.
#[test]
fn a_notification_of_unread_paths_has_every_dll_read() {
    let changes = |uri: &str| serde_json::json!([{ "uri": uri, "type": 2 }]);
    let cases = [
        ("malformed", changes("not a uri"), true),
        ("another scheme", changes("remote://host/p/F.dll"), true),
        ("no changes", serde_json::json!([]), false),
    ];
    on_threads(&cases, |_, (name, changes, unread)| {
        let (_tmp, root) = temporary();
        let fixture = &lay(&root);
        settle();
        let right = twin(fixture);
        generation(&mut Server::cached(fixture), fixture, |_| {});
        plant(fixture, &dll(fixture, "foo0.dll"));
        let mut server = Server::cached(fixture);
        notify(&mut server, changes.clone());
        let (contents, served) = generation(&mut server, fixture, |_| {});
        if *unread {
            assert_eq!((contents, served), (right, Vec::new()), "{name}");
        } else {
            assert_eq!(served, DLLS, "{name}");
        }
    });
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
        assert!(right.holds("NEWx"), "precondition");
        for (again, expected) in [(false, all_but("foo0.dll")), (true, DLLS.to_vec())] {
            let (contents, served) = generation(&mut Server::cached(fixture), fixture, |_| {});
            assert_eq!(contents, right, "again: {again}; {during}");
            assert_eq!(served, expected, "again: {again}; {during}");
        }
    });
}

fn assets(fixture: &Fixture, project: &str) -> PathBuf {
    fixture.root.join(project).join("obj/project.assets.json")
}

/// Rewrite `project`'s assets file without the framework reference, or without package foo.
fn without(fixture: &Fixture, project: &str, what: &str) {
    let path = assets(fixture, project);
    let mut json: serde_json::Value =
        serde_json::from_slice(&host_fs::read(&path).unwrap()).unwrap();
    if what == "framework" {
        json["project"]["frameworks"]["net10.0"]["frameworkReferences"] = serde_json::json!({});
    } else {
        json["targets"]["net10.0"]
            .as_object_mut()
            .unwrap()
            .remove("foo/1.0.0")
            .unwrap();
        json["libraries"]
            .as_object_mut()
            .unwrap()
            .remove("foo/1.0.0")
            .unwrap();
    }
    write(&path, json.to_string().as_bytes());
}

/// A package's DLL that an env confirms by its bytes has changed, on a mount whose stamps can
/// miss it. The env goes before any event comes: it's dropped, or its project stops
/// referencing the package. An env built after the event doesn't have the old projection.
#[test]
fn a_confirmed_dll_of_an_env_gone_before_the_event() {
    let cases = ["still there", "dropped", "unreferenced"];
    let (_tmp, root) = temporary();
    let fixtures = on_threads(&cases, |i, _| lay(&root.join(i.to_string())));
    settle();
    let stale = on_threads(&cases, |i, &how| {
        let fixture = &fixtures[i];
        let _mounts = crate::observed::held_still::hold_every_mount(false);
        let _still = crate::observed::held_still::hold_ancestors_still(&fixture.root);
        let dll = dll(fixture, "foo0.dll");
        let right = twin(fixture);
        generation(&mut Server::cached(fixture), fixture, |_| {});
        plant(fixture, &dll);
        settle();
        let mut server = Server::cached(fixture);
        let marker = version(&dll).join(".nupkg.metadata");
        let (contents, _) = generation(&mut server, fixture, move |point| {
            if matches!(point, BuildPoint::ContentsRead) {
                std::fs::write(&marker, b"{ }").unwrap();
            }
        });
        assert!(has_planted(&contents), "precondition");
        let entry = server.state.assembly_envs.values().next().unwrap();
        assert!(
            entry.contents.reads().any(|read| read.path == dll)
                && entry.contents.exempt_paths().all(|path| path != dll),
            "precondition: confirmed by its bytes"
        );
        settle();
        let original = host_fs::read(assets(fixture, "App")).unwrap();
        match how {
            "dropped" => server.state.drop_every_env(),
            "unreferenced" => {
                without(fixture, "App", "foo");
                let (without, _) = generation(&mut server, fixture, |_| {});
                assert!(
                    !has_planted(&without) && without != right,
                    "precondition: {without}"
                );
            }
            _ => {}
        }
        event(&mut server, &fixture.root.join("elsewhere.txt"));
        write(&assets(fixture, "App"), &original);
        let (contents, served) = generation(&mut server, fixture, |_| {});
        (contents != right).then(|| format!("{how}: {contents}, served {served:?}"))
    });
    let stale: Vec<String> = stale.into_iter().flatten().collect();
    assert!(stale.is_empty(), "{}", stale.join("\n"));
}

/// In every short sequence of builds, events, drops and changes of reference, by two projects:
/// once an event has come after an env held a DLL's old projection, no env served holds it.
#[test]
fn no_sequence_of_builds_and_events_serves_an_old_projection() {
    let steps = [
        "App",
        "Other",
        "app-refs",
        "other-refs",
        "event",
        "named",
        "drop",
    ];
    const MOST: usize = 5;
    let mut sequences: Vec<Vec<&str>> = vec![vec!["App"]];
    let mut all: Vec<Vec<&str>> = Vec::new();
    for _ in 1..MOST {
        sequences = sequences
            .iter()
            .flat_map(|sequence| {
                steps.iter().map(|step| {
                    let mut longer = sequence.clone();
                    longer.push(*step);
                    longer
                })
            })
            .collect();
        all.extend(
            sequences
                .iter()
                .filter(|s| matches!(s.last(), Some(&"App" | &"Other")))
                .cloned(),
        );
    }
    let chunks: Vec<&[Vec<&str>]> = all.chunks(all.len().div_ceil(64)).collect();
    let (_tmp, root) = temporary();
    let fixtures = on_threads(&chunks, |i, _| lay(&root.join(i.to_string())));
    let others: Vec<Fixture> = fixtures.iter().map(Fixture::with_another_project).collect();
    settle();
    let out = on_threads(&chunks, |i, chunk| {
        let (fixture, other) = (&fixtures[i], &others[i]);
        let _mounts = crate::observed::held_still::hold_every_mount(false);
        let _still = crate::observed::held_still::hold_ancestors_still(&fixture.root);
        let dll = dll(fixture, "Fwk.dll");
        generation(&mut Server::cached(fixture), fixture, |_| {});
        let names = ["App", "Other"];
        let originals = names.map(|name| host_fs::read(assets(fixture, name)).unwrap());
        let mut stale = Vec::new();
        for sequence in chunk.iter() {
            plant(fixture, &dll);
            let mut server = Server::cached(fixture);
            let mut with = [true, true];
            for (name, original) in names.iter().zip(&originals) {
                write(&assets(fixture, name), original);
            }
            let (mut seen, mut over) = (false, false);
            for (at, step) in sequence.iter().enumerate() {
                match *step {
                    "App" | "Other" => {
                        let asked = if *step == "App" { fixture } else { other };
                        let (contents, _) = generation(&mut server, asked, |_| {});
                        let planted = has_planted(&contents);
                        if planted && over {
                            stale.push((at + 1, sequence.join(" ")));
                            break;
                        }
                        seen |= planted;
                    }
                    "app-refs" | "other-refs" => {
                        let which = usize::from(*step == "other-refs");
                        with[which] = !with[which];
                        if with[which] {
                            write(&assets(fixture, names[which]), &originals[which]);
                        } else {
                            without(fixture, names[which], "framework");
                        }
                    }
                    "event" => {
                        event(&mut server, &fixture.root.join("elsewhere.txt"));
                        over |= seen;
                    }
                    "named" => {
                        event(&mut server, &self::dll(fixture, "bar0.dll"));
                        over |= seen;
                    }
                    "drop" => server.state.drop_every_env(),
                    _ => unreachable!(),
                }
            }
        }
        stale
    });
    let mut stale: Vec<(usize, String)> = out.into_iter().flatten().collect();
    stale.sort();
    let shown: Vec<&str> = stale.iter().take(40).map(|(_, s)| s.as_str()).collect();
    assert!(
        stale.is_empty(),
        "{} of {} stale:\n{}",
        stale.len(),
        all.len(),
        shown.join("\n")
    );
}

/// A DLL in doubt is read, and its entry still serves if it's of the bytes read, so that the
/// DLL needn't be projected again. Here such an entry holds another assembly's projection, to
/// tell it by.
#[test]
fn a_dll_in_doubt_is_served_an_entry_of_its_bytes() {
    let (_tmp, root) = temporary();
    let fixture = &lay(&root);
    settle();
    let _mounts = crate::observed::held_still::hold_every_mount(false);
    let dll = dll(fixture, "Fwk.dll");
    plant_as(fixture, &dll, &host_fs::read(&dll).unwrap());
    let mut server = Server::cached(fixture);
    event(&mut server, &fixture.root.join("elsewhere.txt"));
    let (contents, served) = generation(&mut server, fixture, |_| {});
    assert!(has_planted(&contents), "{contents}");
    assert_eq!(served, [""; 0], "each was read");
}
