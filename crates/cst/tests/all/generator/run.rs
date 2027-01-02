//! Running a generator (`borzoi_generator::run`), over the small closed language of
//! generators of `borzoi-generator-fixture` ([`Plan`]): each asks for the syntax trees and the
//! bytes of some files in some order, and gives a file made from what it asks for and the answers.
//!
//! What a run must give is computed from the declared files with no generator and no
//! loop ([`expected`]), so it is one value however the generator cuts its requests
//! into rounds and however the answers are listed. The other tests are of generators
//! that are not of the language: ones that never finish, or that give what is no
//! output or no file. [`module`](super::module) runs the same language as WebAssembly.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

use borzoi_cst::directives::preprocess;
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_generator::{
    COMPILED, Declared, Input, InputFile, Language, MAX_INPUT_BYTES, MAX_LINE_BYTES, MAX_ROUNDS,
    Malformed, Output, Refusal, Request, Stopped, Table, Value, run,
};
use borzoi_generator_fixture::{Plan, file_of, step};
use borzoi_print::names::{Ident, LongIdent, ValueRef};
use borzoi_print::tree::{Expr, FileContents, ImplFile, ModuleDecl, ModuleDecls};
use borzoi_print::version::V9_0;
use borzoi_print_wire::File;
use proptest::prelude::*;

use super::message_of;
use super::schema::{self, DOCUMENT, decode};

fn tree_of(input: &str, language: Language) -> Request {
    let input = input.to_owned();
    Request::SyntaxTree { input, language }
}

fn bytes_of(input: &str) -> Request {
    let input = input.to_owned();
    Request::FileBytes { input }
}

/// An F# file.
fn source(text: impl Into<Vec<u8>>, kind: FileKind) -> InputFile {
    InputFile {
        contents: text.into(),
        kind: Some(kind),
    }
}

/// The files the tests declare, and `n` more that are alike.
pub fn declared(n: usize) -> Declared {
    let mut files = BTreeMap::from(
        [
            ("a.fs", "module A\nlet x = 1\n", FileKind::Impl),
            ("sub/b.fs", "type T = { F : int }\n", FileKind::Impl),
            ("b.fsi", "module B\nval x : int\n", FileKind::Sig),
            // Another tree with the symbol than without.
            (
                "if.fs",
                "#if SYMBOL\nlet y = 2\n#else\nlet z = 3 + 4\n#endif\n",
                FileKind::Impl,
            ),
            // F# from 9.0 alone.
            ("null.fs", "let f (s: string | null) = s\n", FileKind::Impl),
            // No F#, for the parser and for the preprocessor.
            ("open.fs", "let x = (1\n", FileKind::Impl),
            ("endif.fs", "let x = 1\n#endif\n", FileKind::Impl),
        ]
        .map(|(input, text, kind)| (input.to_owned(), source(text, kind))),
    );
    // F# by its name, and not UTF-8.
    let latin = source(b"let x = \"\xe9\"\n", FileKind::Impl);
    files.insert("latin.fs".to_owned(), latin);
    // What reads a file as text might lose the byte-order mark, the ends of the lines or the NUL.
    for (input, contents) in [
        ("api.json", &b"{ \"a\": 1 }\n"[..]),
        ("empty", b""),
        ("raw.bin", b"\xef\xbb\xbf\r\n\0\xff\r"),
    ] {
        let contents = contents.to_vec();
        let kind = None;
        files.insert(input.to_owned(), InputFile { contents, kind });
    }
    files.extend((0..n).map(|i| (format!("{i}.fs"), source("let x = 1\n", FileKind::Impl))));
    Declared {
        files,
        symbols: BTreeMap::from([("SYMBOL".to_owned(), true)]),
    }
}

/// Paths a generator of the language asks for: each of the declared files', and ones
/// that lead to a file but are not declared.
const PATHS: &[&str] = &[
    "a.fs",
    "sub/b.fs",
    "b.fsi",
    "if.fs",
    "null.fs",
    "open.fs",
    "endif.fs",
    "latin.fs",
    "api.json",
    "empty",
    "raw.bin",
    "./a.fs",
    "A.fs",
    "",
    concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"),
];

/// [`borzoi_generator_fixture::step`] as the loop calls a generator.
fn native(input: &[u8]) -> Result<Vec<u8>, Stopped> {
    Ok(step(input))
}

