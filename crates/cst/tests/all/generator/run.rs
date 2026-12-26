//! Running a generator (`borzoi_generator::run`), over a small closed language of
//! generators ([`Plan`]): each asks for the syntax trees of some files in some order,
//! and gives a file made from its parameters and the answers.
//!
//! What a run must give is computed from the declared files with no generator and no
//! loop ([`expected`]), so it is one value however the generator cuts its requests
//! into rounds and however the answers are listed. The other tests are of generators
//! that are not of the language: ones that never finish, or that give what is no
//! output or no file.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_generator::{
    Declared, Input, Language, MAX_ROUNDS, MAX_SOURCE_BYTES, Malformed, Output, Refusal, Request,
    SourceFile, run,
};
use borzoi_print::names::{Ident, LongIdent};
use borzoi_print::tree::{Const, Expr, ImplFile, ModuleDecl, ModuleDecls};
use borzoi_print::version::V9_0;
use borzoi_print_wire::File;
use proptest::prelude::*;

use super::message_of;
use super::schema::{DOCUMENT, Value, decode};

fn tree_of(path: &str, language: Language) -> Request {
    let path = path.to_owned();
    Request::SyntaxTree { path, language }
}

/// The files the tests declare, and `n` more that are alike.
fn declared(n: usize) -> Declared {
    let file = |text: &str, kind| SourceFile {
        text: text.to_owned(),
        kind,
    };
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
        .map(|(path, text, kind)| (path.to_owned(), file(text, kind))),
    );
    files.extend((0..n).map(|i| (format!("{i}.fs"), file("let x = 1\n", FileKind::Impl))));
    Declared {
        files,
        symbols: HashSet::from(["SYMBOL".to_owned()]),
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
    "./a.fs",
    "A.fs",
    "",
    concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"),
];

/// A generator of the language.
#[derive(Debug, Clone)]
struct Plan {
    /// What it asks for, in order. One request may stand twice.
    asks: Vec<Request>,
    /// How many of `asks` it asks for at a time, over and over.
    rounds: Vec<usize>,
    /// Whether each time it asks for those it has the answers to as well.
    again: bool,
}

/// A file of an expression for each of `parts`: how many bytes it is, and their hash.
fn file_of<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> ImplFile<V9_0> {
    let decl = |part: &[u8]| {
        let hash = part.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        let text = format!("{} {hash:x}", part.len());
        ModuleDecl::Expr(Expr::Const(Const::String(text)))
    };
    let decls = parts.into_iter().map(decl).collect();
    ImplFile::AnonModule(ModuleDecls::new(decls).expect("expressions"))
}

impl Plan {
    fn step(&self, input: &[u8]) -> Vec<u8> {
        let input = Input::read(input).expect("the host gives an input");
        let mut asked = 0;
        for size in self.rounds.iter().cycle() {
            let from = if self.again { 0 } else { asked };
            if asked == self.asks.len() {
                break;
            }
            asked = (asked + size).min(self.asks.len());
            let round = &self.asks[from..asked];
            if round.iter().any(|ask| !input.answers.contains_key(ask)) {
                return Output::Need(round[0].clone(), round[1..].to_vec()).write();
            }
        }
        let answers = self.asks.iter().map(|ask| input.answers[ask].as_slice());
        let file = file_of([input.parameters.as_slice()].into_iter().chain(answers));
        Output::Done(borzoi_print_wire::write(&file).expect("a shallow file")).write()
    }
}

/// What a generator that asks for `asks` must give: the file, or the first of `asks`
/// that has no answer and whether that is because it is not declared.
fn expected(
    asks: &[Request],
    parameters: &[u8],
    declared: &Declared,
) -> Result<File, (Request, bool)> {
    let answer = |ask: &Request| {
        let Request::SyntaxTree { path, language } = ask;
        let file = declared.files.get(path).ok_or((ask.clone(), true))?;
        let options = ParseOptions {
            file_kind: file.kind,
            symbols: &declared.symbols,
            lang: LanguageVersion::from_lang_version_text(language.name()).expect("a version"),
        };
        let parse = parse_with_options(&file.text, options);
        borzoi_syntax_wire::write(&parse).map_err(|_| (ask.clone(), false))
    };
    let answers: Vec<Vec<u8>> = asks.iter().map(answer).collect::<Result<_, _>>()?;
    let parts = once_and(parameters, &answers);
    Ok(File::V9_0(file_of(parts)))
}

fn once_and<'a>(first: &'a [u8], rest: &'a [Vec<u8>]) -> impl Iterator<Item = &'a [u8]> {
    std::iter::once(first).chain(rest.iter().map(Vec::as_slice))
}

/// `input` with its answers listed from the `by`th on and then the ones before it,
/// the other way about if `by` is odd.
fn relisted(input: &[u8], by: usize) -> Vec<u8> {
    let mut value = decode("Input", input).expect("the host gives an input");
    let Value::Record(fields) = &mut value else {
        panic!("an `Input` is a record");
    };
    let answers = fields.iter_mut().find(|(name, _)| name == "answers");
    let Some((_, Value::List(answers))) = answers else {
        panic!("`answers` is a list");
    };
    let by_length = by % answers.len().max(1);
    answers.rotate_left(by_length);
    if by % 2 == 1 {
        answers.reverse();
    }
    value.encoded()
}

