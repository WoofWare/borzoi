use std::path::PathBuf;

use borzoi_msbuild::observed::{self as msbuild_observed, EntryKind, Observation, Read};
use proptest::prelude::*;

use super::*;
use crate::observed::HostDisk;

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
    /// A finished set is confirmed, by a check that holds or one that does
    /// not.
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

proptest! {
    /// Whatever a program does with observers and read sets, no set is dated
    /// later than any read in it; and none is dated earlier than the
    /// earliest of the dates its reads began by.
    #[test]
    fn no_read_set_is_dated_after_its_reads(steps in prop::collection::vec(step(), 1..60)) {
        let mut checker = ReadChecks::<HostDisk>::default();
        let mut clock = 0;
        let mut paths = 0..;
        let mut path = || PathBuf::from(format!("/borzoi-absent/{}", paths.next().unwrap()));
        let mut observers: Vec<(DatedObserver, Model)> = Vec::new();
        let mut sets: Vec<(DatedReads, Model)> = Vec::new();
        for step in steps {
            let now: Moment = (checker.epoch(), checker.now());
            match step {
                Step::Event => drop(checker.event()),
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
                Step::Confirm(of, holds) if of < sets.len() => {
                    let (set, model) = &mut sets[of];
                    let (path, moved) = (path(), Observation::Kind(Ok(EntryKind::File)));
                    let observation = match holds {
                        true => HostDisk.answer(&path, &moved),
                        false => moved,
                    };
                    let check = Check::new(Read { path, observation });
                    prop_assert_eq!(set.confirm(&checker, [&check]), holds);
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
