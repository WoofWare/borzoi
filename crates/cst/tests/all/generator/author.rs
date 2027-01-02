//! What a function written with `borzoi-generator-author` does as a generator. That it is
//! exported from a module as the host calls it, [`module`](super::module) holds: the
//! fixture is exported with the library.

use std::collections::{BTreeMap, HashSet};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_generator::{Input, Language, Output, Request, Table, Value};
use borzoi_generator_author::{Given, Stop, step};
use borzoi_print::tree::{Expr, FileContents, ImplFile, ModuleDecl, ModuleDecls};
use borzoi_print::version::V11_0;
use borzoi_syntax_wire::v11;

/// The example in the library's documentation, which has no other test.
#[path = "../../../../generator/author/example.rs"]
mod example;

#[test]
fn the_example_does_what_its_documentation_says() {
    let options = ParseOptions {
        file_kind: FileKind::Impl,
        symbols: &HashSet::new(),
        lang: LanguageVersion::V11_0,
    };
    let source = parse_with_options("namespace A\nnamespace B\n", options);
    let request = Request::SyntaxTree {
        input: "source".to_owned(),
        language: Language::V11_0,
    };
    let answered = |answers| {
        let parameters = Table::new();
        let input = Input {
            parameters,
            answers,
        };
        Output::read(&example::step(&input.write())).expect("an output")
    };
    let asked = answered(BTreeMap::new());
    assert_eq!(asked, Output::Need(request.clone(), Vec::new()));
    let answer = borzoi_syntax_wire::write(&source).unwrap();
    let Output::Done(file) = answered(BTreeMap::from([(request, answer)])) else {
        panic!("a file");
    };
    let file = borzoi_print_wire::read(&file).expect("a file");
    assert_eq!(file.print(), "module Generated\nlet sectionCount = (2UL)\n");
}

/// Straight line. What is asked for and has not been given is the request, what has been
/// given is returned, and what cannot be read is a refusal that names it.
#[test]
fn an_input_is_asked_for_until_it_is_given() {
    let request = |input: &str| Request::SyntaxTree {
        input: input.to_owned(),
        language: Language::V11_0,
    };
    let generate = |given: &Given| {
        let both = [given.syntax_tree("a.fs")?, given.syntax_tree("b.fs")?];
        let count = |file: &v11::File| match file.root() {
            v11::ParsedInput::ImplFile(file) => file.modules().count(),
            v11::ParsedInput::SigFile(_) => 0,
        };
        let counts = both.iter().map(count);
        let counts: Vec<_> = counts.map(|n| n.to_string()).collect();
        let parameters = format!("{:?}", given.parameters());
        Err::<ImplFile<V11_0>, _>(Stop::Refuse(format!("{parameters} {}", counts.join(" "))))
    };
    let answered = |answers: &[(&str, &[u8])]| {
        let answers = answers.iter();
        let input = Input {
            parameters: Table::from([("p".to_owned(), Value::Boolean(true))]),
            answers: answers
                .map(|(input, answer)| (request(input), answer.to_vec()))
                .collect::<BTreeMap<_, _>>(),
        };
        Output::read(&step(&input.write(), generate)).expect("an output")
    };
    let wire = |text| {
        let options = ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang: LanguageVersion::V11_0,
        };
        borzoi_syntax_wire::write(&parse_with_options(text, options)).unwrap()
    };
    let (one, two) = (wire("module A\n"), wire("namespace A\nnamespace B\n"));
    assert_eq!(answered(&[]), Output::Need(request("a.fs"), Vec::new()));
    let first = answered(&[("a.fs", &one)]);
    assert_eq!(first, Output::Need(request("b.fs"), Vec::new()));
    let both = answered(&[("a.fs", &one), ("b.fs", &two)]);
    assert_eq!(
        both,
        Output::Refuse("{\"p\": Boolean(true)} 1 2".to_owned())
    );

    let Output::Refuse(why) = answered(&[("a.fs", &one), ("b.fs", b"no wire")]) else {
        panic!("a refusal");
    };
    assert!(why.starts_with("the syntax tree of \"b.fs\": "), "{why}");
}

/// A file's bytes are asked for as a tree is, and are given as they are. They are another answer
/// than the tree of the same input.
#[test]
fn a_files_bytes_are_asked_for_until_they_are_given() {
    let generate = |given: &Given| {
        let bytes = given.file_bytes("a")?;
        given.syntax_tree("a")?;
        Err::<ImplFile<V11_0>, _>(Stop::Refuse(format!("{bytes:?}")))
    };
    let answered = |answers: &[(Request, &[u8])]| {
        let answers = answers.iter();
        let answers = answers.map(|(request, answer)| (request.clone(), answer.to_vec()));
        let input = Input {
            parameters: Table::new(),
            answers: answers.collect(),
        };
        Output::read(&step(&input.write(), generate)).expect("an output")
    };
    let input = "a".to_owned();
    let bytes = Request::FileBytes {
        input: input.clone(),
    };
    let language = Language::V11_0;
    let tree = Request::SyntaxTree { input, language };
    let options = ParseOptions {
        file_kind: FileKind::Impl,
        symbols: &HashSet::new(),
        lang: LanguageVersion::V11_0,
    };
    let wire = borzoi_syntax_wire::write(&parse_with_options("", options)).unwrap();
    let ask = |request: &Request| Output::Need(request.clone(), Vec::new());
    assert_eq!(answered(&[]), ask(&bytes));
    assert_eq!(answered(&[(tree.clone(), &wire)]), ask(&bytes));
    let contents: &[u8] = &[0xef, 0xbb, 0xbf, 0, 0xff, b'\r', b'\n'];
    for contents in [contents, b""] {
        let given = (bytes.clone(), contents);
        assert_eq!(answered(std::slice::from_ref(&given)), ask(&tree));
        let both = answered(&[given, (tree.clone(), &wire)]);
        assert_eq!(both, Output::Refuse(format!("{contents:?}")));
    }
}

/// Bytes that are no input are answered with a refusal, and so is a file one level too deep
/// for the wire.
#[test]
fn what_is_no_input_or_too_deep_is_refused() {
    let file = |depth| {
        let mut expr = Expr::Null;
        // A declaration is a level as well.
        for _ in 2..depth {
            expr = Expr::Lazy(Box::new(expr));
        }
        ModuleDecls::new(vec![ModuleDecl::Expr(expr)])
            .map(|contents| ImplFile::<V11_0>::from(FileContents::AnonModule(contents)))
    };
    let given = move |input: &[u8], depth| {
        let output = step(input, |_| Ok(file(depth).expect("a file")));
        Output::read(&output).expect("an output")
    };
    let input = Input::default().write();
    assert!(matches!(given(b"no input", 2), Output::Refuse(_)));
    let on_its_stack = move || {
        let most = borzoi_print_wire::MAX_DEPTH;
        assert!(matches!(given(&input, most), Output::Done(_)));
        assert!(matches!(given(&input, most + 1), Output::Refuse(_)));
    };
    std::thread::Builder::new()
        .stack_size(borzoi_print_wire::STACK_BYTES)
        .spawn(on_its_stack)
        .unwrap()
        .join()
        .unwrap();
}
