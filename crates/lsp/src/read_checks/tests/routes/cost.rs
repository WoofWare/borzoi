//! What it costs a request to confirm the DLLs of one installed version, such as those of
//! the framework's reference pack that an env is built from.

use super::*;

/// What has become of the way to the version, before the request that is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// It was trusted before, and nothing on it has changed.
    Settled,
    /// The same, but a file is made in the folder above the version's parent before each request
    /// from then on.
    Beside,
    /// Something makes a file in the folder above the version's parent before each request,
    /// so that the way is never trusted.
    Racy,
    /// It was trusted. Then its parent was moved elsewhere, and a link left behind.
    Moved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    None,
    /// Of a file in another folder.
    Unrelated,
    /// Of the version's parent.
    OnTheWay,
}

/// Calls made: `stat`s, `lstat`s and `readlink`s together, and files read whole.
type Cost = (u64, u64);

const VERSION: &str = "/d/packs/Ref/1";
const PARENT: &str = "/d/packs/Ref";
const ABOVE: &str = "/d/packs";

/// What the request after the event costs with so many DLLs, and the one after that.
fn cost(known: bool, way: Way, event: Event, dlls: usize) -> [Cost; 2] {
    let mut model = Model::new(1);
    for dir in ["/d", ABOVE, PARENT, VERSION, "/other"] {
        model.create(Path::new(dir), Node::Dir);
    }
    let dlls: Vec<PathBuf> = (0..dlls)
        .map(|i| Path::new(VERSION).join(format!("{i}.dll")))
        .collect();
    for dll in &dlls {
        model.create(dll, Node::File(b"dll".to_vec()));
    }
    if !known {
        model.unknown.insert(1);
    }
    let model = Rc::new(RefCell::new(model));
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut made = 0;
    let mut begin = |checker: &mut ReadChecks<_>| {
        let mut model = model.borrow_mut();
        model.clock += 10 * SECOND;
        made += 1;
        // The first request reads the version, and three more confirm it before the event.
        if way == Way::Racy || way == Way::Beside && made > 4 {
            model.create(&Path::new(ABOVE).join(format!("{made}")), Node::Dir);
        }
        let now = Nanos(model.clock);
        drop(model);
        checker.begin_generation(now);
        now
    };
    let now = begin(&mut checker);
    let epoch = checker.epoch();
    let trusted: Vec<Check> = dlls
        .iter()
        .map(|dll| {
            let read = StampedRead::Bytes(bytes_digest(b"dll"));
            let stamp = model.file_stamp(dll).unwrap();
            let observation = Observation::Stamp(Ok(ReadStamp { stamp, read }));
            let path = dll.clone();
            checker.check(&Read { path, observation }, epoch, Basis::Installed)
        })
        .collect();
    let version = TrustedVersion {
        path: Path::new(VERSION),
        package: false,
        below: trusted.clone(),
    };
    let checks = SplitChecks {
        confirmed: Vec::new(),
        routes: vec![checker.route(version, epoch, Some(now))],
        trusted,
        apart: TrustedReads::default(),
    };
    checker.end_generation();
    let mut confirm = |checker: &mut ReadChecks<_>, after_event| {
        begin(checker);
        assert!(checks.hold(checker, after_event), "nothing changed");
        let counts = checker.end_generation();
        assert_eq!((counts.listings, counts.canonicalizations), (0, 0));
        (counts.stats, counts.opens)
    };
    for _ in 0..3 {
        confirm(&mut checker, false);
    }
    if way == Way::Moved {
        let (from, to) = (Path::new(PARENT), Path::new("/moved"));
        model.borrow_mut().rename(from, to);
        model
            .borrow_mut()
            .create(from, Node::Link(to.to_path_buf()));
    }
    let named = match event {
        Event::None => None,
        Event::Unrelated => Some("/other/file"),
        Event::OnTheWay => Some(PARENT),
    };
    if let Some(named) = named {
        let named = checker.look([Path::new(named)]);
        checker.hint(&checker.event(&Mounts::default()), &named);
    }
    [
        confirm(&mut checker, named.is_some()),
        confirm(&mut checker, false),
    ]
}

