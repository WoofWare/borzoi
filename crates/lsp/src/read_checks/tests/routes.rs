//! Reads trusted by the way to the version they lie in ([`ReadChecks::trusts`]), held to
//! asking them all again.
//!
//! The version is `/w/a`. Everything in and around it changes hands in every way the
//! model has. What is assumed of a run is what the plan assumes, and
//! [`admissible`] says if it holds.
//!
//! [`what_is_trusted_is_of_one_version`] then moves whole installs between any two calls the
//! checker makes, and back again, some of them still being extracted.

use super::*;

mod admissible;
mod cost;

use admissible::{Installed, LeftOut, admissible};

const VERSION: &str = "/w/a";

/// What the reads were, and the version they were made in.
struct Recorded {
    route: Route,
    trusted: Vec<Check>,
    version: Installed,
}

impl Recorded {
    /// Read everything below the version, in the generation `checker` has open, and then
    /// make the change that `model` has pending, if any. `None` if nothing says that the
    /// version is there.
    fn now(
        model: &RefCell<Model>,
        checker: &ReadChecks<Rc<RefCell<Model>>>,
        world: World,
    ) -> Option<Recorded> {
        let began = model.borrow().clock;
        let pending = model.borrow_mut().interleaved.take();
        let disk = model;
        let model = disk.borrow();
        let paths = PATHS.iter().map(Path::new);
        let below = paths.filter(|p| p.starts_with(VERSION) && *p != Path::new(VERSION));
        let dlls = below.clone().filter(|_| world.dlls);
        let dlls = dlls.filter_map(|path| model.whole(path));
        let reads: Vec<Read> = below
            .flat_map(|path| queries().map(|query| (path, query)))
            .filter(|(_, query)| match query {
                Observation::Canonical(_) => world.canonical,
                Observation::Text(_) => !world.dlls,
                _ => true,
            })
            .map(|(path, query)| Read {
                path: path.to_path_buf(),
                observation: model.answer(path, &query),
            })
            .chain(dlls)
            .filter(|read| a_fact(&read.observation))
            .collect();
        let shown = |read: &Read| match &read.observation {
            Observation::Kind(answer) => answer.is_ok(),
            _ => false,
        };
        reads.iter().any(shown).then_some(())?;
        let installed = world.installed(&model)?;
        drop(model);
        if let Some(pending) = pending {
            disk.borrow_mut().apply(&pending.op);
        }
        let epoch = checker.epoch();
        let trusted: Vec<Check> = reads
            .iter()
            .map(|read| checker.check(read, epoch, Basis::Installed))
            .collect();
        let version = TrustedVersion {
            path: Path::new(VERSION),
            package: world.package,
            below: trusted.clone(),
        };
        Some(Recorded {
            route: checker.route(version, epoch, Some(Nanos(began))),
            trusted,
            version: installed,
        })
    }
}

#[derive(Default, Debug)]
struct Seen {
    /// Generations that trusted the reads for no more than a look at each step.
    trusted: usize,
    /// Those that asked every read again and found it right.
    asked: usize,
    /// Those in which some read's answer had moved.
    moved: usize,
    /// Generations in which something changed that only an event to come can tell of.
    unclaimed: usize,
    /// Changes not made, as the plan would no longer have spoken of the run.
    skipped: usize,
    /// Runs cut short, as a change made during a look had that effect.
    left_out: BTreeMap<LeftOut, usize>,
}

/// The link that the path of a version [`Place::Through`] one leads to, and the two versions
/// that it can lead to.
pub(super) const LINK: &str = "/m/l";
pub(super) const ONE: &str = "/v/a";
pub(super) const OTHER: &str = "/v/b";

/// Where the version is, which never moves without a stamp to show it.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// On the one mount there is.
    Here,
    /// On a mount of its own, whose stamps never show a change.
    Mounted,
    /// The same, and its path is a link to it.
    Linked,
    /// In a folder on such a mount, and its path is a link to it.
    LinkedBelow,
    /// On a mount that is known, and its path is a link to one on such a mount, [`LINK`].
    Through,
}

/// Put the version of [`base_tree`] there.
fn place(model: &mut Model, place: Place) {
    let to = match place {
        Place::Here => return,
        Place::Mounted => VERSION,
        Place::Linked => "/m",
        Place::LinkedBelow => "/m/a",
        Place::Through => ONE,
    };
    let (version, to) = (Path::new(VERSION), Path::new(to));
    if to != version {
        if to != Path::new("/m") {
            model.create(Path::new("/m"), Node::Dir);
        }
        let mut link = to;
        if let Place::Through = place {
            link = Path::new(LINK);
            model.create(link, Node::Link(to.to_path_buf()));
            let other = Path::new(OTHER);
            for dir in [Path::new("/v"), other, &other.join("b")] {
                model.create(dir, Node::Dir);
            }
            model.create(&other.join("b/x"), Node::File(b"z".to_vec()));
        }
        model.rename(version, to);
        model.create(version, Node::Link(link.to_path_buf()));
    }
    let apart = if to == version { VERSION } else { "/m" };
    for (path, entry) in &mut model.entries {
        if path.starts_with(apart) {
            entry.dev = 2;
        }
    }
    model.mounts.insert(2);
    model.quiet.insert(2);
    model.clock += 10 * SECOND;
}

/// What's so of a run from its start.
#[derive(Clone, Copy, Debug)]
struct World {
    granularity: i128,
    /// Whether a new entry can have the inode of one that's gone.
    reuse: bool,
    /// Whether the version has a link in it, to the directory beside that.
    link_inside: bool,
    place: Place,
    package: bool,
    /// Whether real paths are read.
    canonical: bool,
    /// Whether files are read as DLLs, and not as texts, which the checker asks by other rules.
    dlls: bool,
}

