//! The two [`Layout`]s of the filter: where they part, and that a run which
//! never reaches that point is the same under both.

use proptest::prelude::*;
use proptest::strategy::ValueTree;

use super::*;
use crate::language_version::LanguageVersion;
use crate::lexer::lex;

/// The run of `source` under `layout`, as its stream, its diagnostics and
/// whether the layouts differ.
fn run(
    source: &str,
    layout: Layout,
) -> (Vec<(FilteredToken<'_>, Span)>, Vec<OffsideDiagnostic>, bool) {
    let raw = RawTokens::from_active(source, lex(source));
    let run = filter_collect_as(&raw, LanguageVersion::DEFAULT, layout);
    let tokens = run
        .tokens
        .into_items()
        .filter_map(|(tok, span)| Some((tok.ok()?, span)))
        .collect();
    (tokens, run.diagnostics, run.layouts_differ)
}

/// The filtered tokens after the last lexed token that ends before byte
/// `at`, up to the `let` there.
fn around<'s>(tokens: &[(FilteredToken<'s>, Span)], at: usize) -> Vec<FilteredToken<'s>> {
    let from = tokens
        .iter()
        .rposition(|(tok, span)| matches!(tok, FilteredToken::Raw(_)) && span.end <= at)
        .map_or(0, |i| i + 1);
    let to = tokens
        .iter()
        .position(|(tok, span)| {
            span.start >= at
                && matches!(
                    tok,
                    FilteredToken::Raw(Token::Let) | FilteredToken::Virtual(Virtual::Let)
                )
        })
        .expect("a `let` at `at`");
    tokens[from..=to]
        .iter()
        .map(|(tok, _)| tok.clone())
        .collect()
}

/// A `let` aligned with the file's declarations, after a non-block `let`
/// indented under a type: FCS leaves the first `let`'s context open, so the
/// second is a raw `LET` offside of it (FS0058), where the recovering layout
/// pops the context and separates the two.
#[test]
fn an_offside_token_pops_a_non_block_let_only_when_recovering() {
    let source = "type T = int\n let x = 1\nlet z = 2\n";
    let second = source.rfind("let").expect("a second `let`");

    let (tokens, diagnostics, differ) = run(source, Layout::Recovering);
    assert!(differ);
    assert_eq!(
        around(&tokens, second),
        [
            FilteredToken::Virtual(Virtual::BlockEnd),
            FilteredToken::Virtual(Virtual::BlockSep),
            FilteredToken::Virtual(Virtual::Let)
        ],
        "{tokens:?}"
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let (tokens, diagnostics, differ) = run(source, Layout::Fcs);
    assert!(differ);
    assert_eq!(
        around(&tokens, second),
        [
            FilteredToken::Virtual(Virtual::BlockEnd),
            FilteredToken::Raw(Token::Let)
        ],
        "{tokens:?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.span.start == second && d.severity == OffsideSeverity::Error),
        "{diagnostics:?}"
    );
}

/// A file with no non-block `let` reaches no decision the layouts take
/// differently.
#[test]
fn a_block_let_is_laid_out_alike() {
    let source = "let x =\n    1\nlet z = 2\n";
    assert!(!run(source, Layout::Recovering).2);
    assert!(!run(source, Layout::Fcs).2);
}

/// A non-block `let` that its `in` closes, with no token offside of it,
/// reaches no decision either, though the filter reads tokens with its
/// context at the head of the stack.
#[test]
fn a_non_block_let_no_token_is_offside_of_is_laid_out_alike() {
    let source = "type T = int\n let x = 1 in x\n";
    assert!(!run(source, Layout::Recovering).2);
    assert!(!run(source, Layout::Fcs).2);
}

/// Fragments that reach the filter's `let`, block and declaration rules.
const SOUP: &[&str] = &[
    "let",
    "x",
    "=",
    "1",
    "in",
    "type",
    "T",
    "module",
    "N",
    "open",
    "System",
    "(",
    ")",
    "[<",
    ">]",
    "begin",
    "end",
    "do",
    "if",
    "then",
    "else",
    ";;",
    ";",
    "|",
    "->",
    "fun",
    "match",
    "with",
    "and",
    "rec",
    "member",
    "#I \"/tmp\"",
];

/// A source of fragments, each on its own line at a column or after a space.
fn soup() -> impl Strategy<Value = String> {
    prop::collection::vec((0..SOUP.len(), prop::option::of(0usize..9)), 0..24).prop_map(|parts| {
        let mut out = String::new();
        for (i, col) in parts {
            match col {
                Some(col) => {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&" ".repeat(col));
                }
                None => out.push(' '),
            }
            out.push_str(SOUP[i]);
        }
        out.push('\n');
        out
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    /// A run that never reaches the decision the layouts take differently is
    /// the same under both, stream and diagnostics; and both runs agree on
    /// whether they reached it.
    #[test]
    fn layouts_that_do_not_differ_lay_out_alike(source in soup()) {
        let recovering = run(&source, Layout::Recovering);
        let fcs = run(&source, Layout::Fcs);
        prop_assert_eq!(recovering.2, fcs.2);
        if !recovering.2 {
            prop_assert_eq!(&recovering.0, &fcs.0);
            prop_assert_eq!(&recovering.1, &fcs.1);
        }
    }
}

/// The soup reaches the decision often enough for the property to say
/// something.
#[test]
fn the_soup_reaches_the_decision() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut differ = 0;
    let mut alike = 0;
    for _ in 0..512 {
        let source = soup().new_tree(&mut runner).expect("a source").current();
        if run(&source, Layout::Recovering).2 {
            differ += 1;
        } else {
            alike += 1;
        }
    }
    assert!(differ > 20 && alike > 20, "{differ} differ, {alike} alike");
}
