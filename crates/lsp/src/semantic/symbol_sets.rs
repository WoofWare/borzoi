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
//! Where the request has parsed more than four times the project's files
//! (and a few more), it stops ([`SymbolSets::TooDear`]), and where they would be
//! more than 32 it stops too ([`SymbolSets::TooMany`]).
//!
//! Where the names can't be closed, the search refuses with the refusal it
//! met, as the fold of the project under its evaluation's own symbols does:
//! a file that can't be read or whose parse recorded nothing, an evaluation
//! that doesn't give a trusted Compile order, a project whose own defines are
//! unknown (a target outside the SDK may change them, and so take a name
//! away), and every other refusal of the fold.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "no request is answered over symbol sets yet")
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use borzoi_sema::AssemblyEnv;

use super::{FoldKey, ParseInputs, ProjectId, ReferenceShortfall, SemanticState};
use crate::inbox::{Superseded, Watch};
use crate::project_deferral::{FoldRefusal, SymbolSetsVerdict};
use crate::vfs::Vfs;
use crate::workspace::{DecidedSymbols, SymbolSet, Workspace};

/// The most undecided names a project's files may read for it to be folded
/// under every set of values for them: 2⁵ = 32 sets. Every project the #1254
/// prototype measured read at most 5.
pub(crate) const MOST_UNDECIDED_NAMES: usize = 5;

/// How much work of each kind, past four times the project's files, one
/// request may do over its symbol sets ([`Effort`]): each set parses again,
/// and resolves again, every file that reads a name it gives another value,
/// and every file after one whose declarations it changes. A project of 200
/// files that all read 5 names would take 32 times its own fold (108 s and
/// 780 MB on the measurements of #1254); one whose single file reads them
/// takes 231 parses and 1.4 s more than its own fold.
pub(crate) const SPARE_WORK: usize = 32;

/// The work one request has done over a project's symbol sets, counted as it
/// is done: what a cache answered is not counted. The request makes one and
/// hands it to the search and to every fold it asks for, which stop once a
/// kind is past four times the project's files and [`SPARE_WORK`].
#[derive(Debug, Default)]
pub(crate) struct Effort {
    /// The most of each kind, once the search knows how many files there are.
    most: Option<usize>,
    /// Files parsed afresh.
    pub(crate) parses: usize,
    /// Files resolved afresh, by the folds of the sets.
    pub(crate) resolutions: usize,
    /// Files inferred afresh, by the folds of the sets.
    pub(crate) inferences: usize,
    /// The assembly env the first set's fold was given, which every other
    /// set's is given too: the env reads no symbols, so it is the same for
    /// all of them, and a reference that took long to resolve (a restore)
    /// is resolved once.
    pub(crate) env: Option<(Arc<AssemblyEnv>, Option<ReferenceShortfall>)>,
    /// Whether the env was one a transient failure left incomplete, which is
    /// not cached: the request then folds no more sets, as a request over
    /// one fold answers nothing past such an env either.
    pub(crate) transient: bool,
}

impl Effort {
    /// What the request had done when it stopped, over `names`.
    pub(crate) fn too_dear<'a>(
        &self,
        names: impl IntoIterator<Item = &'a String>,
    ) -> SymbolSetsVerdict {
        SymbolSetsVerdict::TooDear {
            names: names.into_iter().cloned().collect(),
            parses: self.parses,
            resolutions: self.resolutions,
            inferences: self.inferences,
        }
    }

    /// Whether some kind of work is past the most.
    pub(crate) fn spent(&self) -> bool {
        self.most.is_some_and(|most| {
            self.parses > most || self.resolutions > most || self.inferences > most
        })
    }
}

/// The most folds a project keeps under symbol sets other than the served
/// one: as many as one search can find, 2 to the power of
/// [`MOST_UNDECIDED_NAMES`].
pub(crate) const MOST_SETS: usize = 1 << MOST_UNDECIDED_NAMES;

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
    /// The request parsed more than four times the project's files, and
    /// [`SPARE_WORK`] more ([`Effort`]): this many, with these names found.
    TooDear {
        names: BTreeSet<String>,
        parses: usize,
    },
    /// The names can't be closed, for this reason.
    Refused(FoldRefusal),
}

