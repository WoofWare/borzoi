//! Keep the request loop running if the parser panics on a source file. Normally
//! callers use [`crate::parses::ParseMemo`], which also lets requests share parses.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};

/// Parse `text` using the given grammar, symbols and language version. If the parser
/// panics, return `None` so the handler can decline the request.
///
/// Use [`crate::workspace::Workspace::lang_version_for`] to get the language version.
/// Explain at the call site why the parse can't go through
/// [`crate::parses::ParseMemo`].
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
