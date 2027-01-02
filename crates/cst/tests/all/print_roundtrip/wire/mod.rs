//! The wire form of a print tree (`borzoi-print-wire`), held to its document and
//! to the tree.
//!
//! Three programs meet here: the crate's writer and reader; [`schema`], an
//! encoder, a decoder and a generator that know the format from the grammar in
//! `docs/print-wire.md` and nothing else; and the round trip's generator over
//! the whole tree ([`super::generate`]). The properties:
//!
//! - every generated tree, at every version, is read back from what was written
//!   of it, and what was written is a file of the document's grammar. A tree
//!   form that generator draws and the wire has no place for fails here;
//! - what the document's decoder reads in a wire is what the tree holds, by the
//!   names both give it ([`meaning`]), whether the tree was written or read;
//! - every file of the document's grammar is either a tree, whose wire is the
//!   file, or refused by one of the tree's constructors;
//! - of any bytes near a wire, what the reader takes is a file of the grammar,
//!   what it calls malformed is not, and the bytes it takes are the ones the
//!   writer gives for what it read;
//! - every path a refusal names is a path of the grammar.
//!
//! [`refusals`] holds each of the constructors' reasons to a wire refused for
//! it, and [`bounds`] the reader's stack and memory.

mod bounds;
mod meaning;
mod refusals;
mod rules;
pub mod schema;

use std::collections::BTreeSet;

use borzoi_print::tree::ImplFile;
use borzoi_print::version::Version;
use borzoi_print_wire::{File, MAX_DEPTH, Malformed, Place, ReadError, TooDeep, Why, read, write};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use schema::{DOCUMENT, Draw, SCHEMA, Shape, Ty, Value, decode_file};

/// The wire of the tree `file` holds, at whichever version.
pub fn rewritten(file: &File) -> Result<Vec<u8>, TooDeep> {
    match file {
        File::V4_6(f) => write(f),
        File::V4_7(f) => write(f),
        File::V5_0(f) => write(f),
        File::V6_0(f) => write(f),
        File::V7_0(f) => write(f),
        File::V8_0(f) => write(f),
        File::V9_0(f) => write(f),
        File::V10_0(f) => write(f),
        File::V11_0(f) => write(f),
        File::Preview(f) => write(f),
    }
}

/// The type of what `place` leads to from a value of `ty`, if it is a step of it.
fn step(ty: &Ty, place: Place) -> Option<Ty> {
    match (place, ty) {
        (Place::Item(_), Ty::List(inner, _)) => Some((**inner).clone()),
        (Place::Field(field), Ty::Name(name)) => {
            let (fields, field) = match (&SCHEMA.def(name)?.shape, field.split_once('.')) {
                (Shape::Record(fields), None) => (fields, field),
                (Shape::Union(variants), Some((variant, field))) => {
                    (&variants.iter().find(|v| v.name == variant)?.fields, field)
                }
                _ => return None,
            };
            Some(fields.iter().find(|f| f.name == field)?.ty.clone())
        }
        _ => None,
    }
}

/// Hold `error`'s path to the grammar: each step is a field of the value the
/// steps before it lead to, or an element of its list.
fn path_is_of_the_grammar(error: &ReadError) -> Result<(), String> {
    let mut at = Ty::Name("File".to_owned());
    for (i, place) in error.path.iter().enumerate() {
        while let Ty::Option(inner) = at {
            at = *inner;
        }
        at = step(&at, *place)
            .ok_or_else(|| format!("step {i} of {:?} is no step of a {at:?}", error.path))?;
    }
    Ok(())
}

/// Hold the reader's answer on `bytes` to the document's decoder and to the
/// writer, and return it.
fn check_bytes(bytes: &[u8]) -> Result<Result<File, ReadError>, String> {
    let answer = read(bytes);
    let value = decode_file(bytes);
    match &answer {
        Ok(file) => {
            let Some(value) = value else {
                return Err(format!("read {file:?} from no file of the grammar"));
            };
            meaning::check(&value, &format!("{file:?}"))?;
            if rewritten(file).as_deref() != Ok(bytes) {
                return Err(format!("the wire of {file:?} is not what it was read from"));
            }
        }
        Err(error) => {
            path_is_of_the_grammar(error)?;
            if matches!(error.why, Why::Malformed(_)) && value.is_some() {
                return Err(format!("a file of the grammar is refused: {error}"));
            }
        }
    }
    Ok(answer)
}

