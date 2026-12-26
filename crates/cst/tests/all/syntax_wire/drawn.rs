//! Files drawn from the schemas, and bytes near them, as the reader takes them.

use std::collections::BTreeSet;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_syntax_wire::{Malformed, ReadError};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use super::schema::{Draw, Field, File, Schema, Ty, Value, encode_uint};
use super::{CASES, Case, compare};

/// Holds the reader's answer on `bytes` to the schema's: it takes a file of the
/// schema, whose accessors answer with what the bytes hold, and refuses anything
/// else.
pub fn check_bytes(
    case: &Case,
    schema: &Schema,
    bytes: &[u8],
) -> Result<Option<ReadError>, String> {
    let file = File::decode(schema, bytes);
    let mut compared = None;
    let read = (case.read)(bytes, &mut |root, language| {
        compared = file.as_ref().map(|file| {
            let named = schema
                .languages
                .iter()
                .find(|(tag, _)| *tag == file.language);
            if named.is_none_or(|(_, name)| name != language) {
                return Err(format!("{named:?} is read as {language}"));
            }
            compare(file.root(schema), root).map(|_| ())
        });
    });
    match (read, compared, file) {
        (Ok(()), Some(compared), Some(file)) => {
            compared?;
            // A file has one spelling.
            match file.encoded(schema) == bytes {
                true => Ok(None),
                false => Err("the file is written otherwise".to_owned()),
            }
        }
        (Ok(()), ..) => Err("the reader takes what is no file of the schema".to_owned()),
        (Err(error), _, None) => Ok(Some(error)),
        (Err(error), _, Some(_)) => Err(format!("a file of the schema is refused: {error}")),
    }
}

/// What stands at `at` in each wire near `bytes`: the byte left out, a 0 or a 1 put
/// before it, and it changed in its lowest bit, in its top bit, to each end of its
/// range and to the one after it.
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

