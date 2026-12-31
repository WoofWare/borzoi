//! Share F# parses across requests. [`ParseMemo`] keeps the text and parse settings
//! together. A file can need a fresh parse even when the editor hasn't changed it,
//! for example when a project starts defining a symbol used by `#if`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use borzoi_cst::directives::{Preprocessed, preprocess_at};
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse};
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::SyntaxRecovery;

use crate::handlers::OutlineEntry;
use crate::paths::{PathKey, lexically_normalize, path_dedup_key};

/// A source file's text and parse settings, together with the result of parsing it.
#[derive(Debug)]
pub struct SourceParse {
    text: Arc<str>,
    file_kind: FileKind,
    symbols: HashSet<String>,
    lang: LanguageVersion,
    /// The parse, or `None` if the parser panicked
    /// ([`crate::cst_panic_safe`]).
    parse: Option<Parse>,
    /// The outline of the parse under each recovery reading it was asked
    /// for ([`Self::outline`]), each computed once.
    outlines: Mutex<Vec<(SyntaxRecovery, Arc<[OutlineEntry]>)>>,
}

impl SourceParse {
    /// Parse `text` from scratch under `file_kind`, `symbols` and `lang`,
    /// panic-safely. What [`ParseMemo::parse`] remembers and must equal.
    pub fn new(
        text: Arc<str>,
        file_kind: FileKind,
        symbols: &HashSet<String>,
        lang: LanguageVersion,
    ) -> SourceParse {
        #[expect(clippy::disallowed_methods, reason = "the parse a memo entry holds")]
        let parse = crate::cst_panic_safe::parse_kind_with_symbols(&text, symbols, lang, file_kind);
        SourceParse {
            text,
            file_kind,
            symbols: symbols.clone(),
            lang,
            parse,
            outlines: Mutex::default(),
        }
    }

    /// The text that was parsed.
    pub fn text(&self) -> &Arc<str> {
        &self.text
    }

    /// The grammar it was parsed under.
    pub fn file_kind(&self) -> FileKind {
        self.file_kind
    }

    /// The `#if` symbols it was parsed under.
    pub fn symbols(&self) -> &HashSet<String> {
        &self.symbols
    }

    /// The language version it was parsed under.
    pub fn lang(&self) -> LanguageVersion {
        self.lang
    }

    /// The parse, or `None` if the parser panicked on this text.
    pub fn parse(&self) -> Option<&Parse> {
        self.parse.as_ref()
    }

    /// What the preprocessor reported for the text under the symbols and the
    /// language version: the parse's own record of its lex, or, if the parser
    /// panicked, a lex made now at the same version, which reports the same
    /// (lexing below F# 8 differs). Parser panics are not expected
    /// (`parser_panic_sweep`), so that lex is not remembered.
    pub fn preprocessed(&self) -> Cow<'_, Preprocessed> {
        match &self.parse {
            Some(parse) => Cow::Borrowed(&parse.preprocessor),
            None => Cow::Owned(preprocess_at(&self.text, &self.symbols, self.lang)),
        }
    }

    /// The outline of this implementation file under `recovery`
    /// ([`crate::handlers::file_export_symbols`]), computed on the first
    /// request for that reading and kept with the parse, which it is a pure
    /// function of. `None` where there is no implementation tree: the parser
    /// panicked, or this is a signature.
    pub fn outline(&self, recovery: &SyntaxRecovery) -> Option<Arc<[OutlineEntry]>> {
        let file = ImplFile::cast(self.parse()?.root.clone())?;
        // A panic while computing leaves nothing pushed, so a poisoned list
        // is still whole.
        let mut outlines = self.outlines.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, outline)) = outlines.iter().find(|(read, _)| read == recovery) {
            return Some(Arc::clone(outline));
        }
        let outline: Arc<[OutlineEntry]> =
            crate::handlers::file_export_symbols(&self.text, &file, recovery).into();
        outlines.push((recovery.clone(), Arc::clone(&outline)));
        Some(outline)
    }

    /// Whether parsing `text` under `symbols` would give this parse: the same
    /// text, grammar and language version, and `symbols` agrees with the set
    /// this was parsed under on every name that the parse looked up. (The
    /// preprocessor reads nothing else of the symbols, so the two parses only
    /// part where it looks up a name on which the sets differ.) A parse that
    /// panicked recorded no names, so it needs the same set.
    fn parses_alike(
        &self,
        text: &Arc<str>,
        file_kind: FileKind,
        symbols: &HashSet<String>,
        lang: LanguageVersion,
    ) -> bool {
        self.file_kind == file_kind
            && self.lang == lang
            && (Arc::ptr_eq(&self.text, text) || *self.text == **text)
            && (self.symbols == *symbols
                || self.parse.as_ref().is_some_and(|parse| {
                    parse
                        .preprocessor
                        .queried_symbols
                        .iter()
                        .all(|name| self.symbols.contains(name) == symbols.contains(name))
                }))
    }

    /// This parse, as the parse of the same text under `symbols`, which
    /// [`Self::parses_alike`] says gives it.
    fn under(&self, symbols: &HashSet<String>) -> SourceParse {
        SourceParse {
            text: Arc::clone(&self.text),
            file_kind: self.file_kind,
            symbols: symbols.clone(),
            lang: self.lang,
            parse: self.parse.clone(),
            outlines: Mutex::default(),
        }
    }

    /// Whether this is the parse of `text` under the other inputs: the text
    /// by pointer, else by bytes.
    fn answers(
        &self,
        text: &Arc<str>,
        file_kind: FileKind,
        symbols: &HashSet<String>,
        lang: LanguageVersion,
    ) -> bool {
        self.has_inputs(file_kind, symbols, lang)
            && (Arc::ptr_eq(&self.text, text) || *self.text == **text)
    }

    /// Whether this was parsed under these inputs besides the text.
    fn has_inputs(
        &self,
        file_kind: FileKind,
        symbols: &HashSet<String>,
        lang: LanguageVersion,
    ) -> bool {
        self.file_kind == file_kind && self.lang == lang && self.symbols == *symbols
    }
}

