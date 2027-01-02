//! Each schema has a place for every line of its facade's lock, and `Unsupported`
//! besides, read here by a program that is not the generator.

use std::collections::BTreeSet;

use borzoi_astgen::facade::{PUBLISHED, checked_in_lock, versions};
use borzoi_astgen::lock::{self, Line, Lock, Payload};
use borzoi_astgen::shape::{Elem, Shape};

use super::CASES;
use super::schema::{DOCUMENT, Field, Schema, Ty};

/// The accessors that answer with a range alone, which no wire holds.
const RANGES: &[(&str, &str)] = &[("ActivePatName", "name_range")];

/// The types of reference that may be to an `Unsupported`, which is in no lock.
const MARKABLE: &[&str] = &[
    "Expr",
    "Measure",
    "MemberDefn",
    "ModuleDecl",
    "Pat",
    "RationalConst",
    "SigDecl",
    "Type",
    "TypeDefnRepr",
];

/// What `schema` has with no `Unsupported`, which is as the document says.
fn of_the_facade(schema: &Schema) -> Schema {
    let mut facade = schema.clone();
    let field = |name: &str, ty| Field {
        name: name.to_owned(),
        ty,
    };
    let marker = (
        "Unsupported".to_owned(),
        vec![
            field("identifiers", Ty::List(Box::new(Ty::Text))),
            field("what", Ty::Text),
        ],
    );
    let at = facade.nodes.iter().position(|node| *node == marker);
    facade.nodes.remove(at.expect("the marker"));
    let variant = ("Unsupported".to_owned(), "Unsupported".to_owned());
    let mut markable = Vec::new();
    for (name, variants) in &mut facade.enums {
        if let Some(at) = variants.iter().position(|v| *v == variant) {
            variants.remove(at);
            markable.push(name.as_str());
        }
    }
    assert_eq!(markable, MARKABLE);
    facade
}

fn ty_of(shape: &Shape) -> Option<Ty> {
    let elem = match shape.elem() {
        Elem::Node(name) | Elem::Enum(name) => Ty::Ref(name.clone()),
        Elem::Value(name) => Ty::Value(name.clone()),
        Elem::Token | Elem::StaticStr | Elem::String => Ty::Text,
        Elem::Bool => Ty::Bool,
        Elem::Usize => Ty::U32,
        Elem::I32 => Ty::I32,
        Elem::TextRange => return None,
        Elem::Tuple(items) => match items.as_slice() {
            [Elem::StaticStr, Elem::TextRange] => Ty::Text,
            other => panic!("no wire form is known for a tuple of {other:?}"),
        },
    };
    Some(match shape {
        Shape::One(_) => elem,
        Shape::Option(_) => Ty::Option(Box::new(elem)),
        Shape::Iter(_) | Shape::Vec(_) => Ty::List(Box::new(elem)),
    })
}

/// Holds `schema` to `lock`: neither has what the other has not.
fn check(schema: &Schema, lock: &Lock) {
    let names = lock.names();
    let nodes: BTreeSet<&String> = schema.nodes.iter().map(|(n, _)| n).collect();
    assert_eq!(nodes, names.nodes.iter().collect());
    let enums: BTreeSet<&String> = schema.enums.keys().collect();
    assert_eq!(enums, names.enums.iter().collect());
    let values: BTreeSet<&String> = schema.values.keys().collect();
    assert_eq!(values, names.values.iter().collect());

    let mut ranges = Vec::new();
    let (mut accessors, mut variants, mut cases) = (0, 0, 0);
    for line in &lock.lines {
        match line {
            Line::Accessor {
                owner, name, shape, ..
            } => {
                let (_, fields) = (schema.nodes.iter().find(|(n, _)| n == owner)).unwrap();
                let field = fields.iter().find(|f| f.name == *name);
                assert_eq!(
                    field.map(|f| &f.ty),
                    ty_of(shape).as_ref(),
                    "{owner}::{name}"
                );
                match field {
                    Some(_) => accessors += 1,
                    None => ranges.push((owner.as_str(), name.as_str())),
                }
            }
            Line::Enum {
                name,
                variant,
                node,
            } => {
                variants += 1;
                let has = schema.enums[name].contains(&(variant.clone(), node.clone()));
                assert!(has, "{name}::{variant}");
            }
            Line::Value {
                name,
                variant,
                payload,
            } => {
                cases += 1;
                let field = |name: &str, shape: &Shape| Field {
                    name: name.to_owned(),
                    ty: ty_of(shape).expect("no range alone"),
                };
                let carried: Vec<Field> = match payload {
                    Payload::Unit => Vec::new(),
                    Payload::Tuple(shapes) => (shapes.iter().enumerate())
                        .map(|(i, s)| field(&i.to_string(), s))
                        .collect(),
                    Payload::Named(fields) => fields.iter().map(|(n, s)| field(n, s)).collect(),
                };
                let has = schema.values[name].contains(&(variant.clone(), carried));
                assert!(has, "{name}::{variant}");
            }
            Line::Node { .. } | Line::Derive { .. } | Line::AliasOf { .. } => {}
        }
    }
    assert_eq!(ranges, RANGES);
    let count = |of: &mut dyn Iterator<Item = usize>| of.sum::<usize>();
    assert_eq!(
        count(&mut schema.nodes.iter().map(|(_, f)| f.len())),
        accessors
    );
    assert_eq!(count(&mut schema.enums.values().map(Vec::len)), variants);
    assert_eq!(count(&mut schema.values.values().map(Vec::len)), cases);
}

