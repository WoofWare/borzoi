//! Each oracle resolves a script's options in exactly one place.
//!
//! `fcs-dump` and `fcs-dump-legacy` reach FCS's script resolution
//! (`GetProjectOptionsFromScript`, which picks the script's .NET SDK) only
//! through one designated function each. A rule about which
//! resolutions an oracle may answer from then binds every mode by being
//! written once, there. Check lexical containment in that function's
//! body, including local bindings. This does not resolve the receiver
//! or establish whether the call is executed.

use std::path::{Path, PathBuf};

use borzoi_cst::lexer::{Token, lex};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AppExpr, AstNode, Binding, Expr, Pat, SyntaxKind};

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

fn is_owner(binding: &Binding, owner: &str) -> bool {
    let Some(Pat::LongIdent(function)) = binding.pat() else {
        return false;
    };
    let Some(name) = function.head() else {
        return false;
    };
    let mut parts = name.idents();
    function.args().next().is_some()
        && parts.next().is_some_and(|part| part.text() == owner)
        && parts.next().is_none()
}

fn is_resolution_call(app: AppExpr, site: usize) -> bool {
    let (Some(func), Some(Expr::Paren(_))) = (app.func(), app.arg()) else {
        return false;
    };
    let range = func.syntax().text_range();
    (usize::from(range.start())..usize::from(range.end())).contains(&site)
        && matches!(
            func.syntax().text().to_string().trim(),
            "checker.GetProjectOptionsFromScript" | "checker.``GetProjectOptionsFromScript``"
        )
}

/// A conditional can put the same call under different function heads in
/// different builds. Refuse such files without guessing the build symbols.
/// Keep the lexical count over the whole file even where the parser recovers.
fn one_call_in(source: &str, owner: &str) -> bool {
    let parsed = parse(source);
    if parsed
        .root
        .tokens_where(|kind| {
            matches!(
                kind,
                SyntaxKind::HASH_IF
                    | SyntaxKind::HASH_ELIF
                    | SyntaxKind::HASH_ELSE
                    | SyntaxKind::HASH_ENDIF
                    | SyntaxKind::INACTIVECODE
            )
        })
        .next()
        .is_some()
    {
        return false;
    }
    let sites = identifier_offsets(source, RESOLUTION);
    let [site] = sites.as_slice() else {
        return false;
    };
    parsed
        .root
        .descendants_of::<Binding>()
        .filter(is_top_level)
        .any(|binding| {
            // Require a clean parse through the owner. The current oracle
            // has unrelated recovery later in the file.
            let end = usize::from(binding.syntax().text_range().end());
            is_owner(&binding, owner)
                && !parsed.errors.iter().any(|error| error.span.start <= end)
                && binding.expr().is_some_and(|rhs| {
                    rhs.syntax()
                        .descendants_of::<AppExpr>()
                        .any(|app| is_resolution_call(app, *site))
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

#[test]
fn the_function_head_must_name_the_owner_and_have_arguments() {
    let call = "checker.GetProjectOptionsFromScript(p, s)";
    for (source, expected) in [
        (
            format!("let expected , other = id, (fun p -> {call})"),
            false,
        ),
        (format!("let expected(p, s) = {call}"), true),
        (format!("let expected = {call}"), false),
        (format!("let expected ([<A({call})>] p) = p"), false),
        (
            format!("let outer p =\n    let expected p = {call}\n    expected p"),
            false,
        ),
        (
            format!("let expected p =\n    let helper p = {call}\n    helper p"),
            true,
        ),
    ] {
        let parsed = parse(&source);
        assert!(parsed.errors.is_empty(), "{source}");
        assert_eq!(one_call_in(&source, "expected"), expected, "{source}");
    }
}

#[test]
fn the_parse_must_be_clean_through_the_owner() {
    let call = "let expected p = checker.GetProjectOptionsFromScript(p, s)";
    assert!(!one_call_in(&format!("{call} +"), "expected"));
    assert!(one_call_in(&format!("{call}\nlet later ="), "expected"));
}

#[test]
fn conditional_compilation_cannot_change_which_function_owns_the_call() {
    let call = "checker.GetProjectOptionsFromScript(p, s)";
    let shared = format!("#if NET10_0\nlet other p =\n#else\nlet expected p =\n#endif\n    {call}");
    assert!(parse(&shared).errors.is_empty());
    assert_eq!(identifier_offsets(&shared, RESOLUTION).len(), 1);
    assert!(!one_call_in(&shared, "expected"));
}

#[test]
fn other_directives_and_comments_leave_the_owner_alone() {
    let source = "#nowarn \"57\"\n// #if NET10_0\n(* #endif *)\nlet expected p = checker.GetProjectOptionsFromScript(p, s)";
    assert!(one_call_in(source, "expected"));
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