/// Number of parses reused or computed in a generation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParseCounts {
    /// Sources parsed: lookups the memo did not hold.
    pub parsed: u64,
    /// Lookups answered with a parse the memo held.
    pub reused: u64,
}

/// The most parses a cache holds of one file, across the inputs it is
/// parsed under: one more than the most symbol sets a project is read under
/// (32: `semantic::symbol_sets`), for the symbols its build is served under.
/// Past it, the parse used longest ago goes, which costs only a parse.
///
/// So it bounds the parses the symbol sets of one project add to a file. It
/// is not a bound on the file's parses alive: each project's own fold keeps
/// the parse it read, evicted or not, so a file several projects link under
/// different defines has one of those for each project besides.
pub const MOST_VARIANTS: usize = 33;

/// Remove from `held` the entries used longest ago, by `last_use`, until
/// there are no more than [`MOST_VARIANTS`].
pub fn evict_oldest<T>(held: &mut Vec<T>, last_use: impl Fn(&T) -> u64) {
    while held.len() > MOST_VARIANTS {
        let oldest = held
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| last_use(entry))
            .map(|(i, _)| i)
            .expect("a list past its bound is not empty");
        held.remove(oldest);
    }
}

/// The most recent parse of each file for each combination of parse settings,
/// up to [`MOST_VARIANTS`] of them.
#[derive(Debug, Default)]
pub struct ParseMemo {
    /// Per file, by [`path_dedup_key`] of its lexically normalised path, the
    /// latest parse under each set of inputs, with when it was last used:
    /// normally one, one more for each other project setting a file linked
    /// into two projects is read under, and one for each symbol set its
    /// project is read under. A parse of a new text replaces the one under
    /// the same inputs, so editing a file does not grow its list.
    files: HashMap<PathKey, Vec<(u64, Arc<SourceParse>)>>,
    /// What stamps a use, counted up by each.
    uses: u64,
    counts: ParseCounts,
}

impl ParseMemo {
    /// The parse of `text` under `file_kind`, `symbols` and `lang`: the one
    /// remembered for `path` under exactly those inputs; else one remembered
    /// under other symbols that agree with `symbols` on every name it looked
    /// up (`SourceParse::parses_alike`), given `symbols`; else a fresh one.
    /// Either of the last two is remembered in place of the one under the
    /// same inputs. With no `path` (a buffer that names no file) the parse is
    /// not remembered.
    pub fn parse(
        &mut self,
        path: Option<&Path>,
        text: &Arc<str>,
        file_kind: FileKind,
        symbols: &HashSet<String>,
        lang: LanguageVersion,
    ) -> Arc<SourceParse> {
        let Some(path) = path else {
            self.counts.parsed += 1;
            #[expect(
                clippy::disallowed_methods,
                reason = "the memo's own parse of a buffer that names no file"
            )]
            return Arc::new(SourceParse::new(Arc::clone(text), file_kind, symbols, lang));
        };
        self.uses += 1;
        let used = self.uses;
        let parses = self
            .files
            .entry(path_dedup_key(&lexically_normalize(path)))
            .or_default();
        if let Some((last, hit)) = parses
            .iter_mut()
            .find(|(_, parse)| parse.answers(text, file_kind, symbols, lang))
        {
            self.counts.reused += 1;
            *last = used;
            return Arc::clone(hit);
        }
        let fresh = match parses
            .iter()
            .map(|(_, parse)| parse)
            .find(|parse| parse.parses_alike(text, file_kind, symbols, lang))
        {
            Some(alike) => {
                self.counts.reused += 1;
                Arc::new(alike.under(symbols))
            }
            None => {
                self.counts.parsed += 1;
                #[expect(
                    clippy::disallowed_methods,
                    reason = "the memo's own parse, which it remembers"
                )]
                Arc::new(SourceParse::new(Arc::clone(text), file_kind, symbols, lang))
            }
        };
        match parses
            .iter_mut()
            .find(|(_, parse)| parse.has_inputs(file_kind, symbols, lang))
        {
            Some(slot) => *slot = (used, Arc::clone(&fresh)),
            None => {
                parses.push((used, Arc::clone(&fresh)));
                evict_oldest(parses, |(last, _)| *last);
            }
        }
        fresh
    }

    /// How many parses the memo holds of `path`, under any inputs.
    #[cfg(test)]
    pub(crate) fn held(&self, path: &Path) -> usize {
        self.files
            .get(&path_dedup_key(&lexically_normalize(path)))
            .map_or(0, Vec::len)
    }

    /// How many sources the memo has parsed since the generation began.
    pub fn parsed(&self) -> u64 {
        self.counts.parsed
    }

    /// Start counting a new generation.
    pub fn begin_generation(&mut self) {
        self.counts = ParseCounts::default();
    }

    /// What the memo did since the generation began, and start afresh.
    pub fn end_generation(&mut self) -> ParseCounts {
        std::mem::take(&mut self.counts)
    }
}

#[cfg(test)]
mod tests;