impl World {
    /// The version, as it's read now.
    fn installed(self, model: &Model) -> Option<Installed> {
        let installed = Installed::at(model, Path::new(VERSION))?;
        Some(match self.dlls {
            true => installed.of_dlls(model),
            false => installed,
        })
    }
}

const PLAIN: World = World {
    granularity: 1,
    reuse: false,
    link_inside: false,
    place: Place::Here,
    package: false,
    canonical: false,
    dlls: false,
};

fn world() -> impl Strategy<Value = World> {
    let place = prop_oneof![
        2 => Just(Place::Here),
        1 => Just(Place::Mounted),
        1 => Just(Place::Linked),
        1 => Just(Place::LinkedBelow),
        1 => Just(Place::Through),
    ];
    (granularity(), any::<[bool; 5]>(), place).prop_map(|(granularity, flags, place)| {
        let [reuse, link_inside, package, canonical, dlls] = flags;
        World {
            granularity,
            reuse,
            link_inside,
            place,
            package,
            canonical,
            dlls,
        }
    })
}

/// Read the version, and trust the reads or not in each generation, while `ops` change what
/// is around it. What's trusted must be right, for as long as the run is [`admissible`]: a
/// change that would end that is skipped, or ends the run if it's made during a look.
fn run(world: World, ops: &[Op], seen: &mut Seen) -> Result<(), TestCaseError> {
    let mut model = Model::new(world.granularity);
    model.reuse = world.reuse;
    for op in base_tree() {
        model.apply(&op);
    }
    if world.link_inside {
        // `/w/a/y`, to the directory beside it.
        model.apply(&Op::Link(8, 2));
        model.apply(&Op::Advance(10_000));
    }
    place(&mut model, world.place);
    let model = Rc::new(RefCell::new(model));
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut recorded: Option<Recorded> = None;
    for op in ops.iter().chain([&Op::Generation]) {
        let mut left_out = |why: LeftOut| *seen.left_out.entry(why).or_default() += 1;
        if !matches!(op, Op::Generation) {
            // An interleaved change is made later, when it may do something else.
            let mut after = model.borrow().clone();
            match op {
                Op::InterleaveAtStat(_, op) => after.apply(op),
                op => after.apply(op),
            }
            let mut installed = recorded.as_ref().map(|recorded| recorded.version.clone());
            if let Some(installed) = &mut installed {
                installed.told(&after);
            }
            after.untold = false;
            if admissible(&after, &installed).is_err() {
                seen.skipped += 1;
                continue;
            }
        }
        if let Op::Stealth(change, report) = op {
            model.borrow_mut().apply(op);
            // If a link in an event's path goes while the event is looked at, it tells of
            // nothing (see `look_at`). So nothing changes then.
            let linked = matches!(report.spelt, Spelling::Linked);
            let pending = model.borrow_mut().interleaved.take_if(|_| linked);
            let (named, _) = report.look(&model, &checker, change.named());
            if linked {
                model.borrow_mut().interleaved = pending;
            }
            checker.hint(&checker.event(&Mounts::default()), &named);
            if let Some(recorded) = &mut recorded {
                recorded.version.told(&model.borrow());
            }
            model.borrow_mut().untold = false;
            continue;
        }
        if !matches!(op, Op::Generation) {
            model.borrow_mut().apply(op);
            continue;
        }
        if model.borrow().untold {
            // An event is due, and it can be of anything.
            if let Some(recorded) = &mut recorded {
                recorded.version.told(&model.borrow());
            }
            drop(checker.event(&Mounts::default()));
            model.borrow_mut().untold = false;
        }
        let installed = recorded.as_ref().map(|recorded| &recorded.version);
        if let Err(why) = admissible(&model.borrow(), installed) {
            left_out(why);
            return Ok(());
        }
        let now = model.borrow().clock;
        checker.begin_generation(Nanos(now));
        let mut dropped = false;
        if let Some(Recorded {
            route,
            trusted,
            version,
        }) = &mut recorded
        {
            let truth = || -> Vec<bool> {
                let model = model.borrow();
                trusted.iter().map(|c| model.gives(c.read())).collect()
            };
            // The version that's there now may have taken the other's place.
            let mut found = world.installed(&model.borrow());
            let before = truth();
            let asked = checker.asked_again();
            let trusts = checker.trusts(route, false);
            // If a change that only an event can tell of was made during the look, the event is
            // still to come, and nothing is claimed until then.
            let untold = model.borrow().untold;
            if untold {
                version.told(&model.borrow());
                found.iter_mut().for_each(|it| it.told(&model.borrow()));
            }
            let both = [&*version].into_iter().chain(&found);
            match admissible(&model.borrow(), both) {
                Ok(()) => {}
                Err(LeftOut::Untold) => seen.unclaimed += 1,
                Err(why) => {
                    left_out(why);
                    return Ok(());
                }
            }
            let after = truth();
            let wrong = trusted.iter().zip(before.iter().zip(&after));
            let wrong: Vec<&Read> = wrong
                .filter(|(_, (before, after))| !**before && !**after)
                .map(|(check, _)| check.read())
                .collect();
            prop_assert!(
                !trusts || untold || wrong.is_empty(),
                "trusted, but wrong: {wrong:?}"
            );
            seen.moved += usize::from(!wrong.is_empty());
            if trusts && checker.asked_again() == asked {
                seen.trusted += 1;
            } else if trusts {
                seen.asked += 1;
                // Asked again, they're of the directory there now.
                if let Some(found) = world.installed(&model.borrow()) {
                    *version = found;
                }
            }
            // An answer that isn't trusted is dropped, and what it read is read afresh.
            dropped = !trusts;
        }
        if dropped || recorded.is_none() {
            // As when another project that uses the version is asked for first.
            checker.list(Path::new("/w/a/b"));
            recorded = Recorded::now(&model, &checker, world);
        }
        checker.end_generation();
    }
    Ok(())
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    // To the version's one file.
    let silent = Op::WriteThrough(6);
    let op = prop_oneof![
        3 => prop_oneof![1u32..50, 1_500u32..4_000].prop_map(Op::Advance),
        3 => change(),
        2 => (after(), prop_oneof![3 => change(), 1 => Just(silent.clone())])
            .prop_map(|(after, op)| Op::InterleaveAtStat(after, Box::new(op))),
        1 => (change(), report()).prop_map(|(op, report)| Op::Stealth(Box::new(op), report)),
        1 => (prop_oneof![Just(silent), Just(Op::Retarget)], report())
            .prop_map(|(op, report)| Op::Stealth(Box::new(op), report)),
        1 => prop_oneof![0usize..12, 0usize..64].prop_map(Op::Fail),
        5 => Just(Op::Generation),
    ];
    prop::collection::vec(op, 1..40)
        .prop_map(|ops| [Op::Generation].into_iter().chain(ops).collect())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 1024, ..ProptestConfig::default() })]

    /// However the way to a version changes, reads are trusted only while each would get
    /// its recorded answer.
    #[test]
    fn what_is_trusted_is_right(world in world(), ops in ops()) {
        run(world, &ops, &mut Seen::default())?;
    }
}