pub fn tape(most: usize) -> impl Strategy<Value = Vec<u16>> {
    prop::collection::vec(any::<u16>(), 0..most)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    #[test]
    fn every_accessor_answers_with_what_a_file_holds(tape in tape(400)) {
        for (case, schema) in CASES.iter() {
            let bytes = Draw::file(schema, &tape).encoded(schema);
            let answer = check_bytes(case, schema, &bytes)
                .map_err(|e| TestCaseError::fail(format!("{}: {e}", case.module)))?;
            prop_assert_eq!(answer, None, "{}", case.module);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Every byte of a wire, disturbed, and every length it could be cut to.
    #[test]
    fn a_disturbed_wire_is_answered_as_the_schema_says(tape in tape(60)) {
        for (case, schema) in CASES.iter() {
            let bytes = Draw::file(schema, &tape).encoded(schema);
            for at in 0..bytes.len() {
                let cut = check_bytes(case, schema, &bytes[..at]).map_err(TestCaseError::fail)?;
                prop_assert!(cut.is_some(), "the first {at} bytes of a wire are a wire");
                for other in near(&bytes, at) {
                    let _answer = check_bytes(case, schema, &other)
                        .map_err(|e| TestCaseError::fail(format!("{}: {e}", case.module)))?;
                }
            }
        }
    }
}

/// Adds to `seen` each place of the schema that `file` fills: every node type,
/// every variant of a value or a dispatch enum, and each option, list and flag
/// with each of what it may hold.
pub fn places(schema: &Schema, file: &File, seen: &mut BTreeSet<String>) {
    for (ty, values) in &file.nodes {
        let (name, fields) = &schema.nodes[*ty];
        seen.insert(name.clone());
        for (v, f) in values.iter().zip(fields) {
            places_in(schema, file, v, &f.ty, &format!("{name}.{}", f.name), seen);
        }
    }
}

/// The places that `v` fills, the value of `ty` at the place `at`.
fn places_in(
    schema: &Schema,
    file: &File,
    v: &Value,
    ty: &Ty,
    at: &str,
    seen: &mut BTreeSet<String>,
) {
    match (v, ty) {
        (Value::Option(inner), Ty::Option(ty)) => {
            seen.insert(format!("{at}? {}", inner.is_some()));
            if let Some(inner) = inner {
                places_in(schema, file, inner, ty, at, seen);
            }
        }
        (Value::List(items), Ty::List(ty)) => {
            seen.insert(format!("{at}[] {}", !items.is_empty()));
            for item in items {
                places_in(schema, file, item, ty, at, seen);
            }
        }
        (Value::Variant(tag, vs), Ty::Value(name)) => {
            let (variant, fields) = &schema.values[name][*tag];
            seen.insert(format!("{name}::{variant}"));
            for (v, f) in vs.iter().zip(fields) {
                let at = format!("{name}::{variant}.{}", f.name);
                places_in(schema, file, v, &f.ty, &at, seen);
            }
        }
        (Value::Node(index), Ty::Ref(name)) => {
            let (node, _) = &schema.nodes[file.nodes[*index].0];
            let variants = schema.enums.get(name).into_iter().flatten();
            for (variant, _) in variants.filter(|(_, n)| n == node) {
                seen.insert(format!("{name}::{variant}"));
            }
        }
        (Value::Bool(b), _) => {
            seen.insert(format!("{at} {b}"));
        }
        _ => {}
    }
}

/// Every place of a schema that [`places`] finds in some file: those of each type
/// that some accessor leads to from a file's root.
pub fn all_places(schema: &Schema) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    // The types whose places are still to be added, and all met so far.
    let mut ahead = vec![Ty::Ref("ParsedInput".to_owned())];
    let mut met = ahead.clone();
    let mut meet = |ty: Ty, ahead: &mut Vec<Ty>| {
        if !met.contains(&ty) {
            met.push(ty.clone());
            ahead.push(ty);
        }
    };
    let mut fields_at = |at: &str, fields: &[Field], ahead: &mut Vec<Ty>| -> Vec<String> {
        let mut places = Vec::new();
        for f in fields {
            let at = format!("{at}.{}", f.name);
            let (each, inner) = match &f.ty {
                Ty::Option(ty) => (Some("? "), &**ty),
                Ty::List(ty) => (Some("[] "), &**ty),
                Ty::Bool => (Some(" "), &Ty::Bool),
                ty => (None, ty),
            };
            for with in [true, false] {
                places.extend(each.map(|each| format!("{at}{each}{with}")));
            }
            if matches!(inner, Ty::Ref(_) | Ty::Value(_)) {
                meet(inner.clone(), ahead);
            }
        }
        places
    };
    while let Some(ty) = ahead.pop() {
        match &ty {
            Ty::Value(name) => {
                for (variant, fields) in &schema.values[name] {
                    let at = format!("{name}::{variant}");
                    out.extend(fields_at(&at, fields, &mut ahead));
                    out.insert(at);
                }
            }
            Ty::Ref(name) => match schema.enums.get(name) {
                Some(variants) => {
                    for (variant, node) in variants {
                        // The root is no accessor's answer, so none of its is met.
                        if name != "ParsedInput" {
                            out.insert(format!("{name}::{variant}"));
                        }
                        ahead.push(Ty::Ref(node.clone()));
                    }
                }
                None if out.insert(name.clone()) => {
                    let (_, fields) = schema.nodes.iter().find(|(n, _)| n == name).unwrap();
                    out.extend(fields_at(name, fields, &mut ahead));
                }
                None => {}
            },
            _ => unreachable!("only a reference and a value enum have places of their own"),
        }
    }
    out
}

/// The files drawn fill every place of every schema, so the properties above are
/// of each accessor's every kind of answer.
#[test]
fn the_files_drawn_fill_every_place_of_a_schema() {
    for (case, schema) in CASES.iter() {
        let wanted = all_places(schema);
        assert!(wanted.len() > 900, "{} places", wanted.len());
        let mut runner = TestRunner::deterministic();
        let mut seen = BTreeSet::new();
        for _ in 0..20_000 {
            let tape = tape(400).new_tree(&mut runner).expect("a tape").current();
            places(schema, &Draw::file(schema, &tape), &mut seen);
            if seen.len() == wanted.len() {
                break;
            }
        }
        let missed: Vec<_> = wanted.difference(&seen).collect();
        assert!(
            missed.is_empty(),
            "{}: never drawn: {missed:?}",
            case.module
        );
        assert_eq!(seen, wanted, "{}", case.module);
    }
}

/// Each way of not being a file of the schema, on a wire that fails in that way
/// alone.
#[test]
fn each_malformed_wire_is_refused_for_its_own_reason() {
    let (case, schema) = super::case_of(LanguageVersion::V11_0).expect("a published facade");
    let tag = |name: &str| schema.nodes.iter().position(|(n, _)| n == name).unwrap() as u8;
    let (file, constant) = (tag("ImplFile"), tag("ConstExpr"));
    let paren = tag("ParenExpr");
    assert!(paren < 128, "each tag here is a byte");
    let wire = |tail: &[u8]| [&schema.digest.to_le_bytes(), tail].concat();
    // At F# 11, two nodes: a constant, and a file of no modules.
    let good = wire(&[8, 2, constant, 1, 1, b'7', file, 0]);
    assert_eq!(check_bytes(case, schema, &good), Ok(None));
    let most = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01];
    let table = [
        (Vec::new(), Malformed::Truncated),
        (
            [&(!schema.digest).to_le_bytes(), &good[8..]].concat(),
            Malformed::Schema {
                found: !schema.digest,
                reads: schema.digest,
            },
        ),
        // F# 10, whose facade is another, and what is no version.
        (wire(&[7, 1, file, 0]), Malformed::Language(7)),
        (wire(&[99, 1, file, 0]), Malformed::Language(99)),
        (wire(&[8, 0]), Malformed::NoRoot),
        (
            wire(&[8, 1, constant, 0]),
            Malformed::WrongNode("ConstExpr"),
        ),
        (wire(&[8, 1, file, 0, 0]), Malformed::Trailing),
        (wire(&[8, 3, constant, 0, file, 0]), Malformed::Truncated),
        (wire(&[8, 1, 0xff, 0x01, 0]), Malformed::UnknownTag(0xff)),
        (wire(&[8, 1, constant, 2]), Malformed::UnknownTag(2)),
        (wire(&[8, 1, constant, 1, 1, 0xff]), Malformed::NotUtf8),
        // One node in two bytes, and sixty-five bits.
        (wire(&[8, 0x81, 0x00, file, 0]), Malformed::Number),
        (
            wire(&[
                8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02,
            ]),
            Malformed::Number,
        ),
        // Lengths that lie: of the nodes, of a token and of a list.
        ([&wire(&[8]), &most[..]].concat(), Malformed::Truncated),
        (
            [&wire(&[8, 1, constant, 1]), &most[..]].concat(),
            Malformed::Truncated,
        ),
        (
            [&wire(&[8, 1, file]), &most[..]].concat(),
            Malformed::Truncated,
        ),
        // A node of itself, of one before the first, and of a file.
        (wire(&[8, 1, paren, 1, 0]), Malformed::NoSuchNode(0)),
        (wire(&[8, 1, paren, 1, 1]), Malformed::NoSuchNode(1)),
        (
            wire(&[8, 2, file, 0, paren, 1, 1]),
            Malformed::WrongNode("ImplFile"),
        ),
    ];
    for (bytes, why) in table {
        let answer = check_bytes(case, schema, &bytes).unwrap_or_else(|e| panic!("{bytes:?}: {e}"));
        assert_eq!(answer.map(|e| e.why), Some(why), "{bytes:?}");
    }
    // What is wrong inside a value enum is in the accessor that answers with it.
    let mut tail = vec![8, 2, file, 0];
    encode_uint(schema.types("TupleType")[0] as u64, &mut tail);
    tail.extend([0, 1, 2, 1]);
    let bytes = wire(&tail);
    let error = check_bytes(case, schema, &bytes).unwrap().expect("no type");
    assert_eq!(error.why, Malformed::WrongNode("ImplFile"));
    assert_eq!(error.field, Some("segments"));
    let rank = tag("ArrayType");
    let bytes = wire(&[8, 1, rank, 0, 0x80, 0x80, 0x80, 0x80, 0x10]);
    let error = check_bytes(case, schema, &bytes)
        .unwrap()
        .expect("a rank of 2^32");
    assert_eq!(error.why, Malformed::OutOfRange);
    assert_eq!(
        error.to_string(),
        "no syntax tree: OutOfRange at byte 17, in node 0, a ArrayType, its `rank`"
    );
}