/// For `n` DLLs: the calls that the request after the event makes and the files that it reads,
/// then the same of the next request. What an event itself asks isn't counted.
const COSTS: &str = "
known   Settled None        4 + 0n, 0n    4 + 0n, 0n
known   Settled Unrelated   4 + 1n, 0n    4 + 0n, 0n
known   Settled OnTheWay    5 + 1n, 0n    4 + 0n, 0n
known   Racy    None        5 + 1n, 0n    5 + 1n, 0n
known   Racy    Unrelated   5 + 1n, 0n    5 + 1n, 0n
known   Racy    OnTheWay    5 + 1n, 0n    5 + 1n, 0n
known   Moved   None        7 + 1n, 0n    5 + 0n, 0n
known   Moved   Unrelated   7 + 1n, 0n    5 + 0n, 0n
known   Moved   OnTheWay    7 + 1n, 0n    5 + 0n, 0n
unknown Settled None        4 + 0n, 0n    4 + 0n, 0n
unknown Settled Unrelated   5 + 1n, 1n    4 + 0n, 0n
unknown Settled OnTheWay    5 + 1n, 1n    4 + 0n, 0n
unknown Racy    None        5 + 1n, 0n    5 + 1n, 0n
unknown Racy    Unrelated   5 + 1n, 1n    5 + 1n, 0n
unknown Racy    OnTheWay    5 + 1n, 1n    5 + 1n, 0n
unknown Moved   None        7 + 1n, 0n    5 + 0n, 0n
unknown Moved   Unrelated   7 + 1n, 1n    5 + 0n, 0n
unknown Moved   OnTheWay    7 + 1n, 1n    5 + 0n, 0n
";

/// A request makes at most one call for each DLL, and none once the way is trusted and no event
/// has come. Only an event has files read, and only on a mount that isn't known.
#[test]
fn what_confirming_an_installed_version_costs() {
    let mut costs = String::from("\n");
    for known in [true, false] {
        for way in [Way::Settled, Way::Racy, Way::Moved] {
            for event in [Event::None, Event::Unrelated, Event::OnTheWay] {
                let [few, many] = [1, 101].map(|dlls| cost(known, way, event, dlls));
                let [this, next] = [0, 1].map(|request| {
                    let ((calls, reads), (more_calls, more_reads)) = (few[request], many[request]);
                    let (each, read) = ((more_calls - calls) / 100, (more_reads - reads) / 100);
                    let apart = calls - each;
                    assert_eq!(
                        [(calls, reads), (more_calls, more_reads)],
                        [1, 101].map(|dlls| (apart + each * dlls, read * dlls)),
                    );
                    format!("{apart} + {each}n, {read}n")
                });
                let mount = if known { "known" } else { "unknown" };
                let [way, event] = [format!("{way:?}"), format!("{event:?}")];
                costs += &format!("{mount:<8}{way:<8}{event:<12}{this}    {next}\n");
            }
        }
    }
    assert_eq!(costs, COSTS, "{costs}");
    for known in [true, false] {
        for event in [Event::None, Event::Unrelated, Event::OnTheWay] {
            let [beside, settled] =
                [Way::Beside, Way::Settled].map(|way| cost(known, way, event, 1));
            assert_eq!(beside[0], settled[0], "{known}, {event:?}");
        }
    }
}

/// What confirming the reads of one DLL says and how many files it reads, in a generation
/// after an event that names nothing, or outside a generation.
fn confirm(
    model: &Rc<RefCell<Model>>,
    checker: &mut ReadChecks<Rc<RefCell<Model>>>,
    checks: &SplitChecks,
    event: bool,
) -> (bool, u64) {
    model.borrow_mut().clock += 10 * SECOND;
    if event {
        drop(checker.event(&Mounts::default()));
    }
    checker.begin_generation(Nanos(model.borrow().clock));
    let holds = checks.hold(checker, event);
    (holds, checker.end_generation().opens)
}

