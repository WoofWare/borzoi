//! Running a generator that was built for an older version of the protocol
//! (`borzoi_generator::call`).
//!
//! There is only one version so far, so the older ones here are made up. Version 103 is the real
//! format, and the only one that the host and [`run`](super::run) know. Version 102 has no lists in
//! its parameters. Version 101 can also only ask for the tree of a file as F# 9.0, by another name,
//! and not for a file's bytes.
//! A generator of version 101 is run through both steps, and must do what the same generator does
//! without them.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use borzoi_generator::{
    Input, Language, Output, Refusal, Request, Step, Stopped, Table, call, run as run_generator,
};
use borzoi_generator_fixture::{Plan, step};
use proptest::prelude::*;

use super::run::{declared, plan};
use super::schema::{self, DOCUMENT, Schema, Value, decode, decode_as};
use super::variants_in;

const LIST: &str = "  | list items:[Value]\n";
const FILE_BYTES: &str = "  | file-bytes input:string\n";
const SYNTAX_TREE: &str = "  | syntax-tree input:string language:Language\n";

fn without(document: &str, line: &str, instead: &str) -> String {
    assert_eq!(document.matches(line).count(), 1, "{line}");
    document.replace(line, instead)
}

static FORMAT_102: LazyLock<Schema> = LazyLock::new(|| Schema::parse(&without(DOCUMENT, LIST, "")));
static FORMAT_101: LazyLock<Schema> = LazyLock::new(|| {
    let document = without(&without(DOCUMENT, LIST, ""), FILE_BYTES, "");
    Schema::parse(&without(&document, SYNTAX_TREE, "  | tree input:string\n"))
});

/// From each version to the next.
const STEPS: [Step; 2] = [
    Step {
        input: |bytes| {
            let input = decode_as(&FORMAT_102, 102, "Input", bytes).ok_or("no input")?;
            Ok(of_version(101, requests(input, &to_101)?))
        },
        output: |bytes| {
            let output = decode_as(&FORMAT_101, 101, "Output", bytes).ok_or("no output")?;
            Ok(of_version(102, requests(output, &from_101)?))
        },
    },
    Step {
        input: |bytes| {
            let input = decode("Input", bytes).ok_or("no input")?;
            match has_list(&input) {
                true => Err("a parameter is a list".to_owned()),
                false => Ok(of_version(102, input)),
            }
        },
        output: |bytes| {
            let output = decode_as(&FORMAT_102, 102, "Output", bytes).ok_or("no output")?;
            Ok(of_version(schema::VERSION, output))
        },
    },
];

fn has_list(input: &Value) -> bool {
    let mut variants = BTreeSet::new();
    variants_in(input, &mut variants);
    variants.contains("list")
}

/// The bytes of a message, with this for its version.
fn of_version(version: u64, mut message: Value) -> Vec<u8> {
    let Value::Record(fields) = &mut message else {
        panic!("a message is a record");
    };
    fields[0].1 = Value::Uint(version);
    message.encoded()
}

type Change<'a> = &'a dyn Fn(&str, Vec<(String, Value)>) -> Result<Value, String>;

/// `value` with each request in it changed.
fn requests(value: Value, change: Change<'_>) -> Result<Value, String> {
    let fields = |fields: Vec<(String, Value)>| {
        let fields = fields.into_iter();
        let fields = fields.map(|(name, value)| Ok((name, requests(value, change)?)));
        fields.collect::<Result<Vec<_>, String>>()
    };
    Ok(match value {
        Value::List(items) => {
            let items = items.into_iter().map(|item| requests(item, change));
            Value::List(items.collect::<Result<_, _>>()?)
        }
        Value::Record(of) => Value::Record(fields(of)?),
        Value::Variant(name, of) if matches!(&*name, "syntax-tree" | "file-bytes" | "tree") => {
            change(&name, of)?
        }
        Value::Variant(name, of) => Value::Variant(name, fields(of)?),
        other => other,
    })
}