/// The version is replaced, and a file goes from inside the new one in the generation that
/// finds it right: no case of the property's, as it changed in place.
#[test]
fn a_change_in_the_version_that_took_its_place_is_no_case() {
    use Op::Generation as G;
    let mut seen = Seen::default();
    for stats in 0..80 {
        let stealth = Op::Stealth(Box::new(Op::ReplaceRewritten(0, 1)), Report::PLAIN);
        let removed = Op::InterleaveAtStat(stats, Box::new(Op::Remove(6)));
        let ops = [removed, G, G, G, G, G, G, G, G, stealth, G, G];
        let ran = run(PLAIN, &ops, &mut seen);
        assert!(ran.is_ok(), "{stats}: {ran:?}");
    }
    assert!(seen.left_out[&LeftOut::InPlace] > 0, "{seen:?}");
}

/// The property's runs trust reads for a look, trust them once they are asked, and find
/// them moved. So many of them are cut short, and for no other reasons.
#[test]
fn the_runs_reach_each_outcome() {
    use proptest::strategy::ValueTree as _;
    use proptest::test_runner::TestRunner;
    const RUNS: usize = 1024;
    let mut runner = TestRunner::deterministic();
    let mut seen = Seen::default();
    for _ in 0..RUNS {
        let (world, ops) = (world(), ops()).new_tree(&mut runner).unwrap().current();
        run(world, &ops, &mut seen).unwrap();
    }
    assert!(
        seen.trusted > 1_000 && seen.asked > 100 && seen.moved > 100 && seen.unclaimed > 50,
        "{seen:?}"
    );
    let left_out = [
        (LeftOut::InPlace, 19),
        (LeftOut::Outside, 1),
        (LeftOut::SameStamp, 1),
    ];
    assert_eq!(seen.left_out, left_out.into(), "of {RUNS} runs");
}

/// The version whose reads are trusted or not, among others that take its place.
const INSTALLED: &str = "/i/p/1";
/// The version itself, its package and the package folder, each with another to change
/// places with.
const LEVELS: [(&str, &str); 3] = [("/i/p/1", "/o/1"), ("/i/p", "/o/p"), ("/i", "/o/i")];
const MARKER: &str = ".nupkg.metadata";

/// How a link's target ends.
#[derive(Clone, Copy, Debug)]
pub(super) enum End {
    /// By the folder's name.
    Name,
    /// `/.`
    Dot,
    /// By the name of a folder in it, and `/..`.
    Up,
}

/// One change to where installs are, made between two calls of the checker's.
#[derive(Clone, Copy, Debug)]
pub(super) enum Move {
    /// The folder at this level changes places with the other.
    Swap(usize),
    /// So many links in a row take its place, or go and let it back. They lead to the
    /// other, or to the folder itself, moved away.
    Link {
        level: usize,
        links: usize,
        itself: bool,
        end: End,
    },
    /// What the folder at this level leads to is deleted and made again, with another file
    /// in the version or one less.
    Remake(usize),
    /// Every extraction still going on writes its last files, in place, and then its marker.
    Finish,
    /// Time passes, in milliseconds.
    Wait(u32),
    /// The next look at a path fails, for once.
    Fail,
}

impl Move {
    pub(super) fn make(self, model: &mut Model) {
        match self {
            Move::Swap(level) => {
                let (here, there) = LEVELS[level];
                let (here, there, aside) = (Path::new(here), Path::new(there), Path::new("/t"));
                model.rename(here, aside);
                model.rename(there, here);
                model.rename(aside, there);
            }
            Move::Link {
                level,
                links,
                itself,
                end,
            } => {
                let (here, there) = LEVELS[level];
                let kept = PathBuf::from(format!("/k{level}"));
                let here = Path::new(here);
                match model.entries.get(here).map(|entry| &entry.node) {
                    Some(Node::Link(_)) => {
                        model.remove(here);
                        model.rename(&kept, here);
                    }
                    Some(_) if !model.entries.contains_key(&kept) => {
                        model.rename(here, &kept);
                        let to = if itself { &kept } else { Path::new(there) };
                        let end = match end {
                            End::Name => "",
                            End::Dot => "/.",
                            End::Up => ["/b/..", "/1/..", "/p/.."][level],
                        };
                        let mut to = PathBuf::from(format!("{}{end}", to.display()));
                        for i in 1..links {
                            let next = PathBuf::from(format!("/c{level}{i}"));
                            model.remove(&next);
                            model.create(&next, Node::Link(to));
                            to = next;
                        }
                        model.create(here, Node::Link(to));
                    }
                    _ => {}
                }
            }
            Move::Remake(level) => {
                let Ok(at) = model.resolve(Path::new(LEVELS[level].0), true) else {
                    return;
                };
                let version = at.join(["", "1", "p/1"][level]);
                let version = PathBuf::from(version.to_str().unwrap().trim_end_matches('/'));
                if !model.entries.contains_key(&version.join("x")) {
                    return;
                }
                let b = model.entries.get(&version.join("b"));
                let side = Side {
                    extra: !model.entries.contains_key(&version.join("e")),
                    linked: b.is_some_and(|b| matches!(b.node, Node::Link(_))),
                    ..FIRST
                };
                model.remove(&at);
                install(model, version.to_str().unwrap(), side);
            }
            Move::Finish => {
                let versions = model.entries.keys().filter(|path| path.ends_with("b"));
                let versions: Vec<PathBuf> = versions
                    .map(|b| b.parent().unwrap().to_path_buf())
                    .collect();
                for version in versions {
                    if !model.entries.contains_key(&version.join(MARKER)) {
                        model.write(&version.join("x"), b"finished");
                        model.create(&version.join("e"), Node::File(b"finished".to_vec()));
                        model.create(&version.join(MARKER), Node::File(Vec::new()));
                    }
                }
            }
            Move::Wait(ms) => model.clock += i128::from(ms) * 1_000_000,
            Move::Fail => model.failing = Some(0),
        }
    }
}

