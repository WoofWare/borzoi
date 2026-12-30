//! Record when a computation starts reading its inputs. Start the observer before the
//! first read so you can't miss a file watcher notification between the read and the
//! timestamp.
//!
//! ```
//! use borzoi::workspace::Workspace;
//! let workspace = Workspace::default();
//! let reads = workspace.reads_begin();
//! borzoi_msbuild::observed::exists(reads.observer(), "/a".as_ref());
//! workspace.cache_checks(&reads.finish().0);
//! ```
//!
//! An undated set of reads can't be paired with a timestamp taken later.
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
//! Nor can an observer absorb undated reads after the fact.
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
//! Use [`DatedReads::union`] to combine computations. This keeps the earlier start
//! time. To read files on several threads, create one observer per thread from the
//! same [`ReadsBegan`].
//!
//! # Caller responsibilities
//!
//! - Open a DLL after creating its observer.
//!   [`borzoi_msbuild::observed::opened_for_cache`] relies on metadata from that open.
//!   `PackageReader::open` does both in order.
//! - Give `CheckedReads::new` checks made at the original start time. It checks
//!   coverage only. `Evaluation::checks_and_exempt` supplies those checks for project
//!   evaluation.
//! - When calling `CheckedReads::confirm`, report any watcher notification since the
//!   last confirmation of inputs normally exempt from checking. `Workspace::validate`
//!   uses the events recorded by `Workspace::note_structural_event`.
//! - DLLs served from the assembly cache can predate the observer.
//!   `Workspace::contents_checks` treats those reads as preceding every notification.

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

/// The generation time and watcher state when a computation started reading.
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

/// Records reads together with when the computation began.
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

    /// Return the recorded reads, their start time and the number of observations.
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

/// The reads a computation made and when it started making them.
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

    /// Combine both sets of reads and keep the earlier start time.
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
    exempt: Vec<Check>,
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
            exempt,
        }
    }

    pub(crate) fn reads(&self) -> &DatedReads {
        &self.reads
    }

    /// Whether the checks hold, as `checker`, which dated the reads, confirms
    /// them: the exempt ones too `after_event`, which says that a watch event
    /// has arrived since they were last confirmed, and is the caller's to
    /// know. If they hold, the reads are as good as made again, and are dated
    /// by when the confirmation began.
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