/// Hold `tree` to its wire: it is read back, and the wire is a file of the
/// grammar at the tree's version.
fn check_tree<V: Version>(
    tree: &ImplFile<V>,
    as_file: impl FnOnce(ImplFile<V>) -> File,
) -> Result<Vec<u8>, String> {
    let bytes = write(tree).map_err(|e| e.to_string())?;
    let Some(value) = decode_file(&bytes) else {
        return Err("the wire is no file of the document's grammar".to_owned());
    };
    if value.encoded() != bytes {
        return Err("the document's encoder writes the tree otherwise".to_owned());
    }
    let file = as_file(tree.clone());
    meaning::check(&value, &format!("{file:?}"))?;
    match read(&bytes) {
        Ok(read) if read == file => {
            assert_eq!(file.language(), V::LANGUAGE);
            assert_eq!(file.print(), borzoi_print::print_impl_file(tree));
            Ok(bytes)
        }
        Ok(other) => Err(format!("read back as another tree: {other:?}")),
        Err(error) => Err(format!("not read back: {error}")),
    }
}

/// `cases` cases, with no cap on the names a tree's leaves filter out
/// (`super::generated` says why).
fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        max_local_rejects: u32::MAX,
        ..ProptestConfig::default()
    }
}

/// What stands at `at` in each wire near `bytes`: the byte left out, one put
/// before it, and it changed in its lowest bit, in its top bit, and to each end
/// of its range.
fn near(bytes: &[u8], at: usize) -> Vec<Vec<u8>> {
    let byte = bytes[at];
    let put = |new: &[u8]| [&bytes[..at], new, &bytes[at + 1..]].concat();
    let mut out = vec![put(&[]), put(&[0, byte]), put(&[1, byte])];
    out.extend(
        [byte ^ 1, byte ^ 0x80, 0, 0xff, byte.wrapping_add(1)]
            .into_iter()
            .filter(|new| *new != byte)
            .map(|new| put(&[new])),
    );
    out
}

macro_rules! per_version {
    ($($module:ident: $version:ident;)*) => {$(
        mod $module {
            use super::*;
            use borzoi_print::version::$version;

            proptest! {
                #![proptest_config(config(128))]
                #[test]
                fn every_generated_tree_is_read_back(
                    tree in super::super::generate::impl_file::<$version>()
                ) {
                    check_tree(&tree, File::$version).map_err(TestCaseError::fail)?;
                }
            }
        }
    )*};
}

per_version! {
    v4_6: V4_6;
    v4_7: V4_7;
    v5_0: V5_0;
    v6_0: V6_0;
    v7_0: V7_0;
    v8_0: V8_0;
    v9_0: V9_0;
    v10_0: V10_0;
    v11_0: V11_0;
    preview: Preview;
}

/// A tape long enough to draw a file of a few declarations.
fn tape() -> impl Strategy<Value = Vec<u16>> {
    prop::collection::vec(any::<u16>(), 0..160)
}

proptest! {
    #![proptest_config(config(2048))]

    /// The document is the whole of what a generator's author needs: a file
    /// built from it is a tree or is refused for the tree's reason.
    #[test]
    fn every_file_of_the_grammar_is_a_tree_or_refused_by_one(tape in tape()) {
        let bytes = Draw::new(&tape).file();
        let _answer = check_bytes(&bytes).map_err(TestCaseError::fail)?;
    }
}

proptest! {
    #![proptest_config(config(64))]

    /// Every byte of a wire, disturbed, and every length it could be cut to.
    #[test]
    fn a_disturbed_wire_is_answered_as_the_document_says(tape in tape()) {
        let bytes = Draw::new(&tape).file();
        for at in 0..bytes.len() {
            let cut = check_bytes(&bytes[..at]).map_err(TestCaseError::fail)?;
            prop_assert!(cut.is_err(), "the first {at} bytes of a wire are a wire");
            for other in near(&bytes, at) {
                let _answer = check_bytes(&other).map_err(TestCaseError::fail)?;
            }
        }
    }
}

/// Adds each `Type.Variant` in `value` to `seen`.
fn variants_in(value: &Value, ty: &Ty, seen: &mut BTreeSet<String>) {
    let mut all = |values: &[Value], tys: &mut dyn Iterator<Item = &Ty>| {
        values
            .iter()
            .zip(tys)
            .for_each(|(v, ty)| variants_in(v, ty, seen));
    };
    match (value, ty) {
        (Value::Option(Some(v)), Ty::Option(ty)) => {
            all(std::slice::from_ref(v), &mut [&**ty].into_iter())
        }
        (Value::List(items), Ty::List(ty, _)) => all(items, &mut std::iter::repeat(&**ty)),
        (_, Ty::Name(name)) => match (value, SCHEMA.def(name).map(|d| &d.shape)) {
            (Value::Record(values), Some(Shape::Record(fields))) => {
                all(values, &mut fields.iter().map(|f| &f.ty));
            }
            (Value::Variant(tag, values), Some(Shape::Union(variants))) => {
                let variant = &variants[*tag];
                all(values, &mut variant.fields.iter().map(|f| &f.ty));
                seen.insert(format!("{name}.{}", variant.name));
            }
            _ => {}
        },
        _ => {}
    }
}

