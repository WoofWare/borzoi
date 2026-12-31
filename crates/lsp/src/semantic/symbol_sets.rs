//! The symbol sets a project's build may use, as far as its files read them
//! (#1254, `docs/symbol-sets-plan.md`, step 3).
//!
//! A project's evaluation can leave some `#if` names undecided: names the
//! build may add, such as `NET8_0_OR_GREATER`. Its files read some of them.
//! [`SemanticState::symbol_sets`] finds the undecided names that any of the
//! project's parses reads, closed under "parse the project under every set of
//! values for the names found so far, and add what those parses read", and
//! gives every set of values for them.
//!
//! What that promises: under each set, every file's parse reads only names
//! that the set or the evaluation decides. So the real build's symbols agree
//! with one set on every name any set's parse reads, and every file parses
//! the same under that set as under the real symbols: the first directive
//! where the two parses differed would read a name whose value differs, which
//! the closure would have found. The tests in `symbol_sets/tests.rs` hold it.
//!
//! Where the sets would take more than four parses per file (and a few
//! more), it stops ([`SymbolSets::TooDear`]), and where they would be more
//! than 32 it stops too ([`SymbolSets::TooMany`]).
//!
//! Where the names can't be closed, the search refuses with the refusal it
//! met, as the fold of the project under its evaluation's own symbols does:
//! a file that can't be read or whose parse recorded nothing, an evaluation
//! that doesn't give a trusted Compile order, a project whose own defines are
//! unknown (a target outside the SDK may change them, and so take a name
//! away), and every other refusal of the fold.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::{FoldKey, SemanticState};
use crate::inbox::{Superseded, Watch};
use crate::project_deferral::{FoldRefusal, SymbolSetsVerdict};
use crate::vfs::Vfs;
use crate::workspace::{DecidedSymbols, SymbolSet, Workspace};

/// The most undecided names a project's files may read for it to be folded
/// under every set of values for them: 2⁵ = 32 sets. Every project the #1254
/// prototype measured read at most 5.
pub(crate) const MOST_UNDECIDED_NAMES: usize = 5;

/// How many parses, past four per file, folding a project under every set
/// may take ([`parses_needed`]) before it is too dear to: each set
/// parses again, and resolves again, every file that reads a name it gives
/// another value, and every file after one whose declarations it changes. A
/// project of 200 files that all read 5 names would take 32 times its own
/// fold (108 s and 780 MB on the measurements of #1254); one whose single file
/// reads them takes 231 parses and 1.4 s more than its own fold.
const SPARE_PARSES: usize = 32;

/// What [`SemanticState::symbol_sets`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SymbolSets {
    /// The undecided names that the project's files read, and a set for each
    /// way of giving them values, in order. With no such names, the one set
    /// is [`SymbolSet::served`].
    Found {
        names: BTreeSet<String>,
        sets: Vec<SymbolSet>,
    },
    /// The files read more than [`MOST_UNDECIDED_NAMES`] undecided names: these, at least.
    TooMany { names: BTreeSet<String> },
    /// The sets would take more than four parses per file, and
    /// [`SPARE_PARSES`] more: so many, at least, over these names, which
    /// so many files read.
    TooDear {
        names: BTreeSet<String>,
        parses: usize,
        files: usize,
    },
    /// The names can't be closed, for this reason.
    Refused(FoldRefusal),
}

