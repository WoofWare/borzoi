//! `borzoi::sdk_host::ResidentHostfxr`, the resident accelerator, held to a
//! fresh `borzoi::sdk_host::ask_hostfxr` helper over the devshell's own
//! hostfxr: generated installs and working directories asked in a mixed
//! order, each answer equal to the fresh helper's, all of them from one
//! server and none from a fallback.
//!
//! Then the slot's lifecycle: a library replaced or rewritten is loaded
//! again, a second library takes the slot, a dead server or one whose
//! response cannot be read is dropped and the fresh helper answers, and
//! the next ask gets a new server rather than a stale response. And what a
//! watch event does to the server: it outlives one only where its library
//! lies on a mount that is known.
//!
//! macOS and Linux only: the server is.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use borzoi::sdk_host::{HOSTFXR_LIBRARY, HostfxrAnswer, ResidentHostfxr, Served, ask_hostfxr};

use crate::common::host_fs;
use crate::common::hostfxr::{helper, hostfxr_path, real_hostfxr};
use crate::sdk_host_serve::{
    CASES, Case, Rng, behaving, case, fixed, hostpolicy, named, scratch, simple_question, stand_in,
    threaded,
};

/// Each generated question, and each fixed one, asked three times in a
/// shuffled order, is answered exactly as a fresh helper answers it. Every
/// answer comes from the one server: one spawn and no fallback, so an
/// accelerator that fell back each time, or answered a question with
/// another's answer, fails.
///
/// It runs twice: for the devshell's hostfxr in place, which the server
/// answers in its own process, and for a link to it outside the verified
/// layout, which it answers in forks; every answer says which.
#[test]
fn the_accelerator_answers_as_a_fresh_helper_does() {
    use crate::common::hostfxr::linked_outside_layout;
    let (_in_server, here) = scratch();
    accelerator_answers_as_a_fresh_helper_does(&here, &real_hostfxr(), Served::InServer);
    let (_in_fork, there) = scratch();
    let link = linked_outside_layout(&there);
    accelerator_answers_as_a_fresh_helper_does(&there, &link, Served::InFork);
}

/// [`the_accelerator_answers_as_a_fresh_helper_does`] over `real`, with
/// cases under `scratch`, each answer given by `served`'s process.
fn accelerator_answers_as_a_fresh_helper_does(scratch: &Path, real: &Path, served: Served) {
    let mut rng = Rng(0x5eed_1456);
    let mut cases: Vec<(Case, HostfxrAnswer)> = fixed(scratch);
    for index in 0..CASES {
        let case = case(scratch, index, &mut rng);
        let fresh = ask_hostfxr(
            helper(),
            &hostfxr_path(real),
            &hostfxr_path(&case.root),
            &hostfxr_path(&case.working),
        )
        .expect("a fresh helper answers");
        cases.push((case, fresh));
    }
    let mut order: Vec<usize> = (0..cases.len()).flat_map(|i| [i, i, i]).collect();
    for i in (1..order.len()).rev() {
        order.swap(i, rng.below(i + 1));
    }
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    assert_eq!(resident.server_id(), None, "no server before the first ask");
    for (asked, &index) in order.iter().enumerate() {
        let (case, expected) = &cases[index];
        let before = resident.answered_in_server();
        assert_eq!(
            resident
                .ask(
                    &hostfxr_path(real),
                    &hostfxr_path(&case.root),
                    &hostfxr_path(&case.working)
                )
                .as_ref(),
            Ok(expected),
            "ask {asked} (case {index})"
        );
        assert_eq!(
            resident.answered_in_server() - before,
            usize::from(served == Served::InServer),
            "ask {asked} (case {index}): answered {served:?}?"
        );
    }
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 0));
}

/// A writable copy of the library `of` at `path`, put there by a rename, so
/// it is a new file wherever one stood.
fn place_copy(of: &Path, path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let staged = path.with_extension("staged");
    std::fs::copy(of, &staged).unwrap();
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&staged, path).unwrap();
}