/// How one of the other installs differs from the first.
#[derive(Clone, Copy, Debug)]
struct Side {
    /// Its file `x` holds something else.
    other: bool,
    /// It has a file `e`, which the first lacks.
    extra: bool,
    /// It has no commit marker yet.
    unfinished: bool,
    /// Its directory `b` is a link to one beside it.
    linked: bool,
}

const FIRST: Side = Side {
    other: false,
    extra: false,
    unfinished: false,
    linked: false,
};

fn install(model: &mut Model, version: &str, side: Side) {
    let version = Path::new(version);
    let mut dirs: Vec<&Path> = version.ancestors().collect();
    dirs.reverse();
    for dir in dirs.into_iter().skip(1) {
        model.create(dir, Node::Dir);
    }
    let x = if side.other {
        b"other".to_vec()
    } else {
        b"x".to_vec()
    };
    model.create(&version.join("x"), Node::File(x));
    let b = if side.linked { "l" } else { "b" };
    model.create(&version.join(b), Node::Dir);
    model.create(&version.join(b).join("x"), Node::File(b"x".to_vec()));
    if side.linked {
        model.create(&version.join("b"), Node::Link(PathBuf::from("l")));
    }
    if side.extra {
        model.create(&version.join("e"), Node::File(b"e".to_vec()));
    }
    if !side.unfinished {
        model.create(&version.join(MARKER), Node::File(Vec::new()));
    }
}

/// What a run trusted.
#[derive(Debug, Default)]
struct Trusted {
    /// Generations that trusted reads of one version, with nothing asked.
    unasked: usize,
    /// Those after a generation in which something moved.
    after_moves: usize,
    /// Those that found the reads wrong.
    refused: usize,
}

/// A move, made so many generations after the last one, and so many calls into that one.
#[derive(Clone, Copy, Debug)]
struct Cue {
    generations: usize,
    calls: usize,
    made: Move,
}

/// What a script's version is, and what is read of it.
#[derive(Clone, Copy, Debug)]
struct Kinds {
    /// Whether it's a package, which has a marker to say that it's finished.
    package: bool,
    /// Whether its files' real paths are read.
    canonical: bool,
    /// Whether nothing else is read but which files are there and what they hold.
    light: bool,
    /// Whether files are read as DLLs, and not as texts.
    dlls: bool,
    /// Whether a new folder can have the inode of one that's gone.
    reuse: bool,
}

const PACKAGE: Kinds = Kinds {
    package: true,
    canonical: false,
    light: false,
    dlls: false,
    reuse: false,
};

fn kinds() -> impl Strategy<Value = Kinds> {
    any::<[bool; 5]>().prop_map(|[package, canonical, light, dlls, reuse]| Kinds {
        package,
        canonical,
        light,
        dlls,
        reuse,
    })
}

/// Read a version in one generation, and confirm the reads in each later one, `pace`
/// milliseconds apart, while `script` moves installs about. In a generation in which nothing
/// moves, what's trusted must be right.
fn run_script(
    (granularity, pace): (i128, u32),
    kind: Kinds,
    [first, sides @ ..]: [Side; 4],
    script: &[Cue],
    seen: &mut Trusted,
) -> Result<(), TestCaseError> {
    let mut model = Model::new(granularity);
    model.reuse = kind.reuse;
    install(&mut model, INSTALLED, first);
    for (version, mut side) in ["/o/1", "/o/p/1", "/o/i/p/1"].into_iter().zip(sides) {
        // Only a package has a marker to say that it's finished.
        side.unfinished &= kind.package;
        install(&mut model, version, side);
    }
    model.clock += 10 * SECOND;
    let mut script: std::collections::VecDeque<Cue> = script.iter().copied().collect();
    let model = Rc::new(RefCell::new(model));
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let version = Path::new(INSTALLED);
    let mut route: Option<Route> = None;
    let mut moved_before = false;
    let mut quiet = 0;
    let mut finished: Vec<Installed> = Vec::new();
    // Once the script is done, long enough for anything wrong to be trusted for good.
    while quiet < 4 {
        model.borrow_mut().clock += i128::from(pace) * 1_000_000;
        if model.borrow().script.is_empty() {
            match script.front_mut() {
                Some(Cue { generations, .. }) if *generations > 0 => *generations -= 1,
                Some(_) => {
                    let cue = script.pop_front().unwrap();
                    model.borrow_mut().script.push_back((cue.calls, cue.made));
                    while let Some(cue) = script.pop_front_if(|cue| cue.generations == 0) {
                        model.borrow_mut().script.push_back((cue.calls, cue.made));
                    }
                }
                None => quiet += 1,
            }
        }
        // Every move keeps what the plan assumes, so no script is left out.
        let admitted = admissible(&model.borrow(), &finished);
        prop_assert_eq!(admitted, Ok(()), "a script moves what it can't");
        finished = installs(&model.borrow());
        let now = Nanos(model.borrow().clock);
        checker.begin_generation(now);
        let left = model.borrow().script.len();
        let asked = checker.asked_again();
        let holds = route.as_ref().map(|route| checker.trusts(route, false));
        let still = model.borrow().script.len() == left;
        if holds == Some(true) && still {
            let model = model.borrow();
            let below = &route.as_ref().unwrap().below.checks;
            let mut reads = below.iter().map(Check::read);
            let wrong = reads.find(|read| !model.gives(read));
            prop_assert!(wrong.is_none(), "trusted, but wrong: {wrong:?}");
            seen.unasked += usize::from(checker.asked_again() == asked);
            seen.after_moves += usize::from(moved_before);
        }
        seen.refused += usize::from(holds == Some(false));
        if holds != Some(true) {
            route = read_version(&model, &checker, version, kind, now);
        }
        checker.end_generation();
        moved_before = model.borrow().script.len() != left;
        // Few calls are made once a version is trusted.
        if !moved_before {
            model.borrow_mut().step();
        }
    }
    Ok(())
}