impl SemanticState {
    /// The undecided names that `project`'s files read, and every set of
    /// values for them, found by parsing the project under each set (the
    /// module's docs). Each set's parses stay cached, under its [`FoldKey`].
    ///
    /// What it finds is recorded on the refusal of the project's fold under
    /// its evaluation's own symbols, so that the message that explains the
    /// refusal says what the sets came to ([`SymbolSetsVerdict`]).
    pub(crate) fn symbol_sets(
        &mut self,
        project: &Path,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<SymbolSets, Superseded> {
        let found = self.find_symbol_sets(project, workspace, docs, watch)?;
        let verdict = match &found {
            SymbolSets::Found { names, sets } if !names.is_empty() => {
                Some(SymbolSetsVerdict::Answered { sets: sets.len() })
            }
            SymbolSets::TooMany { names } => Some(SymbolSetsVerdict::TooMany {
                names: names.iter().cloned().collect(),
            }),
            SymbolSets::TooDear { names, files, .. } => Some(SymbolSetsVerdict::TooDear {
                names: names.iter().cloned().collect(),
                files: *files,
            }),
            SymbolSets::Found { .. } | SymbolSets::Refused(_) => None,
        };
        if let Some((FoldRefusal::UndecidedSymbols { sets, .. }, _)) = self
            .observed_fold_refusals
            .get_mut(&FoldKey::new(project, &SymbolSet::served()))
        {
            *sets = verdict;
        }
        Ok(found)
    }

    /// [`Self::symbol_sets`], before it is recorded.
    fn find_symbol_sets(
        &mut self,
        project: &Path,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<SymbolSets, Superseded> {
        // Only a project whose own defines are known has names a set can give
        // a value ([`SymbolSet::apply`]); any other is folded under its
        // evaluation's own symbols alone.
        let can_vary = matches!(
            workspace.file_symbols_for_project(project).decided,
            DecidedSymbols::AllButAdded { .. }
        );
        let mut names = BTreeSet::new();
        // The names each file has read under some set, and how many files
        // there are, once a set's parses say.
        let mut reads: HashMap<PathBuf, BTreeSet<String>> = HashMap::new();
        let mut files = None;
        'closure: loop {
            let sets = every_set(&names);
            for set in &sets {
                if let Some(parses) = self.parses_in(project, set, workspace, docs, watch)? {
                    files = Some(parses.files().len());
                    for (path, source) in parses.paths().iter().zip(parses.sources()) {
                        let read = source
                            .parse()
                            .map(|parse| &parse.preprocessor.queried_symbols)
                            .into_iter()
                            .flatten();
                        reads.entry(path.clone()).or_default().extend(read.cloned());
                    }
                    if let Some(dear) = too_dear(&names, &reads, files) {
                        return Ok(dear);
                    }
                    continue;
                }
                let refusal = self
                    .observed_fold_refusals
                    .get(&FoldKey::new(project, set))
                    .map(|(refusal, _)| refusal.clone())
                    .expect("a fold that gives no parses records its refusal");
                let FoldRefusal::UndecidedSymbols {
                    file, names: read, ..
                } = &refusal
                else {
                    return Ok(SymbolSets::Refused(refusal));
                };
                if !can_vary {
                    return Ok(SymbolSets::Refused(refusal));
                }
                // With no new name, the parse recorded nothing it read.
                let before = names.len();
                names.extend(read.iter().cloned());
                if names.len() == before {
                    return Ok(SymbolSets::Refused(refusal));
                }
                if names.len() > MOST_UNDECIDED_NAMES {
                    return Ok(SymbolSets::TooMany { names });
                }
                reads
                    .entry(file.clone())
                    .or_default()
                    .extend(read.iter().cloned());
                if let Some(dear) = too_dear(&names, &reads, files) {
                    return Ok(dear);
                }
                continue 'closure;
            }
            return Ok(SymbolSets::Found { names, sets });
        }
    }
}

/// How many parses folding the project under every set of values for
/// `names` takes, as far as `reads` (the names each file has read, under
/// any set) shows: a file that reads `k` of them is parsed under `2ᵏ` sets,
/// and the rest of the `files` once.
fn parses_needed(
    names: &BTreeSet<String>,
    reads: &HashMap<PathBuf, BTreeSet<String>>,
    files: usize,
) -> usize {
    let reading: usize = reads
        .values()
        .map(|read| 1usize << read.intersection(names).count())
        .sum();
    reading + files.saturating_sub(reads.len())
}

/// [`SymbolSets::TooDear`], where [`parses_needed`] is past four per file
/// and [`SPARE_PARSES`]. What the files read only grows as the closure goes
/// on, so a project found too dear stays so. Before any set's parses say
/// how many files there are, nothing is.
fn too_dear(
    names: &BTreeSet<String>,
    reads: &HashMap<PathBuf, BTreeSet<String>>,
    files: Option<usize>,
) -> Option<SymbolSets> {
    let files = files?;
    let parses = parses_needed(names, reads, files);
    (parses > 4 * files + SPARE_PARSES).then(|| SymbolSets::TooDear {
        names: names.clone(),
        parses,
        files: reads
            .values()
            .filter(|read| read.intersection(names).next().is_some())
            .count(),
    })
}

/// Every way of giving `names` values, each a [`SymbolSet`]: 2ⁿ of them, the
/// first giving every name `false`.
fn every_set(names: &BTreeSet<String>) -> Vec<SymbolSet> {
    (0..1u64 << names.len())
        .map(|bits| {
            SymbolSet::new(
                names
                    .iter()
                    .enumerate()
                    .map(|(i, name)| (name.clone(), bits & (1 << i) != 0))
                    .collect::<BTreeMap<_, _>>(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
