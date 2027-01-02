use borzoi_msbuild::observed as msbuild_observed;
use proptest::prelude::*;

use super::*;
use crate::observed::HostDisk;
use crate::read_checks::{Basis, TrustedVersion};
use crate::vfs::Mounts;

/// One step of a generated program over read sets. An index picks among the
/// observers, or the finished sets, held when the step runs.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// A watch event reaches the checker.
    Event,
    /// The open generation ends, if one is open.
    EndGeneration,
    /// A generation begins, this much after the last.
    BeginGeneration(i128),
    /// Reads begin.
    Begin,
    /// An observer made from an observer's date, as a worker's is.
    Worker(usize),
    /// A read through an observer.
    Read(usize),
    /// An observer finishes, and another joins its reads.
    Absorb(usize, usize),
    /// An observer finishes.
    Finish(usize),
    /// Two finished sets become one.
    Union(usize, usize),
    /// A finished set is confirmed, one of its reads having moved or none.
    Confirm(usize, bool),
}

fn step() -> impl Strategy<Value = Step> {
    let index = 0..4usize;
    prop_oneof![
        2 => Just(Step::Event),
        1 => Just(Step::EndGeneration),
        2 => (1..5i128).prop_map(Step::BeginGeneration),
        3 => Just(Step::Begin),
        2 => index.clone().prop_map(Step::Worker),
        4 => index.clone().prop_map(Step::Read),
        2 => (index.clone(), index.clone()).prop_map(|(a, b)| Step::Absorb(a, b)),
        2 => index.clone().prop_map(Step::Finish),
        2 => (index.clone(), index.clone()).prop_map(|(a, b)| Step::Union(a, b)),
        2 => (index, any::<bool>()).prop_map(|(a, holds)| Step::Confirm(a, holds)),
    ]
}

/// A moment, as the checker counts: its events, and the open generation's
/// time.
type Moment = (Epoch, Option<Nanos>);

/// What the model holds of an observer or a set.
#[derive(Clone, Debug)]
struct Model {
    /// The earliest of the dates its reads began by.
    began: Moment,
    /// For each read, the events that had arrived when it was made, and the
    /// time of the last generation begun by then.
    reads: Vec<(Epoch, i128)>,
}

impl Model {
    fn joined(mut self, other: Model) -> Model {
        let time = self.began.1.zip(other.began.1).map(|(a, b)| a.min(b));
        self.began = (self.began.0.min(other.began.0), time);
        self.reads.extend(other.reads);
        self
    }

    /// `began` is the earliest date, and no later than any of the reads.
    fn holds_of(&self, began: ReadsBegan) -> Result<(), TestCaseError> {
        prop_assert_eq!((began.epoch(), began.time()), self.began);
        for (epoch, clock) in &self.reads {
            prop_assert!(began.epoch() <= *epoch, "an event between hides a read");
            prop_assert!(
                began.time().is_none_or(|time| time.0 <= *clock),
                "a generation between hides a read"
            );
        }
        Ok(())
    }
}

/// The checks of reads outside any version, `trusted` without a way to hold.
fn split(
    checker: &ReadChecks<HostDisk>,
    confirmed: Vec<Check>,
    trusted: Vec<Check>,
) -> SplitChecks {
    SplitChecks {
        confirmed,
        apart: checker.apart(trusted, checker.epoch()),
        routes: Vec::new(),
    }
}

/// `reads` with `checker`'s checks of them, the first `exempt` exempt.
fn checked(reads: DatedReads, checker: &ReadChecks<HostDisk>, exempt: usize) -> CheckedReads {
    let epoch = reads.began().epoch_in(checker);
    let mut checks: Vec<Check> = reads
        .reads()
        .reads()
        .iter()
        .map(|read| checker.check(read, epoch, Basis::Content))
        .collect();
    let confirmed = checks.split_off(exempt);
    CheckedReads::new(reads, checker, split(checker, confirmed, checks))
}

