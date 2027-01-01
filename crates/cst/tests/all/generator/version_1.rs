//! Version 1 of the protocol, as it is in the generators that people have already built.
//!
//! The files in `version_1/` don't change once a Doggerel with version 1 has been released, and
//! these tests hold Doggerel to them. So an accidental change to any of the three formats fails
//! here, with [`WHAT_TO_DO`], and so does a rule that starts to refuse what version 1 allowed.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::FileKind;
use borzoi_generate::{Contents, Manifest, generate};
use borzoi_generator::{Declared, Input, InputFile, Language, Output, Request, Table, Value, run};

use borzoi_oracle_harness::manifest;

use super::module::bytes_of;
use super::schema::{SCHEMA, decode};
use super::{example, variants_in, variants_of_the_grammar};
use crate::print_roundtrip::wire;
use crate::syntax_wire;

const WHAT_TO_DO: &str = "Version 1 of the protocol that generators speak has changed. If a \
    Doggerel with version 1 has been released, then this change stops generators that people have \
    already built from working. Don't update the files in crates/cst/tests/all/generator/version_1: \
    add a version instead. \"Changing a format\" in crates/generator/AGENTS.md says how to do that, \
    how to find out whether version 1 has been released, and what to do if it hasn't been.";

/// Set this to write the files again, which is only right before version 1 is released. It isn't
/// `BORZOI_UPDATE_MANIFESTS`, so that nobody writes these files while updating others.
const UPDATE: &str = "BORZOI_UPDATE_UNRELEASED_PROTOCOL";

#[allow(
    clippy::disallowed_methods,
    reason = "the developer's request to write the files again; not a build's environment"
)]
fn is_update() -> bool {
    std::env::var_os(UPDATE).is_some_and(|value| value == "1")
}

/// The file `name` of version 1. If the developer asks for it, `now` is written there first.
fn frozen(name: &str, now: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    read(name, is_update().then(now))
}

fn read(name: &str, now: Option<Vec<u8>>) -> Vec<u8> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/all/generator/version_1");
    let path = directory.join(name);
    if let Some(now) = now {
        std::fs::write(&path, now).unwrap();
    }
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Holds `text`, which Doggerel printed for a generator of version 1, to the file `name`. The
/// promise doesn't cover the text itself, so this file can change after the release, if it still
/// means the same.
fn is_printed(name: &str, text: &str) {
    let is_update = is_update() || manifest::update_requested();
    let expected = read(name, is_update.then(|| text.into()));
    assert!(
        text.as_bytes() == expected,
        "Doggerel prints another text than {name} for a generator of version 1:\n{text}\n\
         If you changed what the printer writes, and this still means the same, run the test with \
         BORZOI_UPDATE_MANIFESTS=1. Otherwise: {WHAT_TO_DO}"
    );
}

fn frozen_text(name: &str, now: impl FnOnce() -> String) -> String {
    String::from_utf8(frozen(name, || now().into_bytes())).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    let digits = |at| u8::from_str_radix(&text[at..at + 2], 16).unwrap();
    (0..text.len()).step_by(2).map(digits).collect()
}

/// The digests of the formats are those that version 1 has.
#[test]
fn the_formats_are_those_of_version_1() {
    let mut formats = format!(
        "protocol {:#018x}\nprint-wire {:#018x}\n",
        SCHEMA.digest,
        wire::digest()
    );
    for language in Language::ALL {
        let version = LanguageVersion::from_lang_version_text(language.name()).unwrap();
        let digest = syntax_wire::digest(version).expect("a schema");
        formats += &format!("syntax-wire {} {digest:#018x}\n", language.name());
    }
    let frozen = frozen_text("formats.txt", || formats.clone());
    assert_eq!(frozen, formats, "{WHAT_TO_DO}");
}

