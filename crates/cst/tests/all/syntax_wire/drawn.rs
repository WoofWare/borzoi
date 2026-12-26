//! Files drawn from the schemas, and bytes near them, as the reader takes them.

use std::collections::BTreeSet;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_syntax_wire::{Malformed, ReadError};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use super::schema::{Draw, File, Schema, Value};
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
            if file.language != language {
                return Err(format!("read as version {language} of {}", file.language));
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
/// every variant, and each option and list with something in it and with nothing.
pub fn places(schema: &Schema, file: &File, seen: &mut BTreeSet<String>) {
    fn value(
        schema: &Schema,
        v: &Value,
        ty: &super::schema::Ty,
        at: &str,
        seen: &mut BTreeSet<String>,
    ) {
        use super::schema::Ty;
        match (v, ty) {
            (Value::Option(inner), Ty::Option(ty)) => {
                seen.insert(format!("{at}? {}", inner.is_some()));
                if let Some(inner) = inner {
                    value(schema, inner, ty, at, seen);
                }
            }
            (Value::List(items), Ty::List(ty)) => {
                seen.insert(format!("{at}[] {}", !items.is_empty()));
                items.iter().for_each(|v| value(schema, v, ty, at, seen));
            }
            (Value::Variant(tag, vs), Ty::Value(name)) => {
                let (variant, fields) = &schema.values[name][*tag];
                seen.insert(format!("{name}::{variant}"));
                for (v, f) in vs.iter().zip(fields) {
                    value(
                        schema,
                        v,
                        &f.ty,
                        &format!("{name}::{variant}.{}", f.name),
                        seen,
                    );
                }
            }
            (Value::Bool(b), _) => {
                seen.insert(format!("{at} {b}"));
            }
            _ => {}
        }
    }
    for (ty, values) in &file.nodes {
        let (name, fields) = &schema.nodes[*ty];
        seen.insert(name.clone());
        for (v, f) in values.iter().zip(fields) {
            value(schema, v, &f.ty, &format!("{name}.{}", f.name), seen);
        }
    }
}

/// How many places a schema has for [`places`] to find, but for those no accessor
/// leads to from a file's root.
pub fn all_places(schema: &Schema) -> BTreeSet<String> {
    use super::schema::Ty;
    let mut out = BTreeSet::new();
    let mut nodes: Vec<usize> = schema.types("ParsedInput");
    let mut values: Vec<&str> = Vec::new();
    let (mut node, mut enumeration) = (0, 0);
    let mut field = |at: String, ty: &'_ Ty, nodes: &mut Vec<usize>| -> Option<String> {
        let mut inner = ty;
        match ty {
            Ty::Option(ty) => {
                out.extend([format!("{at}? true"), format!("{at}? false")]);
                inner = ty;
            }
            Ty::List(ty) => {
                out.extend([format!("{at}[] true"), format!("{at}[] false")]);
                inner = ty;
            }
            Ty::Bool => out.extend([format!("{at} true"), format!("{at} false")]),
            _ => {}
        }
        match inner {
            Ty::Ref(name) => {
                for ty in schema.types(name) {
                    if !nodes.contains(&ty) {
                        nodes.push(ty);
                    }
                }
                None
            }
            Ty::Value(name) => Some(name.clone()),
            _ => None,
        }
    };
    let mut names = BTreeSet::new();
    while node < nodes.len() || enumeration < values.len() {
        if node < nodes.len() {
            let (name, fields) = &schema.nodes[nodes[node]];
            node += 1;
            names.insert(name.clone());
            for f in fields {
                if let Some(value) = field(format!("{name}.{}", f.name), &f.ty, &mut nodes) {
                    let (key, _) = schema.values.get_key_value(&value).expect("a value enum");
                    if !values.contains(&key.as_str()) {
                        values.push(key);
                    }
                }
            }
        } else {
            let name = values[enumeration];
            enumeration += 1;
            for (variant, fields) in &schema.values[name] {
                names.insert(format!("{name}::{variant}"));
                for f in fields {
                    field(format!("{name}::{variant}.{}", f.name), &f.ty, &mut nodes);
                }
            }
        }
    }
    out.extend(names);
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
