//! What a server serves after a file changes behind its stamp, on a mount that
//! is not known, and an event of any kind follows: an env, an evaluation and the
//! diagnostics shown for a `.fsproj`, each of which trusts what an installed
//! version holds (D3's axiom), are what a server that starts then gives.
//!
//! No test can mount a file system whose stamps do not move, so the fixture's
//! stamps are held as they were ([`hold_tree_still`]) and its mount said to be
//! known or not ([`hold_every_mount`]). The rules themselves are held over two
//! mounts by `read_checks::tests::mounts`; here, that each holder is under them.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use super::build_points::BuildPoint;
use super::package_cache_tests::{dll, lay, notify, version};
use super::package_swap_tests::{Server, assembly, on_threads, settle, template, temporary, twin};
use borzoi_msbuild::ParsedProject;
use borzoi_msbuild::observed::ReadCounts;

use crate::observed::held_still::{hold_ancestors_still, hold_every_mount, hold_tree_still};
use crate::sdk_discovery::SdkDiscoveryEnv;
use crate::server::State;
use crate::uri::UriExt as _;
use crate::vfs::{Clock, Nanos};
use crate::workspace::Workspace;

/// The changes of a watched-files notification that names `path`.
fn naming(path: &Path) -> serde_json::Value {
    let uri = lsp_types::Uri::from_file_path(path).unwrap();
    serde_json::json!([{ "uri": uri.as_str(), "type": 2 }])
}

/// The events that can follow a change to the file at `changed`, below `root`:
/// each with its name and the changes its notification carries. `alias` is a
/// link to `root`.
fn events(root: &Path, alias: &Path, changed: &Path) -> Vec<(&'static str, serde_json::Value)> {
    let through = alias.join(changed.strip_prefix(root).unwrap());
    vec![
        ("the file", naming(changed)),
        ("the file, through a link", naming(&through)),
        ("its directory", naming(changed.parent().unwrap())),
        ("another file", naming(Path::new("/elsewhere/A.fs"))),
        (
            "nothing that can be read",
            serde_json::json!([{ "uri": 7 }]),
        ),
        ("nothing", serde_json::json!([])),
    ]
}

