//! The kind-filtered scans of the syntax table (`descendants_where`,
//! `descendants_of`, `tokens_where`, `first_token_where`, `last_token_where`)
//! against the compositions of the general walks they stand for, on every node
//! of every source in a generated family. They exist to skip building a handle
//! for an element the filter rejects, so the only thing they may change is
//! cost: each yields what its composition yields, and asks its filter about
//! the same kinds in the same order, between the same yields, so a filter that
//! keeps state, or reads state its caller changes between items, sees no
//! difference either.

use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_cst::syntax::{
    AstNode, Expr, NodeOrToken, Pat, SyntaxKind, SyntaxNode, SyntaxToken, Type, TypeDefn,
};

type KindFilter = fn(SyntaxKind) -> bool;

/// Kind filters: both trivial ones, the trivia test sema scans with, and one
/// that splits every kind range arbitrarily.
const FILTERS: [(&str, KindFilter); 4] = [
    ("every kind", |_| true),
    ("no kind", |_| false),
    ("trivia", SyntaxKind::is_trivia),
    ("odd kinds", |k| k as u16 % 2 == 1),
];

/// One step of a scan, in the order it happens: its filter asked about a
/// kind, or an item handed back to the caller.
#[derive(Debug, PartialEq)]
enum Step<T> {
    Asked(SyntaxKind),
    Yielded(T),
}

/// Every step of `run`, which scans with the filter it is handed (one that
/// applies `keep`) and hands each item to the sink it is handed as soon as
/// the scan yields it.
fn trace<T>(
    keep: KindFilter,
    run: impl FnOnce(&mut dyn FnMut(SyntaxKind) -> bool, &mut dyn FnMut(T)),
) -> Vec<Step<T>> {
    let steps = std::cell::RefCell::new(Vec::new());
    run(
        &mut |kind| {
            steps.borrow_mut().push(Step::Asked(kind));
            keep(kind)
        },
        &mut |item| steps.borrow_mut().push(Step::Yielded(item)),
    );
    steps.into_inner()
}

fn typed<T: AstNode>(node: &SyntaxNode) {
    let fast: Vec<SyntaxNode> = node
        .descendants_of::<T>()
        .map(|t| t.syntax().clone())
        .collect();
    let slow: Vec<SyntaxNode> = node
        .descendants()
        .filter_map(T::cast)
        .map(|t| t.syntax().clone())
        .collect();
    assert_eq!(
        fast,
        slow,
        "descendants_of::<{}>",
        std::any::type_name::<T>()
    );
}

fn check_source(src: &str, file_kind: FileKind) {
    let symbols = Default::default();
    let parse = parse_with_options(
        src,
        ParseOptions {
            file_kind,
            symbols: &symbols,
            lang: borzoi_cst::language_version::LanguageVersion::Preview,
        },
    );
    for node in parse.root.descendants() {
        for (name, keep) in FILTERS {
            let ctx = format!("{src:?}, {node:?}, {name}");
            assert_eq!(
                trace(keep, |keep, out| node.descendants_where(keep).for_each(out)),
                trace(keep, |keep, out| node
                    .descendants()
                    .filter(|n| keep(n.kind()))
                    .for_each(out)),
                "{ctx}: descendants_where"
            );
            let tokens: Vec<SyntaxToken> = node
                .descendants_with_tokens()
                .filter_map(NodeOrToken::into_token)
                .collect();
            assert_eq!(
                trace(keep, |keep, out| node.tokens_where(keep).for_each(out)),
                trace(keep, |keep, out| tokens
                    .iter()
                    .filter(|t| keep(t.kind()))
                    .cloned()
                    .for_each(out)),
                "{ctx}: tokens_where"
            );
            assert_eq!(
                trace(keep, |keep, out| out(node.first_token_where(keep))),
                trace(keep, |keep, out| out(tokens
                    .iter()
                    .find(|t| keep(t.kind()))
                    .cloned())),
                "{ctx}: first_token_where"
            );
            // The search from the end: the last token's kind is asked first.
            assert_eq!(
                trace(keep, |keep, out| out(node.last_token_where(keep))),
                trace(keep, |keep, out| out(tokens
                    .iter()
                    .rev()
                    .find(|t| keep(t.kind()))
                    .cloned())),
                "{ctx}: last_token_where"
            );
        }
        typed::<Expr>(&node);
        typed::<Pat>(&node);
        typed::<Type>(&node);
        typed::<TypeDefn>(&node);
    }
}

/// Every two-piece source over the panic sweep's wide alphabet, as an
/// implementation and as a signature file: error recovery makes the empty and
/// oddly nested nodes where an off-by-one in a range scan would show.
#[test]
fn scans_agree_with_the_walks_they_stand_for() {
    use crate::parser_panic_sweep::WIDE;
    for a in WIDE {
        for b in WIDE {
            let src = format!("{a}{b}\n");
            check_source(&src, FileKind::Impl);
            check_source(&src, FileKind::Sig);
        }
    }
}