fn plan() -> impl Strategy<Value = Plan> {
    let ask = (
        prop::sample::select(PATHS),
        prop::sample::select(&Language::ALL[..]),
    );
    // Most plans are of files that every version can read, or hardly any would end in
    // a file.
    let good = (0..4_usize).prop_map(|i| PATHS[i]);
    let good = (good, prop::sample::select(&Language::ALL[..]));
    let asks = prop_oneof![
        prop::collection::vec(good, 0..8),
        prop::collection::vec(ask, 0..8),
    ];
    let rounds = prop::collection::vec(1..5_usize, 1..4);
    (asks, rounds, any::<bool>()).prop_map(|(asks, rounds, again)| Plan {
        asks: asks.into_iter().map(|(path, l)| tree_of(path, l)).collect(),
        rounds,
        again,
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Determinism and containment. A run gives what [`expected`] says, whatever the
    /// rounds and the order of the answers, and that is made from declared files
    /// alone; and what it refuses, it refuses for the request that has no answer.
    #[test]
    fn a_run_gives_what_its_requests_and_the_declared_files_say(
        plan in plan(),
        parameters in prop::collection::vec(any::<u8>(), 0..4),
        by in 0..20_usize,
    ) {
        let declared = declared(0);
        let step = |input: &[u8]| plan.step(&relisted(input, by));
        match (run(step, parameters.clone(), &declared), expected(&plan.asks, &parameters, &declared)) {
            (Ok(file), Ok(wanted)) => prop_assert_eq!(file, wanted),
            (Err(Refusal::Undeclared(path)), Err((Request::SyntaxTree { path: wanted, .. }, true))) => {
                prop_assert_eq!(path, wanted);
            }
            (Err(Refusal::Unparsed { path, language, errors }), Err((wanted, false))) => {
                prop_assert_eq!(tree_of(&path, language), wanted);
                prop_assert!(errors.parser.len() + errors.preprocessor.len() > 0);
            }
            (got, wanted) => prop_assert!(false, "{got:?}, and not {wanted:?}"),
        }
    }

    /// Replay. Each call has every answer that the one before had, unchanged, and some
    /// that it asked for; so a generator that is given all of the answers at once goes
    /// straight to the end.
    #[test]
    fn a_call_has_the_answers_of_every_call_before(plan in plan()) {
        let calls = RefCell::new(Vec::new());
        let step = |bytes: &[u8]| {
            let output = plan.step(bytes);
            calls.borrow_mut().push((bytes.to_vec(), output.clone()));
            output
        };
        let answer = run(step, b"p".to_vec(), &declared(0));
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
            prop_assert_eq!(&plan.step(input), output);
        }
        if answer.is_ok() {
            let (last, done) = calls.last().unwrap();
            let at_once = Plan { rounds: vec![plan.asks.len().max(1)], ..plan };
            prop_assert_eq!(&at_once.step(last), done);
        }
    }

    /// The edge. What a generator gives for its file is a file if the print wire's
    /// reader says so, and is refused for the reader's reason if not.
    #[test]
    fn a_file_is_given_only_if_its_tree_is_one(at in 0..200_usize, byte in any::<u8>()) {
        let good = file_of([&b"1"[..], b"2"]);
        let mut bytes = borzoi_print_wire::write(&good).unwrap();
        let at = at % bytes.len();
        bytes[at] = byte;
        let given = run(|_| Output::Done(bytes.clone()).write(), Vec::new(), &declared(0));
        prop_assert_eq!(given, borzoi_print_wire::read(&bytes).map_err(Refusal::File));
    }
}

/// The plans drawn are not all of one kind: some end in a file after several rounds,
/// and some are refused for each reason.
#[test]
fn the_plans_drawn_end_in_every_way() {
    use proptest::strategy::ValueTree;
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..200 {
        let plan = plan().new_tree(&mut runner).unwrap().current();
        let mut calls = 0;
        let step = |input: &[u8]| {
            calls += 1;
            plan.step(input)
        };
        let end = match run(step, Vec::new(), &declared(0)) {
            Ok(_) => "a file",
            Err(Refusal::Undeclared(_)) => "undeclared",
            Err(Refusal::Unparsed { .. }) => "unparsed",
            Err(other) => panic!("{other}"),
        };
        *seen.entry(end).or_default() += 1;
        if end == "a file" && calls > 2 {
            *seen.entry("a file after rounds").or_default() += 1;
        }
    }
    assert_eq!(seen.len(), 4, "{seen:?}");
}

/// Runs `step` and gives the refusal, and how many times it was called.
fn refused(mut step: impl FnMut(usize, &Input) -> Output, declared: &Declared) -> (Refusal, usize) {
    let mut calls = 0;
    let counted = |input: &[u8]| {
        calls += 1;
        step(calls, &Input::read(input).unwrap()).write()
    };
    let refusal = run(counted, Vec::new(), declared).expect_err("no file");
    (refusal, calls)
}

/// Bounds. One that asks for the same for ever is refused as soon as it does, and one
/// that asks for something new for ever at the bound.
#[test]
fn a_generator_that_never_finishes_is_refused() {
    assert!(DOCUMENT.contains(&format!("after the {MAX_ROUNDS}th call")));

    let same = |_, _: &Input| Output::Need(tree_of("a.fs", Language::V9_0), Vec::new());
    assert_eq!(refused(same, &declared(0)), (Refusal::NothingNew, 2));

    // A few more things to ask for than there are rounds.
    let declared = declared(MAX_ROUNDS / Language::ALL.len() + 1);
    let nth = |n: usize| {
        let language = Language::ALL[n % Language::ALL.len()];
        tree_of(&format!("{}.fs", n / Language::ALL.len()), language)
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
    };
    let most = one_at_a_time(MAX_ROUNDS - 1);
    assert!(run(|input| most.step(input), Vec::new(), &declared).is_ok());
    let more = one_at_a_time(MAX_ROUNDS);
    let ended = run(|input| more.step(input), Vec::new(), &declared);
    assert_eq!(ended, Err(Refusal::TooManyRounds));
}

/// Unknown kinds. A request or a result the host has no name for ends the run, by that
/// name, though what stands beside it is known.
#[test]
fn an_unknown_kind_ends_the_run() {
    let known: &[u8] = b"\x0bsyntax-tree\x04a.fs\x039.0";
    for (bytes, ty, name) in [
        (
            message_of(&[b"\x04need\x02", known, b"\x0afile-bytes\x04a.fs"]),
            "Request",
            "file-bytes",
        ),
        (message_of(&[b"\x05defer\x00"]), "Result", "defer"),
    ] {
        let refusal = run(|_| bytes.clone(), Vec::new(), &declared(0)).expect_err("a refusal");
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
    let decls = vec![ModuleDecl::Expr(Expr::Name(name))];
    let file: ImplFile<V9_0> = ImplFile::AnonModule(ModuleDecls::new(decls).unwrap());
    let mut bytes = borzoi_print_wire::write(&file).unwrap();
    assert_eq!(bytes.last(), Some(&b'x'));
    *bytes.last_mut().unwrap() = b'\n';
    let (refusal, _) = refused(|_, _| Output::Done(bytes.clone()), &declared(0));
    let said = refusal.to_string();
    assert!(matches!(refusal, Refusal::File(_)), "{said}");
    assert!(
        said.contains("file.AnonModule.decls[0].Expr.expr.Name.path"),
        "{said}"
    );
}

/// What each other refusal says is what whoever reads it needs to know.
#[test]
fn a_refusal_says_why() {
    let says = |output: Output| refused(|_, _| output.clone(), &declared(0)).0.to_string();
    let asks = |path, language| says(Output::Need(tree_of(path, language), Vec::new()));
    assert_eq!(
        says(Output::Refuse("no record".to_owned())),
        "the generator refuses: no record"
    );
    let undeclared = asks("./a.fs", Language::V9_0);
    assert!(undeclared.contains("\"./a.fs\""), "{undeclared}");
    for (path, language, name) in [
        ("null.fs", Language::V8_0, "8.0"),
        ("open.fs", Language::V11_0, "11.0"),
        ("endif.fs", Language::V9_0, "9.0"),
    ] {
        let said = asks(path, language);
        let start = format!("{path:?} is not F# {name}: ");
        assert!(
            said.starts_with(&start) && said.contains(", at byte "),
            "{said}"
        );
    }
}

/// The parser takes no file of any length, nor a tree of any height: past either there is
/// a refusal, on the stack that [`run`] asks for.
#[test]
fn a_source_the_parser_does_not_take_is_refused() {
    let ends = |text: String| {
        let ask = tree_of("big.fs", Language::V9_0);
        let kind = FileKind::Impl;
        let files = BTreeMap::from([("big.fs".to_owned(), SourceFile { text, kind })]);
        let symbols = HashSet::new();
        let declared = Declared { files, symbols };
        let on_its_stack = move || refused(|_, _| Output::Need(ask.clone(), Vec::new()), &declared);
        std::thread::Builder::new()
            .stack_size(borzoi_print_wire::STACK_BYTES)
            .spawn(on_its_stack)
            .unwrap()
            .join()
            .unwrap()
    };
    let megabytes = MAX_SOURCE_BYTES >> 20;
    assert!(DOCUMENT.contains(&format!("longer than {megabytes} MiB")));
    let (long, _) = ends(" ".repeat(MAX_SOURCE_BYTES + 1));
    assert_eq!(long, Refusal::TooLong("big.fs".to_owned()));
    assert!(long.to_string().contains("\"big.fs\""), "{long}");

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
        let file: ImplFile<V9_0> = ImplFile::AnonModule(decls);
        let bytes = borzoi_print_wire::write(&file).unwrap();
        let given = run(
            |_| Output::Done(bytes.clone()).write(),
            Vec::new(),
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
