//! Read sets dated by when their reads began.
//!
//! A check of a whole-file read is dated by how many watch events had
//! reached the workspace's checker when the read was taken: an event since
//! puts the read's stamp in doubt ([`crate::read_checks`]). A package a read
//! lies in is trusted only if it was complete before then. A date later than
//! a read would hide an event between the two, so the date is part of the read
//! set: the functions of [`crate::workspace::Workspace`] that make checks of
//! one (`env_checks`, `contents_checks`, `cache_checks`, `buffer_reads`) take a
//! [`DatedReads`], and no date beside it. Pairing a set with a date taken after
//! its reads does not compile (below).
//!
//! Where a set's date comes from:
//!
//! - [`ReadsBegan`] is a date, taken from a checker as of now
//!   ([`ReadsBegan::now`]). Nothing makes one of another time but the earlier
//!   of two.
//! - [`DatedObserver`] is made from a date already taken
//!   ([`ReadsBegan::observer`]), so what it asks the file system, it asks
//!   since. A computation that reads on several threads makes one per thread
//!   from one date, and joins them ([`DatedObserver::absorb`]).
//! - [`DatedReads`] is what a dated observer recorded, or what an evaluation
//!   run here read ([`ReadsBegan::evaluate`]): `borzoi-msbuild` knows no dates,
//!   so an evaluation's own read set ([`ParsedProject::read_set`]) has none,
//!   and gets one from the function that runs it. Two sets joined take the
//!   earlier date.
//! - A cached set is kept with checks of its reads (`CheckedReads`), and dated
//!   again when they hold: a read that gets its recorded answer again is a read
//!   made again.
//!
//! A reader nothing confirms names itself through
//! [`crate::observed::Unobserved::msbuild_observer`], and its read set, being
//! undated, can be made into no check; the crate's `clippy.toml` bans a bare
//! [`Observer::new`], which would name no reader.
//!
//! A DLL served from the assembly cache is in the set as the read it stands
//! for, whose bytes were read before the set's date: a check of it by contents
//! is made as of no event at all (`Workspace::contents_checks`).
//!
//! That the date is right for the reads in the set also rests on these
//! callers, which nothing here checks:
//!
//! - [`borzoi_msbuild::observed::opened_for_cache`] takes the metadata its
//!   caller had when it opened the file, which must be since the observer was
//!   made. `PackageReader::open` opens the file itself, handed the observer.
//! - `CheckedReads::new` asserts that every read has a check, not what date the
//!   checks were made as of, which must be the set's. `cached_or_evaluated`
//!   makes them by `Evaluation::checks_and_exempt`, which uses it.
//! - `CheckedReads::confirm` is told whether a structural event has arrived
//!   since the exempt reads were last confirmed. `Workspace::validate` tells it
//!   what `Workspace::note_structural_event` recorded. Of every other event the
//!   checker's own count tells it.
//!
//! A read set does not pair with a date taken after its reads:
//!
//! ```compile_fail,E0308
//! use borzoi::{observed::Unobserved, workspace::Workspace};
//! let workspace = Workspace::default();
//! let observer = Unobserved::Harness.msbuild_observer();
//! borzoi_msbuild::observed::exists(&observer, "/a".as_ref());
//! let too_late = workspace.reads_begin();
//! workspace.cache_checks(&observer.finish().0);
//! ```
//!
//! nor is an undated set joined to the observer a date came with:
//!
//! ```compile_fail,E0596
//! use borzoi::{observed::Unobserved, workspace::Workspace};
//! let workspace = Workspace::default();
//! let observer = Unobserved::Harness.msbuild_observer();
//! borzoi_msbuild::observed::exists(&observer, "/a".as_ref());
//! let too_late = workspace.reads_begin();
//! too_late.observer().absorb(observer.finish());
//! workspace.cache_checks(&too_late.finish().0);
//! ```
//!
//! Reading through that observer compiles:
//!
//! ```
//! use borzoi::workspace::Workspace;
//! let workspace = Workspace::default();
//! let reads = workspace.reads_begin();
//! borzoi_msbuild::observed::exists(reads.observer(), "/a".as_ref());
//! workspace.cache_checks(&reads.finish().0);
//! ```

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use borzoi_msbuild::observed::{ImportDocuments, Observer, ReadCounts, ReadSet};
use borzoi_msbuild::{
    GlobResolver, ParseError, ParsedProject, ProjectFile, SdkResolver,
    parse_fsproj_with_imports_reusing,
};

use crate::read_checks::{Check, Epoch, Probe, ReadChecks};
use crate::sdk_discovery::SdkDiscovery;
use crate::vfs::Nanos;