/// The messages of a run that has every kind of request, result and value: the input of its last
/// call, and an output of each kind.
fn messages() -> (Input, BTreeMap<&'static str, Output>) {
    let value = Value::Table(Table::from([
        ("a".to_owned(), Value::Integer(-300)),
        ("é".to_owned(), Value::Boolean(false)),
    ]));
    let list = vec![Value::Text("\u{1f600}".to_owned()), value];
    let parameters = Table::from([
        ("".to_owned(), Value::List(list)),
        ("flag".to_owned(), Value::Boolean(true)),
    ]);
    let file = InputFile {
        contents: include_bytes!("version_1/Source.fs").to_vec(),
        kind: Some(FileKind::Impl),
    };
    // Not UTF-8, and it has a byte-order mark and the ends of lines of Windows.
    let bytes = InputFile {
        contents: b"\xef\xbb\xbf{\r\n}\0\xff".to_vec(),
        kind: None,
    };
    let declared = Declared {
        files: BTreeMap::from([("source".to_owned(), file), ("bytes".to_owned(), bytes)]),
        symbols: BTreeMap::new(),
    };
    let trees = Language::ALL.map(|language| Request::SyntaxTree {
        input: "source".to_owned(),
        language,
    });
    let input = "bytes".to_owned();
    let mut asks = Vec::from(trees);
    asks.push(Request::FileBytes { input });
    let need = Output::Need(asks[0].clone(), asks[1..].to_vec());
    let refuse = Output::Refuse("no «record»".to_owned());
    let inputs = RefCell::new(Vec::new());
    let step = |input: &[u8]| {
        let mut inputs = inputs.borrow_mut();
        inputs.push(Input::read(input).expect("an input"));
        Ok(if inputs.len() == 1 { &need } else { &refuse }.write())
    };
    run(step, parameters, &declared).expect_err("the generator's refusal");
    let input = inputs.into_inner().pop().expect("a last call");
    asks.sort();
    assert!(input.answers.keys().eq(&asks));
    let done = Output::Done(example(
        include_str!("../../../../../docs/print-wire.md"),
        "file",
    ));
    let outputs = [("need", need), ("refuse", refuse), ("done", done)];
    (input, outputs.into())
}

/// Each message is written as it was, and what was written is read as it was. Between them they
/// have every variant of the grammar.
#[test]
fn the_messages_are_those_of_version_1() {
    let (input, outputs) = messages();
    let written = || {
        let mut text = format!("input {}\n", hex(&input.write()));
        for (kind, output) in &outputs {
            text += &format!("{kind} {}\n", hex(&output.write()));
        }
        text
    };
    let frozen = frozen_text("messages.txt", written);
    let mut seen = Default::default();
    let mut kinds = 0;
    for line in frozen.lines() {
        let (kind, bytes) = line.split_once(' ').expect("a kind and its bytes");
        let bytes = unhex(bytes);
        let message = if kind == "input" {
            assert_eq!(Input::read(&bytes).as_ref(), Ok(&input), "{WHAT_TO_DO}");
            assert!(input.write() == bytes, "{kind}: {WHAT_TO_DO}");
            "Input"
        } else {
            assert_eq!(
                Output::read(&bytes).as_ref(),
                Ok(&outputs[kind]),
                "{WHAT_TO_DO}"
            );
            assert!(outputs[kind].write() == bytes, "{kind}: {WHAT_TO_DO}");
            "Output"
        };
        let value = decode(message, &bytes).expect("a message of the document's");
        variants_in(&value, &mut seen);
        kinds += 1;
    }
    assert_eq!(kinds, 1 + outputs.len());
    let missing: Vec<_> = variants_of_the_grammar()
        .difference(&seen)
        .cloned()
        .collect();
    assert!(missing.is_empty(), "no message has {missing:?}");
}

/// Every file that version 1 allowed is still allowed, and is the file that it was: it has the
/// same bytes, and prints the same. Between them they have every form of the print tree.
#[test]
fn a_file_of_version_1_is_still_accepted() {
    let now = || {
        let files = wire::files_of_every_form();
        files.iter().map(|file| hex(file) + "\n").collect()
    };
    let frozen = frozen_text("print-files.txt", now);
    let files: Vec<_> = frozen.lines().map(unhex).collect();
    let missing = wire::forms_in_none_of(&files);
    assert!(missing.is_empty(), "no file has {missing:?}");
    let mut text = String::new();
    for (line, bytes) in frozen.lines().zip(files) {
        let file = borzoi_print_wire::read(&bytes);
        let file = file.unwrap_or_else(|error| panic!("{line}: {error}. {WHAT_TO_DO}"));
        assert_eq!(wire::rewritten(&file), Ok(bytes), "{WHAT_TO_DO}");
        text += &format!("{line}\n{}\n", file.print());
    }
    is_printed("print-files.generated.txt", &text);
}

/// A module that was built for version 1 still runs, and gives what it gave.
#[test]
fn a_module_of_version_1_still_runs() {
    let manifest = "version = 1\ndirectory = \"Gen\"\n[[output]]\nfile = \"Record.fs\"\n\
                    generator = \"g.wasm\"\n[output.inputs]\nsource = \"Record.fs\"\n";
    let manifest = Manifest::read(manifest).unwrap();
    let module = frozen("remove-options.wasm", || bytes_of("borzoi-remove-options"));
    let contents = Contents::read(&manifest, |path| match path.to_string().as_str() {
        "g.wasm" => Ok(module.clone()),
        "Record.fs" => Ok(include_bytes!("version_1/Record.fs").to_vec()),
        path => Err(path.to_owned()),
    });
    let made = generate(&contents.unwrap());
    let made = made.unwrap_or_else(|failures| panic!("{}. {WHAT_TO_DO}", failures[0]));
    let text = made.into_values().next().expect("one output");
    is_printed("Record.generated.fs", &text);
}