/// A library replaced at its path is loaded again: once a library with no
/// `hostfxr_resolve_sdk2` stands there, the answer is the fresh helper's
/// `Err`, not the old server's answer; once a hostfxr stands there again, a
/// new server answers.
#[test]
fn a_replaced_library_is_loaded_again() {
    let (_dir, scratch) = scratch();
    let (root, working, answer) = simple_question(&scratch);
    let library = scratch.join(HOSTFXR_LIBRARY);
    place_copy(&real_hostfxr(), &library);
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer.clone())
    );
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer.clone())
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 0));
    place_copy(&hostpolicy(), &library);
    let asked = resident.ask(
        &hostfxr_path(&library),
        &hostfxr_path(&root),
        &hostfxr_path(&working),
    );
    assert!(
        matches!(&asked, Err(why) if why.contains("dlsym")),
        "{asked:?}"
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (2, 1));
    place_copy(&real_hostfxr(), &library);
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer)
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (3, 1));
}

/// A library rewritten in place, its inode kept, is loaded again: its
/// mtime moved.
#[test]
fn a_library_rewritten_in_place_is_loaded_again() {
    let (_dir, scratch) = scratch();
    let (root, working, answer) = simple_question(&scratch);
    let library = scratch.join(HOSTFXR_LIBRARY);
    place_copy(&real_hostfxr(), &library);
    let inode = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        host_fs::metadata(path).unwrap().ino()
    };
    let before = inode(&library);
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer.clone())
    );
    std::fs::write(&library, host_fs::read(real_hostfxr()).unwrap()).unwrap();
    host_fs::set_modified(
        &library,
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000),
    )
    .unwrap();
    assert_eq!(inode(&library), before, "the rewrite kept the inode");
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer)
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (2, 0));
}

/// One server at a time: asking about a second library replaces the
/// first's server, and asking about the first again replaces it back.
#[test]
fn one_library_holds_the_slot_at_a_time() {
    let (_dir, scratch) = scratch();
    let (root, working, answer) = simple_question(&scratch);
    let real = real_hostfxr();
    let link = scratch.join(HOSTFXR_LIBRARY);
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    for (spawns, library) in [(1, &real), (1, &real), (2, &link), (3, &real)] {
        assert_eq!(
            resident.ask(
                &hostfxr_path(library),
                &hostfxr_path(&root),
                &hostfxr_path(&working)
            ),
            Ok(answer.clone())
        );
        assert_eq!((resident.spawns(), resident.fallbacks()), (spawns, 0));
    }
}

/// A server killed between asks is dropped: the fresh helper answers, and
/// the next ask gets a new server.
#[test]
fn a_dead_server_is_dropped() {
    let (_dir, scratch) = scratch();
    let (root, working, answer) = simple_question(&scratch);
    let library = real_hostfxr();
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer.clone())
    );
    let id = resident.server_id().expect("a server is running");
    // SAFETY: `kill` is handed the id of a child this process spawned and
    // has not reaped.
    assert_eq!(unsafe { libc::kill(id as libc::pid_t, libc::SIGKILL) }, 0);
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer.clone())
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 1));
    assert_eq!(resident.server_id(), None);
    assert_eq!(
        resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(answer)
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (2, 1));
}

/// A server whose response cannot be read is dropped: the fresh helper
/// answers (here a script, which as a fresh helper fails at once), and the
/// next ask gets a new server, never the well-formed `/stale` answer the old
/// one would have written next. The helper is a script that, as a server,
/// answers its first request with a payload no server writes, and its
/// second with an answer naming `/stale`.
#[test]
fn a_server_whose_response_cannot_be_read_is_dropped() {
    use borzoi::sdk_host::{Recorder, encode_answer};
    use borzoi::spawn::frame;
    use std::os::unix::fs::PermissionsExt;
    let (_dir, scratch) = scratch();
    let unreadable = scratch.join("unreadable");
    std::fs::write(&unreadable, frame::encode(b"X\0\0\0\0").unwrap()).unwrap();
    let mut recorder = Recorder::new();
    recorder.record(0, Some(b"/stale"));
    recorder.record(3, Some(b"valid"));
    let stale = scratch.join("stale");
    let answer = encode_answer(Served::InFork, &recorder.finish(0).unwrap());
    std::fs::write(&stale, frame::encode(&answer).unwrap()).unwrap();
    // A request for `/` and `/` is a frame of two one-byte fields
    // (4 + 2 * (4 + 1) bytes).
    let script = scratch.join("helper.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             [ \"$1\" = __hostfxr-serve ] || exit 1\n\
             /usr/bin/head -c 14 >/dev/null; /bin/cat '{unreadable}'\n\
             /usr/bin/head -c 14 >/dev/null; /bin/cat '{stale}'\n\
             /bin/sleep 30\n",
            unreadable = unreadable.display(),
            stale = stale.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut resident = ResidentHostfxr::new(script);
    let library = real_hostfxr();
    for asks in 1..=2 {
        let asked = resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(Path::new("/")),
            &hostfxr_path(Path::new("/")),
        );
        assert!(asked.is_err(), "ask {asks}: {asked:?}");
        assert_eq!(resident.server_id(), None);
        assert_eq!((resident.spawns(), resident.fallbacks()), (asks, asks));
    }
}