impl SemanticState {
    /// The undecided names that `project`'s files read, and every set of
    /// values for them, found by parsing the project under each set (the
    /// module's docs).
    ///
    /// The search starts from the names the last one found, which leaves the
    /// project's folds under those names' sets the ones most recently used,
    /// and so the ones its bound keeps ([`MOST_SETS`]). Where a name it starts
    /// from is no longer read under any set, it starts again from none, so
    /// that the sets halve when an edit removes the last read of a name.
    pub(crate) fn symbol_sets(
        &mut self,
        project: &Path,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
        effort: &mut Effort,
    ) -> Result<SymbolSets, Superseded> {
        let id = ProjectId::new(project);
        let served = workspace.file_symbols_for_project(project);
        let start: BTreeSet<String> = self
            .names_found
            .remove(&id)
            .unwrap_or_default()
            .into_iter()
            .filter(|name| !served.decided.names(name))
            .collect();
        let restart = !start.is_empty();
        let (read, mut outcome) = self.search(project, start, workspace, docs, watch, effort)?;
        if let SymbolSets::Found { names, .. } = &outcome
            && restart
            && !names.is_subset(&read)
        {
            outcome = self
                .search(project, BTreeSet::new(), workspace, docs, watch, effort)?
                .1;
        }
        if let SymbolSets::Found { names, .. } = &outcome {
            self.names_found.insert(id, names.clone());
        }
        let verdict = match &outcome {
            SymbolSets::Found { names, sets } if !names.is_empty() => {
                Some(SymbolSetsVerdict::Answered { sets: sets.len() })
            }
            SymbolSets::TooMany { names } => Some(SymbolSetsVerdict::TooMany {
                names: names.iter().cloned().collect(),
            }),
            SymbolSets::TooDear { names, .. } => Some(effort.too_dear(names)),
            SymbolSets::Found { .. } | SymbolSets::Refused(_) => None,
        };
        self.record_symbol_sets_verdict(project, verdict);
        Ok(outcome)
    }

    /// Record what reading `project` under every symbol set came to on the
    /// refusal of its fold under its evaluation's own symbols, so that the
    /// message that explains the refusal says it ([`SymbolSetsVerdict`]).
    pub(crate) fn record_symbol_sets_verdict(
        &mut self,
        project: &Path,
        verdict: Option<SymbolSetsVerdict>,
    ) {
        if let Some((FoldRefusal::UndecidedSymbols { sets, .. }, _)) = self
            .observed_fold_refusals
            .get_mut(&FoldKey::new(project, &SymbolSet::served()))
        {
            *sets = verdict;
        }
    }

    /// The closure, from the names `start`, with the names that any set's
    /// parses read.
    fn search(
        &mut self,
        project: &Path,
        start: BTreeSet<String>,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
        effort: &mut Effort,
    ) -> Result<(BTreeSet<String>, SymbolSets), Superseded> {
        // Only a project whose own defines are known has names a set can give
        // a value ([`SymbolSet::apply`]); any other is folded under its
        // evaluation's own symbols alone.
        let can_vary = matches!(
            workspace.file_symbols_for_project(project).decided,
            DecidedSymbols::AllButAdded { .. }
        );
        let files = match ParseInputs::of(project, &SymbolSet::served(), workspace) {
            Ok(inputs) => inputs.items.len(),
            Err(refusal) => return Ok((BTreeSet::new(), SymbolSets::Refused(refusal))),
        };
        effort.most.get_or_insert(4 * files + SPARE_WORK);
        // The names any set's parses read.
        let mut read: BTreeSet<String> = BTreeSet::new();
        let mut names = start;
        let outcome = 'closure: loop {
            let sets = every_set(&names);
            for set in &sets {
                let parsed = self.parses.parsed();
                let parses = self.parses_in(project, set, workspace, docs, watch)?;
                let parses = parses.cloned();
                effort.parses += usize::try_from(self.parses.parsed() - parsed)
                    .expect("a count of parses fits in memory");
                if effort.spent() {
                    break 'closure SymbolSets::TooDear {
                        names,
                        parses: effort.parses,
                    };
                }
                if let Some(parses) = parses {
                    read.extend(
                        parses
                            .sources()
                            .iter()
                            .filter_map(|source| source.parse())
                            .flat_map(|parse| parse.preprocessor.queried_symbols.iter().cloned()),
                    );
                    continue;
                }
                let refusal = self
                    .observed_fold_refusals
                    .get(&FoldKey::new(project, set))
                    .map(|(refusal, _)| refusal.clone())
                    .expect("a fold that gives no parses records its refusal");
                let FoldRefusal::UndecidedSymbols { names: read, .. } = &refusal else {
                    break 'closure SymbolSets::Refused(refusal);
                };
                if !can_vary {
                    break 'closure SymbolSets::Refused(refusal);
                }
                // With no new name, the parse recorded nothing it read.
                let before = names.len();
                names.extend(read.iter().cloned());
                if names.len() == before {
                    break 'closure SymbolSets::Refused(refusal);
                }
                if names.len() > MOST_UNDECIDED_NAMES {
                    break 'closure SymbolSets::TooMany { names };
                }
                continue 'closure;
            }
            break SymbolSets::Found { names, sets };
        };
        Ok((read, outcome))
    }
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