proptest! {
    /// Over programs of these steps, where each read is asked through its
    /// observer when the step runs and each set's checks are made as of its
    /// date, no set is dated later than any read in it; and none is dated
    /// earlier than the earliest of the dates its reads began by.
    #[test]
    fn no_read_set_is_dated_after_its_reads(steps in prop::collection::vec(step(), 1..60)) {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut checker = ReadChecks::<HostDisk>::default();
        let mut clock = 0;
        let mut paths = 0..;
        let mut path = || tmp.path().join(format!("{}", paths.next().unwrap()));
        let mut observers: Vec<(DatedObserver, Model)> = Vec::new();
        let mut sets: Vec<(DatedReads, Model)> = Vec::new();
        for step in steps {
            let now: Moment = (checker.epoch(), checker.now());
            match step {
                Step::Event => drop(checker.event(&Mounts::default())),
                Step::EndGeneration => {
                    if checker.generation().is_some() {
                        checker.end_generation();
                    }
                }
                Step::BeginGeneration(after) => {
                    if checker.generation().is_some() {
                        checker.end_generation();
                    }
                    clock += after;
                    checker.begin_generation(Nanos(clock));
                }
                Step::Begin => observers.push((
                    ReadsBegan::now(&checker).observer(),
                    Model { began: now, reads: Vec::new() },
                )),
                Step::Worker(from) if from < observers.len() => {
                    let (observer, model) = &observers[from];
                    let worker = observer.began().observer();
                    let began = model.began;
                    observers.push((worker, Model { began, reads: Vec::new() }));
                }
                Step::Read(by) if by < observers.len() => {
                    let (observer, model) = &mut observers[by];
                    msbuild_observed::exists(observer.observer(), &path());
                    model.reads.push((now.0, clock));
                }
                Step::Absorb(from, into) if from.max(into) < observers.len() && from != into => {
                    let (observer, joined) = observers.remove(from);
                    let (into, model) = &mut observers[into - usize::from(from < into)];
                    into.absorb(observer.finish());
                    *model = model.clone().joined(joined);
                }
                Step::Finish(of) if of < observers.len() => {
                    let (observer, model) = observers.remove(of);
                    sets.push((observer.finish().0, model));
                }
                Step::Union(a, b) if a.max(b) < sets.len() && a != b => {
                    let (other, joined) = sets.remove(a.max(b));
                    let (set, model) = sets.remove(a.min(b));
                    sets.push((set.union(other), model.joined(joined)));
                }
                Step::Confirm(of, holds)
                    if of < sets.len() && (holds || !sets[of].0.reads().is_empty()) =>
                {
                    let (set, model) = &mut sets[of];
                    let mut checked = checked(set.clone(), &checker, 0);
                    let moved = (!holds).then(|| set.reads().reads()[0].path.clone());
                    if let Some(moved) = &moved {
                        std::fs::write(moved, "").unwrap();
                    }
                    prop_assert_eq!(checked.confirm(&checker, false), holds);
                    if let Some(moved) = &moved {
                        std::fs::remove_file(moved).unwrap();
                    }
                    *set = checked.reads().clone();
                    if holds {
                        model.began = now;
                        model.reads.fill((now.0, clock));
                    }
                }
                _ => {}
            }
            for (observer, model) in &observers {
                model.holds_of(observer.began())?;
            }
            for (set, model) in &sets {
                model.holds_of(set.began())?;
                prop_assert_eq!(set.reads().len(), model.reads.len());
            }
        }
    }
}

/// Another checker counts other events, so its dates say nothing here.
#[test]
#[should_panic(expected = "reads dated by one checker were checked by another")]
fn a_date_is_no_other_checker_s() {
    let (one, other) = (
        ReadChecks::<HostDisk>::default(),
        ReadChecks::<HostDisk>::default(),
    );
    ReadsBegan::now(&one).epoch_in(&other);
}

