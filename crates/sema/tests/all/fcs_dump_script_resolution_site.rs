//! Each oracle resolves a script's options in exactly one place.
//!
//! `fcs-dump` and `fcs-dump-legacy` reach FCS's script resolution
//! (`GetProjectOptionsFromScript`, which picks the script's .NET SDK) only
//! through one designated function each. A rule about which
//! resolutions an oracle may answer from then binds every mode by being
//! written once, there. This check holds each oracle's source to one call
//! of the method outside comments and strings, so a mode that calls FCS
//! directly fails here instead of escaping the rule unseen.

use std::path::{Path, PathBuf};

use borzoi_cst::lexer::{Token, lex};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AppExpr, AstNode, Binding, Expr, SyntaxKind};

/// FCS's script resolution, as F# code names it.
const RESOLUTION: &str = "GetProjectOptionsFromScript";

const ORACLES: &[(&str, &str)] = &[
    ("tools/fcs-dump/Program.fs", "scriptResolutionAsReported"),
    ("tools/fcs-dump-legacy/Program.fs", "scriptOptions"),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root")
}

/// The byte offsets of every identifier token in `source` spelt `name`, plain
/// or in double backticks. Comments and string literals lex as their own
/// tokens, so a mention in one is not counted.
fn identifier_offsets(source: &str, name: &str) -> Vec<usize> {
    lex(source)
        .filter_map(|(token, span)| match token {
            Ok(Token::Ident(text) | Token::QuotedIdent(text))
                if text.trim_start_matches("``").trim_end_matches("``") == name =>
            {
                Some(span.start)
            }
            Ok(_) => None,
            Err(e) => panic!(
                "the oracle source does not lex at byte {}: {e:?}",
                span.start
            ),
        })
        .collect()
}

fn is_top_level(binding: &Binding) -> bool {
    binding.syntax().ancestors().map(|node| node.kind()).eq([
        SyntaxKind::BINDING,
        SyntaxKind::LET_DECL,
        SyntaxKind::MODULE_OR_NAMESPACE,
        SyntaxKind::IMPL_FILE,
    ])
}

/// Keep a separate lexical count so a recovery node cannot hide a
/// second reference. The sole occurrence must be the method of an
/// application inside the named top-level binding.
fn one_call_in(source: &str, owner: &str) -> bool {
    let sites = identifier_offsets(source, RESOLUTION);
    let [site] = sites.as_slice() else {
        return false;
    };
    let root = parse(source).root;
    root.descendants().filter_map(AppExpr::cast).any(|app| {
        let (Some(func), Some(Expr::Paren(_))) = (app.func(), app.arg()) else {
            return false;
        };
        let range = func.syntax().text_range();
        if !(usize::from(range.start())..usize::from(range.end())).contains(site) {
            return false;
        }
        let head = func.syntax().text().to_string();
        if !matches!(
            head.trim(),
            "checker.GetProjectOptionsFromScript" | "checker.``GetProjectOptionsFromScript``"
        ) {
            return false;
        }
        // The legacy oracle destructures the result in a local let.
        let Some(binding) = app
            .syntax()
            .ancestors()
            .filter_map(Binding::cast)
            .find(is_top_level)
        else {
            return false;
        };
        binding.pat().is_some_and(|pat| {
            let text = pat.syntax().text().to_string();
            text.split_whitespace().next() == Some(owner)
        })
    })
}

#[test]
fn each_oracle_resolves_scripts_at_one_site() {
    let root = repo_root();
    for &(oracle, owner) in ORACLES {
        let source = std::fs::read_to_string(root.join(oracle))
            .unwrap_or_else(|e| panic!("read {oracle}: {e}"));
        assert!(
            one_call_in(&source, owner),
            "{oracle} must invoke {RESOLUTION} once inside {owner}"
        );
    }
}

#[test]
fn a_reference_or_a_call_elsewhere_cannot_supply_the_site() {
    for (source, expected) in [
        (
            "let expected p = checker.GetProjectOptionsFromScript",
            false,
        ),
        (
            "let other p = checker.GetProjectOptionsFromScript(p, s)",
            false,
        ),
        (
            "let expected p = checker.GetProjectOptionsFromScript(p, s)",
            true,
        ),
        (
            "let expected p = checker.``GetProjectOptionsFromScript`` (p, s)",
            true,
        ),
        (
            "let expected p = checker.GetProjectOptionsFromScript(p, s)\nlet other = checker.GetProjectOptionsFromScript",
            false,
        ),
    ] {
        assert_eq!(one_call_in(source, "expected"), expected, "{source}");
    }
}

#[test]
fn only_a_file_level_binding_can_own_the_call() {
    for &(_, owner) in ORACLES {
        let binding = format!("let {owner} p = checker.GetProjectOptionsFromScript(p, s)");
        for (scope, expected) in [
            ("", true),
            ("module Nested =\n    ", false),
            ("type Resolver() =\n    ", false),
        ] {
            let source = format!("module FcsDump.Program\n{scope}{binding}");
            assert!(parse(&source).errors.is_empty(), "{source}");
            assert_eq!(one_call_in(&source, owner), expected, "{source}");
        }
    }
}

/// The count above sees a site only if the lexer reports it: three spellings
/// of a call, and the two that are not one.
#[test]
fn the_count_sees_a_call_and_nothing_else() {
    let cases: &[(&str, usize)] = &[
        ("checker.GetProjectOptionsFromScript(p, s)", 1),
        ("checker.GetProjectOptionsFromScript (p, s)", 1),
        ("checker.``GetProjectOptionsFromScript``(p, s)", 1),
        ("// checker.GetProjectOptionsFromScript(p, s)\n()", 0),
        ("let s = \"GetProjectOptionsFromScript\"", 0),
    ];
    for (source, expected) in cases {
        assert_eq!(
            identifier_offsets(source, RESOLUTION).len(),
            *expected,
            "{source:?}"
        );
    }
}
