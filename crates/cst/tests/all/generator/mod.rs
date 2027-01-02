//! What a source generator and its host say to each other (`borzoi-generator`), held
//! to its document.
//!
//! [`schema`] is an encoder, a decoder and a generator that know the format from the
//! grammar in `docs/generator-protocol.md` and nothing else. Of any bytes, the crate
//! reads a message where the document's decoder does and nowhere else, and what it
//! reads is what the document says is there, by the grammar's names
//! ([`input_of`], [`output_of`]).
//!
//! [`run`] holds the loop that runs a generator, and [`module`] a generator that is a
//! WebAssembly module. [`author`] holds what one is written with, and
//! [`remove_options`] the first that does what a plugin of Myriad's does.

mod author;
mod command;
mod generate;
mod manifest;
mod module;
mod package;
mod package_folders;
mod remove_options;
mod run;
mod schema;
mod skipped_directives;
pub mod step;
pub mod version_1;
mod versions;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use borzoi_generator::{Input, Language, Malformed, Output, ReadError, Request, Table};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use schema::{Def, SCHEMA, Value, decode};

fn request_of(value: &Value) -> Request {
    match value.variant() {
        "syntax-tree" => Request::SyntaxTree {
            input: value["input"].text().to_owned(),
            language: match value["language"].variant() {
                "4.6" => Language::V4_6,
                "4.7" => Language::V4_7,
                "5.0" => Language::V5_0,
                "6.0" => Language::V6_0,
                "7.0" => Language::V7_0,
                "8.0" => Language::V8_0,
                "9.0" => Language::V9_0,
                "10.0" => Language::V10_0,
                "11.0" => Language::V11_0,
                other => panic!("the crate has no F# {other}"),
            },
        },
        "file-bytes" => Request::FileBytes {
            input: value["input"].text().to_owned(),
        },
        other => panic!("the crate has no request {other}"),
    }
}

/// Converts a list of `Entry` from the document's grammar to a table.
fn table_of(entries: &Value) -> Table {
    let entry = |entry: &Value| (entry["key"].text().to_owned(), value_of(&entry["value"]));
    entries.items().iter().map(entry).collect()
}

/// Converts a `Value` from the document's grammar.
fn value_of(value: &Value) -> borzoi_generator::Value {
    use borzoi_generator::Value as Given;
    match value.variant() {
        "text" => Given::Text(value["text"].text().to_owned()),
        "integer" => Given::Integer(value["integer"].int()),
        "true" => Given::Boolean(true),
        "false" => Given::Boolean(false),
        "list" => Given::List(value["items"].items().iter().map(value_of).collect()),
        "table" => Given::Table(table_of(&value["entries"])),
        other => panic!("the crate has no value {other}"),
    }
}

/// Values that a project could use as a parameter.
pub fn any_value() -> impl Strategy<Value = borzoi_generator::Value> {
    use borzoi_generator::Value as Given;
    const TEXTS: &[&str] = &["", "a", "é\"\\\n", "$__toml_private_datetime", "2026-12-28"];
    let text = || prop::sample::select(TEXTS).prop_map(str::to_owned);
    let leaf = prop_oneof![
        text().prop_map(Given::Text),
        prop_oneof![any::<i64>(), Just(i64::MIN), -2..3_i64].prop_map(Given::Integer),
        any::<bool>().prop_map(Given::Boolean),
    ];
    leaf.prop_recursive(3, 12, 3, move |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..3).prop_map(Given::List),
            prop::collection::btree_map(text(), inner, 0..3).prop_map(Given::Table),
        ]
    })
}

/// The input that `value`, an `Input` of the grammar, is.
fn input_of(value: &Value) -> Input {
    let answered = |answered: &Value| {
        let answer = answered["answer"].bytes().to_vec();
        (request_of(&answered["request"]), answer)
    };
    Input {
        parameters: table_of(&value["parameters"]),
        answers: value["answers"].items().iter().map(answered).collect(),
    }
}

/// The output that `value`, an `Output` of the grammar, is.
fn output_of(value: &Value) -> Output {
    let result = &value["result"];
    match result.variant() {
        "need" => {
            let mut requests = result["requests"].items().iter().map(request_of);
            let first = requests.next().expect("one at least");
            Output::Need(first, requests.collect())
        }
        "done" => Output::Done(result["file"].bytes().to_vec()),
        "refuse" => Output::Refuse(result["why"].text().to_owned()),
        other => panic!("the crate has no result {other}"),
    }
}

