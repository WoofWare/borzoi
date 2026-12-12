//! A report never changes the tree: the tree built with the reports is the
//! tree built with them dropped unpushed ([`SUPPRESS_REPORTS`]). The reports
//! are the "`kw` cannot appear directly after a prefix operator" diagnostics
//! for the keywords [`decl_expr_keyword`] sends to
//! [`AfterPrefixSink::Reports`], so the cells put each of those keywords
//! directly after each prefix, in each place an expression sits, laid out at
//! each module nesting with each kind of follower at each indentation.

use super::*;

/// What comes before the keyword: each `minusExpr` prefix of FCS's grammar,
/// glued and spaced, and two prefixes in a row (the prefixes of
/// `tests/all/parser_diff_prefix_yield_grid.rs`).
const PREFIXES: &[&str] = &[
    "-",
    "- ",
    "+",
    "+.",
    "-.",
    "?+",
    "?-",
    "%",
    "%%",
    "% ",
    "&",
    "&&",
    "& ",
    "^",
    "upcast ",
    "downcast ",
    "- -",
    "upcast -",
];

/// Each keyword whose diagnostic is a report ([`AfterPrefixSink::Reports`]),
/// alone and in a complete form. [`reported_keywords_are_the_report_sink`]
/// holds this list to the classifier.
const KEYWORDS: &[(&str, &[&str])] = &[
    ("let!", &[" x = y in x"]),
    ("use", &[" x = y in x"]),
    ("use!", &[" x = y in x"]),
    ("do", &[" x"]),
    ("do!", &[" x"]),
    ("extern", &[" int f()"]),
];

/// The hole the prefixed keyword goes in.
const HOLE: &str = "@";

/// Where the expression sits on its line: a module-level expression, a `let`
/// body, a parenthesised argument, a computation expression, and an infix
/// operand (the places of `parser_diff_prefix_yield_grid`).
const HOSTS: &[&str] = &[
    "@",
    "let a = @",
    "let a = f (@)",
    "let a = seq { @ }",
    "let a = x + @",
];

/// What follows the expression's line.
const FOLLOWERS: &[&str] = &["let b = 2", "b", "do ()", "type T = int"];

/// The follower's indentation relative to the host line's.
const FOLLOWER_OFFSETS: &[isize] = &[-4, 0, 1, 2, 4, 8];

/// Every layout of a host line: inside no module header, a top-level
/// `module M`, and one or two nested `module … =` levels; then nothing after
/// it, or each follower at each indentation the nesting allows.
fn contexts() -> Vec<String> {
    let mut out = Vec::new();
    // (header lines, the host line's indentation)
    let mut layouts: Vec<(String, usize)> = vec![(String::new(), 0), ("module M\n".into(), 0)];
    for depth in 1..=2 {
        let header: String = (0..depth)
            .map(|level| format!("{}module M{level} =\n", " ".repeat(4 * level)))
            .collect();
        layouts.push((header, 4 * depth));
    }
    for (header, indent) in &layouts {
        for host in HOSTS {
            let line = format!("{header}{}{host}\n", " ".repeat(*indent));
            out.push(line.clone());
            for follower in FOLLOWERS {
                for offset in FOLLOWER_OFFSETS {
                    let Some(at) = indent.checked_add_signed(*offset) else {
                        continue;
                    };
                    out.push(format!("{line}{}{follower}\n", " ".repeat(at)));
                }
            }
        }
    }
    out
}

/// Parse `source` with the report-only diagnostics dropped unpushed.
fn parse_without_reports(source: &str) -> Parse {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            SUPPRESS_REPORTS.set(false);
        }
    }
    SUPPRESS_REPORTS.set(true);
    let _restore = Restore;
    parse(source)
}

const AFTER_PREFIX: &str = "cannot appear directly after a prefix operator";