#[test]
fn a_schema_has_a_place_for_every_line_of_its_lock() {
    let mut served = Vec::new();
    for version in versions() {
        let module = version.module();
        if !PUBLISHED.contains(&module.as_str()) {
            continue;
        }
        let text = checked_in_lock(&version).expect("a published facade has a lock");
        let lock = lock::parse(&text).expect("a lock");
        let head = lock.alias_of().unwrap_or(&module);
        let (case, schema) = (CASES.iter().find(|(case, _)| case.module == head))
            .unwrap_or_else(|| panic!("the published `{module}` has no wire"));
        if head == module {
            check(&of_the_facade(schema), &lock);
        }
        served.push(
            case.versions
                .iter()
                .find(|v| format!("{v:?}") == version.variant),
        );
    }
    assert!(served.iter().all(Option::is_some), "{served:?}");
    let versions: usize = CASES.iter().map(|(case, _)| case.versions.len()).sum();
    assert_eq!(served.len(), versions);
}

/// The document's table of the schemas has each of them, with its versions and its digest.
#[test]
fn the_document_lists_the_schemas() {
    let rows: String = CASES
        .iter()
        .map(|(case, schema)| {
            let versions: Vec<String> = case.versions.iter().map(|v| v.to_string()).collect();
            let (versions, module) = (versions.join(", "), case.module);
            format!(
                "| {versions} | `{module}.txt` | `{:#018x}` |\n",
                schema.digest
            )
        })
        .collect();
    let (_, table) = DOCUMENT
        .split_once("| F# | schema | digest |\n| --- | --- | --- |\n")
        .expect("the document lists the schemas");
    assert_eq!(table, rows);
}

/// The reader is of the schemas and the document it is held to.
#[test]
fn each_reader_names_its_schemas_digest() {
    for (case, schema) in CASES.iter() {
        assert_eq!(case.digest, schema.digest, "{}", case.module);
    }
    let digests: BTreeSet<u64> = CASES.iter().map(|(_, s)| s.digest).collect();
    assert_eq!(digests.len(), CASES.len(), "two facades have one schema");
}

/// An author who doesn't read Rust has only the comments in the schema to learn from.
#[test]
fn each_node_and_field_has_a_comment_that_is_not_about_rust() {
    for (case, schema) in CASES.iter() {
        let nodes = case.schema.split("\nNode =\n").nth(1).expect("the nodes");
        let nodes = nodes.split("\n\n").next().expect("their lines");
        // What each comment is on: a node, or a field after its node.
        let mut described: Vec<(&str, Vec<&str>)> = Vec::new();
        for line in nodes.lines() {
            // `  | 7 AnonType underscore:string?`, `  -- A …` and then `  --   underscore: The …`,
            // with two more spaces on the other lines of a field's comment.
            if line.starts_with("  | ") {
                let node = line.split(' ').nth(4).expect("a name");
                described.push((node, Vec::new()));
                continue;
            }
            let (node, fields) = described.last_mut().expect("its node");
            let comment = line.strip_prefix("  -- ").expect("a comment");
            assert!(!comment.trim().is_empty(), "{node}: an empty comment");
            for word in ["Self", "eturns", "iterator", "has an error"] {
                assert!(!comment.contains(word), "{}: {comment}", case.module);
            }
            match comment.strip_prefix("  ") {
                None if fields.is_empty() => fields.push("the node"),
                Some(text) if !text.starts_with(' ') => {
                    let (field, what) = text.split_once(": ").expect("what the field is");
                    assert!(!what.is_empty(), "{node}: nothing on {field}");
                    fields.push(field.split(' ').next().expect("a name"));
                }
                _ => {}
            }
        }
        let wanted = schema.nodes.iter().map(|(name, fields)| {
            let fields = fields.iter().map(|field| field.name.as_str());
            (
                name.as_str(),
                ["the node"].into_iter().chain(fields).collect(),
            )
        });
        let wanted: Vec<(&str, Vec<&str>)> = wanted.collect();
        assert_eq!(described, wanted, "{}", case.module);
    }
}
