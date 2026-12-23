//! Panic-safe wrappers over the CST parser.
//!
//! The parser is hand-written recursive descent; on a (rare) malformed input
//! one of its internal invariant guards may fire. The diagnostic-publish path
//! ([`crate::diagnostics`]) has wrapped the parser call in [`catch_unwind`]
//! since it was first wired up; every other LSP-side caller (request handlers,
//! the per-project fold) needs the same guard or a parser panic on a stray
//! buffer will unwind through the request loop and terminate the server.
//!
//! This module centralises the policy so the wrapper is one named place rather
//! than a copy/paste at every call site.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};

/// [`borzoi_cst::parser::parse_with_options`] under `file_kind`'s grammar,
/// wrapped in [`catch_unwind`]. Returns `None` if the parser panicked so callers
/// can degrade to a no-result answer — never an LSP error envelope, never a
/// server crash. `lang` drives the language-version feature gate (e.g. `#elif`);
/// resolve it with [`crate::workspace::Workspace::lang_version_for`].
///
/// A source is parsed through [`crate::parses::ParseMemo`], so a call of this
/// says why it is not (the crate's `clippy.toml`).
pub fn parse_kind_with_symbols(
    text: &str,
    symbols: &HashSet<String>,
    lang: LanguageVersion,
    file_kind: FileKind,
) -> Option<Parse> {
    let opts = ParseOptions {
        file_kind,
        symbols,
        lang,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the panic guard every parse of the server goes through"
    )]
    let parsed = catch_unwind(AssertUnwindSafe(|| parse_with_options(text, opts)));
    match parsed {
        Ok(parsed) => Some(parsed),
        Err(_) => {
            crate::log_warn!("parser panicked; returning no result for this buffer");
            None
        }
    }
}
