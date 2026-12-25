//! Read sets dated by when their reads began.
//!
//! A check of a whole-file read is dated by how many watch events had
//! reached the workspace's checker when the read was taken: an event since
//! puts the read's stamp in doubt ([`crate::read_checks`]). A package a read
//! lies in is trusted only if it was complete before then. A date later than
//! a read would hide an event between the two, so the date is not passed
//! beside a read set but is part of it, and every way to make one here dates
//! it no later than its reads:
//!
//! - [`ReadsBegan`] is a date, taken from a checker as of now
//!   ([`ReadsBegan::now`]). Nothing makes one of another time but the earlier
//!   of two.
//! - [`DatedObserver`] is made from a date already taken
//!   ([`ReadsBegan::observer`]), so what it reads, it reads since. A
//!   computation that reads on several threads makes one per thread from one
//!   date, and joins them ([`DatedObserver::absorb`]).
//! - [`DatedReads`] is what a dated observer read, or what an evaluation run
//!   here read ([`ReadsBegan::evaluate`]): `borzoi-msbuild` knows no dates, so
//!   an evaluation's own read set ([`ParsedProject::read_set`]) has none, and
//!   gets one only from the function that runs it. Two sets joined take the
//!   earlier date.
//! - A cached set is kept with its own checks (`CheckedReads`), and dated
//!   again by confirming them: a read that gets its recorded answer again is
//!   a read made again.
//!
//! The functions of [`crate::workspace::Workspace`] that make checks take a
//! [`DatedReads`] alone. A reader is lent the observer itself
//! ([`DatedObserver::observer`]), through which it can record only what it
//! reads then: [`Observer::absorb`] takes an observer exclusively, and a read
//! served from a cache is recorded with a stamp the observer took
//! ([`borzoi_msbuild::observed::CacheStat`]). A reader nothing confirms names
//! itself through [`crate::observed::Unobserved::msbuild_observer`], and its
//! read set, being undated, can be made into no check; the crate's
//! `clippy.toml` bans a bare [`Observer::new`], which would name no reader.
//!
//! A set whose date was taken after its reads does not compile:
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
//! nor does joining older reads to the observer a date came with:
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
//! while reading through that observer does:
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

    /// An observer whose reads this date is no later than.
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
    /// No later than any read in `observer`: when it was made, or earlier
    /// where it has joined earlier reads ([`Self::absorb`]).
    began: Cell<ReadsBegan>,
    observer: Observer,
    /// The sets joined, which `observer` absorbs once nothing else holds it.
    joined: RefCell<Vec<(ReadSet, ReadCounts)>>,
}

impl DatedObserver {
    /// The observer, for a reader to read through. What a reader adds to it,
    /// it reads then, after the date.
    pub fn observer(&self) -> &Observer {
        &self.observer
    }

    /// A date no later than any read made so far, for observers and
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

/// A read set, and a date no later than any of its reads.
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

/// A read set kept with the checks made of it, so that confirming it, which
/// dates it again, confirms its own reads.
#[derive(Debug)]
pub(crate) struct CheckedReads {
    reads: DatedReads,
    /// Confirmed every time: the reads not in `exempt`, and any more the
    /// maker asks for (that an exempt read's version directory is there).
    confirmed: Vec<Check>,
    /// The reads trusted without confirming them until a watch event (D3's
    /// axiom).
    exempt: Vec<Check>,
}

impl CheckedReads {
    /// `reads`, dated by `checker`, with `confirmed` and `exempt`, the checks
    /// made of them: every read has its check in one of the two, each in the
    /// reads' order.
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
            exempt,
        }
    }

    pub(crate) fn reads(&self) -> &DatedReads {
        &self.reads
    }

    /// Whether the reads get their answers again, as `checker`, which dated
    /// them, confirms them: the exempt ones too `after_event`, a watch event
    /// having arrived since they were last confirmed. If so they are as good
    /// as made again, and are dated by when the confirmation began.
    pub(crate) fn confirm<D: Probe>(&mut self, checker: &ReadChecks<D>, after_event: bool) -> bool {
        self.reads.began.epoch_in(checker);
        let began = ReadsBegan::now(checker);
        let holds = self.confirmed.iter().all(|check| checker.holds(check))
            && (!after_event || self.exempt.iter().all(|check| checker.holds(check)));
        if holds {
            self.reads.began = began;
        }
        holds
    }

    /// The checks alone, for a holder that keeps their witnesses.
    pub(crate) fn into_checks(self) -> Vec<Check> {
        let mut checks = self.confirmed;
        checks.extend(self.exempt);
        checks
    }
}

#[cfg(test)]
mod tests;