/// When a computation's reads began: the open generation's time, or `None`
/// between generations, by which a package it read is trusted only if it was
/// complete before then; and how many watch events had reached the checker,
/// after which an event puts each whole-file read's stamp in doubt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadsBegan {
    /// The [`ReadChecks`] whose events and generations it counts in.
    checker: u64,
    time: Option<Nanos>,
    epoch: Epoch,
}

impl ReadsBegan {
    /// Reads begin now, as `checker` counts.
    pub fn now<D: Probe>(checker: &ReadChecks<D>) -> Self {
        ReadsBegan {
            checker: checker.id(),
            time: checker.now(),
            epoch: checker.epoch(),
        }
    }

    /// The generation's time when the reads began, or `None` between
    /// generations.
    pub fn time(self) -> Option<Nanos> {
        self.time
    }

    /// How many watch events had reached the checker when the reads began.
    pub fn epoch(self) -> Epoch {
        self.epoch
    }

    /// [`Self::epoch`], for `checker` to make checks as of. Another checker's
    /// count says nothing of the events this one has seen.
    pub fn epoch_in<D: Probe>(self, checker: &ReadChecks<D>) -> Epoch {
        assert_eq!(
            self.checker,
            checker.id(),
            "reads dated by one checker were checked by another"
        );
        self.epoch
    }

    /// A new observer, dated by this date, which was taken before it.
    pub fn observer(self) -> DatedObserver {
        #[expect(
            clippy::disallowed_methods,
            reason = "the one observer whose reads are dated: by a date already taken"
        )]
        let observer = Observer::new();
        DatedObserver {
            began: Cell::new(self),
            observer,
            joined: RefCell::default(),
        }
    }

    /// Evaluate `project` now, resolving SDKs through `discovery` (or none)
    /// and globs on the file system, and reusing the parsed imports in
    /// `documents`: the evaluation, and what it read.
    pub fn evaluate(
        self,
        project: &ProjectFile,
        extra_properties: &HashMap<String, String>,
        environment: &HashMap<String, String>,
        discovery: Option<&SdkDiscovery>,
        documents: &mut ImportDocuments,
    ) -> Result<(ParsedProject, DatedReads), ParseError> {
        let resolver = discovery.map(|discovery| {
            move |name: &str, observer: &Observer| discovery.resolve(name, observer)
        });
        let glob_resolver: &GlobResolver<'_> = &borzoi_msbuild::glob_resolver::resolve;
        let parsed = parse_fsproj_with_imports_reusing(
            project,
            extra_properties,
            environment,
            resolver
                .as_ref()
                .map(|resolver| resolver as &SdkResolver<'_>),
            Some(glob_resolver),
            documents,
        )?;
        crate::observed::report_evaluation(&parsed);
        let reads = DatedReads {
            reads: parsed.read_set.clone(),
            began: self,
        };
        Ok((parsed, reads))
    }

    /// The earlier of two dates of one checker. Between generations is no
    /// time to have seen a package complete before, so it is the earlier.
    fn earlier(self, other: ReadsBegan) -> ReadsBegan {
        assert_eq!(
            self.checker, other.checker,
            "reads dated by two checkers were joined"
        );
        ReadsBegan {
            checker: self.checker,
            time: self.time.zip(other.time).map(|(this, that)| this.min(that)),
            epoch: self.epoch.min(other.epoch),
        }
    }
}

/// An observer with the date its reads began by ([`ReadsBegan::observer`]).
#[derive(Debug)]
pub struct DatedObserver {
    /// A date taken before `observer` was made, or an earlier one where it
    /// has joined a set of that date ([`Self::absorb`]).
    began: Cell<ReadsBegan>,
    observer: Observer,
    /// The sets joined, which `observer` absorbs once nothing else holds it.
    joined: RefCell<Vec<(ReadSet, ReadCounts)>>,
}

impl DatedObserver {
    /// The observer, for a reader to read through. It is lent shared, so the
    /// reader cannot join another's read set to it ([`Observer::absorb`]).
    pub fn observer(&self) -> &Observer {
        &self.observer
    }

    /// The date the set would have if finished now, for observers and
    /// evaluations whose reads join these.
    pub fn began(&self) -> ReadsBegan {
        self.began.get()
    }

    /// Join `reads` and their `counts`, as [`Observer::absorb`] does. The
    /// earlier date stands for them all.
    pub fn absorb(&self, (reads, counts): (DatedReads, ReadCounts)) {
        self.began.set(self.began.get().earlier(reads.began));
        self.joined.borrow_mut().push((reads.reads, counts));
    }

    /// The read set, dated, and the counts.
    pub fn finish(self) -> (DatedReads, ReadCounts) {
        let Self {
            began,
            mut observer,
            joined,
        } = self;
        for reads in joined.into_inner() {
            observer.absorb(reads);
        }
        let (reads, counts) = observer.finish();
        let reads = DatedReads {
            reads,
            began: began.get(),
        };
        (reads, counts)
    }
}