/// Handles to one node are equal however it was reached, and hash alike; those to
/// two are not, though the nodes hold the same.
#[test]
fn a_node_is_equal_to_itself_alone() {
    use std::hash::{BuildHasher, RandomState};

    use borzoi_syntax_wire::v11::{self, Expr, ModuleDecl, ParsedInput, RecordExprItem};

    let (_, schema) = super::case_of(LanguageVersion::V11_0).expect("a published facade");
    let node = |name: &str, set: &[(&str, Value)]| {
        let ty = schema.nodes.iter().position(|(n, _)| n == name).unwrap();
        let fields = schema.nodes[ty].1.iter();
        let values = fields.map(|f| {
            let given = set.iter().find(|(name, _)| *name == f.name);
            given.map_or_else(
                || super::bounds::smallest(&f.ty, 0, schema),
                |(_, v)| v.clone(),
            )
        });
        (ty, values.collect())
    };
    let list = |nodes: &[usize]| Value::List(nodes.iter().map(|n| Value::Node(*n)).collect());
    let nodes = vec![
        node("RecordField", &[]),
        node("RecordField", &[]),
        node(
            "RecordExpr",
            &[("fields", list(&[0, 1])), ("items", list(&[0, 1]))],
        ),
        node(
            "ExprDecl",
            &[("expr", Value::Option(Some(Box::new(Value::Node(2)))))],
        ),
        node("ModuleOrNamespace", &[("decls", list(&[3]))]),
        node("ImplFile", &[("modules", list(&[4]))]),
    ];
    let language = schema.languages[0].0;
    let bytes = File { language, nodes }.encoded(schema);
    let (file, again) = (
        v11::File::read(&bytes).unwrap(),
        v11::File::read(&bytes).unwrap(),
    );
    let record = |file: &v11::File| {
        let ParsedInput::ImplFile(root) = file.root() else {
            panic!("an implementation file")
        };
        let decl = root.modules().next().unwrap().decls().next();
        let Some(ModuleDecl::Expr(decl)) = decl else {
            panic!("an expression")
        };
        let Some(Expr::Record(record)) = decl.expr() else {
            panic!("a record")
        };
        let fields: Vec<String> = record.fields().map(|f| format!("{f:?}")).collect();
        assert_eq!(fields, ["RecordField#0", "RecordField#1"]);
        let hash = RandomState::new();
        for (i, field) in record.fields().enumerate() {
            for (j, item) in record.items().enumerate() {
                let RecordExprItem::Field(item) = item else {
                    panic!("a field")
                };
                assert_eq!(field == item, i == j);
                assert!(i != j || hash.hash_one(field) == hash.hash_one(item));
            }
        }
    };
    record(&file);
    record(&again);
    assert_eq!(file.root(), file.root());
    assert_ne!(
        file.root(),
        again.root(),
        "two files read of the same bytes"
    );
}