/// #2132's rows for an env that exists: a pack's DLL and a committed package's,
/// each rewritten behind its stamp. On a mount that is not known, whatever the
/// event names, the env served next holds the DLL as it is. On a known one a
/// DLL in an installed version is trusted never to change in place, so only an
/// event that names it has the env built again.
#[test]
fn an_env_reads_a_dll_changed_behind_its_stamp() {
    const EVENTS: usize = 7;
    let mut cases = Vec::new();
    for name in ["Fwk.dll", "foo0.dll"] {
        for event in 0..EVENTS {
            for known in [false, true] {
                cases.push((name, event, known));
            }
        }
    }
    let (_tmp, root) = temporary();
    let fixtures = on_threads(&cases, |i, _| lay(&root.join(i.to_string())));
    settle();
    let wrong: Vec<String> = on_threads(&cases, |i, &(name, event, known)| {
        let fixture = &fixtures[i];
        let _class = hold_every_mount(known);
        let dll = dll(fixture, name);
        let alias = root.join(format!("alias{i}"));
        std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
        let mut events = events(&fixture.root, &alias, &dll);
        events.push(("its version's directory", naming(version(&dll))));
        assert_eq!(events.len(), EVENTS);
        let (named, changes) = events.swap_remove(event);
        let mut server = Server::new(fixture);
        let mut serve = |changes: Option<serde_json::Value>| {
            if let Some(changes) = changes {
                notify(&mut server, changes);
            }
            server.generation(fixture, || {}, |_| {}, false).1
        };
        let before = serve(None);
        assert_eq!(serve(None), before, "precondition: nothing changed");
        let _silent = hold_tree_still(&fixture.root);
        std::fs::write(&dll, assembly(&template(), "NEWx")).unwrap();
        assert_eq!(serve(None), before, "precondition: the change is silent");
        let served = serve(Some(changes));
        let right = twin(fixture);
        assert!(right.holds("NEWx") && !before.holds("NEWx"), "precondition");
        let expected = if known && named != "the file" {
            &before
        } else {
            &right
        };
        (served != *expected)
            .then(|| format!("{name}, known: {known}, the event names {named}: {served}"))
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An env is not vouched for by what the assembly cache serves another
/// project's: a hit opens no DLL, so after it the first project's env still asks
/// the DLL's bytes for the event before it. A pack's DLL and a package's, on a
/// mount that is not known.
#[test]
fn a_cache_hit_for_one_project_vouches_for_no_other_s_env() {
    for name in ["Fwk.dll", "foo0.dll"] {
        let (_tmp, root) = temporary();
        let first = lay(&root);
        let second = first.with_another_project();
        settle();
        let _class = hold_every_mount(false);
        let mut server = Server::cached(&first);
        let before = server.generation(&first, || {}, |_| {}, false).1;
        notify(&mut server, naming(Path::new("/elsewhere/A.fs")));
        let served = Rc::new(RefCell::new(false));
        let hook = {
            let (served, name) = (Rc::clone(&served), name.to_string());
            move |point: BuildPoint<'_>| {
                if let BuildPoint::Served(dll) = point {
                    *served.borrow_mut() |= dll.ends_with(&name);
                }
            }
        };
        server.generation(&second, || {}, hook, false);
        assert!(*served.borrow(), "precondition: the cache serves {name}");
        // The change is one from before the event: with its stamp held, nothing
        // the server has done would have shown it. The cache looks at the stamp
        // there is, which no test can hold, so it is made only now.
        let _silent = hold_tree_still(&first.root);
        std::fs::write(dll(&first, name), assembly(&template(), "NEWx")).unwrap();
        let after = server.generation(&first, || {}, |_| {}, false).1;
        assert!(!before.holds("NEWx"), "precondition");
        assert_eq!(after, twin(&first), "{name}");
    }
}

/// A tree of an SDK and two projects that use it.
struct World {
    root: PathBuf,
    sdk: PathBuf,
    projects: [PathBuf; 2],
    env: SdkDiscoveryEnv,
}

impl World {
    /// Its SDK defines a constant, another if a file is there, and those of the
    /// files in a directory; and says which project the projects reference.
    fn lay(root: &Path) -> World {
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let dotnet = root.join("dotnet");
        let sdk = dotnet.join("sdk/10.0.100/Sdks/Microsoft.NET.Sdk/Sdk");
        std::fs::create_dir_all(&sdk).unwrap();
        crate::sdk_host::hosted::install_sdk_of(&sdk);
        write(&sdk.join("Sdk.props"), &World::props("ONE"));
        write(&sdk.join("Sdk.targets"), "<Project />");
        write(&sdk.join("extra/a.props"), &World::define("EXTRA"));
        let projects = ["A", "B"].map(|name| root.join(format!("repo/{name}/{name}.fsproj")));
        for project in &projects {
            write(project, World::PROJECT);
        }
        World {
            root: root.to_path_buf(),
            sdk,
            projects,
            env: crate::sdk_host::hosted::checked(SdkDiscoveryEnv {
                dotnet_root: Some(dotnet),
                ..SdkDiscoveryEnv::default()
            }),
        }
    }

    const PROJECT: &str = r#"<Project Sdk="Microsoft.NET.Sdk"><ItemGroup><ProjectReference Include="../$(Referenced)/Lib.fsproj" /></ItemGroup></Project>"#;

    fn define(constant: &str) -> String {
        format!(
            "<Project><PropertyGroup><DefineConstants>$(DefineConstants);{constant}</DefineConstants></PropertyGroup></Project>"
        )
    }

    fn props(constant: &str) -> String {
        format!(
            r#"<Project>
  <PropertyGroup><DefineConstants>$(DefineConstants);{constant}</DefineConstants><Referenced>{constant}</Referenced></PropertyGroup>
  <PropertyGroup Condition="Exists('$(MSBuildThisFileDirectory)marker')"><DefineConstants>$(DefineConstants);MARKED</DefineConstants></PropertyGroup>
  <Import Project="$(MSBuildThisFileDirectory)extra/*.props" />
</Project>"#
        )
    }

    fn state(&self) -> State {
        let mut state = State::default();
        state.workspace = Workspace::with_env(self.env.clone());
        // No stamp of what was just written is racy.
        state.clock = Clock::HostAhead(std::time::Duration::from_secs(3600));
        state
    }

    /// What `state` serves of each project in a generation of its own, and what
    /// confirming the evaluations asked.
    fn serve(&self, state: &mut State, projects: &[PathBuf]) -> (Vec<ParsedProject>, ReadCounts) {
        state.begin_generation();
        let served = projects.iter().map(|project| {
            let parsed = state.workspace.project(project).expect("it evaluates");
            let mut parsed = parsed.clone();
            // How the evaluation came to be, and no answer.
            parsed.read_set = Default::default();
            parsed.read_counts = Default::default();
            parsed
        });
        let served = served.collect();
        let ended = state.end_generation();
        (served, ended.evaluations.validation)
    }
}

fn tell(state: &mut State, changes: serde_json::Value) {
    let (connection, _client) = lsp_server::Connection::memory();
    let params = serde_json::json!({ "changes": changes });
    let method = "workspace/didChangeWatchedFiles".to_string();
    crate::server::handle_notification(
        state,
        &connection,
        lsp_server::Notification { method, params },
    );
}

/// The changes to what an SDK holds, each with the file changed: a text it
/// imports, whether a file it asks after is there, and what a directory it lists
/// holds.
const CHANGES: [(&str, &str); 4] = [
    ("a text", "Sdk.props"),
    ("a file that was not there", "marker"),
    ("a listing", "extra/b.props"),
    ("a listed text", "extra/a.props"),
];

fn change(world: &World, at: &str) -> PathBuf {
    let path = world.sdk.join(at);
    let text = match at {
        "Sdk.props" => World::props("TWO"),
        "marker" => String::new(),
        _ => World::define("CHANGED"),
    };
    std::fs::write(&path, text).unwrap();
    path
}

/// An evaluation is asked again for all that it trusts of its SDK once any event
/// follows a change behind a stamp, on a mount that is not known; and each of two
/// that share the SDK is.
#[test]
fn an_evaluation_reads_an_sdk_changed_behind_its_stamps() {
    for (what, at) in CHANGES {
        for event in 0..6 {
            let (_tmp, root) = temporary();
            let world = World::lay(&root);
            let alias = root.with_extension("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            let _class = hold_every_mount(false);
            let mut state = world.state();
            let (before, _) = world.serve(&mut state, &world.projects);
            let _silent = hold_tree_still(&world.root);
            let changed = change(&world, at);
            assert_eq!(
                world.serve(&mut state, &world.projects).0,
                before,
                "{what}: silent"
            );
            let (named, changes) = events(&world.root, &alias, &changed).swap_remove(event);
            tell(&mut state, changes);
            let (right, _) = world.serve(&mut world.state(), &world.projects);
            assert_ne!(right, before, "precondition: {what} matters");
            // In two generations, as two requests would.
            for (project, right) in world.projects.iter().zip(&right) {
                let (served, _) = world.serve(&mut state, std::slice::from_ref(project));
                assert!(
                    served[0] == *right,
                    "{what} changed, the event names {named}: {} is served as it was",
                    project.display()
                );
            }
            std::fs::remove_file(&alias).unwrap();
        }
    }
}

/// On a known mount, what evaluations trust is asked once, at the first event
/// after it was read, however many of them share it and in however many
/// generations they are asked for: the second project's costs what it does with
/// no event. And no later event asks again.
#[test]
fn what_evaluations_trust_is_asked_once_on_a_known_mount() {
    let (_tmp, root) = temporary();
    let world = World::lay(&root);
    let _still = hold_ancestors_still(&root);
    let _class = hold_every_mount(true);
    let mut state = world.state();
    let mut costs = |event: bool| {
        if event {
            tell(&mut state, naming(Path::new("/elsewhere/A.fs")));
        }
        let each = world.projects.each_ref().map(std::slice::from_ref);
        each.map(|project| world.serve(&mut state, project).1)
    };
    for _ in 0..3 {
        costs(false);
    }
    let settled = costs(false);
    let first = costs(true);
    // `Sdk.props`, `Sdk.targets` and `extra/a.props`.
    assert_eq!(first[0].opens, settled[0].opens + 3, "each text, once");
    assert_eq!(first[1], settled[1], "nothing that they share, again");
    for _ in 0..2 {
        assert_eq!(costs(true), settled, "nothing at a later event");
    }
}

/// The diagnostics shown for a `.fsproj` buffer are owed again once an event
/// follows a change behind a stamp to the SDK they read, on a mount that is not
/// known: whether they were shown before the change or, computed before it, are
/// shown after the event.
#[test]
fn shown_diagnostics_hear_of_an_sdk_changed_behind_its_stamps() {
    for shown_first in [true, false] {
        for event in 0..6 {
            let (_tmp, root) = temporary();
            let world = World::lay(&root);
            let alias = root.with_extension("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            let _class = hold_every_mount(false);
            let mut state = world.state();
            let uri = lsp_types::Uri::from_file_path(&world.projects[0]).unwrap();
            let open = HashSet::from([uri.clone()]);
            let buffer: Arc<str> = Arc::from(format!("{}<!-- unsaved -->", World::PROJECT));
            let mut at = i128::MAX / 2;
            let mut generation = |state: &mut State| {
                at += 1;
                state.workspace.begin_generation(Nanos(at));
            };
            generation(&mut state);
            let diagnosed = crate::server::grouped_for_uri(
                &uri,
                &buffer,
                &mut state.workspace,
                &mut crate::parses::ParseMemo::default(),
            );
            let mut computed = Some(diagnosed.expect("an .fsproj is diagnosed").shown);
            state.workspace.end_generation();
            if shown_first {
                state
                    .workspace
                    .show_buffer_diagnostics(computed.take().unwrap());
                for _ in 0..2 {
                    generation(&mut state);
                    assert!(state.workspace.moved_buffer_diagnostics(&open).is_empty());
                    state.workspace.end_generation();
                }
            }
            let _silent = hold_tree_still(&world.root);
            let changed = change(&world, "Sdk.props");
            let (named, changes) = events(&world.root, &alias, &changed).swap_remove(event);
            tell(&mut state, changes);
            if let Some(computed) = computed {
                state.workspace.show_buffer_diagnostics(computed);
            }
            generation(&mut state);
            assert_eq!(
                state.workspace.moved_buffer_diagnostics(&open),
                std::slice::from_ref(&uri),
                "shown before the change: {shown_first}, the event names {named}"
            );
            state.workspace.end_generation();
            std::fs::remove_file(&alias).unwrap();
        }
    }
}
