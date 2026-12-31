//! Reads trusted by the way to the version they lie in ([`ReadChecks::trusts`]), held to
//! asking them all again.
//!
//! The version is `/w/a`. Everything in and around it changes hands in every way the
//! model has. The one thing assumed is what is assumed of an installed version: while
//! the directory the reads were made in is there, nothing in it changes.

use super::*;

const VERSION: &str = "/w/a";

/// What the reads were, and what was in the directory they were made in.
struct Recorded {
    route: Route,
    trusted: Vec<Check>,
    directory: (u64, u64),
    contents: Contents,
}

type Contents = BTreeMap<PathBuf, ((u64, u64, bool), Node)>;

/// The directory `directory`, wherever it is now, and the entries below it: each one's
/// path from there, identity and contents. `None` if it's gone.
fn contents(model: &Model, directory: (u64, u64)) -> Option<Contents> {
    let mut entries = model.entries.iter();
    let (at, _) = entries.find(|(_, entry)| (entry.dev, entry.ino) == directory)?;
    let below = model.entries.iter().filter_map(|(path, entry)| {
        let below = path.strip_prefix(at).ok()?.to_path_buf();
        let identity = (entry.dev, entry.ino, entry.protected);
        Some((below, (identity, entry.node.clone())))
    });
    Some(below.collect())
}

impl Recorded {
    /// Read everything below the version, in the generation `checker` has open, and then
    /// make the change that `model` has pending, if any. `None` if nothing says that the
    /// version is there.
    fn now(
        model: &RefCell<Model>,
        checker: &ReadChecks<Rc<RefCell<Model>>>,
        package: bool,
        canonical: bool,
    ) -> Option<Recorded> {
        let began = model.borrow().clock;
        let pending = model.borrow_mut().interleaved.take();
        let disk = model;
        let model = disk.borrow();
        let paths = PATHS.iter().map(Path::new);
        let below = paths.filter(|p| p.starts_with(VERSION) && *p != Path::new(VERSION));
        let reads: Vec<Read> = below
            .flat_map(|path| queries().map(|query| (path, query)))
            .filter(|(_, query)| canonical || !matches!(query, Observation::Canonical(_)))
            .map(|(path, query)| Read {
                path: path.to_path_buf(),
                observation: model.answer(path, &query),
            })
            .filter(|read| a_fact(&read.observation))
            .collect();
        let shown = |read: &Read| match &read.observation {
            Observation::Kind(answer) => answer.is_ok(),
            _ => false,
        };
        reads.iter().any(shown).then_some(())?;
        let at = model.resolve(Path::new(VERSION), true).ok()?;
        let directory = (model.entries[&at].dev, model.entries[&at].ino);
        let contents = contents(&model, directory)?;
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
            package,
            below: trusted.clone(),
        };
        let mut routes = checker.routes(vec![version], epoch, Some(Nanos(began)));
        Some(Recorded {
            route: routes.remove(0),
            trusted,
            directory,
            contents,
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
}

fn run(
    granularity: i128,
    (reuse, link_inside): (bool, bool),
    (package, canonical): (bool, bool),
    ops: &[Op],
    seen: &mut Seen,
) -> Result<(), TestCaseError> {
    let model = Rc::new(RefCell::new(Model::new(granularity)));
    for op in reuse
        .then_some(Op::ReuseInodes)
        .into_iter()
        .chain(base_tree())
    {
        model.borrow_mut().apply(&op);
    }
    if link_inside {
        // `/w/a/y`, to the directory beside it.
        model.borrow_mut().apply(&Op::Link(8, 2));
        model.borrow_mut().apply(&Op::Advance(10_000));
    }
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut recorded: Option<Recorded> = None;
    for op in ops.iter().chain([&Op::Generation]) {
        if let Op::Stealth(change, report) = op {
            model.borrow_mut().apply(op);
            let (named, _) = report.look(&model, &checker, change.named());
            checker.hint(&checker.event(&Mounts::default()), &named);
            continue;
        }
        if !matches!(op, Op::Generation) {
            model.borrow_mut().apply(op);
            continue;
        }
        if let Some(recorded) = &recorded
            && contents(&model.borrow(), recorded.directory)
                .is_some_and(|contents| contents != recorded.contents)
        {
            // Something changed in the version itself.
            return Ok(());
        }
        let now = model.borrow().clock;
        checker.begin_generation(Nanos(now));
        let mut dropped = false;
        if let Some(Recorded {
            route,
            trusted,
            directory,
            contents: held,
        }) = &mut recorded
        {
            let truth = || -> Vec<bool> {
                let model = model.borrow();
                let right = |c: &Check| {
                    model.answer(&c.read().path, &c.read().observation) == c.read().observation
                };
                trusted.iter().map(right).collect()
            };
            let before = truth();
            let asked = checker.asked();
            let trusts = checker.trusts(route);
            if contents(&model.borrow(), *directory).is_some_and(|contents| contents != *held) {
                // So did something during the look.
                return Ok(());
            }
            let after = truth();
            let wrong = trusted.iter().zip(before.iter().zip(&after));
            let wrong: Vec<&Read> = wrong
                .filter(|(_, (before, after))| !**before && !**after)
                .map(|(check, _)| check.read())
                .collect();
            prop_assert!(!trusts || wrong.is_empty(), "trusted, but wrong: {wrong:?}");
            seen.moved += usize::from(!wrong.is_empty());
            if trusts && checker.asked() == asked {
                seen.trusted += 1;
            } else if trusts {
                seen.asked += 1;
                // Asked again, they're of the directory there now.
                let model = model.borrow();
                let at = model.resolve(Path::new(VERSION), true).unwrap();
                *directory = (model.entries[&at].dev, model.entries[&at].ino);
                *held = contents(&model, *directory).unwrap();
            }
            // An answer that isn't trusted is dropped, and what it read is read afresh.
            dropped = !trusts;
        }
        if dropped || recorded.is_none() {
            // As when another project that uses the version is asked for first.
            checker.list(Path::new("/w/a/b"));
            recorded = Recorded::now(&model, &checker, package, canonical);
        }
        checker.end_generation();
    }
    Ok(())
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        3 => prop_oneof![1u32..50, 1_500u32..4_000].prop_map(Op::Advance),
        3 => change(),
        1 => (after(), change()).prop_map(|(after, op)| Op::InterleaveAtStat(after, Box::new(op))),
        1 => (change(), report()).prop_map(|(op, report)| Op::Stealth(Box::new(op), report)),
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
    fn what_is_trusted_is_right(
        granularity in granularity(),
        world in any::<(bool, bool)>(),
        kind in any::<(bool, bool)>(),
        ops in ops(),
    ) {
        run(granularity, world, kind, &ops, &mut Seen::default())?;
    }
}

/// The property's runs trust reads for a look, trust them once they are asked, and find
/// them moved.
#[test]
fn the_runs_reach_each_outcome() {
    use proptest::strategy::ValueTree as _;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let mut seen = Seen::default();
    for _ in 0..512 {
        let ops = ops().new_tree(&mut runner).unwrap().current();
        let flags = any::<(bool, bool)>();
        let mut flags = || flags.new_tree(&mut runner).unwrap().current();
        let (world, kind) = (flags(), flags());
        run(1, world, kind, &ops, &mut seen).unwrap();
    }
    assert!(
        seen.trusted > 500 && seen.asked > 50 && seen.moved > 50,
        "{seen:?}"
    );
}
