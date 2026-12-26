//! [`filter_collect_swallowed`] on hand-written sources. The property over the
//! lex-filter fixtures and the corpus is `tests/all/common/swallowed.rs`.

use std::collections::HashSet;

use super::*;
use crate::tokens::lex_full_trivia_at;

/// Each swallowed token as its kind, its text, and the filtered tokens either
/// side of where it was dropped (`None` at an end of the stream).
fn swallowed_in(source: &str) -> Vec<(SwallowedKind, String, Option<String>, Option<String>)> {
    let lang = LanguageVersion::DEFAULT;
    let raw = lex_full_trivia_at(source, &HashSet::new(), lang).tokens;
    let (run, swallowed) = filter_collect_swallowed(&raw, lang);
    let describe = |i: usize| format!("{:?} {:?}", run.tokens.kind(i), run.tokens.text(i));
    swallowed
        .iter()
        .map(|s| {
            (
                s.kind,
                raw.text(s.raw_index).to_string(),
                s.filtered_index.checked_sub(1).map(describe),
                (s.filtered_index < run.tokens.len()).then(|| describe(s.filtered_index)),
            )
        })
        .collect()
}

/// The `)` is dropped after the `1` it closes, before the `let`'s block
/// ends (at the `type`); the `type` after the block separator its line
/// starts with, before the `T`.
#[test]
fn a_paren_and_a_type_are_swallowed_in_place() {
    assert_eq!(
        swallowed_in("let x = (1)\ntype T = int\n"),
        vec![
            (
                SwallowedKind::RParen,
                ")".to_string(),
                Some("Token(Int) \"1\"".to_string()),
                Some("Virtual(BlockEnd) \"type\"".to_string()),
            ),
            (
                SwallowedKind::Type,
                "type".to_string(),
                Some("Virtual(BlockSep) \"\"".to_string()),
                Some("Token(Ident) \"T\"".to_string()),
            ),
        ]
    );
}

/// Both `module`s are swallowed (the file's first context is already open
/// at the leading one, as in FCS's `MODULE, _ :: _`), and so is a record's
/// `}`.
#[test]
fn a_nested_module_and_a_brace_are_swallowed() {
    let got = swallowed_in("module M\nmodule N =\n    let r = { a = 1 }\n");
    let kinds: Vec<(SwallowedKind, String)> = got.into_iter().map(|(k, t, _, _)| (k, t)).collect();
    assert_eq!(
        kinds,
        vec![
            (SwallowedKind::Module, "module".to_string()),
            (SwallowedKind::Module, "module".to_string()),
            (SwallowedKind::RBrace, "}".to_string()),
        ]
    );
}

/// Placing every dropped token reads the raw table once, however many there
/// are: 60,000 nested parentheses, each `)` dropped, step the cursor over
/// fewer raw tokens than the file has. A search per dropped token would read
/// about log₂ of the table's length for each: over a million here.
#[test]
fn placing_dropped_tokens_reads_the_raw_table_once() {
    let lang = LanguageVersion::DEFAULT;
    let n = 60_000;
    let source = format!("let x = {}1{}\n", "(".repeat(n), ")".repeat(n));
    let raw = lex_full_trivia_at(&source, &HashSet::new(), lang).tokens;
    let (_, log) = filter_collect_logged(&raw, lang);
    assert_eq!(log.swallowed.len(), n);
    assert!(
        log.steps < raw.len(),
        "{} steps over {} raw tokens",
        log.steps,
        raw.len()
    );
}

/// A raw table may hold zero-width entries that share a start, or a whole
/// span, with a dropped token, and each dropped token is found as the entry it
/// is: an `Err` before a `)`, and a `)` and a `}` at one empty span.
#[test]
fn a_zero_width_entry_beside_a_dropped_token_is_told_from_it() {
    use crate::lexer::{LexError, Token};
    use crate::tokens::RawTokens;
    let raw = RawTokens::from_active(
        ")",
        [(Err(LexError::Unknown), 0..0), (Ok(Token::RParen), 0..1)],
    );
    let (_, swallowed) = filter_collect_swallowed(&raw, LanguageVersion::DEFAULT);
    assert_eq!(
        swallowed
            .iter()
            .map(|s| (s.kind, s.raw_index))
            .collect::<Vec<_>>(),
        [(SwallowedKind::RParen, 1)]
    );

    let raw = RawTokens::from_active("", [(Ok(Token::RParen), 0..0), (Ok(Token::RBrace), 0..0)]);
    let (_, swallowed) = filter_collect_swallowed(&raw, LanguageVersion::DEFAULT);
    assert_eq!(
        swallowed
            .iter()
            .map(|s| (s.kind, s.raw_index))
            .collect::<Vec<_>>(),
        [(SwallowedKind::RParen, 0), (SwallowedKind::RBrace, 1)]
    );
}