/// Every value of `ty` with one reference in it, to the first node, and the rest as
/// small as it can be: one for each place in the type that a reference may stand.
fn references(schema: &Schema, ty: &Ty) -> Vec<Value> {
    match ty {
        Ty::Ref(_) => vec![Value::Node(0)],
        Ty::Option(ty) => (references(schema, ty).into_iter())
            .map(|v| Value::Option(Some(Box::new(v))))
            .collect(),
        Ty::List(ty) => (references(schema, ty).into_iter())
            .map(|v| Value::List(vec![v]))
            .collect(),
        Ty::Value(name) => {
            let mut out = Vec::new();
            for (tag, (_, fields)) in schema.values[name].iter().enumerate() {
                for (at, field) in fields.iter().enumerate() {
                    for reference in references(schema, &field.ty) {
                        let others = fields.iter();
                        let others = others.map(|f| super::bounds::smallest(&f.ty, 1, schema));
                        let mut values: Vec<Value> = others.collect();
                        values[at] = reference;
                        out.push(Value::Variant(tag, values));
                    }
                }
            }
            out
        }
        Ty::Bool | Ty::U32 | Ty::I32 | Ty::Text => Vec::new(),
    }
}

/// Each place a reference may stand takes a node of the types the schema gives it
/// and of no other, and so does the root: every place against every type.
#[test]
fn a_reference_is_to_a_node_of_its_type() {
    use super::bounds::node;
    for (case, schema) in CASES.iter() {
        let language = schema.languages[0].0;
        let root = schema.types("ImplFile")[0];
        let (mut taken, mut refused) = (0, 0);
        let mut check = |nodes: Vec<(usize, Vec<Value>)>| {
            let bytes = File { language, nodes }.encoded(schema);
            match check_bytes(case, schema, &bytes) {
                Ok(None) => taken += 1,
                Ok(Some(error)) => {
                    assert!(matches!(error.why, Malformed::WrongNode(_)), "{error}");
                    refused += 1;
                }
                Err(e) => panic!("{}: {e}", case.module),
            }
        };
        for ty in 0..schema.nodes.len() {
            check(vec![node(schema, ty, 0, None)]);
            for (holder, (_, fields)) in schema.nodes.iter().enumerate() {
                for (at, field) in fields.iter().enumerate() {
                    for value in references(schema, &field.ty) {
                        check(vec![
                            node(schema, ty, 0, None),
                            node(schema, holder, 1, Some((at, value))),
                            node(schema, root, 2, None),
                        ]);
                    }
                }
            }
        }
        assert!(
            taken > 5000 && refused > 5 * taken,
            "{taken} taken, {refused} refused"
        );
    }
}