/// Why a request has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unanswered {
    Undeclared,
    NotFSharp,
    NotUtf8,
    Unparsed,
}

/// What the generator `plan` must give: the file, or the first of its requests that has no
/// answer, and why.
pub fn expected(plan: &Plan, declared: &Declared) -> Result<File, (Request, Unanswered)> {
    let answer = |ask: &Request| {
        let (input, language) = match ask {
            Request::SyntaxTree { input, language } => (input, Some(language)),
            Request::FileBytes { input } => (input, None),
        };
        let file = declared.files.get(input).ok_or(Unanswered::Undeclared)?;
        let Some(language) = language else {
            return Ok(file.contents.clone());
        };
        let options = ParseOptions {
            file_kind: file.kind.ok_or(Unanswered::NotFSharp)?,
            symbols: &HashSet::from(["SYMBOL".to_owned()]),
            lang: LanguageVersion::from_lang_version_text(language.name()).expect("a version"),
        };
        let text = std::str::from_utf8(&file.contents).map_err(|_| Unanswered::NotUtf8)?;
        let parse = parse_with_options(text, options);
        borzoi_syntax_wire::write(&parse).map_err(|_| Unanswered::Unparsed)
    };
    let answers = plan.asks.iter();
    let answers = answers.map(|ask| answer(ask).map_err(|why| (ask.clone(), why)));
    let answers: Vec<Vec<u8>> = answers.collect::<Result<_, _>>()?;
    let subject = plan.subject();
    let parts = once_and(&subject, &answers);
    Ok(File::V9_0(file_of(parts, plan.nested)))
}

fn once_and<'a>(first: &'a [u8], rest: &'a [Vec<u8>]) -> impl Iterator<Item = &'a [u8]> {
    std::iter::once(first).chain(rest.iter().map(Vec::as_slice))
}

/// `input` with its answers listed from the `by`th on and then the ones before it,
/// the other way about if `by` is odd.
fn relisted(input: &[u8], by: usize) -> Vec<u8> {
    let mut value = decode("Input", input).expect("the host gives an input");
    let schema::Value::Record(fields) = &mut value else {
        panic!("an `Input` is a record");
    };
    let answers = fields.iter_mut().find(|(name, _)| name == "answers");
    let Some((_, schema::Value::List(answers))) = answers else {
        panic!("`answers` is a list");
    };
    let by_length = by % answers.len().max(1);
    answers.rotate_left(by_length);
    if by % 2 == 1 {
        answers.reverse();
    }
    value.encoded()
}