/// Holds what the crate read of `bytes` as a `message` to what the document's decoder
/// reads, and what the crate `wrote` of it to the same.
fn check_read<T: Debug + PartialEq>(
    message: &str,
    bytes: &[u8],
    read: Result<T, ReadError>,
    of: impl Fn(&Value) -> T,
    write: impl Fn(&T) -> Vec<u8>,
) -> Result<Option<ReadError>, String> {
    match (read, decode(message, bytes)) {
        (Ok(read), Some(value)) => {
            if read != of(&value) {
                return Err(format!("{value:?} is read as {read:?}"));
            }
            let written = decode(message, &write(&read));
            if written.as_ref().map(&of) != Some(read) {
                return Err(format!("{value:?} is written as {written:?}"));
            }
            Ok(None)
        }
        (Err(error), None) => Ok(Some(error)),
        (Ok(read), None) => Err(format!("{read:?} is read from no {message}")),
        (Err(error), Some(value)) => Err(format!("{value:?} is refused: {error}")),
    }
}

/// Holds the crate's readers to the document on `bytes`, as an `Input` and as an
/// `Output`, and gives each one's refusal.
fn check(bytes: &[u8]) -> Result<[Option<ReadError>; 2], String> {
    Ok([
        check_read("Input", bytes, Input::read(bytes), input_of, Input::write)?,
        check_read(
            "Output",
            bytes,
            Output::read(bytes),
            output_of,
            Output::write,
        )?,
    ])
}

/// A message of either type.
fn message() -> impl Strategy<Value = Value> {
    prop_oneof![schema::any("Input"), schema::any("Output")]
}

