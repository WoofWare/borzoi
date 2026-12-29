//! Check that caching filesystem answers and parsed imports leaves the
//! evaluation unchanged. Use [`super::Observer::asking_every_time`] to get
//! a reference result without caching.

use super::{Observation, ReadCounts, ReadSet};
use crate::ParsedProject;

/// Compare the two evaluations and return `reused`.
///
/// # Panics
///
/// Panics if the results differ apart from the operation counts, if the
/// cached evaluation didn't perform one operation per distinct filesystem
/// read, or if it performed more operations of any kind than the reference.
pub fn same_as_reference(reference: ParsedProject, reused: ParsedProject) -> ParsedProject {
    assert!(
        reused
            == ParsedProject {
                read_counts: reused.read_counts,
                ..reference.clone()
            },
        "reusing parses and answers changed the evaluation:\nreference: {reference:#?}\nreused: {reused:#?}"
    );
    let once = one_query_per_read(&reused.read_set);
    assert_eq!(
        reused.read_counts, once,
        "the evaluation asked some query more than once"
    );
    let asked = reference.read_counts;
    assert!(
        once.opens <= asked.opens
            && once.stats <= asked.stats
            && once.listings <= asked.listings
            && once.canonicalizations <= asked.canonicalizations,
        "the reference asked fewer queries ({asked:?}) than its distinct reads ({once:?})"
    );
    reused
}

/// Count the filesystem operations needed to perform each read once.
/// An SDK lookup through hostfxr contributes no filesystem operation.
pub fn one_query_per_read(reads: &ReadSet) -> ReadCounts {
    let mut counts = ReadCounts::default();
    for read in reads.reads() {
        match read.observation {
            Observation::Text(_) | Observation::Prefix { .. } | Observation::Stamp(_) => {
                counts.opens += 1;
            }
            Observation::Kind(_) | Observation::LinkKind(_) | Observation::Identity(_) => {
                counts.stats += 1;
            }
            Observation::ModifiedAt(_) | Observation::ModifiedAfter { .. } => counts.stats += 1,
            Observation::Listing(_) => counts.listings += 1,
            Observation::Canonical(_) => counts.canonicalizations += 1,
            Observation::Hostfxr { .. } => {}
        }
    }
    counts
}