pub fn plan() -> impl Strategy<Value = Plan> {
    let language = || prop::sample::select(&Language::ALL[..]);
    // With no language, the file's bytes are asked for.
    let ask = (
        prop::sample::select(PATHS),
        prop_oneof![language().prop_map(Some), Just(None)],
    );
    // Most plans have an answer to each request, or hardly any would end in a file. Every
    // version can read the first four files.
    let good = prop_oneof![
        (0..4_usize, language()).prop_map(|(i, language)| (PATHS[i], Some(language))),
        (0..11_usize).prop_map(|i| (PATHS[i], None)),
    ];
    let asks = prop_oneof![
        prop::collection::vec(good, 0..8),
        prop::collection::vec(ask, 0..8),
    ];
    let rounds = prop::collection::vec(1..5_usize, 1..4);
    let rest = super::any_value();
    (asks, rounds, any::<bool>(), 0..4_usize, rest).prop_map(
        |(asks, rounds, again, nested, rest)| Plan {
            asks: asks
                .into_iter()
                .map(|(input, language)| match language {
                    Some(language) => tree_of(input, language),
                    None => bytes_of(input),
                })
                .collect(),
            rounds,
            again,
            nested,
            rest,
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Determinism and containment. A run gives what [`expected`] says, whatever the
    /// rounds and the order of the answers, and that is made from declared files
    /// alone; and what it refuses, it refuses for the request that has no answer.
    #[test]
    fn a_run_gives_what_its_requests_and_the_declared_files_say(
        plan in plan(),
        by in 0..20_usize,
    ) {
        let declared = declared(0);
        let step = |input: &[u8]| native(&relisted(input, by));
        let wanted = expected(&plan, &declared);
        let refusal = match run(step, plan.parameters(), &declared) {
            Ok(file) => {
                prop_assert_eq!(Ok(file), wanted);
                return Ok(());
            }
            Err(refusal) => refusal,
        };
        let Err((ask, why)) = wanted else {
            return Err(TestCaseError::fail(format!("{refusal:?}, and not a file")));
        };
        let (Request::SyntaxTree { input, .. } | Request::FileBytes { input }) = &ask;
        let input = input.clone();
        match refusal {
            Refusal::Unparsed { input, language, errors } => {
                prop_assert_eq!((tree_of(&input, language), Unanswered::Unparsed), (ask, why));
                prop_assert!(errors.parser.len() + errors.preprocessor.len() > 0);
            }
            refusal => prop_assert_eq!(refusal, match why {
                Unanswered::Undeclared => Refusal::Undeclared(input),
                Unanswered::NotFSharp => Refusal::NotFSharp(input),
                Unanswered::NotUtf8 => Refusal::NotUtf8(input),
                Unanswered::Unparsed => return Err(TestCaseError::fail("it does not parse")),
            }),
        }
    }

    /// Replay. Each call has every answer that the one before had, unchanged, and some
    /// that it asked for; so a generator that is given all of the answers at once goes
    /// straight to the end.
    #[test]
    fn a_call_has_the_answers_of_every_call_before(plan in plan()) {
        let calls = RefCell::new(Vec::new());
        let recorded = |bytes: &[u8]| {
            let output = step(bytes);
            calls.borrow_mut().push((bytes.to_vec(), output.clone()));
            Ok(output)
        };
        let answer = run(recorded, plan.parameters(), &declared(0));
        let calls = calls.into_inner();
        let read: Vec<(Input, Output)> = calls
            .iter()
            .map(|(i, o)| (Input::read(i).unwrap(), Output::read(o).unwrap()))
            .collect();
        prop_assert!(read[0].0.answers.is_empty());
        for pair in read.windows(2) {
            let [(before, output), (after, _)] = pair else { unreachable!() };
            let Output::Need(first, rest) = output else {
                panic!("called again after {output:?}");
            };
            let mut wanted: Vec<&Request> = before.answers.keys().chain([first]).chain(rest).collect();
            wanted.sort();
            wanted.dedup();
            prop_assert_eq!(after.answers.keys().collect::<Vec<_>>(), wanted);
            prop_assert!(before.answers.iter().all(|(ask, answer)| after.answers[ask] == *answer));
            prop_assert_eq!(&before.parameters, &after.parameters);
        }
        for (input, output) in &calls {
            prop_assert_eq!(&step(input), output);
        }
        if answer.is_ok() {
            let mut input = read.last().unwrap().0.clone();
            let at_once = Plan { rounds: vec![plan.asks.len().max(1)], ..plan };
            input.parameters = at_once.parameters();
            prop_assert_eq!(&step(&input.write()), &calls.last().unwrap().1);
        }
    }

    /// The edge. What a generator gives for its file is a file if the print wire's
    /// reader says so, and is refused for the reader's reason if not.
    #[test]
    fn a_file_is_given_only_if_its_tree_is_one(at in 0..200_usize, byte in any::<u8>()) {
        let good = file_of([&b"1"[..], b"2"], 0);
        let mut bytes = borzoi_print_wire::write(&good).unwrap();
        let at = at % bytes.len();
        bytes[at] = byte;
        let given = run(|_| Ok(Output::Done(bytes.clone()).write()), Table::new(), &declared(0));
        prop_assert_eq!(given, borzoi_print_wire::read(&bytes).map_err(Refusal::File));
    }
}

/// The symbols that a drawn file asks about, and a few of the values they may be given.
const SYMBOLS: [&str; 3] = ["A", "B", "C"];

/// The condition of an `#if`, over [`SYMBOLS`] and [`COMPILED`].
fn condition() -> impl Strategy<Value = String> {
    let symbol = prop::sample::select(&["A", "B", "C", COMPILED][..]);
    symbol
        .prop_map(str::to_owned)
        .prop_recursive(3, 8, 2, |inner| {
            prop_oneof![
                inner.clone().prop_map(|c| format!("!({c})")),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| format!("({a}) && ({b})")),
                (inner.clone(), inner).prop_map(|(a, b)| format!("({a}) || ({b})")),
            ]
        })
}

/// Declarations, each of its own name, some of them inside conditions.
fn conditional_file() -> impl Strategy<Value = String> {
    let leaf = Just("let x# = 1\n".to_owned());
    let nested = leaf.prop_recursive(3, 12, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone()).prop_map(|(a, b)| a + &b),
            (condition(), inner.clone()).prop_map(|(c, a)| format!("#if {c}\n{a}#endif\n")),
            (condition(), inner.clone(), inner)
                .prop_map(|(c, a, b)| format!("#if {c}\n{a}#else\n{b}#endif\n")),
        ]
    });
    nested.prop_map(|text| {
        let parts = text.split('#').enumerate();
        // A `#` that starts no directive stands for a number.
        let parts = parts.map(|(i, part)| match part {
            _ if i == 0 => part.to_owned(),
            part if part.starts_with(' ') => format!("{i}{part}"),
            part => format!("#{part}"),
        });
        parts.collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// No symbol is assumed. What is refused is exactly the symbols that the file's conditions
    /// ask about and that have no value; and a tree that is given is the tree whatever those
    /// with none are. The file's bytes are given whatever it asks about.
    #[test]
    fn a_tree_does_not_depend_on_a_symbol_with_no_value(
        text in conditional_file(),
        assigned in prop::array::uniform3(any::<Option<bool>>()),
    ) {
        let answer_to = |ask: Request, assigned: [Option<bool>; 3]| {
            let values = SYMBOLS.into_iter().zip(assigned);
            let symbols = values.filter_map(|(name, value)| Some((name.to_owned(), value?)));
            let file = source(text.clone(), FileKind::Impl);
            let declared = Declared {
                files: BTreeMap::from([("a.fs".to_owned(), file)]),
                symbols: symbols.collect(),
            };
            let plan = Plan {
                asks: vec![ask],
                rounds: vec![1],
                again: false,
                nested: 0,
                rest: Value::Boolean(false),
            };
            (run(native, plan.parameters(), &declared), plan.subject())
        };
        let answer = |assigned| answer_to(tree_of("a.fs", Language::V9_0), assigned).0;
        let (bytes, subject) = answer_to(bytes_of("a.fs"), assigned);
        let of_bytes = file_of([&subject, text.as_bytes()], 0);
        prop_assert_eq!(bytes, Ok(File::V9_0(of_bytes)));
        // Each way to give the symbols with no value one.
        let completed = (0..8_usize).filter_map(|bits| {
            let values = std::array::from_fn(|i| Some(bits & (1 << i) != 0));
            let agrees = std::iter::zip(assigned, values).all(|(a, v)| a.is_none() || a == v);
            agrees.then_some(values)
        });
        let values = SYMBOLS.into_iter().zip(assigned);
        let defined = values.filter_map(|(name, value)| (value == Some(true)).then_some(name));
        let defined = defined.chain([COMPILED]).map(str::to_owned).collect();
        let asked = preprocess(&text, &defined).queried_symbols;
        let has_none = |name: &String| {
            let i = SYMBOLS.iter().position(|symbol| symbol == name);
            i.is_some_and(|i| assigned[i].is_none())
        };
        let unassigned: Vec<String> = asked.into_iter().filter(has_none).collect();
        match answer(assigned) {
            Ok(file) => {
                prop_assert!(unassigned.is_empty(), "{:?} of:\n{}", unassigned, text);
                for values in completed {
                    let given = answer(values);
                    prop_assert_eq!(given.as_ref(), Ok(&file), "{:?} of:\n{}", values, text);
                }
            }
            Err(Refusal::Unassigned { input, symbols }) => {
                prop_assert_eq!(input, "a.fs");
                prop_assert!(!symbols.is_empty());
                prop_assert_eq!(symbols, unassigned, "{}", text);
            }
            Err(other) => prop_assert!(false, "{other} of:\n{text}"),
        }
    }
}

/// What a file is read under: `COMPILED` whatever is said of it, a symbol by its value, and
/// one with no value not at all.
#[test]
fn a_symbol_with_no_value_is_refused_by_name() {
    let ask = |text: &str, symbols: &[(&str, bool)]| {
        let file = source(text, FileKind::Impl);
        let symbols = symbols
            .iter()
            .map(|(name, value)| ((*name).to_owned(), *value));
        let declared = Declared {
            files: BTreeMap::from([("a.fs".to_owned(), file)]),
            symbols: symbols.collect(),
        };
        let asks = |_, _: &Input| Output::Need(tree_of("a.fs", Language::V9_0), Vec::new());
        refused(asks, &declared)
    };
    // With the answer given, there is nothing new.
    let given = (Refusal::NothingNew, 2);
    // A file that parses only if the symbol is defined.
    let only_if = |symbol| format!("#if {symbol}\nlet x = 1\n#else\nlet x = (\n#endif\n");
    assert_eq!(ask(&only_if("COMPILED"), &[]), given);
    assert_eq!(ask(&only_if("COMPILED"), &[("COMPILED", false)]), given);
    assert_eq!(ask(&only_if("A"), &[("A", true)]), given);
    let (refusal, _) = ask(&only_if("A"), &[("A", false)]);
    assert!(matches!(refusal, Refusal::Unparsed { .. }), "{refusal}");

    let says = |text: &str| ask(text, &[("a", true)]).0.to_string();
    assert_eq!(
        says(&only_if("A")),
        "the input \"a.fs\" asks whether A is defined, and the project does not say"
    );
    assert_eq!(
        says("#if B || A\n#endif\n"),
        "the input \"a.fs\" asks whether A, B are defined, and the project does not say"
    );
}

/// The plans drawn are not all of one kind: some end in a file after several rounds,
/// and some are refused for each reason.
#[test]
fn the_plans_drawn_end_in_every_way() {
    use proptest::strategy::ValueTree;
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..400 {
        let plan = plan().new_tree(&mut runner).unwrap().current();
        let mut calls = 0;
        let counted = |input: &[u8]| {
            calls += 1;
            native(input)
        };
        let end = match run(counted, plan.parameters(), &declared(0)) {
            Ok(_) => "a file",
            Err(Refusal::Undeclared(_)) => "undeclared",
            Err(Refusal::Unparsed { .. }) => "unparsed",
            Err(Refusal::NotFSharp(_)) => "not F#",
            Err(Refusal::NotUtf8(_)) => "not UTF-8",
            Err(other) => panic!("{other}"),
        };
        *seen.entry(end).or_default() += 1;
        if end == "a file" && calls > 2 {
            *seen.entry("a file after rounds").or_default() += 1;
        }
        let kind = |ask: &Request| matches!(ask, Request::FileBytes { .. });
        if end == "a file" && plan.asks.iter().any(kind) && !plan.asks.iter().all(kind) {
            *seen.entry("a file from trees and bytes").or_default() += 1;
        }
    }
    assert_eq!(seen.len(), 7, "{seen:?}");
}

/// Runs `step` and gives the refusal, and how many times it was called.
fn refused(mut step: impl FnMut(usize, &Input) -> Output, declared: &Declared) -> (Refusal, usize) {
    let mut calls = 0;
    let counted = |input: &[u8]| {
        calls += 1;
        Ok(step(calls, &Input::read(input).unwrap()).write())
    };
    let refusal = run(counted, Table::new(), declared).expect_err("no file");
    (refusal, calls)
}

/// Bounds. One that asks for the same for ever is refused as soon as it does, and one
/// that asks for something new for ever at the bound.
#[test]
fn a_generator_that_never_finishes_is_refused() {
    assert!(DOCUMENT.contains(&format!("after the {MAX_ROUNDS}th call")));

    for ask in [tree_of("a.fs", Language::V9_0), bytes_of("a.fs")] {
        let same = |_, _: &Input| Output::Need(ask.clone(), Vec::new());
        assert_eq!(refused(same, &declared(0)), (Refusal::NothingNew, 2));
    }

    // A few more things to ask for than there are rounds: each file's tree at every version,
    // and its bytes.
    let of_each = Language::ALL.len() + 1;
    let declared = declared(MAX_ROUNDS / of_each + 1);
    let nth = |n: usize| {
        let input = format!("{}.fs", n / of_each);
        match Language::ALL.get(n % of_each) {
            Some(language) => tree_of(&input, *language),
            None => bytes_of(&input),
        }
    };
    let new = |call, _: &Input| Output::Need(nth(call - 1), Vec::new());
    assert_eq!(
        refused(new, &declared),
        (Refusal::TooManyRounds, MAX_ROUNDS)
    );

    // What the last call asks for is not looked for: there is no call to give it to.
    let undeclared_at_last = |call, _: &Input| {
        let ask = if call == MAX_ROUNDS {
            tree_of("no.fs", Language::V9_0)
        } else {
            nth(call - 1)
        };
        Output::Need(ask, Vec::new())
    };
    assert_eq!(
        refused(undeclared_at_last, &declared),
        (Refusal::TooManyRounds, MAX_ROUNDS)
    );

    // The last round there may be is one to finish in.
    let one_at_a_time = |asks| Plan {
        asks: (0..asks).map(nth).collect(),
        rounds: vec![1],
        again: false,
        nested: 0,
        rest: Value::Boolean(false),
    };
    let most = one_at_a_time(MAX_ROUNDS - 1).parameters();
    assert!(run(native, most, &declared).is_ok());
    let more = one_at_a_time(MAX_ROUNDS).parameters();
    let ended = run(native, more, &declared);
    assert_eq!(ended, Err(Refusal::TooManyRounds));
}

/// Unknown kinds. A request or a result the host has no name for ends the run, by that
/// name, though what stands beside it is known.
#[test]
fn an_unknown_kind_ends_the_run() {
    let known: &[u8] = b"\x0bsyntax-tree\x04a.fs\x039.0";
    for (bytes, ty, name) in [
        (
            message_of(&[b"\x04need\x02", known, b"\x07type-of\x04a.fs"]),
            "Request",
            "type-of",
        ),
        (message_of(&[b"\x05defer\x00"]), "Result", "defer"),
    ] {
        let refusal =
            run(|_| Ok(bytes.clone()), Table::new(), &declared(0)).expect_err("a refusal");
        let Refusal::Malformed(error) = &refusal else {
            panic!("{refusal}");
        };
        let name = name.to_owned();
        assert!(refusal.to_string().contains(&name), "{refusal}");
        assert_eq!(error.why, Malformed::Unknown { ty, name });
    }
}

/// The edge, by the name of the node: `x` as a name, with a line break in its place.
#[test]
fn a_tree_the_constructors_refuse_is_refused_naming_the_node() {
    let name = LongIdent::single(Ident::new("x").unwrap());
    let decls = vec![ModuleDecl::Expr(Expr::Name(ValueRef::Plain(name)))];
    let file: ImplFile<V9_0> =
        ImplFile::from(FileContents::AnonModule(ModuleDecls::new(decls).unwrap()));
    let mut bytes = borzoi_print_wire::write(&file).unwrap();
    assert_eq!(bytes.last(), Some(&b'x'));
    *bytes.last_mut().unwrap() = b'\n';
    let (refusal, _) = refused(|_, _| Output::Done(bytes.clone()), &declared(0));
    let said = refusal.to_string();
    assert!(matches!(refusal, Refusal::File(_)), "{said}");
    assert!(
        said.contains("file.contents.AnonModule.decls[0].Expr.expr.Name.name.Plain.path"),
        "{said}"
    );
}

/// What each other refusal says is what whoever reads it needs to know.
#[test]
fn a_refusal_says_why() {
    let says = |output: Output| refused(|_, _| output.clone(), &declared(0)).0.to_string();
    let asks = |input, language| says(Output::Need(tree_of(input, language), Vec::new()));
    assert_eq!(
        says(Output::Refuse("no record".to_owned())),
        "the generator refuses: no record"
    );
    let undeclared = asks("./a.fs", Language::V9_0);
    assert!(undeclared.contains("\"./a.fs\""), "{undeclared}");
    let bytes = says(Output::Need(bytes_of("./a.fs"), Vec::new()));
    assert_eq!(bytes, undeclared);
    for (input, is_not) in [("api.json", "an F# file"), ("latin.fs", "UTF-8")] {
        assert_eq!(
            asks(input, Language::V9_0),
            format!("the generator requested the syntax tree of {input:?}, which is not {is_not}")
        );
    }
    for (input, language, name) in [
        ("null.fs", Language::V8_0, "8.0"),
        ("open.fs", Language::V11_0, "11.0"),
        ("endif.fs", Language::V9_0, "9.0"),
    ] {
        let said = asks(input, language);
        let start = format!("the input {input:?} is not F# {name}: ");
        assert!(
            said.starts_with(&start) && said.contains(", at byte "),
            "{said}"
        );
    }
}

/// No file longer than the bound is given, whichever way it is asked for, and the refusal names
/// it. Nor does the parser take a tree of any height, on the stack that [`run`] asks for.
#[test]
fn a_file_that_is_too_long_or_too_deep_is_refused() {
    let ends_for = |ask: Request, text: String| {
        let file = source(text, FileKind::Impl);
        let files = BTreeMap::from([("big.fs".to_owned(), file)]);
        let symbols = BTreeMap::from([("A".to_owned(), false)]);
        let declared = Declared { files, symbols };
        let on_its_stack = move || refused(|_, _| Output::Need(ask.clone(), Vec::new()), &declared);
        std::thread::Builder::new()
            .stack_size(borzoi_print_wire::STACK_BYTES)
            .spawn(on_its_stack)
            .unwrap()
            .join()
            .unwrap()
    };
    let tree = || tree_of("big.fs", Language::V9_0);
    let ends = |text| ends_for(tree(), text);
    let megabytes = MAX_INPUT_BYTES >> 20;
    assert!(DOCUMENT.contains(&format!("longer than {megabytes} MiB")));
    for ask in [tree(), bytes_of("big.fs")] {
        let (long, _) = ends_for(ask, " ".repeat(MAX_INPUT_BYTES + 1));
        assert_eq!(long, Refusal::TooLong("big.fs".to_owned()));
        assert!(long.to_string().contains("\"big.fs\""), "{long}");
    }
    let (longest, calls) = ends_for(bytes_of("big.fs"), " ".repeat(MAX_INPUT_BYTES));
    assert_eq!((longest, calls), (Refusal::NothingNew, 2));

    assert!(DOCUMENT.contains("a line longer than 4,194,303 bytes"));
    for end in ["\n", "\r\n"] {
        let line = |length| format!("let x = 1{end}{}{end}let y = 2{end}", " ".repeat(length));
        // With the answer given, there is nothing new.
        assert_eq!(ends(line(MAX_LINE_BYTES)), (Refusal::NothingNew, 2));
        let (long, _) = ends(line(MAX_LINE_BYTES + 1));
        let input = "big.fs".to_owned();
        assert_eq!(long, Refusal::LineTooLong { input, line: 2 });
        assert!(long.to_string().contains("4194303"), "{long}");
    }

    let nested = 20_000;
    let (tall, _) = ends(format!(
        "let x = {}1{}\n",
        "(".repeat(nested),
        ")".repeat(nested)
    ));
    assert!(matches!(tall, Refusal::Unparsed { .. }), "{tall}");

    // It takes a condition of any length: with the answer given, there is nothing new.
    let nested = 300_000;
    let condition = format!("{}A{}", "!(".repeat(nested), ")".repeat(nested));
    let (given, calls) = ends(format!("#if {condition}\nlet x = 1\n#endif\n"));
    assert_eq!((given, calls), (Refusal::NothingNew, 2));
}

/// A file nested as deep as the print wire may be is given, on the stack that
/// [`run`] asks for.
#[test]
fn a_deep_file_is_given_on_the_stack_the_loop_asks_for() {
    let mut expr = Expr::Null;
    // A declaration is a level as well.
    for _ in 2..borzoi_print_wire::MAX_DEPTH {
        expr = Expr::Lazy(Box::new(expr));
    }
    let run_it = move || {
        let decls = ModuleDecls::new(vec![ModuleDecl::Expr(expr)]).unwrap();
        let file: ImplFile<V9_0> = ImplFile::from(FileContents::AnonModule(decls));
        let bytes = borzoi_print_wire::write(&file).unwrap();
        let given = run(
            |_| Ok(Output::Done(bytes.clone()).write()),
            Table::new(),
            &declared(0),
        );
        assert_eq!(given, Ok(File::V9_0(file)));
    };
    std::thread::Builder::new()
        .stack_size(borzoi_print_wire::STACK_BYTES)
        .spawn(run_it)
        .unwrap()
        .join()
        .unwrap();
}
