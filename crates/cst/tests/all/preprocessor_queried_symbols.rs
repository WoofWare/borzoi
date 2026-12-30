//! A preprocessing depends on its symbol set only through the names it asked
//! about (`Preprocessed::queried_symbols`).
//!
//! The driver reads its set through one query, which records the name. So a
//! set that agrees with another on every name the preprocessing under it
//! queried must preprocess the source the same way: the same streams from
//! both drivers, the same errors, `#line` record and feature-checked `#elif`
//! spans, the same parse tree, and the same queried names. This file holds the
//! recording to that over every source its generator draws, a closed language
//! of directive sources. It draws no hostile source text: that is the lexer's
//! and parser's input, graded by their own harnesses, where this property
//! relates two runs of one text (`boundaries.tsv`).

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use borzoi_cst::directives::{
    PreprocError, Preprocessed, TriviaToken, lex_with_symbols, lex_with_symbols_full_trivia,
    preprocess,
};
use borzoi_cst::lexer::Token;
use borzoi_cst::parser::parse_with_symbols;
use borzoi_cst::syntax::SyntaxKind;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

/// The names conditions read: enough that some appear only where a branch is
/// dead under a given set.
const NAMES: [&str; 6] = ["A", "B", "C", "D", "E", "F"];

/// A block of a generated source: content, a conditional with compound
/// conditions, `#elif` arms and an optional `#else`, a directive-like line
/// the preprocessor must not take as one (inside a triple-quoted string or a
/// block comment), a directive out of balance (a stray `#else`, `#elif` or
/// `#endif`, a bare `#if`, or an `#if` whose expression does not parse), or a
/// `#line` directive, which an active branch records and a dead one does not.
#[derive(Clone, Debug)]
enum Block {
    Content(String),
    If {
        cond: String,
        then_blocks: Vec<Block>,
        elifs: Vec<(String, Vec<Block>)>,
        else_blocks: Option<Vec<Block>>,
    },
    Stray(String),
    InString(String),
    InComment(String),
    Line(u32),
}

fn arb_content() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just(' '),
            Just('a'),
            Just('x'),
            Just('1'),
            Just('+'),
            Just('='),
            Just(';'),
            Just('.'),
            Just('_'),
        ],
        0..12,
    )
    .prop_map(|cs| cs.into_iter().collect())
}

fn arb_name() -> impl Strategy<Value = String> {
    proptest::sample::select(NAMES.as_slice()).prop_map(str::to_string)
}

/// A condition: names, `!`, `&&` and `||`, with and without parentheses, so
/// precedence and short-circuiting both matter.
fn arb_cond() -> impl Strategy<Value = String> {
    arb_name().prop_recursive(3, 12, 2, |inner| {
        prop_oneof![
            inner.clone().prop_map(|e| format!("!{e}")),
            inner.clone().prop_map(|e| format!("({e})")),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| format!("{a} && {b}")),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| format!("{a} || {b}")),
            (inner.clone(), inner).prop_map(|(a, b)| format!("!({a} || {b})")),
        ]
    })
}

fn arb_block() -> impl Strategy<Value = Block> {
    let leaf = arb_content().prop_map(Block::Content);
    leaf.prop_recursive(3, 24, 3, |inner| {
        prop_oneof![
            arb_content().prop_map(Block::Content),
            (
                arb_cond(),
                prop::collection::vec(inner.clone(), 0..3),
                prop::collection::vec(
                    (arb_cond(), prop::collection::vec(inner.clone(), 0..2)),
                    0..2
                ),
                prop::option::of(prop::collection::vec(inner, 0..3)),
            )
                .prop_map(|(cond, then_blocks, elifs, else_blocks)| Block::If {
                    cond,
                    then_blocks,
                    elifs,
                    else_blocks,
                }),
            prop_oneof![
                Just("#else".to_string()),
                Just("#endif".to_string()),
                arb_cond().prop_map(|e| format!("#elif {e}")),
                arb_cond().prop_map(|e| format!("#if {e} &&")),
                Just("#if".to_string()),
            ]
            .prop_map(Block::Stray),
            arb_cond().prop_map(Block::InString),
            arb_cond().prop_map(Block::InComment),
            (1u32..500).prop_map(Block::Line),
        ]
    })
}

fn render(blocks: &[Block], out: &mut String) {
    for b in blocks {
        match b {
            Block::Content(s) => {
                out.push_str(s);
                out.push('\n');
            }
            Block::If {
                cond,
                then_blocks,
                elifs,
                else_blocks,
            } => {
                out.push_str(&format!("#if {cond}\n"));
                render(then_blocks, out);
                for (cond, blocks) in elifs {
                    out.push_str(&format!("#elif {cond}\n"));
                    render(blocks, out);
                }
                if let Some(blocks) = else_blocks {
                    out.push_str("#else\n");
                    render(blocks, out);
                }
                out.push_str("#endif\n");
            }
            Block::Stray(line) => {
                out.push_str(line);
                out.push('\n');
            }
            Block::InString(cond) => out.push_str(&format!("let s = \"\"\"\n#if {cond}\n\"\"\"\n")),
            Block::InComment(cond) => out.push_str(&format!("(*\n#if {cond}\n*)\n")),
            Block::Line(number) => out.push_str(&format!("#line {number} \"f.fs\"\n")),
        }
    }
}