/// Files drawn from the grammar that the reader takes, each with its value, until
/// `enough` says so of one.
fn draw_until(mut enough: impl FnMut(&File, &Value) -> bool) {
    const DRAWS: usize = 40_000;
    let mut runner = TestRunner::deterministic();
    for _ in 0..DRAWS {
        let tape = tape().new_tree(&mut runner).expect("a tape").current();
        let bytes = Draw::new(&tape).file();
        if let Ok(file) = read(&bytes) {
            let value = decode_file(&bytes).expect("a file of the grammar");
            if enough(&file, &value) {
                return;
            }
        }
    }
}

/// The digest of the format: of the document's table of values and its grammar.
pub fn digest() -> u64 {
    SCHEMA.digest
}

/// Each `Type.Variant` of the grammar.
fn variants_of_the_grammar() -> BTreeSet<String> {
    let mut variants = BTreeSet::new();
    for (name, def) in &SCHEMA.defs {
        if let Shape::Union(of) = &def.shape {
            variants.extend(of.iter().map(|v| format!("{name}.{}", v.name)));
        }
    }
    assert!(
        variants.len() > 100,
        "the grammar has {} variants",
        variants.len()
    );
    variants
}

/// Each `Type.Variant` of the grammar that is in none of `files`.
pub fn forms_in_none_of(files: &[Vec<u8>]) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    for file in files {
        let value = decode_file(file).expect("a file of the grammar");
        variants_in(&value, &Ty::Name("File".to_owned()), &mut seen);
    }
    variants_of_the_grammar()
        .difference(&seen)
        .cloned()
        .collect()
}

/// Files that between them have every variant of every type of the grammar, each of which
/// is one that the reader takes.
pub fn files_of_every_form() -> Vec<Vec<u8>> {
    let wanted = variants_of_the_grammar();
    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    let mut taken = 0;
    draw_until(|file, value| {
        taken += 1;
        let before = seen.len();
        variants_in(value, &Ty::Name("File".to_owned()), &mut seen);
        if seen.len() > before {
            files.push(rewritten(file).expect("a file that was read"));
        }
        seen.len() == wanted.len()
    });
    let missed: Vec<_> = wanted.difference(&seen).collect();
    assert!(
        missed.is_empty(),
        "{taken} files taken, none with {missed:?}"
    );
    files
}

/// The files drawn from the grammar are not refused before they are read: every
/// variant of every type of the grammar is in one the reader takes.
#[test]
fn the_files_drawn_reach_every_variant_of_the_grammar() {
    assert_eq!(forms_in_none_of(&files_of_every_form()), BTreeSet::new());
}

/// Were the writer and the reader to exchange two fields of one type, or the tags
/// of two variants with the same fields, every file would still be of the grammar
/// and read back. [`meaning::check`] tells each such exchange, wherever it is
/// made, from what the tree holds.
#[test]
fn an_exchange_of_two_fields_or_two_tags_is_another_meaning() {
    let wanted = meaning::exchangeable();
    assert!(wanted.len() > 100, "{} exchanges", wanted.len());
    let mut seen = BTreeSet::new();
    draw_until(|file, value| {
        let debug = format!("{file:?}");
        assert_eq!(meaning::check(value, &debug), Ok(()));
        for (pair, other) in meaning::exchanged(value, &Ty::Name("File".to_owned())) {
            assert!(
                meaning::check(&other, &debug).is_err(),
                "{pair:?} exchanged in {value:?} is not told from it"
            );
            seen.insert(pair);
        }
        seen.len() == wanted.len()
    });
    let missed: Vec<_> = wanted.difference(&seen).collect();
    assert!(missed.is_empty(), "never exchanged: {missed:?}");
    assert_eq!(seen, wanted);
}

#[test]
fn the_crate_has_the_documents_depth() {
    assert!(DOCUMENT.contains(&format!("at most {MAX_DEPTH} of them")));
}

/// The document's example is a file, which prints as the document says.
#[test]
fn the_documents_example_is_as_it_says() {
    let bytes = crate::generator::example(DOCUMENT, "file");
    let file = read(&bytes).expect("the example is a file");
    assert_eq!(rewritten(&file).as_ref(), Ok(&bytes));
    let (_, printed) = DOCUMENT
        .split_once("```fsharp example\n")
        .expect("the example's text");
    let (printed, _) = printed.split_once("```\n").expect("the end of it");
    assert_eq!(file.print(), printed);
}

