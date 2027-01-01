//! The depth limit may latch at any safe point without breaking a production.
//!
//! Latching drains the rest of the input, so a production that is not ready
//! to see end of input next — one that bumped a token it looked ahead at and
//! then assumes the rest of what it saw — panics or drops bytes. The tree
//! bound latches far more often than the recursion bound ever did, and in the
//! middle of chains rather than only at extreme depth, so every safe point is
//! reachable. This drives the latch to each of them: the token soup of
//! `tests/all/parser_panic_sweep.rs`'s exhaustive triples (its `CORE`
//! alphabet), parsed with every low stop height, so the latch fires at the
//! first safe point past each height.

use super::*;
use crate::tokens::lex_full_trivia;

/// `parser_panic_sweep`'s `CORE` alphabet: the punctuation and keywords the
/// productions' guards branch on.
const CORE: &[&str] = &[
    "(", ")", "[", "]", "{", "}", "|", ".", "..", "*", "-", "&", "?", "_", "1", "x", "\n", " ",
    "match", "with", "let", "fun", "try", "if", "->", "=",
];

/// Parse `src` stopping at every height in `stops`; `Err` describes the first
/// panic or lost byte.
fn probe(src: &str, stops: std::ops::RangeInclusive<usize>) -> Result<(), String> {
    let symbols = HashSet::new();
    for stop in stops {
        for kind in [FileKind::Impl, FileKind::Sig] {
            let parsed = std::panic::catch_unwind(|| {
                parse_inner_stopping_at(src, &symbols, kind, LanguageVersion::Preview, stop)
            })
            .map_err(|_| format!("{src:?} as {kind:?} panicked stopping at height {stop}"))?;
            if parsed.depth_attempts.len() != 1 {
                return Err(format!("{src:?} as {kind:?} retried at height {stop}"));
            }
            if parsed.root.text() != src {
                return Err(format!(
                    "{src:?} as {kind:?} lost bytes stopping at height {stop}"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn every_core_triple_survives_a_latch_at_every_low_height() {
    let mut failures = Vec::new();
    for a in CORE {
        for b in CORE {
            for c in CORE {
                let src = format!("{a}{b}{c}\n");
                if let Err(failure) = probe(&src, 0..=8) {
                    failures.push(failure);
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures, first: {:?}",
        failures.len(),
        failures.iter().take(10).collect::<Vec<_>>()
    );
}

/// Well-formed input reaches safe points the soup does not: chains, bodies,
/// members, signatures.
#[test]
fn well_formed_snippets_survive_a_latch_at_every_height() {
    for src in [
        "let x = f a b c\nlet y = x + 1 * 2 |> g\n",
        "let f x =\n  match x with\n  | Some (a, b) :: rest when a > 0 -> a.M().N.[0]\n  | _ -> 0\n",
        "type T() =\n  member _.M(x: int list) = x\n  static member N = 1.0<m * s>\n",
        "module M =\n  type R = { A: int; B: string }\n  let r = { A = 1; B = \"s\" }\n",
        "let x = seq { for i in 1 .. 10 do yield i }\nlet y = async { let! a = b in return a }\n",
        "let g = fun (a: 'T) -> _.Length\nlet h<'a when 'a : equality> (x: 'a) = x\n",
        "namespace N\nmodule M =\n  let x = if a then b elif c then d else e\n",
    ] {
        let symbols = HashSet::new();
        let full = parse_inner(src, &symbols, FileKind::Impl, LanguageVersion::Preview);
        assert!(full.errors.is_empty(), "{src:?}: {:?}", full.errors);
        // No tree is taller than it has nodes, so this reaches every height.
        let nodes = full.root.descendants().count();
        probe(src, 0..=nodes).unwrap_or_else(|failure| panic!("{failure}"));
    }
}

fn height(root: &SyntaxNode) -> usize {
    let (mut depth, mut height) = (0usize, 0usize);
    for event in root.preorder() {
        match event {
            crate::syntax::WalkEvent::Enter(_) => {
                depth += 1;
                height = height.max(depth);
            }
            crate::syntax::WalkEvent::Leave(_) => depth -= 1,
        }
    }
    height
}

/// Each low stop must actually drain input. Deeper stops on a chain of
/// nested parentheses reach later tokens once past the outer declarations.
#[test]
fn low_stops_latch_at_distinct_safe_points() {
    let symbols = HashSet::new();
    for (kind, prefix) in [(FileKind::Impl, "let x = "), (FileKind::Sig, "val x : ")] {
        let src = format!("{prefix}{}int{}\n", "(".repeat(32), ")".repeat(32));
        let mut positions = Vec::new();
        for stop in 0..=16 {
            let parsed =
                parse_inner_stopping_at(&src, &symbols, kind, LanguageVersion::Preview, stop);
            let attempts = &parsed.depth_attempts;
            let [Some(span)] = attempts.as_slice() else {
                panic!("{kind:?} stop {stop} expected one latched attempt, got {attempts:?}");
            };
            assert_eq!(parsed.root.text(), src.as_str());
            assert_eq!(parsed.errors.len(), 1);
            assert_eq!(parsed.errors[0].span, *span);
            positions.push(span.start);
        }
        assert!(positions.is_sorted(), "{kind:?} {positions:?}");
        // Once inside the chain, every further level opens one parenthesis.
        assert!(
            positions[8..].windows(2).all(|p| p[1] == p[0] + 1),
            "{kind:?} {positions:?}"
        );
    }
}

/// An or-pattern whose operands are all missing: no operand reaches its own
/// safe point, so only the pattern-tail loop's check stops the run. It must
/// stop near the bound in the first parse, not fall back to a lower stop or to
/// giving the file up (each fallback costs a whole reparse).
#[test]
fn a_chain_of_missing_pattern_operands_stops_at_the_bound() {
    let src = format!("let f (a{}) = 0\n", " |".repeat(1018));
    let symbols = HashSet::new();
    let parsed = parse_inner(&src, &symbols, FileKind::Impl, LanguageVersion::Preview);
    let attempts = &parsed.depth_attempts;
    assert!(matches!(attempts.as_slice(), [Some(_)]), "{attempts:?}");
    let h = height(&parsed.root);
    assert!(h <= MAX_TREE_HEIGHT, "height {h}");
    assert!(
        h > TREE_HEIGHT_STOP / 2,
        "height {h}: the parse gave up far below the bound"
    );
    assert_eq!(parsed.root.text(), src.as_str());
}

/// The last resort keeps the whole source, losslessly, in a two-level tree.
#[test]
fn giving_a_file_up_whole_is_lossless_and_flat() {
    let src = "let x = f a b c\n";
    let symbols = HashSet::new();
    let raw = lex_full_trivia(src, &symbols).tokens;
    let run = filter_collect(&raw, LanguageVersion::Preview);
    let mut parser = Parser::new(
        src,
        raw,
        run.tokens,
        run.adjacent_prefix_ops,
        run.split_operator_readings,
        TREE_HEIGHT_STOP,
    );
    parser.give_up_whole(FileKind::Impl);
    let root = parser.builder.finish();
    assert_eq!(root.text(), src);
    assert_eq!(height(&root), 2);
    assert!(parser.depth_limit_hit);
}

/// A parse that is redone lower (a file deeper than the parse can see coming,
/// here modules nested around a long application) keeps the lex filter's
/// reading of each `-`: `f -x` applies `f` to `-x`, in the redone parse as in
/// the first, up to where the depth limit stops it.
#[test]
fn a_redone_parse_reads_prefix_operators_as_the_first() {
    let modules = 70;
    let mut src = String::new();
    for i in 0..modules {
        src.push_str(&format!("{}module M{i} =\n", " ".repeat(i)));
    }
    src.push_str(&format!(
        "{}let y = f{}\n",
        " ".repeat(modules),
        " -x a b".repeat(340)
    ));
    let symbols = HashSet::new();
    let parsed = parse_inner(&src, &symbols, FileKind::Impl, LanguageVersion::Preview);
    assert_eq!(parsed.depth_attempts.len(), 2, "expected one parse redone");
    assert!(
        !parsed
            .root
            .descendants()
            .any(|n| n.kind() == SyntaxKind::INFIX_APP_EXPR),
        "a `-` read as a subtraction"
    );
    assert_eq!(parsed.root.text(), src.as_str());
}

/// Every node and token of the first `let c` in `root`, but trivia, as
/// kind and text.
fn let_c_shape(root: &SyntaxNode) -> Vec<(SyntaxKind, String)> {
    let decl = root
        .descendants()
        .find(|n| n.kind() == SyntaxKind::LET_DECL)
        .expect("a `let`");
    let mut shape = Vec::new();
    for event in decl.preorder_with_tokens() {
        let crate::syntax::WalkEvent::Enter(element) = event else {
            continue;
        };
        match element {
            crate::syntax::NodeOrToken::Node(n) => shape.push((n.kind(), String::new())),
            crate::syntax::NodeOrToken::Token(t) if !t.kind().is_trivia() => {
                shape.push((t.kind(), t.text().to_string()));
            }
            crate::syntax::NodeOrToken::Token(_) => {}
        }
    }
    shape
}

/// An operator after each kind of left operand (a type application, a
/// measure, interpolated strings, a bracket, a name) reads the same at the
/// top of a parse that is redone lower as it does on its own: whatever the
/// lex filter decided for the parser, the redone parse has too.
#[test]
fn an_operator_reads_the_same_in_a_redone_parse() {
    let symbols = HashSet::new();
    let modules = 70;
    for left in ["f<int>", "1.0<m>", "$\"{p}\"", "$\"a\"", "(p)", "p"] {
        for op in [
            "-", "+", "+.", "-.", "%", "%%", "&", "&&", "?%", "$*", ">", ":",
        ] {
            for (before, after) in [("", ""), (" ", "")] {
                let cell = format!("let c = {left}{before}{op}{after}x\n");
                let alone = parse_inner(&cell, &symbols, FileKind::Impl, LanguageVersion::Preview);
                let mut src = String::new();
                for i in 0..modules {
                    src.push_str(&format!("{}module M{i} =\n", " ".repeat(i)));
                }
                let indent = " ".repeat(modules);
                src.push_str(&format!(
                    "{indent}{cell}{indent}let y = f{}\n",
                    " -x a b".repeat(340)
                ));
                let nested = parse_inner(&src, &symbols, FileKind::Impl, LanguageVersion::Preview);
                assert_eq!(nested.depth_attempts.len(), 2, "{cell:?} was not redone");
                assert_eq!(
                    let_c_shape(&nested.root),
                    let_c_shape(&alone.root),
                    "{cell:?} reads otherwise in a redone parse"
                );
            }
        }
    }
}