/// Every version that has its marker, wherever it is. Nothing is assumed of the others.
fn installs(model: &Model) -> Vec<Installed> {
    let markers = model.entries.keys().filter(|path| path.ends_with(MARKER));
    let versions = markers.map(|marker| marker.parent().unwrap());
    versions
        .filter_map(|version| Installed::at(model, version))
        .collect()
}

/// What an evaluation reads in a version, one call after another. It has no way to the disk
/// but by calls.
fn reads_in(disk: &impl Probe, version: &Path, kind: Kinds) -> Vec<Read> {
    let mut below = Vec::new();
    for name in ["x", "e", "b", "b/x"] {
        if kind.dlls {
            let path = version.join(name);
            let observation = disk.read_stamped(
                &path,
                &Observation::Stamp(Err(Failure::of(&io::Error::from(io::ErrorKind::NotFound)))),
            );
            below.push(Read { path, observation });
        }
        for query in queries() {
            let asked = match query {
                Observation::Kind(_) => true,
                Observation::Text(_) => !kind.dlls,
                Observation::Canonical(_) => kind.canonical,
                _ => !kind.light,
            };
            if asked {
                let path = version.join(name);
                let observation = disk.answer(&path, &query);
                below.push(Read { path, observation });
            }
        }
    }
    below.retain(|read| a_fact(&read.observation));
    below
}

/// What an evaluation does: read, look for the marker, and only then see the way.
fn read_version<D: Probe>(
    disk: &D,
    checker: &ReadChecks<D>,
    version: &Path,
    kind: Kinds,
    now: Nanos,
) -> Option<Route> {
    let below = reads_in(disk, version, kind);
    let shown = |read: &Read| matches!(read.observation, Observation::Kind(Ok(_)));
    let trusted =
        below.iter().any(shown) && (!kind.package || checker.committed_before(version, now));
    let epoch = checker.epoch();
    let check = |read: &Read| checker.check(read, epoch, Basis::Installed);
    let version = TrustedVersion {
        path: version,
        package: kind.package,
        below: below.iter().map(check).collect(),
    };
    trusted.then(|| checker.route(version, epoch, Some(now)))
}

fn script() -> impl Strategy<Value = Vec<Cue>> {
    let level = 0..LEVELS.len();
    let links = prop_oneof![Just(1usize), 1usize..=8];
    let end = prop::sample::select(vec![End::Name, End::Dot, End::Up]);
    let made = prop_oneof![
        4 => level.clone().prop_map(Move::Swap),
        2 => (level.clone(), links, any::<bool>(), end).prop_map(|(level, links, itself, end)| {
            Move::Link { level, links, itself, end }
        }),
        2 => level.prop_map(Move::Remake),
        3 => Just(Move::Finish),
        1 => prop_oneof![1u32..50, 1_500u32..4_000].prop_map(Move::Wait),
        1 => Just(Move::Fail),
    ];
    // Close together, so that a folder can go and come back within one confirmation, or
    // in different generations.
    let generations = prop_oneof![2 => Just(0usize), 1 => 1usize..5];
    let calls = prop_oneof![0usize..6, 0usize..40];
    let cue = (generations, calls, made).prop_map(|(generations, calls, made)| Cue {
        generations,
        calls,
        made,
    });
    // Half the time, each move is undone a few calls later.
    (prop::collection::vec(cue, 1..7), any::<bool>(), 0usize..12).prop_map(
        |(script, back, soon)| {
            let undone = script.iter().flat_map(|&cue| match cue.made {
                Move::Swap(_) | Move::Link { .. } if back => {
                    let undo = Cue {
                        generations: 0,
                        calls: soon,
                        made: cue.made,
                    };
                    vec![cue, undo]
                }
                _ => vec![cue],
            });
            undone.collect()
        },
    )
}

/// The installs, the version itself first, which is finished.
fn sides() -> impl Strategy<Value = [Side; 4]> {
    any::<[[bool; 4]; 4]>().prop_map(|sides| {
        let mut sides = sides.map(|[other, extra, unfinished, linked]| Side {
            other,
            extra,
            unfinished,
            linked,
        });
        sides[0].unfinished = false;
        sides
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 4096, ..ProptestConfig::default() })]

    /// Whatever moves between any two calls, and back, what's trusted once nothing moves
    /// is of one finished version, the one that's there.
    #[test]
    fn what_is_trusted_is_of_one_version(
        clock in (granularity(), prop::sample::select(vec![700, 3_000])),
        kind in kinds(),
        sides in sides(),
        script in script(),
    ) {
        run_script(clock, kind, sides, &script, &mut Trusted::default())?;
    }
}

