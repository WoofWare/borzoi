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

use crate::inbox::{Superseded, Watch};
use crate::project_deferral::SymbolSetsVerdict;
use crate::vfs::Vfs;
use crate::workspace::{DecidedSymbols, SymbolSet};
use borzoi_cst::directives::names_in_conditions;

/// The most undecided names a project's files may mention for it to be folded
/// under every set of values for them: 2⁵ = 32 sets.
pub(crate) const MOST_UNDECIDED_NAMES: usize = 5;

/// The most files read over all of a project's sets, where that is more than
/// four times its files.
pub(crate) const MOST_FILES_READ: usize = 1024;

/// The most bytes the undecided names may come to together: each set's
/// parses hold them for every file. No real project's names come near it.
pub(crate) const MOST_NAME_BYTES: usize = 1024;

/// What reading the project whose Compile items are `files` under every
/// symbol set comes to, stopping at a checkpoint before each file once
/// `watch` sees a notification. A file's names are scanned once for each text
/// it has (`scanned`).
///
/// No set is tried where the evaluation doesn't trust the project's
/// `LangVersion` (`version_doubted`): each set's fold would parse every file
/// whose tree may depend on the version once more at each other version the
/// build may use, so a project of 32 sets would parse such a file 64 times
/// more. Requests there fall back as for any refused project. The evaluation
/// says so before any file is parsed.
pub(super) fn symbol_sets(
    files: &[PathBuf],
    decided: &DecidedSymbols,
    version_doubted: bool,
    docs: &Vfs,
    scanned: &mut ScannedNames,
    watch: &Watch,
) -> Result<Option<SymbolSetsVerdict>, Superseded> {
    // Only a project whose own defines are known has names a set can give a
    // value ([`SymbolSet::apply`]).
    if !matches!(decided, DecidedSymbols::AllButAdded { .. }) || version_doubted {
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
    // Past it no set is tried, nor named in the message.
    if names.iter().map(String::len).sum::<usize>() > MOST_NAME_BYTES {
        return Ok(None);
    }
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
    Ok(Some(SymbolSetsVerdict::Tried { names }))
}

/// The words without which the preprocessor sees no conditional directive.
const DIRECTIVE_WORDS: [&str; 4] = ["#if", "#elif", "#else", "#endif"];

/// Whether `byte` of `text` is on a line that holds `#if`, `#elif`, `#else`
/// or `#endif` anywhere, in a comment or a string too, whatever stands before
/// or after it. A conditional directive, well-formed or broken, can only be on
/// such a line, so no rule of the preprocessor's is copied here: the test is
/// wider than any of them. It costs an answer on a line like
/// `let s = "#if"`.
pub(crate) fn on_a_directive_line(text: &str, byte: usize) -> bool {
    let byte = byte.min(text.len());
    // Inside a character no cursor stands; refusing there is the safe side.
    if !text.is_char_boundary(byte) {
        return true;
    }
    let is_end = |c: char| c == '\n' || c == '\r';
    let start = text[..byte].rfind(is_end).map_or(0, |i| i + 1);
    let end = text[byte..].find(is_end).map_or(text.len(), |i| byte + i);
    let line = &text[start..end];
    DIRECTIVE_WORDS.iter().any(|word| line.contains(word))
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

#[cfg(test)]
mod directive_lines;