fn to_101(kind: &str, mut fields: Vec<(String, Value)>) -> Result<Value, String> {
    if kind == "file-bytes" {
        return Err("it has the bytes of a file".to_owned());
    }
    let (_, language) = fields.pop().expect("a language");
    match language.variant() {
        "9.0" => Ok(Value::Variant("tree".to_owned(), fields)),
        other => Err(format!("it has a syntax tree of F# {other}")),
    }
}

fn from_101(_: &str, mut fields: Vec<(String, Value)>) -> Result<Value, String> {
    let language = Value::Variant("9.0".to_owned(), Vec::new());
    fields.push(("language".to_owned(), language));
    Ok(Value::Variant("syntax-tree".to_owned(), fields))
}

/// The fixture as a generator of version 101, which refuses any other.
fn step_101(input: &[u8]) -> Vec<u8> {
    let input = decode_as(&FORMAT_101, 101, "Input", input).expect("an input of version 101");
    let input = requests(input, &from_101).unwrap();
    let output = step(&of_version(schema::VERSION, input));
    let output = decode("Output", &output).expect("an output");
    of_version(101, requests(output, &to_101).unwrap())
}

fn untranslatable(message: &'static str, from: u32, to: u32, why: &str) -> Stopped {
    Stopped::Untranslatable {
        message,
        from,
        to,
        why: why.to_owned(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// A generator of an older version ends as it would if it were of the newest: in the same
    /// file, or the same refusal. If it can't be given what the project says, that is a refusal,
    /// and nothing is left out.
    #[test]
    fn a_generator_of_an_older_version_does_the_same(plan in plan()) {
        let asks = plan.asks.into_iter().map(|ask| {
            let (Request::SyntaxTree { input, .. } | Request::FileBytes { input }) = ask;
            Request::SyntaxTree { input, language: Language::V9_0 }
        });
        let plan = Plan { asks: asks.collect(), ..plan };
        let input = Input { parameters: plan.parameters(), ..Input::default() };
        let has_list = has_list(&decode("Input", &input.write()).unwrap());
        let declared = declared(0);
        let older = |input: &[u8]| call(101, &STEPS, input, |input| Ok(step_101(input)));
        let given = run_generator(older, plan.parameters(), &declared);
        if has_list {
            let why = untranslatable("input", 103, 102, "a parameter is a list");
            prop_assert_eq!(given, Err(Refusal::Stopped(why)));
        } else {
            let newest = |input: &[u8]| Ok(step(input));
            prop_assert_eq!(given, run_generator(newest, plan.parameters(), &declared));
        }
    }
}

/// What has no form in another version is an error that says what, and names the two versions
/// between which it was lost. The generator isn't called if it is the input.
#[test]
fn what_has_no_form_in_an_older_version_is_an_error() {
    let with = |request| {
        let input = Input {
            parameters: Table::new(),
            answers: [(request, Vec::new())].into(),
        };
        call(101, &STEPS, &input.write(), |_| panic!("it is called"))
    };
    let input = "a.fs".to_owned();
    let bytes = with(Request::FileBytes { input });
    let why = untranslatable("input", 102, 101, "it has the bytes of a file");
    assert_eq!(bytes, Err(why));
    let given = with(Request::SyntaxTree {
        input: "a.fs".to_owned(),
        language: Language::V11_0,
    });
    let why = untranslatable("input", 102, 101, "it has a syntax tree of F# 11.0");
    assert_eq!(given, Err(why.clone()));
    assert_eq!(
        why.to_string(),
        "its input cannot be translated from version 102 of the protocol to version 101: it has a \
         syntax tree of F# 11.0"
    );
    let input = Input::default().write();
    let given = call(101, &STEPS, &input, |_| Ok(b"no output".to_vec()));
    assert_eq!(given, Err(untranslatable("output", 101, 102, "no output")));
    let given = call(101, &STEPS, &input, |_| Err(Stopped::Fuel));
    assert_eq!(given, Err(Stopped::Fuel));
    // A generator of the newest version has no step.
    let output = Output::Refuse("no".to_owned()).write();
    let given = call(103, &[], &input, |given| {
        assert_eq!(given, input);
        Ok(output.clone())
    });
    assert_eq!(given, Ok(output.clone()));
}