/// The same, for each move at each call of the first generations, one at a time: a package
/// still being extracted takes the version's place, in time to be read or only to be looked
/// at, and stays, or goes back so many calls later. It's finished so many generations on.
#[test]
fn a_move_at_any_call_is_seen() {
    // More than an evaluation and the confirmation after it make.
    const CALLS: usize = 60;
    let same_so_far = Side {
        unfinished: true,
        ..FIRST
    };
    let sides = [FIRST, same_so_far, same_so_far, same_so_far];
    let mut seen = Trusted::default();
    let cue = |generations, calls, made| Cue {
        generations,
        calls,
        made,
    };
    for level in 0..LEVELS.len() {
        for calls in 0..CALLS {
            for (canonical, dlls) in [(false, false), (true, false), (false, true)] {
                for finished in 1..6 {
                    for back in [None, Some(1), Some(3), Some(10), Some(25)] {
                        let swap = cue(0, calls, Move::Swap(level));
                        let back = back.map(|soon| cue(0, soon, Move::Swap(level)));
                        let finish = cue(finished, 0, Move::Finish);
                        let script: Vec<Cue> = [Some(swap), back, Some(finish)]
                            .into_iter()
                            .flatten()
                            .collect();
                        let kind = Kinds {
                            canonical,
                            dlls,
                            ..PACKAGE
                        };
                        let run = run_script((1, 3_000), kind, sides, &script, &mut seen);
                        assert!(run.is_ok(), "{script:?}, {kind:?}: {run:?}");
                    }
                }
            }
        }
    }
    assert!(seen.unasked > 0 && seen.refused > 0, "{seen:?}");
}

/// Each way to ask the model's disk is one call: what is due before it is done first, and it
/// fails if it's a look and one is to fail.
#[test]
fn a_change_can_fall_before_any_call() {
    type Disk = Rc<RefCell<Model>>;
    let kind = Observation::Kind(Ok(EntryKind::File));
    let finds = |observation| !matches!(observation, Observation::Kind(Err(_)));
    /// Its name, whether it's a look, and whether it finds the link that it's asked about.
    type Call<'a> = (&'a str, bool, &'a dyn Fn(&Disk, &Path) -> bool);
    let calls: [Call; 9] = [
        ("stat", true, &|disk, path| disk.stat(path).is_ok()),
        ("lstat", true, &|disk, path| disk.lstat(path).is_ok()),
        ("readlink", true, &|disk, path| disk.read_link(path).is_ok()),
        ("a file's stamp", true, &|disk, path| {
            disk.file_stamp(path).is_ok()
        }),
        ("a marker", true, &|disk, path| {
            disk.regular_stamp(path).is_some()
        }),
        ("read", false, &|disk, path| disk.read(path).is_ok()),
        ("a DLL read", false, &|disk, path| {
            let read = disk.read_stamped(path, &kind);
            matches!(read, Observation::Stamp(Ok(_)))
        }),
        ("a DLL read again", false, &|disk, path| {
            disk.racy_content(path, bytes_digest(b"x")).is_some()
        }),
        ("a query", false, &|disk, path| {
            finds(disk.answer(path, &kind))
        }),
    ];
    for (name, look, finds) in calls {
        let disk = || {
            let mut model = Model::new(1);
            install(&mut model, INSTALLED, FIRST);
            install(&mut model, LEVELS[0].1, FIRST);
            // The other version has no such link.
            let link = Path::new(INSTALLED).join("link");
            model.create(&link, Node::Link(PathBuf::from("x")));
            (Rc::new(RefCell::new(model)), link)
        };
        let (before, path) = disk();
        before.borrow_mut().script.push_back((0, Move::Swap(0)));
        assert!(!finds(&before, &path), "{name}: the move comes first");

        let (after, path) = disk();
        after.borrow_mut().script.push_back((1, Move::Swap(0)));
        assert!(finds(&after, &path), "{name}: the move comes after it");
        let left = after.borrow().script.front().unwrap().0;
        assert_eq!(left, 0, "{name} is one call");

        let (fails, path) = disk();
        fails.borrow_mut().failing = Some(0);
        assert_eq!(finds(&fails, &path), !look, "{name}: only a look fails");

        for at_stat in [true, false] {
            let (changes, path) = disk();
            changes.borrow_mut().interleaved = Some(Interleaved {
                at_stat,
                after: 0,
                op: Op::File(0),
            });
            finds(&changes, &path);
            let made = changes.borrow().interleaved.is_none();
            assert_eq!(made, at_stat == look, "{name}: a change due at such a call");
        }
    }
}

/// Another version takes the place of the one that's read, for the read of one file alone, and
/// gives it back right after.
#[test]
fn a_swap_for_the_read_of_one_dll_is_seen() {
    let other = Side {
        other: true,
        extra: true,
        ..FIRST
    };
    let kind = Kinds {
        dlls: true,
        light: true,
        ..PACKAGE
    };
    let cue = |calls| Cue {
        generations: 0,
        calls,
        made: Move::Swap(0),
    };
    let sides = [FIRST, other, FIRST, FIRST];
    let mut alone = BTreeMap::new();
    for calls in 0..60 {
        let script = [cue(calls), cue(1)];
        let run = run_script((1, 3_000), kind, sides, &script, &mut Trusted::default());
        assert!(run.is_ok(), "{calls}: {run:?}");

        // Which reads does that make of the other version?
        let mut model = Model::new(1);
        install(&mut model, INSTALLED, FIRST);
        install(&mut model, LEVELS[0].1, other);
        model.clock += 10 * SECOND;
        let read = |model: Model| {
            let disk = Rc::new(RefCell::new(model));
            reads_in(&disk, Path::new(INSTALLED), kind)
        };
        let undisturbed = read(model.clone());
        model.script = script.map(|cue| (cue.calls, cue.made)).into();
        let reads = read(model);
        let mut others = reads.iter().filter(|read| !undisturbed.contains(read));
        if let (Some(one), None) = (others.next(), others.next())
            && matches!(one.observation, Observation::Stamp(_))
        {
            let name = one.path.strip_prefix(INSTALLED).unwrap();
            *alone.entry(name.to_path_buf()).or_insert(0) += 1;
        }
    }
    let each = ["x", "e", "b/x"].map(|name| (PathBuf::from(name), 1));
    assert_eq!(alone, each.into(), "how often a DLL alone is the other's");
}