/// A server that gives a reason rather than an answer is dropped, and the
/// fresh helper answers: here for a library that starts a thread when
/// loaded, which the server does not fork for and the helper calls.
#[test]
fn a_server_that_gives_a_reason_is_dropped() {
    let (_dir, scratch) = scratch();
    let threaded = threaded(&scratch);
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    let asked = resident.ask(
        &hostfxr_path(&threaded),
        &hostfxr_path(Path::new("/")),
        &hostfxr_path(Path::new("/")),
    );
    assert_eq!(asked, Ok(named("/threaded")));
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 1));
    assert_eq!(resident.server_id(), None);
}

/// A library whose stamp cannot be read is asked of no server: the fresh
/// helper answers.
#[test]
fn a_library_that_cannot_be_stamped_is_asked_fresh() {
    let (_dir, scratch) = scratch();
    let missing = scratch.join("no-such-library");
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    let asked = resident.ask(
        &hostfxr_path(&missing),
        &hostfxr_path(Path::new("/")),
        &hostfxr_path(Path::new("/")),
    );
    assert!(
        matches!(&asked, Err(why) if why.contains("dlopen")),
        "{asked:?}"
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (0, 1));
}

/// The server runs as the fresh helper does: from `/`, with an empty
/// environment.
#[test]
fn the_server_runs_as_the_helper_does() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    let asked = resident.ask(
        &hostfxr_path(&behaving),
        &hostfxr_path(Path::new("/environment")),
        &hostfxr_path(Path::new("/")),
    );
    assert_eq!(asked, Ok(named("/ok")));
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 0));
}

/// A relative helper is run as no server, which would be whatever program
/// of that name a search of the default path finds: here `true`, which
/// every platform's default path holds, so a server spawned for it would
/// count. The fresh helper refuses it.
#[test]
fn a_relative_helper_is_run_as_no_server() {
    let real = hostfxr_path(&real_hostfxr());
    let root = hostfxr_path(Path::new("/"));
    let mut resident = ResidentHostfxr::new(PathBuf::from("true"));
    let asked = resident.ask(&real, &root, &root);
    assert!(
        matches!(&asked, Err(why) if why.contains("relative")),
        "{asked:?}"
    );
    assert_eq!(resident.spawns(), 0);
}

/// One ask has one budget, `SERVER_ASK`, which the server and the fresh
/// helper it falls back to share: for a stand-in whose `/sleep` call sleeps
/// for 90 s, the server's timer ends the call in its fork, and the fresh
/// helper, whose call sleeps too, is given only, and all of, what is left.
/// So the ask ends with no answer after about 10 s. The upper bound asserted
/// is the least a helper given a whole budget of its own could take: the
/// server's `CALL_BOUND`, then `SERVER_ASK` again.
#[test]
fn a_call_that_does_not_return_spends_one_budget_in_all() {
    use borzoi::sdk_host::{CALL_BOUND, SERVER_ASK};
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let pids = scratch.join("pids");
    std::fs::create_dir(&pids).unwrap();
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    let start = std::time::Instant::now();
    let asked = resident.ask(
        &hostfxr_path(&behaving),
        &hostfxr_path(Path::new("/sleep")),
        &hostfxr_path(&pids),
    );
    let took = start.elapsed();
    assert!(asked.is_err(), "{asked:?}");
    assert!(
        (SERVER_ASK..CALL_BOUND + SERVER_ASK).contains(&took),
        "the ask took {took:?}, not its whole budget of {SERVER_ASK:?} once"
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 1));
    // Each sleeping call names its process in `pids`, so both calls ran.
    let calls = host_fs::read_dir(&pids).unwrap().count();
    assert_eq!(
        calls, 2,
        "the server's call and the fresh helper's both ran"
    );
}

