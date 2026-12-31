//! The symbol sets a project's build may use, as far as its files read them
//! (#1254, `docs/symbol-sets-plan.md`, step 3).
//!
//! A project's evaluation can leave some `#if` names undecided: names the
//! build may add, such as `NET8_0_OR_GREATER`. [`symbol_sets`] takes every
//! undecided name that a line of the project's files spelt as an `#if` or
//! `#elif` mentions, in skipped regions, strings and comments too, and says
//! whether definition and hover try every way of giving them values.
//!
//! **What it promises.** The preprocessor reads a condition only at the start
//! of a line, so whatever symbols are defined, the names a parse looks up are
//! among the ones found. So the real build's symbols agree with one set on
//! every name that any parse reads, and every file parses the same under
//! both. Nothing rests on the scan being right: a set's fold refuses a file
//! that reads an undecided name, as every fold does.
//!
//! **The bound.** A project is tried where the files read, one for each file
//! and set, are at most four times its files or [`MOST_FILES_READ`],
//! whichever is more, and it mentions at most [`MOST_UNDECIDED_NAMES`] names.
//! That is decided from the evaluation and the texts alone, before any
//! file is parsed, so no cache, earlier request or order can change it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use borzoi_cst::directives::names_in_conditions;
use borzoi_sema::AssemblyEnv;

use super::ReferenceShortfall;
use crate::project_deferral::SymbolSetsVerdict;
use crate::vfs::Vfs;
use crate::workspace::{DecidedSymbols, SymbolSet};

/// The most undecided names a project's files may mention for it to be folded
/// under every set of values for them: 2⁵ = 32 sets.
pub(crate) const MOST_UNDECIDED_NAMES: usize = 5;

/// The most files read over all of a project's sets, where that is more than
/// four times its files.
pub(crate) const MOST_FILES_READ: usize = 1024;

/// The assembly env the first set's fold was given, which the request gives
/// every other set's: the env reads no symbols, so it is the same for all of
/// them, and references that took long to resolve (a restore) are resolved
/// once, even where a transient failure keeps the env from being cached (the
/// flag).
pub(crate) type RequestEnv = Option<(Arc<AssemblyEnv>, Option<ReferenceShortfall>, bool)>;

/// What reading the project whose Compile items are `files` under every
/// symbol set comes to.
pub(super) fn symbol_sets(
    files: &[PathBuf],
    decided: &DecidedSymbols,
    docs: &Vfs,
) -> Option<SymbolSetsVerdict> {
    // Only a project whose own defines are known has names a set can give a
    // value ([`SymbolSet::apply`]).
    if !matches!(decided, DecidedSymbols::AllButAdded { .. }) {
        return None;
    }
    let mut names = BTreeSet::new();
    for file in files {
        // A file that can't be read is refused by every set's fold.
        let text = docs.text_of(file)?;
        names.extend(
            names_in_conditions(&text)
                .into_iter()
                .filter(|name| !decided.names(name)),
        );
    }
    let names: Vec<String> = names.into_iter().collect();
    if names.len() > MOST_UNDECIDED_NAMES {
        return Some(SymbolSetsVerdict::TooMany { names });
    }
    let sets = 1 << names.len();
    if sets * files.len() > MOST_FILES_READ.max(4 * files.len()) {
        return Some(SymbolSetsVerdict::TooDear {
            names,
            files: files.len(),
        });
    }
    Some(SymbolSetsVerdict::Tried { names })
}

/// Every way of giving `names` values, each a [`SymbolSet`]: 2ⁿ of them, the
/// first giving every name `false`.
pub(super) fn every_set(names: &[String]) -> Vec<SymbolSet> {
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