fn arb_program() -> impl Strategy<Value = String> {
    prop::collection::vec(arb_block(), 0..5).prop_map(|blocks| {
        let mut s = String::new();
        render(&blocks, &mut s);
        s
    })
}

fn arb_symbols() -> impl Strategy<Value = HashSet<String>> {
    prop::collection::hash_set(arb_name(), 0..6)
}

/// Everything the preprocessing of `source` under `symbols` reports, by both
/// drivers and through a parse.
#[derive(Debug, PartialEq)]
struct Preprocessing<'a> {
    swallow: Vec<(Result<Token<'a>, PreprocError>, Range<usize>)>,
    swallow_record: Preprocessed,
    full_trivia: Vec<(Result<TriviaToken<'a>, PreprocError>, Range<usize>)>,
    full_trivia_queried: BTreeSet<String>,
    elif_directives: Vec<Range<usize>>,
    parse_record: Preprocessed,
    parse_tree: String,
}

fn preprocessing<'a>(source: &'a str, symbols: &HashSet<String>) -> Preprocessing<'a> {
    let mut full = lex_with_symbols_full_trivia(source, symbols);
    let full_trivia = full.by_ref().collect();
    let parse = borzoi_cst::parser::parse_with_symbols(source, symbols);
    Preprocessing {
        swallow: lex_with_symbols(source, symbols).collect(),
        swallow_record: preprocess(source, symbols),
        full_trivia,
        full_trivia_queried: full.queried_symbols().clone(),
        elif_directives: full.elif_directives().to_vec(),
        parse_record: parse.preprocessor.clone(),
        parse_tree: format!("{:#?}", parse.root),
    }
}

/// `Err` naming how the recording fails for `source` under `symbols`, with
/// `other` deciding every name the preprocessing did not ask about.
fn check(source: &str, symbols: &HashSet<String>, other: &HashSet<String>) -> Result<(), String> {
    let first = preprocessing(source, symbols);
    let queried = &first.swallow_record.queried_symbols;
    if queried != &first.full_trivia_queried || queried != &first.parse_record.queried_symbols {
        return Err(format!(
            "the drivers disagree on what they queried: {queried:?}, {:?}, {:?}",
            first.full_trivia_queried, first.parse_record.queried_symbols
        ));
    }
    let agreeing: HashSet<String> = NAMES
        .into_iter()
        .map(str::to_string)
        .filter(|name| {
            if queried.contains(name) {
                symbols.contains(name)
            } else {
                other.contains(name)
            }
        })
        .collect();
    let second = preprocessing(source, &agreeing);
    if first != second {
        return Err(format!(
            "{symbols:?} and {agreeing:?} agree on {queried:?} and preprocess differently"
        ));
    }
    Ok(())
}

/// The property over 512 generated sources.
#[test]
fn a_set_agreeing_on_the_queried_names_preprocesses_alike() {
    let strategy = (arb_program(), arb_symbols(), arb_symbols());
    let mut runner = TestRunner::deterministic();
    let mut failures = Vec::new();
    let mut recorded_line = false;
    for _ in 0..512usize {
        let (text, symbols, other) = strategy
            .new_tree(&mut runner)
            .expect("a generated case")
            .current();
        recorded_line |= !preprocess(&text, &symbols).line_directives.is_empty();
        if let Err(why) = check(&text, &symbols, &other) {
            failures.push(format!("{why}\nsource {text:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    assert!(
        recorded_line,
        "no case recorded a #line directive, so the #line records compared were all empty"
    );
}

/// A condition of any length decides its branch as a short one does, and records what it
/// asked, on the stack that a parse is given.
#[test]
fn a_long_condition_picks_its_branch() {
    let repeats = 100_001;
    // Each asks for `A`, which nothing before it decides.
    let conditions = [
        (format!("{}A", "!".repeat(repeats)), false),
        (
            format!("{}A{}", "(".repeat(repeats), ")".repeat(repeats)),
            true,
        ),
        (
            format!("{}A{}", "!(".repeat(repeats), ")".repeat(repeats)),
            false,
        ),
        (format!("{}A", "B || ".repeat(repeats)), true),
        (format!("{}A", "!B && ".repeat(repeats)), true),
    ];
    let parses = move || {
        let symbols = HashSet::from(["A".to_owned()]);
        for (condition, holds) in conditions {
            let shape = &condition[..6];
            let source = format!(
                "#if {condition}\nlet x = 1\n#elif {condition}\nlet y = 2\n#else\nlet z = 3\n#endif\n"
            );
            let preprocessed = preprocess(&source, &symbols);
            let mut asked = BTreeSet::from(["A".to_owned()]);
            if condition.contains('B') {
                asked.insert("B".to_owned());
            }
            assert_eq!(preprocessed.queried_symbols, asked, "{shape}");
            let parse = parse_with_symbols(&source, &symbols);
            assert!(parse.errors.is_empty(), "{shape}");
            let live = if holds { "x" } else { "z" };
            let tokens = parse.root.descendants_with_tokens();
            let names: Vec<String> = tokens
                .filter_map(|element| element.into_token())
                .filter(|token| token.kind() == SyntaxKind::IDENT_TOK)
                .map(|token| token.text().to_owned())
                .collect();
            assert_eq!(names, [live], "{shape}");
        }
    };
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(parses)
        .unwrap()
        .join()
        .unwrap();
}
