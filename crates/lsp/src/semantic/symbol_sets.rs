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
//! Where the sets found so far hold more than four parses per file (and a
//! few more), it stops ([`SymbolSets::TooDear`]), and where they would be
//! more than 32 it stops too ([`SymbolSets::TooMany`]).
//!
//! Where the names can't be closed, the search refuses with the refusal it
//! met, as the fold of the project under its evaluation's own symbols does:
//! a file that can't be read or whose parse recorded nothing, an evaluation
//! that doesn't give a trusted Compile order, a project whose own defines are
//! unknown (a target outside the SDK may change them, and so take a name
//! away), and every other refusal of the fold.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use super::{FoldKey, ParseInputs, ProjectId, SemanticState};
use crate::inbox::{Superseded, Watch};
use crate::project_deferral::{FoldRefusal, SymbolSetsVerdict};
use crate::vfs::Vfs;
use crate::workspace::{DecidedSymbols, SymbolSet, Workspace};

/// The most undecided names a project's files may read for it to be folded
/// under every set of values for them: 2⁵ = 32 sets. Every project the #1254
/// prototype measured read at most 5.
pub(crate) const MOST_UNDECIDED_NAMES: usize = 5;

/// How many parses, past four per file, the sets of a project may hold
/// before it is too dear to fold under every one: each set parses again,
/// and resolves again, every file that reads a name it gives another value,
/// and every file after one whose declarations it changes. A project of 200
/// files that all read 5 names would take 32 times its own fold (108 s and
/// 780 MB on the measurements of #1254); one whose single file reads them
/// takes 231 parses and 1.4 s more than its own fold.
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
    /// The sets found so far held more than four parses per file, and
    /// [`SPARE_PARSES`] more: this many, with these names found.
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
    /// The sets of the search's last round keep their parses and folds, under
    /// their [`FoldKey`]s, so that the next search finds them cached; every
    /// other set's are dropped, with the parses only they used, so a session
    /// that types one `#if` name after another holds only the last one's.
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
        let mut round = Vec::new();
        let found = self.search(project, workspace, docs, watch, &mut round)?;
        self.drop_sets_but(project, &round, workspace);
        let verdict = match &found {
            SymbolSets::Found { names, sets } if !names.is_empty() => {
                Some(SymbolSetsVerdict::Answered { sets: sets.len() })
            }
            SymbolSets::TooMany { names } => Some(SymbolSetsVerdict::TooMany {
                names: names.iter().cloned().collect(),
            }),
            SymbolSets::TooDear { names, parses } => Some(SymbolSetsVerdict::TooDear {
                names: names.iter().cloned().collect(),
                parses: *parses,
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

    /// [`Self::symbol_sets`], leaving the sets of its last round in `round`.
    fn search(
        &mut self,
        project: &Path,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
        round: &mut Vec<SymbolSet>,
    ) -> Result<SymbolSets, Superseded> {
        // Only a project whose own defines are known has names a set can give
        // a value ([`SymbolSet::apply`]); any other is folded under its
        // evaluation's own symbols alone.
        let can_vary = matches!(
            workspace.file_symbols_for_project(project).decided,
            DecidedSymbols::AllButAdded { .. }
        );
        let files = match ParseInputs::of(project, &SymbolSet::served(), workspace) {
            Ok(inputs) => inputs.items.len(),
            Err(refusal) => return Ok(SymbolSets::Refused(refusal)),
        };
        let most = 4 * files + SPARE_PARSES;
        // The parses the sets found so far hold, counted whether the memo
        // made them now or held them already: two sets share a file's parse
        // exactly where they agree on every name it read
        // (`SourceParse::parses_alike`), so a file and the values of the
        // names it read is one parse.
        let mut held: HashSet<(PathBuf, BTreeMap<String, bool>)> = HashSet::new();
        let mut names = BTreeSet::new();
        'closure: loop {
            *round = every_set(&names);
            for set in round.clone() {
                if let Some(parses) = self.parses_in(project, &set, workspace, docs, watch)? {
                    for (path, source) in parses.paths().iter().zip(parses.sources()) {
                        let read = source
                            .parse()
                            .map(|parse| &parse.preprocessor.queried_symbols)
                            .into_iter()
                            .flatten()
                            .map(|name| (name.clone(), source.symbols().contains(name)))
                            .collect();
                        held.insert((path.clone(), read));
                    }
                    if held.len() > most {
                        return Ok(SymbolSets::TooDear {
                            names,
                            parses: held.len(),
                        });
                    }
                    continue;
                }
                let refusal = self
                    .observed_fold_refusals
                    .get(&FoldKey::new(project, &set))
                    .map(|(refusal, _)| refusal.clone())
                    .expect("a fold that gives no parses records its refusal");
                let FoldRefusal::UndecidedSymbols { names: read, .. } = &refusal else {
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
                continue 'closure;
            }
            return Ok(SymbolSets::Found {
                names,
                sets: round.clone(),
            });
        }
    }

    /// Drop every fold of `project` under a set other than the served one and
    /// those in `keep`, and each parse they held that no kept fold of the
    /// project, nor its served symbols, parses under.
    fn drop_sets_but(&mut self, project: &Path, keep: &[SymbolSet], workspace: &mut Workspace) {
        let id = ProjectId::new(project);
        let dropped = |key: &FoldKey| {
            key.project == id && key.symbols != SymbolSet::served() && !keep.contains(&key.symbols)
        };
        // The symbols each dropped fold parsed its files under, and which.
        let mut unread: Vec<(Vec<PathBuf>, HashSet<String>)> = Vec::new();
        let mut kept = vec![workspace.file_symbols_for_project(project).symbols];
        for (key, cached) in &self.project_parses {
            if key.project != id {
                continue;
            }
            let symbols = &cached.inputs.symbols.symbols;
            if dropped(key) {
                unread.push((cached.parses.paths().to_vec(), symbols.clone()));
            } else {
                kept.push(symbols.clone());
            }
        }
        self.project_parses.retain(|key, _| !dropped(key));
        self.resolved_projects.retain(|key, _| !dropped(key));
        self.inferred_projects.retain(|key, _| !dropped(key));
        self.prev_resolved.retain(|key, _| !dropped(key));
        self.observed_fold_refusals.retain(|key, _| !dropped(key));
        self.superseded.retain(|key, _| !dropped(key));
        for (paths, symbols) in unread {
            if kept.contains(&symbols) {
                continue;
            }
            for path in paths {
                if let Some(variants) = self.file_parses.get_mut(&path) {
                    variants.retain(|variant| *variant.parse.symbols() != symbols);
                }
                self.parses.forget(&path, &symbols);
            }
        }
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