/// The bytes near `bytes`: each byte left out, one put before it, and it changed in
/// its lowest bit, in its top bit, and to each end of its range; and each length they
/// could be cut to.
fn near(bytes: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    (0..bytes.len()).flat_map(|at| {
        let byte = bytes[at];
        let put = |new: &[u8]| [&bytes[..at], new, &bytes[at + 1..]].concat();
        let changed = [byte ^ 1, byte ^ 0x80, 0, 0xff, byte.wrapping_add(1)];
        let mut out = vec![bytes[..at].to_vec(), put(&[]), put(&[0, byte])];
        out.push(put(&[1, byte]));
        out.extend(changed.map(|new| put(&[new])));
        out
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn a_message_is_read_and_written_as_the_document_says(message in message()) {
        check(&message.encoded()).map_err(TestCaseError::fail)?;
    }

    /// A `Need` with its requests in their order and any repeated, and the rest, have
    /// one spelling each.
    #[test]
    fn an_output_is_written_as_it_was_read(output in schema::any("Output")) {
        let bytes = output.encoded();
        prop_assert_eq!(Output::read(&bytes).map(|o| o.write()), Ok(bytes));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_disturbed_message_is_answered_as_the_document_says(message in message()) {
        for bytes in near(&message.encoded()) {
            check(&bytes).map_err(TestCaseError::fail)?;
        }
    }
}

/// Adds the name of each variant in `value` to `seen`.
fn variants_in(value: &Value, seen: &mut BTreeSet<String>) {
    match value {
        Value::Uint(_) | Value::Int(_) | Value::Bytes(_) | Value::Text(_) => {}
        Value::List(items) => items.iter().for_each(|v| variants_in(v, seen)),
        Value::Record(fields) => fields.iter().for_each(|(_, v)| variants_in(v, seen)),
        Value::Variant(name, fields) => {
            seen.insert(name.clone());
            fields.iter().for_each(|(_, v)| variants_in(v, seen));
        }
    }
}

/// The name of each variant in the document's grammar.
fn variants_of_the_grammar() -> BTreeSet<String> {
    let unions = SCHEMA.defs.values().filter_map(|def| match def {
        Def::Record(_) => None,
        Def::Union(variants) => Some(variants.iter().map(|(name, _)| name.clone())),
    });
    unions.flatten().collect()
}

/// Every variant of the grammar is in a message drawn from it that is read, so each
/// has its place in [`request_of`] and [`output_of`].
#[test]
fn the_messages_drawn_reach_every_variant_of_the_grammar() {
    let wanted = variants_of_the_grammar();
    assert!(wanted.contains("syntax-tree") && wanted.contains("file-bytes"));
    for name in ["Input", "Output"] {
        let mut runner = TestRunner::deterministic();
        let mut seen = BTreeSet::new();
        for _ in 0..500 {
            let value = schema::any(name).new_tree(&mut runner).expect("a message");
            let value = value.current();
            if check(&value.encoded()).unwrap().iter().any(Option::is_none) {
                variants_in(&value, &mut seen);
            }
        }
        // An `Input` holds no result, and an `Output` no value.
        let missed: Vec<_> = wanted.difference(&seen).map(String::as_str).collect();
        let results: &[&str] = &["done", "need", "refuse"];
        let values: &[&str] = &["false", "integer", "list", "table", "text", "true"];
        assert_eq!(missed, if name == "Input" { results } else { values });
    }
}

#[test]
fn the_crate_and_the_document_are_of_one_version() {
    let version = u64::from(borzoi_generator::VERSION);
    assert_eq!(version, schema::VERSION);
    for says in [
        format!("version, which is now {version}."),
        format!("the version of the protocol, {version}."),
        format!("| `{}{version}` |", borzoi_generator::VERSION_EXPORT),
    ] {
        assert!(schema::DOCUMENT.contains(&says), "{says}");
    }
}

/// The bytes in `document`'s block of the kind `hex <name>`. What follows `--` in a line is a
/// comment.
pub fn example(document: &str, name: &str) -> Vec<u8> {
    let (_, block) = document
        .split_once(&format!("```hex {name}\n"))
        .unwrap_or_else(|| panic!("the document has no example `{name}`"));
    let lines = block.lines().take_while(|line| *line != "```");
    lines
        .flat_map(|line| line.split("--").next().unwrap_or("").split_whitespace())
        .map(|byte| u8::from_str_radix(byte, 16).expect("a byte in hexadecimal"))
        .collect()
}

/// The document's examples are what the crate writes.
#[test]
fn the_documents_examples_are_as_it_says() {
    let input = Input {
        parameters: Table::from([(
            "prefix".to_owned(),
            borzoi_generator::Value::Text("My".to_owned()),
        )]),
        answers: BTreeMap::new(),
    };
    assert_eq!(example(schema::DOCUMENT, "input"), input.write());
    let request = Request::SyntaxTree {
        input: "source".to_owned(),
        language: Language::V10_0,
    };
    let output = Output::Need(request, Vec::new());
    assert_eq!(example(schema::DOCUMENT, "output"), output.write());
    let request = Request::FileBytes {
        input: "schema".to_owned(),
    };
    let answered = Input {
        parameters: Table::new(),
        answers: BTreeMap::from([(request, b"{}".to_vec())]),
    };
    assert_eq!(example(schema::DOCUMENT, "answered"), answered.write());
}

/// The version, then each of `parts`, a string as the format writes it.
fn message_of(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = vec![1];
    parts.iter().for_each(|part| out.extend(*part));
    out
}

/// What the format has no name for is refused, and the refusal says the name.
#[test]
fn an_unknown_kind_is_refused_by_name() {
    let table: [(&[&[u8]], &str, &str, &str); 3] = [
        (
            &[b"\x04need\x01", b"\x07type-of", b"\x04a.fs"],
            "Request",
            "type-of",
            "no kind of request is known by the name \"type-of\"",
        ),
        (
            &[b"\x05defer", b"\x00"],
            "Result",
            "defer",
            "no kind of result is known by the name \"defer\"",
        ),
        (
            &[
                b"\x04need\x01",
                b"\x0bsyntax-tree",
                b"\x04a.fs",
                b"\x04",
                b"12.0",
            ],
            "Language",
            "12.0",
            "no version of F# is known by the name \"12.0\"",
        ),
    ];
    for (parts, ty, name, says) in table {
        let [_, refused] = check(&message_of(parts)).unwrap();
        let refused = refused.expect("a refusal");
        let name = name.to_owned();
        assert_eq!(refused.why, Malformed::Unknown { ty, name });
        assert_eq!(refused.to_string(), says);
    }
}

/// Each other way of not being a message, on bytes that fail in that way alone.
#[test]
fn each_malformed_message_is_refused_for_its_own_reason() {
    let refused = |bytes: &[u8]| {
        let why = |error: Option<ReadError>| error.map(|e| e.why);
        check(bytes).unwrap().map(why)
    };
    let tree: &[u8] = b"\x0bsyntax-tree\x04a.fs\x039.0";
    let twice = Request::SyntaxTree {
        input: "a.fs".to_owned(),
        language: Language::V9_0,
    };
    let refusing = |version: &[u8]| [version, b"\x06refuse\x00"].concat();
    assert_eq!(refused(&refusing(&[1]))[1], None);
    let long_zero = message_of(&[b"\x06refuse", b"\x80\x00"]);
    let outputs = [
        (refusing(&[0]), Malformed::Version(0)),
        (refusing(&[2]), Malformed::Version(2)),
        (refusing(&[0x81, 0x01]), Malformed::Version(129)),
        (refusing(&[0x81, 0x00]), Malformed::Number),
        (Vec::new(), Malformed::Truncated),
        (message_of(&[]), Malformed::Truncated),
        (message_of(&[b"\x06refuse", b"\x01"]), Malformed::Truncated),
        (
            message_of(&[b"\x06refuse\x00", b"\x00"]),
            Malformed::Trailing,
        ),
        (long_zero, Malformed::Number),
        (message_of(&[b"\x06refuse", &[0xff; 10]]), Malformed::Number),
        (
            message_of(&[b"\x06refuse", b"\x01\xff"]),
            Malformed::NotUtf8,
        ),
        (message_of(&[b"\x04need", b"\x00"]), Malformed::NoRequests),
        (
            message_of(&[b"\x04need", b"\x02", tree]),
            Malformed::Truncated,
        ),
    ];
    for (bytes, why) in outputs {
        assert_eq!(refused(&bytes)[1], Some(why), "{bytes:?}");
    }
    let answered = [tree, b"\x01x"].concat();
    let input =
        |n: &[u8], answers: &[&[u8]]| message_of(&[&[b"\x00", n].concat(), &answers.concat()]);
    assert_eq!(refused(&input(b"\x01", &[&answered]))[0], None);
    assert_eq!(
        refused(&input(b"\x02", &[&answered, &answered]))[0],
        Some(Malformed::AnsweredTwice(twice))
    );
}

/// The keys of a table must be in order without duplicates, and values can't be nested more deeply
/// than the document says.
#[test]
fn a_table_has_one_encoding() {
    let input = |entries: &[u8]| message_of(&[entries, b"\x00"]);
    let refused = |bytes: &[u8]| check(bytes).unwrap()[0].clone().map(|error| error.why);
    let (a, b): (&[u8], &[u8]) = (b"\x01a\x04true", b"\x01b\x05false");
    assert_eq!(refused(&input(&[b"\x02", a, b].concat())), None);
    for (first, second, key) in [(b, a, "a"), (a, a, "a")] {
        let entries = [b"\x02", first, second].concat();
        assert_eq!(
            refused(&input(&entries)),
            Some(Malformed::Key(key.to_owned()))
        );
    }
    let unknown = refused(&input(b"\x01\x01a\x05float"));
    let name = "float".to_owned();
    assert_eq!(unknown, Some(Malformed::Unknown { ty: "Value", name }));
    for (deep, is_right) in [(64, true), (65, false)] {
        let mut entries = b"\x01\x01a".to_vec();
        (0..deep).for_each(|_| entries.extend(b"\x04list\x01"));
        entries.extend(b"\x04true");
        let why = (!is_right).then_some(Malformed::TooDeep);
        assert_eq!(refused(&input(&entries)), why, "{deep}");
    }
}

/// The language versions are in order, and are those of the grammar.
#[test]
fn every_language_has_its_name() {
    let Def::Union(variants) = &SCHEMA.defs["Language"] else {
        panic!("a union");
    };
    let names: Vec<&str> = variants.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(Language::ALL.map(Language::name).to_vec(), names);
    assert!(Language::ALL.is_sorted());
}

/// The answers of an input are what they are in whatever order they are listed.
#[test]
fn the_order_of_answers_is_not_read() {
    let request = |input: &str| Request::SyntaxTree {
        input: input.to_owned(),
        language: Language::V9_0,
    };
    let input = Input {
        parameters: Table::new(),
        answers: BTreeMap::from([
            (request("a.fs"), b"1".to_vec()),
            (request("b.fs"), b"2".to_vec()),
        ]),
    };
    let mut value = decode("Input", &input.write()).expect("an input");
    let Value::Record(fields) = &mut value else {
        panic!("a record");
    };
    let (_, Value::List(answers)) = &mut fields[2] else {
        panic!("the answers");
    };
    answers.reverse();
    assert_ne!(value.encoded(), input.write());
    assert_eq!(Input::read(&value.encoded()), Ok(input));
}
