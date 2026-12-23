//! A preprocessing depends on its symbol set only through the names it asked
//! about (`Preprocessed::queried_symbols`).
//!
//! The driver reads its set through one query, which records the name. So a
//! set that agrees with another on every name the preprocessing under it
//! queried must preprocess the source the same way: the same streams from
//! both drivers, the same errors, `#line` record and feature-checked `#elif`
//! spans, the same parse tree, and the same queried names. This file holds the
//! recording to that over every source its generator draws, a closed language
//! of directive sources, and over those sources changed by the hostile source
//! mutations (`hostile::source`): each once, in [`enumerated_cases`], and then
//! mixed into the generated cases at `hostile::RATE`. The two symbol sets vary
//! the names tools define (`EDITING`, `COMPILED`, `INTERACTIVE`), which only
//! the mutations query, as they vary the generator's own.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use borzoi_cst::directives::{
    PreprocError, Preprocessed, TriviaToken, lex_with_symbols, lex_with_symbols_full_trivia,
    preprocess,
};
use borzoi_cst::lexer::Token;
use borzoi_oracle_harness::hostile::source::{self, Mutation};
use borzoi_oracle_harness::hostile::{self, Dimension, Entry, coverage};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

/// The names conditions read: enough that some appear only where a branch is
/// dead under a given set.
const NAMES: [&str; 6] = ["A", "B", "C", "D", "E", "F"];

/// The names some tool defines and another does not, which the hostile source
/// mutations query (`hostile::Dimension::ToolDefine`).
const TOOL_NAMES: [&str; 3] = ["EDITING", "COMPILED", "INTERACTIVE"];

/// Every name a symbol set holds or leaves out.
fn all_names() -> impl Iterator<Item = &'static str> {
    NAMES.into_iter().chain(TOOL_NAMES)
}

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
    let names: Vec<&'static str> = all_names().collect();
    prop::collection::hash_set(
        proptest::sample::select(names).prop_map(str::to_string),
        0..9,
    )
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
    let agreeing: HashSet<String> = all_names()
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

/// The command that regenerates the census's manifest.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --test all \
     preprocessor_queried_symbols::";

/// The hostile mutations a case may draw. The not-UTF-8 entry of
/// `Dimension::NotText` is left out, as the preprocessor reads `&str` and
/// no such text reaches it; the dimension's NUL entry is UTF-8 and stays.
fn mutations() -> Vec<Entry<Mutation>> {
    source::alphabet()
        .entries()
        .iter()
        .filter(
            |e| !matches!(e.value, Mutation::Append(bytes) if std::str::from_utf8(bytes).is_err()),
        )
        .cloned()
        .collect()
}

/// `text` changed by `entry`, which is UTF-8 by [`mutations`].
fn mutated(text: &str, entry: &Entry<Mutation>) -> String {
    String::from_utf8(entry.value.apply(text)).expect("mutations() keeps UTF-8 results only")
}

/// One case: a source, the symbol set it is preprocessed under, the set that
/// decides the names that preprocessing did not query, and the hostile
/// dimensions mixed into the source.
struct Case {
    text: String,
    symbols: HashSet<String>,
    other: HashSet<String>,
    hostile: BTreeSet<Dimension>,
    /// Whether the case is one of [`enumerated_cases`], whose mutation's
    /// tool-defined names must be queried.
    enumerated: bool,
}

/// Each hostile mutation once, applied to a generated source and checked
/// under the empty set against every name and every name against the empty
/// set, so each name the mutation adds is defined in one run and not in the
/// other.
fn enumerated_cases(runner: &mut TestRunner) -> Vec<Case> {
    let every: HashSet<String> = all_names().map(str::to_string).collect();
    mutations()
        .iter()
        .flat_map(|entry| {
            let text = mutated(
                &arb_program()
                    .new_tree(runner)
                    .expect("a generated program")
                    .current(),
                entry,
            );
            [
                (HashSet::new(), every.clone()),
                (every.clone(), HashSet::new()),
            ]
            .map(|(symbols, other)| Case {
                text: text.clone(),
                symbols,
                other,
                hostile: BTreeSet::from([entry.dimension]),
                enumerated: true,
            })
        })
        .collect()
}

/// `n` generated cases, one in `hostile::RATE` changed by a hostile mutation
/// drawn evenly from those of bounded size: the long runs are enumerated
/// only, as each case preprocesses its text several times over.
fn generated_cases(runner: &mut TestRunner, n: usize) -> Vec<Case> {
    let mixable: Vec<Entry<Mutation>> = mutations()
        .into_iter()
        .filter(|e| e.dimension != Dimension::LongRun)
        .collect();
    let strategy = (arb_program(), arb_symbols(), arb_symbols(), any::<u64>());
    (0..n)
        .map(|_| {
            let (text, symbols, other, entropy) = strategy
                .new_tree(runner)
                .expect("a generated case")
                .current();
            match hostile::sample(&mixable, entropy) {
                Some(entry) => Case {
                    text: mutated(&text, entry),
                    symbols,
                    other,
                    hostile: BTreeSet::from([entry.dimension]),
                    enumerated: false,
                },
                None => Case {
                    text,
                    symbols,
                    other,
                    hostile: BTreeSet::new(),
                    enumerated: false,
                },
            }
        })
        .collect()
}

/// The property over each hostile mutation and 512 generated sources.
#[test]
fn a_set_agreeing_on_the_queried_names_preprocesses_alike() {
    let census = coverage::open(file!(), "queried_symbols", &[]);
    let mut runner = TestRunner::deterministic();
    let mut cases = enumerated_cases(&mut runner);
    cases.extend(generated_cases(&mut runner, 512));
    let mut failures = Vec::new();
    let mut recorded_line = false;
    let mut mixed = 0usize;
    for case in &cases {
        let record = preprocess(&case.text, &case.symbols);
        recorded_line |= !record.line_directives.is_empty();
        // Not vacuous: an enumerated mutation's `#if` on a tool-defined name
        // is live, so the name is queried and varies between the two runs. A
        // generated source ending in a dead branch would hide it.
        // (A lookalike's `#if` is in a string, and is no directive.)
        if case.enumerated
            && case
                .hostile
                .iter()
                .any(|d| matches!(d, Dimension::ToolDefine | Dimension::ScriptDirective))
        {
            for name in TOOL_NAMES {
                if case.text.contains(&format!("\n#if {name}\n")) {
                    assert!(
                        record.queried_symbols.contains(name),
                        "{name} is not queried under {:?}: its `#if` is dead in {:?}",
                        case.symbols,
                        &case.text[..case.text.len().min(400)]
                    );
                }
            }
        }
        mixed += usize::from(!case.hostile.is_empty());
        let outcome = match check(&case.text, &case.symbols, &case.other) {
            Ok(()) => "preprocesses alike",
            Err(why) => {
                failures.push(format!(
                    "{why}\nhostile {:?}\nsource {:?}",
                    case.hostile,
                    &case.text[..case.text.len().min(400)]
                ));
                "differs"
            }
        };
        census.reached(&case.hostile, outcome);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    assert!(
        recorded_line,
        "no case recorded a #line directive, so the #line records compared were all empty"
    );
    assert!(
        mixed > 0 && mixed < cases.len(),
        "{mixed} of {} cases are hostile",
        cases.len()
    );
    census.finish(REGENERATE);
}