/// The checks that `checker` makes of `/p/a/1/dll`, which is trusted by the way to `/p/a/1`, or
/// held apart; and of a listing, if `listed` says of what.
fn one_dll(
    model: &Rc<RefCell<Model>>,
    checker: &mut ReadChecks<Rc<RefCell<Model>>>,
    version: &str,
    apart: bool,
    listed: Option<&str>,
) -> SplitChecks {
    model.borrow_mut().clock += 10 * SECOND;
    let now = Nanos(model.borrow().clock);
    checker.begin_generation(now);
    let epoch = checker.epoch();
    let version = Path::new(version);
    let read = model.borrow().whole(&version.join("dll")).unwrap();
    let check = checker.check(&read, epoch, Basis::Installed);
    let mut checks = SplitChecks {
        confirmed: listed
            .map(|dir| checker.list(Path::new(dir)))
            .into_iter()
            .collect(),
        trusted: vec![check.clone()],
        ..SplitChecks::default()
    };
    if apart {
        checks.apart = checker.apart(vec![check], epoch);
    } else {
        let version = TrustedVersion {
            path: version,
            package: false,
            below: vec![check],
        };
        checks.routes = vec![checker.route(version, epoch, Some(now))];
    }
    checker.end_generation();
    checks
}

/// A disk with `/p/a/1/dll`.
fn with_one_dll() -> Rc<RefCell<Model>> {
    let mut model = Model::new(1);
    for dir in ["/p", "/p/a", "/p/a/1"] {
        model.create(Path::new(dir), Node::Dir);
    }
    let dll = Path::new("/p/a/1/dll");
    model.create(dll, Node::File(b"x".to_vec()));
    Rc::new(RefCell::new(model))
}

/// An overlay whose layers are on different file systems gives a file or a link of a lower one
/// that layer's device, and each directory its own. It's known all the same, and so no event has
/// a DLL there read, though an event asks about the device by a link.
#[test]
fn no_event_has_a_dll_on_an_overlay_read() {
    let model = with_one_dll();
    let link = Node::Link(PathBuf::from("/p/a"));
    model.borrow_mut().create(Path::new("/l"), link);
    for entry in model.borrow_mut().entries.values_mut() {
        if !matches!(entry.node, Node::Dir) {
            entry.dev = 9;
        }
    }
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let checks = one_dll(&model, &mut checker, "/l/1", false, Some("/l"));
    for event in [false, false, true, true, true] {
        assert_eq!(
            confirm(&model, &mut checker, &checks, event),
            (true, 0),
            "{event}"
        );
    }
}

/// A DLL that the caller holds the version of is asked like any other: by its bytes after an
/// event if its mount isn't known.
#[test]
fn an_event_has_the_bytes_of_a_dll_held_apart_asked_again() {
    for known in [true, false] {
        for rewritten in [true, false] {
            let model = with_one_dll();
            match (known, rewritten) {
                (true, _) => false,
                // No stamp shows that.
                (false, true) => model.borrow_mut().quiet.insert(1),
                (false, false) => model.borrow_mut().unknown.insert(1),
            };
            let mut checker = ReadChecks::with_disk(Rc::clone(&model));
            let checks = one_dll(&model, &mut checker, "/p/a/1", true, None);
            assert_eq!(confirm(&model, &mut checker, &checks, false), (true, 0));
            if rewritten {
                let dll = Path::new("/p/a/1/dll");
                model.borrow_mut().rewrite(dll);
            }
            assert_eq!(
                confirm(&model, &mut checker, &checks, true),
                (!rewritten, u64::from(!known))
            );
        }
    }
}

/// Outside a generation, nothing says that the way is as it was, and the reads are asked.
#[test]
fn a_version_that_is_gone_is_not_trusted_outside_a_generation() {
    let model = with_one_dll();
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let checks = one_dll(&model, &mut checker, "/p/a/1", false, None);
    for _ in 0..3 {
        confirm(&model, &mut checker, &checks, false);
    }
    assert!(checks.hold(&checker, false));
    model.borrow_mut().remove(Path::new("/p/a"));
    assert!(!checks.hold(&checker, false));
}