/// Whatever a `workspace/didChangeWatchedFiles` notification carries, no
/// answer after it comes from a server started before it for a library on a
/// mount that is not known: the library changed behind its stamp is loaded
/// again. Where the mount is known the same server answers on, so an event
/// starts none and drops none.
///
/// The change is one library renamed over another, with the stamp the first
/// had held for the path: all five of its fields are as they were, as after a
/// rewrite in place where stamps show nothing. (A rewrite in place on this
/// host's disk would also change what the server has mapped.)
#[test]
fn every_watch_event_drops_the_server_of_a_library_on_a_mount_that_is_not_known() {
    use borzoi::observed::held_still::{hold_ancestors_still, hold_every_mount};
    use borzoi::sdk_host::HostfxrAsker;
    use borzoi::uri::UriExt as _;
    use lsp_server::{Connection, Notification};
    use serde_json::json;
    let (_dir, scratch) = scratch();
    let answering = |answer: &str| {
        let source = r#"
#[no_mangle]
pub extern "C" fn hostfxr_resolve_sdk2(
    _exe_dir: *const std::ffi::c_char,
    _working_dir: *const std::ffi::c_char,
    _flags: i32,
    keep: extern "C" fn(i32, *const std::ffi::c_char),
) -> i32 {
    keep(0, c"ANSWER".as_ptr());
    0
}
"#;
        stand_in(
            &scratch,
            &format!("answers_{answer}"),
            &source.replace("ANSWER", answer),
        )
    };
    let (old, new) = (answering("old"), answering("new"));
    let library = scratch.join(HOSTFXR_LIBRARY);
    let uri = |path: &Path| lsp_types::Uri::from_file_path(path).unwrap();
    let events = [
        (
            "unrelated",
            json!({ "changes": [{ "uri": uri(Path::new("/nowhere/A.fs")), "type": 2 }] }),
        ),
        ("no params", serde_json::Value::Null),
        ("no change", json!({ "changes": [] })),
        (
            "no URI",
            json!({ "changes": [{ "uri": "file:///p/A b.fs", "type": 2 }] }),
        ),
        (
            "the library",
            json!({ "changes": [{ "uri": uri(&library), "type": 2 }] }),
        ),
        (
            "its directory",
            json!({ "changes": [{ "uri": uri(&scratch), "type": 2 }] }),
        ),
    ];
    let (server, _client) = Connection::memory();
    for known in [true, false] {
        let _class = hold_every_mount(known);
        for (event, params) in &events {
            place_copy(&old, &library);
            let mut state = crate::common::state();
            let asker = HostfxrAsker::new(helper().to_path_buf());
            state.workspace.ask_hostfxr_in(asker.clone());
            let ask = || {
                let root = hostfxr_path(Path::new("/"));
                let answer = asker.ask(&hostfxr_path(&library), &root, &root);
                let [dir] = answer.unwrap().resolved_sdk_dirs.try_into().unwrap();
                String::from_utf8(dir).unwrap()
            };
            assert_eq!((ask().as_str(), asker.spawns()), ("old", 1));
            // The library is an ancestor of a path below it, so held with them.
            let _still = hold_ancestors_still(&library.join("held"));
            place_copy(&new, &library);
            assert_eq!(
                (ask().as_str(), asker.spawns()),
                ("old", 1),
                "the stamp shows nothing"
            );
            for events in 1..=2 {
                borzoi::server::handle_notification(
                    &mut state,
                    &server,
                    Notification {
                        method: "workspace/didChangeWatchedFiles".to_owned(),
                        params: params.clone(),
                    },
                );
                let (answer, before, after) = if known {
                    ("old", 1, 1)
                } else {
                    ("new", events, events + 1)
                };
                assert_eq!(asker.spawns(), before, "{event}: an event starts no server");
                for _ in 0..2 {
                    assert_eq!(
                        (ask().as_str(), asker.spawns(), asker.fallbacks()),
                        (answer, after, 0),
                        "known: {known}, {event}, event {events}"
                    );
                }
            }
        }
    }
}
