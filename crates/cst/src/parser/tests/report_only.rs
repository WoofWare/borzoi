//! The keywords whose diagnostic after a prefix is a report
//! ([`AfterPrefixSink::Reports`]) never change the tree: the tree the parser
//! builds knowing them is the tree it builds treating them as any other token
//! ([`IGNORE_REPORTED_KEYWORDS`]). That covers both paths that ask about such
//! a keyword: the "`kw` cannot appear directly after a prefix operator" report
//! and the `<-` guard. So the cells put each of those keywords after each
//! prefix or none, with and without a `<-` after it, in each place an
//! expression sits, laid out at each module nesting with each kind of
//! follower at each indentation.

use super::*;

/// What comes before the keyword: nothing, and each `minusExpr` prefix of
/// FCS's grammar, glued and spaced, and two prefixes in a row (the prefixes
/// of `tests/all/parser_diff_prefix_yield_grid.rs`).
const PREFIXES: &[&str] = &[
    "",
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
/// alone and in its complete forms. [`reported_keywords_are_the_report_sink`]
/// holds this list to the classifier.
const KEYWORDS: &[(&str, &[&str])] = &[
    ("let!", &[" x = y in x"]),
    ("use", &[" x = y in x"]),
    ("use!", &[" x = y in x"]),
    ("do", &[" x", " x done"]),
    ("do!", &[" x"]),
    ("extern", &[" int f()"]),
];

/// What follows the keyword's expression: nothing, or a `<-` assignment to
/// it, plain or typed, which FCS refuses for a `declExpr`.
const TAILS: &[&str] = &["", " <- 1", " : int <- 1"];

/// The hole the keyword's expression goes in.
const HOLE: &str = "@";

/// Where the expression sits on its line: a module-level expression, a `let`
/// body, in parentheses, a parenthesised argument, a computation expression,
/// and an infix operand (the places of `parser_diff_prefix_yield_grid`, and
/// parentheses).
const HOSTS: &[&str] = &[
    "@",
    "let a = @",
    "let a = (@)",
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

/// Parse `source` with the [`AfterPrefixSink::Reports`] keywords treated as
/// any other token.
fn parse_ignoring_reported_keywords(source: &str) -> Parse {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            IGNORE_REPORTED_KEYWORDS.set(false);
        }
    }
    IGNORE_REPORTED_KEYWORDS.set(true);
    let _restore = Restore;
    parse(source)
}

const AFTER_PREFIX: &str = "cannot appear directly after a prefix operator";

/// What one context's cells found ([`sweep_context`]).
#[derive(Default)]
struct Swept {
    cells: usize,
    /// The cells that report a keyword after a prefix.
    reported: usize,
    /// The cells whose two trees differ.
    differ: Vec<String>,
}

/// Every cell of one context: each prefix, keyword, body and tail in its hole.
fn sweep_context(context: &str) -> Swept {
    assert!(context.contains(HOLE), "{context:?} has no hole");
    let mut swept = Swept::default();
    for prefix in PREFIXES {
        for (keyword, bodies) in KEYWORDS {
            for body in std::iter::once(&"").chain(bodies.iter()) {
                for tail in TAILS {
                    let source = context.replace(HOLE, &format!("{prefix}{keyword}{body}{tail}"));
                    swept.cells += 1;
                    let knowing = parse(&source);
                    if knowing
                        .errors
                        .iter()
                        .any(|e| e.message.contains(AFTER_PREFIX))
                    {
                        swept.reported += 1;
                    }
                    let ignoring = parse_ignoring_reported_keywords(&source);
                    assert!(
                        !ignoring
                            .errors
                            .iter()
                            .any(|e| e.message.contains(AFTER_PREFIX)),
                        "ignoring the reported keywords, {source:?} still reports one",
                    );
                    if !knowing.root.structurally_eq(&ignoring.root) {
                        swept.differ.push(source);
                    }
                }
            }
        }
    }
    swept
}

#[test]
fn reported_keywords_never_change_the_tree() {
    let contexts = contexts();
    // The switch is per thread, so each worker parses with its own.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = contexts.len().div_ceil(threads);
    let swept: Vec<(&String, Swept)> = std::thread::scope(|scope| {
        let workers: Vec<_> = contexts
            .chunks(chunk)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|context| (context, sweep_context(context)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("a sweep worker panicked"))
            .collect()
    });
    assert_eq!(swept.len(), contexts.len());
    let cells: usize = swept.iter().map(|(_, s)| s.cells).sum();
    let reported: usize = swept.iter().map(|(_, s)| s.reported).sum();
    // Every context put some keyword directly after a prefix.
    let unreported: Vec<&String> = swept
        .iter()
        .filter(|(_, s)| s.reported == 0)
        .map(|(c, _)| *c)
        .collect();
    assert!(
        unreported.is_empty(),
        "no cell of these contexts reported a keyword after a prefix: {unreported:?}",
    );
    let differ: Vec<&String> = swept.iter().flat_map(|(_, s)| &s.differ).collect();
    assert!(
        differ.is_empty(),
        "{} of {cells} cells ({reported} of which report a keyword after a prefix) build \
         another tree when the parser ignores the reported keywords:\n{}",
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
        parse_ignoring_reported_keywords(&source)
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
