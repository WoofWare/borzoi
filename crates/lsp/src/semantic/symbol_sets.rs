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

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::directives::names_in_conditions;
use borzoi_sema::AssemblyEnv;

use super::ReferenceShortfall;
use crate::inbox::{Superseded, Watch};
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
/// symbol set comes to, stopping at a checkpoint before each file once
/// `watch` sees a notification. A file's names are scanned once for each text
/// it has (`scanned`).
///
/// `version_doubted` says the language version the project's files are
/// parsed at may not be the build's: a set's fold then refuses a file whose
/// tree differs at another version the build may use, as the project's own
/// fold does, which the verdict records for the message to say.
pub(super) fn symbol_sets(
    files: &[PathBuf],
    decided: &DecidedSymbols,
    docs: &Vfs,
    scanned: &mut ScannedNames,
    watch: &Watch,
    version_doubted: bool,
) -> Result<Option<SymbolSetsVerdict>, Superseded> {
    // Only a project whose own defines are known has names a set can give a
    // value ([`SymbolSet::apply`]).
    if !matches!(decided, DecidedSymbols::AllButAdded { .. }) {
        return Ok(None);
    }
    let mut names = BTreeSet::new();
    for file in files {
        watch.check()?;
        // A file that can't be read is refused by every set's fold.
        let Some(text) = docs.text_of(file) else {
            return Ok(None);
        };
        names.extend(
            scanned
                .names(file, &text)
                .iter()
                .filter(|name| !decided.names(name))
                .cloned(),
        );
    }
    let names: Vec<String> = names.into_iter().collect();
    if names.len() > MOST_UNDECIDED_NAMES {
        return Ok(Some(SymbolSetsVerdict::TooMany { names }));
    }
    let sets = 1 << names.len();
    if sets * files.len() > MOST_FILES_READ.max(4 * files.len()) {
        return Ok(Some(SymbolSetsVerdict::TooDear {
            names,
            files: files.len(),
        }));
    }
    Ok(Some(SymbolSetsVerdict::Tried {
        names,
        version_doubted,
    }))
}

/// The names each file's `#if` and `#elif` lines mention
/// ([`names_in_conditions`]), beside the text they were scanned from: one
/// entry for each file, replaced when its text changes, so that an unchanged
/// file is scanned once however many requests read it.
#[derive(Debug, Default)]
pub(super) struct ScannedNames {
    files: HashMap<PathBuf, (Arc<str>, Arc<BTreeSet<String>>)>,
    /// How many texts have been scanned, for the tests.
    scanned: u64,
}

impl ScannedNames {
    /// The names `text`, the text of `path` the [`Vfs`] hands out now,
    /// mentions: those scanned before while the file had this text, compared
    /// by allocation first.
    fn names(&mut self, path: &Path, text: &Arc<str>) -> Arc<BTreeSet<String>> {
        if let Some((held, names)) = self.files.get(path)
            && (Arc::ptr_eq(held, text) || **held == **text)
        {
            return Arc::clone(names);
        }
        self.scanned += 1;
        let names = Arc::new(names_in_conditions(text));
        self.files
            .insert(path.to_path_buf(), (Arc::clone(text), Arc::clone(&names)));
        names
    }

    /// How many texts have been scanned.
    #[cfg(test)]
    pub(super) fn scanned(&self) -> u64 {
        self.scanned
    }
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