/// Every pair of moves, each long enough after the last for trust to have begun: what then
/// lets us trust the version has to be of where the first of them led, and not of where the
/// version was when it was read.
#[test]
fn each_of_two_moves_is_seen() {
    let link = |level, links, itself, end| Move::Link {
        level,
        links,
        itself,
        end,
    };
    let moves: Vec<Move> = (0..LEVELS.len())
        .flat_map(|level| {
            let links =
                [1, 8].map(|links| [true, false].map(|to| link(level, links, to, End::Name)));
            let others = [
                Move::Swap(level),
                Move::Remake(level),
                link(level, 1, false, End::Dot),
                link(level, 1, false, End::Up),
            ];
            links.into_iter().flatten().chain(others)
        })
        .collect();
    let linked = Side {
        linked: true,
        ..FIRST
    };
    let mut seen = Trusted::default();
    let mut wrong = Vec::new();
    for (&first, &second) in moves.iter().flat_map(|m| moves.iter().map(move |n| (m, n))) {
        let script = [first, second].map(|made| Cue {
            generations: 4,
            calls: 0,
            made,
        });
        for (canonical, light) in [(false, false), (false, true), (true, true)] {
            let kind = Kinds {
                canonical,
                light,
                reuse: true,
                ..PACKAGE
            };
            for (here, there) in [(FIRST, FIRST), (FIRST, linked), (linked, FIRST)] {
                let sides = [here, there, there, there];
                if run_script((1, 3_000), kind, sides, &script, &mut seen).is_err() {
                    wrong.push(format!("{first:?}, {second:?}, {kind:?}, {sides:?}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:#?}",
        wrong.len(),
        &wrong[..3.min(wrong.len())]
    );
    assert!(seen.after_moves > 1_000, "{seen:?}");
}

/// The property's runs trust versions, some of them after a move.
#[test]
fn the_scripts_reach_each_outcome() {
    use proptest::strategy::ValueTree as _;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let mut seen = Trusted::default();
    for _ in 0..512 {
        let inputs = (kinds(), sides(), script());
        let (kind, sides, script) = inputs.new_tree(&mut runner).unwrap().current();
        run_script((1, 3_000), kind, sides, &script, &mut seen).unwrap();
    }
    assert!(
        seen.unasked > 500 && seen.after_moves > 200 && seen.refused > 200,
        "{seen:?}"
    );
}

/// On a mount whose stamps never show a change, a file of a trusted version is rewritten,
/// and an event comes that names nothing: the next generation finds the change, by the
/// file's bytes. It does so too if both happen while the version is first read.
#[test]
fn an_event_has_the_bytes_of_a_version_asked_again() {
    for package in [true, false] {
        for while_read in [true, false] {
            for rewritten in [true, false] {
                let mut model = Model::new(1);
                install(&mut model, INSTALLED, FIRST);
                model.clock += 10 * SECOND;
                let file = Path::new(INSTALLED).join("x");
                model.quiet.insert(model.stamp(&file).unwrap().dev);
                let model = Rc::new(RefCell::new(model));
                let mut checker = ReadChecks::with_disk(Rc::clone(&model));
                let change = |checker: &ReadChecks<Rc<RefCell<Model>>>| {
                    let before = model.borrow().stamp(&file).unwrap();
                    if rewritten {
                        model.borrow_mut().write(&file, b"y");
                    }
                    let after = model.borrow().stamp(&file).unwrap();
                    assert_eq!(before, after, "precondition: no stamp moved");
                    drop(checker.event(&Mounts::default()));
                };
                let now = Nanos(model.borrow().clock);
                checker.begin_generation(now);
                let epoch = checker.epoch();
                let read = Read {
                    path: file.clone(),
                    observation: Observation::Stamp(Ok(ReadStamp {
                        stamp: model.file_stamp(&file).unwrap(),
                        read: StampedRead::Bytes(bytes_digest(
                            &model.borrow().bytes(&file).unwrap(),
                        )),
                    })),
                };
                if while_read {
                    change(&checker);
                }
                let version = TrustedVersion {
                    path: Path::new(INSTALLED),
                    package,
                    below: vec![checker.check(&read, epoch, Basis::Installed)],
                };
                let route = checker.route(version, epoch, Some(now));
                checker.end_generation();
                let trusts = |checker: &mut ReadChecks<Rc<RefCell<Model>>>| {
                    model.borrow_mut().clock += 10 * SECOND;
                    let now = Nanos(model.borrow().clock);
                    checker.begin_generation(now);
                    let trusts = checker.trusts(&route, false);
                    checker.end_generation();
                    trusts
                };
                if !while_read {
                    assert!((0..3).all(|_| trusts(&mut checker)));
                    change(&checker);
                }
                assert_eq!(
                    trusts(&mut checker),
                    !rewritten,
                    "package {package}, while read {while_read}"
                );
            }
        }
    }
}

/// A folder in a trusted version is on a mount of its own that isn't known, and a DLL in it is
/// rewritten, or not. The way stands, as nothing on it is on that mount. An event
/// that has the version's reads asked shows the change, and no other DLL is read for it.
#[test]
fn an_event_has_the_bytes_of_a_dll_on_a_mount_inside_a_version_asked_again() {
    for rewritten in [true, false] {
        let mut model = Model::new(1);
        install(&mut model, INSTALLED, FIRST);
        let inside = Path::new(INSTALLED).join("b");
        for (path, entry) in &mut model.entries {
            if path.starts_with(&inside) {
                entry.dev = 2;
            }
        }
        match rewritten {
            // No stamp shows that.
            true => model.quiet.insert(2),
            false => model.unknown.insert(2),
        };
        model.clock += 10 * SECOND;
        let dlls = [inside.join("x"), Path::new(INSTALLED).join("x")];
        let reads = dlls.each_ref().map(|dll| model.whole(dll).unwrap());
        let model = Rc::new(RefCell::new(model));
        let mut checker = ReadChecks::with_disk(Rc::clone(&model));
        let now = Nanos(model.borrow().clock);
        checker.begin_generation(now);
        let epoch = checker.epoch();
        let below = reads.map(|read| checker.check(&read, epoch, Basis::Installed));
        let version = TrustedVersion {
            path: Path::new(INSTALLED),
            package: false,
            below: below.to_vec(),
        };
        let route = checker.route(version, epoch, Some(now));
        checker.end_generation();
        let trusts = |checker: &mut ReadChecks<Rc<RefCell<Model>>>, after_event| {
            model.borrow_mut().clock += 10 * SECOND;
            checker.begin_generation(Nanos(model.borrow().clock));
            let trusts = checker.trusts(&route, after_event);
            (trusts, checker.end_generation().opens)
        };
        for _ in 0..3 {
            assert_eq!(trusts(&mut checker, false), (true, 0));
        }
        if rewritten {
            model.borrow_mut().write(&dlls[0], b"y");
        }
        drop(checker.event(&Mounts::default()));
        assert_eq!(trusts(&mut checker, true), (!rewritten, 1));
        if !rewritten {
            assert_eq!(trusts(&mut checker, true), (true, 0), "asked already");
            // Once the mount is known, no event has it read.
            model.borrow_mut().unknown.clear();
            for _ in 0..2 {
                drop(checker.event(&Mounts::default()));
                assert_eq!(trusts(&mut checker, true), (true, 0));
            }
        }
    }
}

/// Once a version is trusted, each generation makes one call for it, beside those for the
/// folders it shares with others, whichever way its route is held.
#[test]
fn a_trusted_version_costs_one_call() {
    for canonical in [false, true] {
        let kind = Kinds {
            canonical,
            ..PACKAGE
        };
        let steady = |packages: &[&str]| {
            let mut model = Model::new(1);
            for package in packages {
                install(&mut model, package, FIRST);
            }
            model.clock += 10 * SECOND;
            let model = Rc::new(RefCell::new(model));
            let mut checker = ReadChecks::with_disk(Rc::clone(&model));
            let now = Nanos(model.borrow().clock);
            checker.begin_generation(now);
            let read = |package: &&str| {
                let version = Path::new(package);
                read_version(&model, &checker, version, kind, now)
            };
            let routes: Vec<Route> = packages.iter().map(|p| read(p).unwrap()).collect();
            checker.end_generation();
            let mut calls = 0;
            for _ in 0..3 {
                model.borrow_mut().clock += 10 * SECOND;
                checker.begin_generation(Nanos(model.borrow().clock));
                assert!(routes.iter().all(|route| checker.trusts(route, false)));
                calls = checker.counts_so_far().stats;
                checker.end_generation();
            }
            calls
        };
        let (one, two) = (steady(&["/i/p/1"]), steady(&["/i/p/1", "/i/q/1"]));
        assert_eq!(two - one, 1, "canonical {canonical}: {one}, then {two}");
    }
}

/// A version is on a mount of its own, whose stamps can miss a change, and was before it was
/// read. Nothing is mounted or unmounted. An event has it asked again, though its mount isn't
/// that of any directory on the way. It does so too if any one look at a path failed in the
/// generation that read the version, or in the first that asked again.
#[test]
fn a_version_on_a_mount_of_its_own_is_asked_again_after_an_event() {
    use Op::Generation as G;
    let mut wrong = Vec::new();
    let places = [
        (Place::Mounted, Op::WriteThrough(6)),
        (Place::Linked, Op::WriteThrough(6)),
        (Place::LinkedBelow, Op::WriteThrough(6)),
        // Here only the way is on such a mount.
        (Place::Through, Op::Retarget),
    ];
    for ((place, change), dlls) in places.iter().flat_map(|it| [(it, false), (it, true)]) {
        let change = Op::Stealth(Box::new(change.clone()), Report::PLAIN);
        for (package, asked_first) in [(false, false), (false, true), (true, false), (true, true)] {
            for fails in std::iter::once(None).chain((0..30).map(Some)) {
                let mut ops = vec![Op::Advance(0), G];
                ops.insert(
                    if asked_first { 2 } else { 0 },
                    match fails {
                        Some(after) => Op::Fail(after),
                        None => Op::Advance(0),
                    },
                );
                ops.extend([G, G, G, G, change.clone(), G]);
                let world = World {
                    place: *place,
                    package,
                    dlls,
                    ..PLAIN
                };
                let mut seen = Seen::default();
                if run(world, &ops, &mut seen).is_err() {
                    wrong.push(format!("{world:?}, {ops:?}"));
                }
                assert_eq!(
                    (seen.skipped, seen.left_out.len()),
                    (0, 0),
                    "{world:?}, {ops:?}"
                );
                assert!(
                    seen.moved > 0 || !wrong.is_empty(),
                    "{world:?}, {ops:?}: {seen:?}"
                );
            }
        }
    }
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
}