#[test]
fn report_only_diagnostics_never_change_the_tree() {
    let contexts = contexts();
    let mut cells = 0;
    let mut reported = 0;
    let mut contexts_reported = std::collections::BTreeSet::new();
    let mut differ = Vec::new();
    for context in &contexts {
        assert!(context.contains(HOLE), "{context:?} has no hole");
        for prefix in PREFIXES {
            for (keyword, bodies) in KEYWORDS {
                for body in std::iter::once(&"").chain(bodies.iter()) {
                    let source = context.replace(HOLE, &format!("{prefix}{keyword}{body}"));
                    cells += 1;
                    let with = parse(&source);
                    if !with.errors.iter().any(|e| e.message.contains(AFTER_PREFIX)) {
                        continue;
                    }
                    reported += 1;
                    contexts_reported.insert(context.as_str());
                    let without = parse_without_reports(&source);
                    assert!(
                        !without
                            .errors
                            .iter()
                            .any(|e| e.message.contains(AFTER_PREFIX)),
                        "the suppressed parse of {source:?} still reports a keyword after a prefix",
                    );
                    if debug_tree(&with.root) != debug_tree(&without.root) {
                        differ.push(source);
                    }
                }
            }
        }
    }
    // Every context put some keyword directly after a prefix.
    let unreported: Vec<&String> = contexts
        .iter()
        .filter(|c| !contexts_reported.contains(c.as_str()))
        .collect();
    assert!(
        unreported.is_empty(),
        "no cell of these contexts reported a keyword after a prefix: {unreported:?}",
    );
    assert!(
        differ.is_empty(),
        "{} of the {reported} cells (of {cells}) that report a keyword after a prefix \
         build another tree without the report:\n{}",
        differ.len(),
        differ
            .iter()
            .take(40)
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
}

/// FCS keeps `b` here (as a declaration of the outer `M`; we keep it inside
/// the nested module, a placement difference, #1495). The report at the `do`
/// must not make `a`'s binding take the nested module's close.
#[test]
fn do_after_prefix_keeps_the_next_declaration() {
    for keyword in ["do", "do!"] {
        let source = format!("module M =\n    let a = - {keyword} x\n      let b = 2\n");
        let parse = parse(&source);
        assert!(
            parse
                .errors
                .iter()
                .any(|e| e.message.contains(AFTER_PREFIX)),
            "errors: {:?}",
            parse.errors
        );
        let lets: Vec<String> = parse
            .root
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::LET_DECL)
            .map(|n| n.text().to_string().trim().to_owned())
            .collect();
        assert!(
            lets.iter().any(|t| t == "let b = 2"),
            "`let b = 2` is not a declaration in {source:?}: {lets:?}\n{}",
            debug_tree(&parse.root)
        );
        assert_lossless(&source, &parse);
    }
}

/// The keywords this file puts after a prefix are exactly those the
/// classifier sends to [`AfterPrefixSink::Reports`]: each reports, and every
/// keyword spelling the lexer has that reports is one of them.
#[test]
fn reported_keywords_are_the_report_sink() {
    let reported = |keyword: &str| {
        let source = format!("let v = - {keyword}\n");
        parse_without_reports(&source)
            .errors
            .iter()
            .all(|e| !e.message.contains(AFTER_PREFIX))
            && parse(&source)
                .errors
                .iter()
                .any(|e| e.message.contains(AFTER_PREFIX))
    };
    for (keyword, _) in KEYWORDS {
        assert!(reported(keyword), "`- {keyword}` is not a report");
    }
    let listed: Vec<&str> = KEYWORDS.iter().map(|(k, _)| *k).collect();
    // Every `#[token("…")]` spelling of the lexer that starts like a word.
    let spellings: Vec<&str> = include_str!("../../lexer/mod.rs")
        .split("#[token(\"")
        .skip(1)
        .filter_map(|rest| rest.split_once("\")]").map(|(text, _)| text))
        .filter(|text| text.starts_with(|c: char| c.is_ascii_alphabetic()))
        .collect();
    assert!(
        spellings.contains(&"do!") && spellings.contains(&"while"),
        "read the wrong spellings: {spellings:?}"
    );
    let others = spellings
        .into_iter()
        .filter(|k| !listed.contains(k) && reported(k))
        .collect::<Vec<_>>();
    assert!(
        others.is_empty(),
        "these keywords report but are not listed: {others:?}"
    );
}