/// A read set, and the date checks of it are made as of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatedReads {
    reads: ReadSet,
    began: ReadsBegan,
}

impl DatedReads {
    pub fn reads(&self) -> &ReadSet {
        &self.reads
    }

    /// The reads, without their date: what is reported, or held to the file
    /// system, but no longer to be made into checks.
    pub fn into_reads(self) -> ReadSet {
        self.reads
    }

    pub fn began(&self) -> ReadsBegan {
        self.began
    }

    /// Both sets' reads as one ([`ReadSet::union`]), as of the earlier date.
    pub fn union(self, other: DatedReads) -> DatedReads {
        DatedReads {
            began: self.began.earlier(other.began),
            reads: self.reads.union(other.reads),
        }
    }

    /// `reads`, which a test states rather than makes, as of `began`.
    #[cfg(test)]
    pub(crate) fn stated(reads: ReadSet, began: ReadsBegan) -> DatedReads {
        DatedReads { reads, began }
    }
}

/// A read set kept with checks of its reads, so that confirming it, which
/// dates it again, asks after each read not trusted without asking.
#[derive(Debug)]
pub(crate) struct CheckedReads {
    reads: DatedReads,
    /// Confirmed every time: the reads not in `exempt`, and any more the
    /// maker asks for (that an exempt read's version directory is there).
    confirmed: Vec<Check>,
    /// The reads trusted without confirming them until a watch event (D3's
    /// axiom).
    exempt: TrustedReads,
}

/// The reads a cached value trusts rather than confirms: those of installed
/// contents, which D3's axiom says an installer never changes in place. What
/// they rest on is not known until they are asked, so the first event after they
/// were read asks each; a later one asks those on a mount it does not find known
/// ([`ReadChecks::still_trusted`]).
#[derive(Debug)]
pub(crate) struct TrustedReads(Vec<Check>);

impl TrustedReads {
    pub(crate) fn new(checks: Vec<Check>) -> TrustedReads {
        TrustedReads(checks)
    }

    /// Whether they hold, each as good as asked when `checker`'s count of events
    /// was `since`: asking each that an event since has doubted, or every one if
    /// `all`, but none that has been asked since the last event, for whomever.
    pub(crate) fn hold<D: Probe>(&self, checker: &ReadChecks<D>, since: Epoch, all: bool) -> bool {
        if !all && checker.epoch() <= since {
            return true;
        }
        self.0.iter().all(|check| {
            let trusted = if all {
                checker.asked_since_event(check)
            } else {
                checker.still_trusted(check, since)
            };
            trusted || checker.confirm_trusted(check)
        })
    }
}

impl CheckedReads {
    /// `reads`, dated by `checker`, with `confirmed` and `exempt`, checks of
    /// them. Asserts that every read has its check in one of the two, each in
    /// the reads' order. That the checks were made as of the reads' date, and
    /// not a later one, is the caller's to see to.
    pub(crate) fn new<D: Probe>(
        reads: DatedReads,
        checker: &ReadChecks<D>,
        (confirmed, exempt): (Vec<Check>, Vec<Check>),
    ) -> CheckedReads {
        reads.began.epoch_in(checker);
        let (mut of_confirmed, mut of_exempt) = (
            confirmed.iter().map(Check::read).peekable(),
            exempt.iter().map(Check::read).peekable(),
        );
        for read in reads.reads.reads() {
            assert!(
                of_confirmed.next_if_eq(&read).is_some() || of_exempt.next_if_eq(&read).is_some(),
                "a read of a cached set has no check: {read:?}"
            );
        }
        CheckedReads {
            reads,
            confirmed,
            exempt: TrustedReads::new(exempt),
        }
    }

    pub(crate) fn reads(&self) -> &DatedReads {
        &self.reads
    }

    /// Whether the checks hold, as `checker`, which dated the reads, confirms
    /// them: of the exempt ones, those an event since has doubted, or every one
    /// after a `structural` event, which is the caller's to know of. If they
    /// hold, the reads are as good as made again, and are dated by when the
    /// confirmation began.
    pub(crate) fn confirm<D: Probe>(&mut self, checker: &ReadChecks<D>, structural: bool) -> bool {
        let since = self.reads.began.epoch_in(checker);
        let began = ReadsBegan::now(checker);
        let holds = self.confirmed.iter().all(|check| checker.holds(check))
            && self.exempt.hold(checker, since, structural);
        if holds {
            self.reads.began = began;
        }
        holds
    }

    /// The checks alone, for a holder that keeps their witnesses.
    pub(crate) fn into_checks(self) -> Vec<Check> {
        let mut checks = self.confirmed;
        checks.extend(self.exempt.0);
        checks
    }
}

#[cfg(test)]
mod tests;
