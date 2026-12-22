//! [`FilterRun::swallowed`] on hand-written sources. The property over the
//! lex-filter fixtures and the corpus is `tests/all/common/swallowed.rs`.

use std::collections::HashSet;

use super::*;
use crate::tokens::lex_full_trivia_at;

/// Each swallowed token as its kind, its text, and the filtered tokens either
/// side of where it was dropped (`None` at an end of the stream).
fn swallowed_in(source: &str) -> Vec<(SwallowedKind, String, Option<String>, Option<String>)> {
    let lang = LanguageVersion::DEFAULT;
    let raw = lex_full_trivia_at(source, &HashSet::new(), lang).tokens;
    let run = filter_collect(&raw, lang);
    let describe = |i: usize| format!("{:?} {:?}", run.tokens.kind(i), run.tokens.text(i));
    run.swallowed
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