/// The `ImplFile` of `contents`, as [`file_bytes`] takes one, with no `nowarn`.
fn of_contents(contents: &str) -> String {
    format!("{{[] {contents}}}")
}

/// A file of the grammar with `file` for its `ImplFile`, at `language`.
fn file_bytes(language: &str, file: &str) -> Vec<u8> {
    let mut out = Vec::new();
    schema::value("Language", language).encode(&mut out);
    schema::value("ImplFile", file).encode(&mut out);
    out
}

/// Each way of not being a file of the grammar, on a wire that fails in that way
/// alone.
#[test]
fn each_malformed_wire_is_refused_for_its_own_reason() {
    let good = file_bytes(
        "Preview",
        &of_contents("(AnonModule [(Expr (Const (Byte 7)))])"),
    );
    assert!(read(&good).is_ok());
    // The language, no `nowarn`, `AnonModule`, one declaration, `Expr`, `Const` and
    // `Byte` are a byte each.
    let value = 7;
    assert_eq!(good[value..], [7]);
    let with = |tail: &[u8]| [&good[..value], tail].concat();
    let from = |start: usize, tail: &[u8]| [&good[..start], tail].concat();
    // A list's length, in place of the one declaration's.
    let claims = |length: &[u8]| from(3, length);
    let most = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01];
    let table = [
        (Vec::new(), Malformed::Truncated),
        (from(0, &[10]), Malformed::UnknownTag(10)),
        (from(2, &[3]), Malformed::UnknownTag(3)),
        (with(&[]), Malformed::Truncated),
        (with(&[7, 0]), Malformed::Trailing),
        // Seven in two bytes; sixty-five bits; and more bytes than sixty-four
        // bits take.
        (with(&[0x87, 0x00]), Malformed::Number),
        (
            with(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02]),
            Malformed::Number,
        ),
        (with(&[0x80; 32]), Malformed::Number),
        (with(&[0x80, 0x02]), Malformed::OutOfRange),
        (claims(&most), Malformed::Truncated),
        (claims(&[5, 1, 1, 1, 1]), Malformed::Truncated),
        // `Expr (Name (Plain []))`, `Expr (Name (Global ["A"]))`, `Expr (Tuple [Null])`,
        // and `Expr (Const (String …))` of a byte no UTF-8 text holds.
        (from(4, &[1, 2, 0, 0]), Malformed::TooFew),
        (from(4, &[1, 2, 1, 1, 1, b'A']), Malformed::TooFew),
        (from(4, &[1, 8, 1, 1]), Malformed::TooFew),
        (from(4, &[1, 0, 15, 1, 0xff]), Malformed::NotUtf8),
        // `Expr (Tuple [OpValue "\x1a"])`: too short a list, before what the
        // tree refuses in it.
        (from(4, &[1, 8, 1, 3, 1, 0x1a]), Malformed::TooFew),
    ];
    for (bytes, why) in table {
        let answer = check_bytes(&bytes).unwrap_or_else(|e| panic!("{bytes:?}: {e}"));
        assert_eq!(
            answer.map_err(|e| e.why),
            Err(Why::Malformed(why)),
            "{bytes:?}"
        );
    }
}

/// The reader stops at what the tree refuses, and says nothing of the bytes that
/// follow: a `DotLambda` in an F# 7 file is refused with its path left out.
#[test]
fn a_refusal_says_nothing_of_the_bytes_after_it() {
    let whole = file_bytes(
        "V7_0",
        &of_contents("(AnonModule [(Expr (DotLambda [\"A\"]))])"),
    );
    // The path is a length, and a name of a length and a byte.
    let cut = &whole[..whole.len() - 3];
    assert!(decode_file(cut).is_none());
    let refused = |bytes: &[u8]| {
        let answer = check_bytes(bytes).unwrap_or_else(|e| panic!("{bytes:?}: {e}"));
        answer.expect_err("no such expression in F# 7")
    };
    assert!(matches!(refused(&whole).why, Why::Refused(_)));
    assert_eq!(refused(cut), refused(&whole));
}

/// An error says what is wrong, and where by the grammar's names.
#[test]
fn an_error_names_the_value() {
    let message = |bytes: &[u8]| read(bytes).expect_err("a wire refused").to_string();
    let named_twice =
        "(AnonModule [(Expr Null) (Types [{- [] - \"T\" [\"a\" \"a\"] (Slots [])}])])";
    let bytes = file_bytes("Preview", &of_contents(named_twice));
    assert_eq!(message(&bytes).split(" at ").count(), 2);
    assert!(
        message(&bytes)
            .contains("file.contents.AnonModule.decls[1].Types.defs[0].repr.Slots.slots"),
        "{}",
        message(&bytes)
    );
}