#[test]
#[should_panic(expected = "reads dated by two checkers were joined")]
fn sets_dated_by_two_checkers_are_not_joined() {
    let [one, other] = [(); 2].map(|()| {
        let checker = ReadChecks::<HostDisk>::default();
        ReadsBegan::now(&checker).observer().finish().0
    });
    let _ = one.union(other);
}

/// Two absent files read through an observer of `checker`'s.
fn two_absences(checker: &ReadChecks<HostDisk>, dir: &std::path::Path) -> DatedReads {
    let observer = ReadsBegan::now(checker).observer();
    for name in ["a", "b"] {
        assert!(!msbuild_observed::exists(
            observer.observer(),
            &dir.join(name)
        ));
    }
    observer.finish().0
}

/// An exempt read is confirmed after an event, and only then.
#[test]
fn an_exempt_read_is_confirmed_after_an_event() {
    let tmp = tempfile::TempDir::new().unwrap();
    let checker = ReadChecks::<HostDisk>::default();
    let reads = two_absences(&checker, tmp.path());
    let began = reads.began();
    let mut checked = checked(reads, &checker, 1);
    std::fs::write(tmp.path().join("a"), "").unwrap();
    drop(checker.event(&Mounts::default()));
    assert!(!checked.confirm(&checker, true));
    assert_eq!(checked.reads().began(), began, "a set that moved is as old");
    assert!(checked.confirm(&checker, false));
    assert_eq!(checked.reads().began(), ReadsBegan::now(&checker));
}

/// A set is not kept with a read that has no check, or with another read's
/// check in its place. A trusted read may be below a route, or apart.
#[test]
fn a_set_is_kept_only_with_its_own_checks() {
    let tmp = tempfile::TempDir::new().unwrap();
    let checker = ReadChecks::<HostDisk>::default();
    let reads = two_absences(&checker, tmp.path());
    let epoch = checker.epoch();
    let check = |read: &msbuild_observed::Read| checker.check(read, epoch, Basis::Content);
    let [a, b] = reads.reads().reads() else {
        panic!("two reads: {reads:?}")
    };
    let elsewhere = msbuild_observed::Read {
        path: tmp.path().join("elsewhere"),
        ..a.clone()
    };
    for (confirmed, apart, below, kept) in [
        (vec![a, b], vec![], vec![], true),
        (vec![b, &elsewhere], vec![a], vec![], true),
        (vec![], vec![a, b], vec![], true),
        (vec![b], vec![], vec![a], true),
        (vec![], vec![a], vec![b], true),
        (vec![], vec![], vec![b, a], true),
        (vec![], vec![], vec![], false),
        (vec![a], vec![], vec![], false),
        (vec![b], vec![], vec![], false),
        (vec![&elsewhere, b], vec![], vec![], false),
        (vec![b], vec![], vec![&elsewhere], false),
        (vec![], vec![], vec![b], false),
    ] {
        let [confirmed_checks, apart_checks, below_checks] = [&confirmed, &apart, &below]
            .map(|group| group.iter().map(|read| check(read)).collect::<Vec<_>>());
        let version = TrustedVersion {
            path: tmp.path(),
            package: false,
            below: below_checks,
        };
        let checks = SplitChecks {
            routes: vec![checker.route(version, epoch, None)],
            ..split(&checker, confirmed_checks, apart_checks)
        };
        let new = std::panic::AssertUnwindSafe(|| {
            CheckedReads::new(reads.clone(), &checker, checks);
        });
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        assert_eq!(
            std::panic::catch_unwind(new).is_ok(),
            kept,
            "{confirmed:?} {apart:?} {below:?}"
        );
    }
}

/// Another checker's confirmation would date the set by its own count.
#[test]
#[should_panic(expected = "reads dated by one checker were checked by another")]
fn a_set_is_confirmed_only_by_the_checker_that_dated_it() {
    let (one, other) = (
        ReadChecks::<HostDisk>::default(),
        ReadChecks::<HostDisk>::default(),
    );
    let reads = ReadsBegan::now(&one).observer().finish().0;
    CheckedReads::new(reads, &one, SplitChecks::default()).confirm(&other, false);
}
