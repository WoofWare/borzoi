//! Generate the code that sends an F# syntax tree to a source generator.
//!
//! The host uses the writer to encode the tree. The generator uses the
//! reader to get back the same nodes, token text and values. For example,
//! `ParenExpr::inner` identifies the same expression on both sides.
//! Source ranges are omitted. An accessor that only returns a range has
//! no counterpart in the reader.
//!
//! The format has one node that no facade has, `Unsupported`. It stands for syntax
//! that the facade can't express. The writer never writes it.
//!
//! Each distinct published facade has its own schema, reader and writer.
//! Versions with the same facade share all three. For example, F# 10 uses
//! the F# 9 definitions. Preview has no published format.
//!
//! See `docs/syntax-wire.md` for the encoding.
use std::collections::{BTreeMap, BTreeSet};

use crate::facade::Version;
use crate::lock::{Line, Lock, Payload};
use crate::shape::{Elem, Shape};
use crate::{comments, reformat, screaming_snake};

/// The format specification. Its table of values contributes to the schema ID.
const DOCUMENT: &str = include_str!("../../../docs/syntax-wire.md");

const CRATE: &str = "crates/syntax-wire";

/// Path to the table of accessors that the round-trip tests compare.
pub const TABLE_PATH: &str = "crates/cst/tests/all/syntax_wire/table.rs";

/// Returns the path to the schema for `module` relative to the repository root.
pub fn schema_path(module: &str) -> String {
    format!("{CRATE}/schemas/{module}.txt")
}

fn reader_path(module: &str) -> String {
    format!("{CRATE}/src/generated/{module}.rs")
}

fn writer_path(module: &str) -> String {
    format!("{CRATE}/src/generated/write/{module}.rs")
}

/// Returns the paths of the schema, reader and writer for a published
/// module, relative to the repository root. For an alias, pass the name
/// of the module it re-exports.
pub fn paths_of(module: &str) -> Vec<String> {
    vec![
        schema_path(module),
        reader_path(module),
        writer_path(module),
    ]
}

// These lists cover the return types and enum fields in the published
// locks. Before adding a shape, check that the syntax-wire tests can
// generate and read it and that Surface::borrows gives it the right lifetime.
/// The return types that the writer can encode, grouped by [`shape_kind`].
const ANSWERED: &[&str] = &[
    "iter enum",
    "iter node",
    "iter token",
    "iter value",
    "one bool",
    "one usize",
    "one value",
    "option enum",
    "option i32",
    "option node",
    "option static-str",
    "option string",
    "option token",
    "option value",
    "vec enum",
    "vec usize",
    "vec value",
];
/// Field types that can appear in variants of a value enum.
const CARRIED: &[&str] = &["one enum", "one node", "one token", "option token"];

/// Groups types by container and element, so `Option<Expr>` becomes `option enum`.
fn shape_kind(shape: &Shape) -> String {
    let container = match shape {
        Shape::One(_) => "one",
        Shape::Option(_) => "option",
        Shape::Iter(_) => "iter",
        Shape::Vec(_) => "vec",
    };
    let elem = match shape.elem() {
        Elem::Node(_) => "node",
        Elem::Enum(_) => "enum",
        Elem::Value(_) => "value",
        Elem::Token => "token",
        Elem::Bool => "bool",
        Elem::Usize => "usize",
        Elem::I32 => "i32",
        Elem::StaticStr => "static-str",
        Elem::String => "string",
        Elem::TextRange | Elem::Tuple(_) => unreachable!("not on the wire"),
    };
    format!("{container} {elem}")
}

/// The node type that stands for syntax that a facade can't express. It is in the
/// schemas and the readers, and in no lock. `docs/syntax-wire.md` says what it means.
const MARKER: &str = "Unsupported";

/// The dispatch enums that have a variant for [`MARKER`].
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

/// And those that don't. If a file can't have a root, it can't be given at all. An
/// item of a record is also in the record's `fields`, which is a list of plain
/// nodes. A marked item would be missing from there, so the whole record is marked.
const NOT_MARKABLE: &[&str] = &["ParsedInput", "RecordExprItem", "RecordReprItem"];

/// The fields of [`MARKER`], in the order in which they are written.
fn marker_fields() -> Vec<Field> {
    let field = |name: &str, shape, doc: &str| Field {
        name: name.to_string(),
        shape,
        doc: doc
            .replace("\n///\n", "\n")
            .replace("/// ", "")
            .replace("\n", " "),
    };
    let [identifiers, what] = MARKER_FIELD_DOCS;
    vec![
        field("identifiers", Shape::Iter(Elem::Token), identifiers),
        field("what", Shape::One(Elem::Token), what),
    ]
}

/// The documentation of the reader's type for [`MARKER`].
const MARKER_DOC: &str = "\
/// Syntax that this version of F# doesn't have.
///
/// It stands for exactly one piece of syntax: a whole expression, declaration, type
/// and so on. It never means that something is absent. If your generator needs the
/// part of the file that this stands for, it has to refuse. Otherwise it can ignore it.
///
/// The marker can hide a declaration, an attribute or a use of a name only if the
/// name is in [`identifiers`](Self::identifiers).
";

/// The documentation of each accessor of [`MARKER`], in the order of [`marker_fields`].
const MARKER_FIELD_DOCS: [&str; 2] = [
    "\
/// Every identifier in the source that this stands for, as the source writes it, so
/// with any double backticks. Each is given once, in the order of its first appearance.
///
/// This is the only thing about the hidden syntax that a program can rely on.
",
    "\
/// Says what the syntax is, for a person to read. The words can change in any
/// release, so don't compare them.
",
];

const HEADER: &str = "// Generated by `tools/astgen`. Do not edit by hand.\n\
                      // Regenerate with `cargo run -p borzoi-astgen --example generate`.\n";

/// A published facade and all the language versions that use it.
pub struct Head<'a> {
    /// The module that defines the types, for example `v9`.
    pub module: String,
    /// The API that determines which nodes and fields the writer encodes.
    pub lock: &'a Lock,
    /// The module's own version followed by its aliases, for example F# 9 and F# 10.
    pub serves: Vec<&'a Version>,
}

/// A field that stores an accessor result or part of an enum variant.
struct Field {
    name: String,
    shape: Shape,
    /// The accessor's doc comment, or nothing for part of an enum variant.
    doc: String,
}

/// A value enum's variant.
struct Variant {
    name: String,
    /// True for named fields, false for positional fields or no fields.
    named: bool,
    fields: Vec<Field>,
}

/// The parts of a facade's API that appear in the encoded tree.
struct Surface {
    module: String,
    serves: Vec<Version>,
    /// Node types and their fields, indexed by the numeric tag in the file.
    /// [`MARKER`] is one of them.
    nodes: Vec<(String, Vec<Field>)>,
    /// The doc comment of each node type's first syntax kind.
    node_docs: BTreeMap<String, String>,
    /// Each dispatch enum's variants in the facade, `(variant, node)`. Use
    /// [`Surface::variants`] for those in the file.
    enums: BTreeMap<String, Vec<(String, String)>>,
    values: BTreeMap<String, Vec<Variant>>,
}

/// Removes ranges from a field. A name paired with a range becomes just a name.
fn elem_on_wire(elem: &Elem) -> Result<Option<Elem>, String> {
    match elem {
        Elem::TextRange => Ok(None),
        Elem::Tuple(items) => {
            let mut kept = Vec::new();
            for item in items {
                kept.extend(elem_on_wire(item)?);
            }
            match kept.len() {
                0 => Ok(None),
                1 => Ok(kept.pop()),
                _ => Err(
                    "the tuple still has multiple fields after removing source ranges".to_string(),
                ),
            }
        }
        other => Ok(Some(other.clone())),
    }
}

/// Removes ranges while preserving the container, such as `Option`.
fn shape_on_wire(shape: &Shape) -> Result<Option<Shape>, String> {
    let elem = elem_on_wire(shape.elem())?;
    Ok(elem.map(|e| match shape {
        Shape::One(_) => Shape::One(e),
        Shape::Option(_) => Shape::Option(e),
        Shape::Iter(_) => Shape::Iter(e),
        Shape::Vec(_) => Shape::Vec(e),
    }))
}

/// Returns the encoded field, or `None` for a range-only accessor.
fn field(known: &[&str], owner: &str, name: &str, shape: &Shape) -> Result<Option<Field>, String> {
    let shape =
        shape_on_wire(shape).map_err(|e| format!("cannot encode `{owner}::{name}`: {e}"))?;
    if let Some(kind) = shape.as_ref().map(shape_kind)
        && !known.contains(&kind.as_str())
    {
        return Err(format!(
            "cannot encode `{owner}::{name}` with shape `{kind}`. Check the supported \
             accessor and enum field types in tools/astgen/src/wire.rs"
        ));
    }
    Ok(shape.map(|shape| Field {
        name: name.to_string(),
        shape,
        doc: String::new(),
    }))
}

impl Surface {
    fn from_facade(head: &Head<'_>) -> Result<Surface, String> {
        let names = head.lock.names();
        let mut nodes: BTreeMap<String, Vec<Field>> = names
            .nodes
            .iter()
            .map(|n| (n.clone(), Vec::new()))
            .collect();
        let mut enums: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        let mut values: BTreeMap<String, Vec<Variant>> = BTreeMap::new();
        let marker_doc = "Syntax that this version of F# doesn't have. See docs/syntax-wire.md.";
        let mut node_docs = BTreeMap::from([(MARKER.to_string(), marker_doc.to_string())]);
        for line in &head.lock.lines {
            match line {
                Line::Accessor {
                    owner,
                    name,
                    shape,
                    delegate,
                } => {
                    let fields = nodes.get_mut(owner).ok_or_else(|| {
                        format!("accessor `{owner}::{name}` belongs to an unknown node type")
                    })?;
                    if let Some(mut field) = field(ANSWERED, owner, name, shape)? {
                        let method = delegate.as_ref().unwrap_or(name);
                        field.doc = comments::of_accessor(owner, method)?.to_string();
                        fields.push(field);
                    }
                }
                Line::Enum {
                    name,
                    variant,
                    node,
                } => {
                    let variants = enums.entry(name.clone()).or_default();
                    // The reader has only the node type to identify the variant.
                    if variants.iter().any(|(_, n)| n == node) {
                        return Err(format!(
                            "two variants of `{name}` wrap `{node}`, so the reader cannot distinguish them"
                        ));
                    }
                    variants.push((variant.clone(), node.clone()));
                }
                Line::Value {
                    name,
                    variant,
                    payload,
                } => {
                    let variant_path = format!("{name}::{variant}");
                    let (named, fields) = match payload {
                        Payload::Unit => (false, Vec::new()),
                        Payload::Tuple(shapes) => (
                            false,
                            (shapes.iter().enumerate())
                                .map(|(i, s)| field(CARRIED, &variant_path, &i.to_string(), s))
                                .collect::<Result<Vec<_>, _>>()?,
                        ),
                        Payload::Named(fields) => (
                            true,
                            (fields.iter())
                                .map(|(n, s)| field(CARRIED, &variant_path, n, s))
                                .collect::<Result<Vec<_>, _>>()?,
                        ),
                    };
                    let whole = fields.len();
                    let fields: Vec<Field> = fields.into_iter().flatten().collect();
                    if fields.len() != whole {
                        return Err(format!(
                            "a field of `{variant_path}` contains only source ranges"
                        ));
                    }
                    values.entry(name.clone()).or_default().push(Variant {
                        name: variant.clone(),
                        named,
                        fields,
                    });
                }
                Line::Node { node, kind } => {
                    if !node_docs.contains_key(node) {
                        node_docs.insert(node.clone(), comments::of_kind(kind)?.to_string());
                    }
                }
                Line::Derive { .. } | Line::AliasOf { .. } => {}
            }
        }
        if nodes.insert(MARKER.to_string(), marker_fields()).is_some() {
            return Err(format!(
                "the facade has a node type of its own named `{MARKER}`"
            ));
        }
        for (name, variants) in &enums {
            if MARKABLE.contains(&name.as_str()) == NOT_MARKABLE.contains(&name.as_str()) {
                return Err(format!(
                    "add `{name}` to MARKABLE or NOT_MARKABLE in tools/astgen/src/wire.rs, to say \
                     whether `{MARKER}` can stand in its place"
                ));
            }
            if variants.iter().any(|(variant, _)| variant == MARKER) {
                return Err(format!(
                    "`{name}` has a variant of its own named `{MARKER}`"
                ));
            }
        }
        Ok(Surface {
            module: head.module.clone(),
            serves: head.serves.iter().map(|v| **v).collect(),
            nodes: nodes.into_iter().collect(),
            node_docs,
            enums,
            values,
        })
    }

    fn tag(&self, node: &str) -> usize {
        (self.nodes.iter().position(|(n, _)| n == node)).expect("a lock names only its own nodes")
    }

    /// The variants of a dispatch enum in the file: the facade's, and [`MARKER`] last
    /// if the enum can have one.
    fn variants<'a>(&'a self, name: &str) -> impl Iterator<Item = (&'a str, &'a str)> {
        let marker = MARKABLE.contains(&name).then_some((MARKER, MARKER));
        let own = self.enums[name].iter();
        own.map(|(variant, node)| (variant.as_str(), node.as_str()))
            .chain(marker)
    }

    /// Returns the accepted node tags in ascending order.
    fn tags(&self, name: &str) -> Vec<usize> {
        let mut tags: Vec<usize> = self.variants(name).map(|(_, n)| self.tag(n)).collect();
        tags.sort();
        tags
    }

    /// Does this enum need a lifetime parameter in the reader?
    fn borrows(&self, value: &str) -> bool {
        // Every field type in CARRIED borrows from the decoded tree.
        self.values[value].iter().any(|v| !v.fields.is_empty())
    }
}

// ---- the schema ----

fn schema_type(shape: &Shape) -> String {
    let elem = match shape.elem() {
        Elem::Node(n) | Elem::Enum(n) => format!("&{n}"),
        Elem::Value(n) => n.clone(),
        Elem::Token | Elem::StaticStr | Elem::String => "string".to_string(),
        Elem::Bool => "bool".to_string(),
        Elem::Usize => "u32".to_string(),
        Elem::I32 => "i32".to_string(),
        Elem::TextRange | Elem::Tuple(_) => unreachable!("not on the wire"),
    };
    match shape {
        Shape::One(_) => elem,
        Shape::Option(_) => format!("{elem}?"),
        Shape::Iter(_) | Shape::Vec(_) => format!("[{elem}]"),
    }
}

fn schema_fields(fields: &[Field]) -> String {
    fields
        .iter()
        .map(|f| format!(" {}:{}", f.name, schema_type(&f.shape)))
        .collect()
}

/// The names that a comment can use: `Node`, `Node.field`, `Enum` and `Enum.Variant`.
fn names(s: &Surface) -> BTreeSet<String> {
    let nodes = s.nodes.iter();
    let nodes = nodes.map(|(name, fields)| (name, fields.iter().map(|f| &f.name).collect()));
    let enums = s.enums.iter();
    let enums = enums.map(|(name, variants)| (name, variants.iter().map(|(v, _)| v).collect()));
    let values = s.values.iter();
    let values = values.map(|(name, variants)| (name, variants.iter().map(|v| &v.name).collect()));
    let all = nodes.chain(enums).chain(values);
    all.flat_map(|(name, parts): (_, Vec<&String>)| {
        let parts: Vec<String> = parts.iter().map(|part| format!("{name}.{part}")).collect();
        parts.into_iter().chain([name.clone()])
    })
    .collect()
}

/// Describes an encoded tree using the notation in `docs/syntax-wire.md`.
fn schema(s: &Surface) -> Result<String, String> {
    let known = names(s);
    let mut out = format!(
        "-- GENERATED by tools/astgen from crates/cst/facades/{}.lock. The notation, how each\n\
         -- value is written, and what {MARKER} means are in docs/syntax-wire.md.\n\
         --\n\
         -- Below each node is what it is, and what its fields are. A field with a `?` can be\n\
         -- missing. \"Always seen\" says that it never was in the files that we tried. Those are the\n\
         -- F# compiler's own sources and tests, and a few that we wrote. That isn't a promise, so if\n\
         -- your generator needs such a field and it is missing, refuse the file.\n\n\
         File = schema:digest nodes:[Node]\n\nNode =\n",
        s.module
    );
    for (tag, (name, fields)) in s.nodes.iter().enumerate() {
        out.push_str(&format!("  | {tag} {name}{}\n", schema_fields(fields)));
        out.push_str(&comments::of_node(&known, name, &s.node_docs[name])?);
        for f in fields {
            out.push_str(&comments::of_field(&known, name, &f.name, &f.doc)?);
        }
    }
    for (name, variants) in &s.values {
        out.push_str(&format!("\n{name} =\n"));
        let docs = crate::facade::value_docs(name);
        let docs = docs.ok_or_else(|| format!("`{name}` has no doc comment"))?;
        out.push_str(&comments::of_node(&known, name, &docs.doc.join(" "))?);
        for (tag, v) in variants.iter().enumerate() {
            out.push_str(&format!(
                "  | {tag} {}{}\n",
                v.name,
                schema_fields(&v.fields)
            ));
            let doc = docs.variants.iter().find(|variant| variant.name == v.name);
            if let Some(doc) = doc.filter(|variant| !variant.doc.is_empty()) {
                out.push_str(&comments::of_node(&known, name, &doc.doc.join(" "))?);
            }
        }
    }
    for name in s.enums.keys() {
        out.push_str(&format!("\n&{name} =\n"));
        for (variant, node) in s.variants(name) {
            out.push_str(&format!("  | {variant} &{node}\n"));
        }
    }
    Ok(out)
}

/// Returns the schema ID that the writer puts in the file header.
fn schema_id(schema: &str) -> u64 {
    // The format specifies FNV-1a over the table of values and the schema.
    // Omit schema comments and put a single space after each word.
    let (_, table) = DOCUMENT
        .split_once("| --- | --- |\n")
        .expect("the document has a table of values");
    let table = table.lines().take_while(|line| line.starts_with('|'));
    let schema = schema
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"));
    table
        .chain(schema)
        .flat_map(str::split_whitespace)
        .flat_map(|word| word.bytes().chain(*b" "))
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

// ---- the reader ----

/// The name of the constant that holds a dispatch enum's types or a value enum's
/// variants.
fn enum_constant_name(name: &str) -> String {
    screaming_snake(name)
}

fn reader_shape(s: &Surface, shape: &Shape) -> String {
    let elem = match shape.elem() {
        Elem::Node(n) => format!("Elem::Node(&[{}])", s.tag(n)),
        Elem::Enum(n) => format!("Elem::Node({})", enum_constant_name(n)),
        Elem::Value(n) => format!("Elem::Value({})", enum_constant_name(n)),
        Elem::Token | Elem::StaticStr | Elem::String => "Elem::Text".to_string(),
        Elem::Bool => "Elem::Bool".to_string(),
        Elem::Usize => "Elem::U32".to_string(),
        Elem::I32 => "Elem::I32".to_string(),
        Elem::TextRange | Elem::Tuple(_) => unreachable!("not on the wire"),
    };
    match shape {
        Shape::One(_) => format!("Shape::One({elem})"),
        Shape::Option(_) => format!("Shape::Option({elem})"),
        Shape::Iter(_) | Shape::Vec(_) => format!("Shape::List({elem})"),
    }
}

fn reader_fields(s: &Surface, fields: &[Field]) -> String {
    let fields: Vec<String> = fields
        .iter()
        .map(|f| {
            format!(
                "Field {{ name: \"{}\", shape: {} }}",
                f.name,
                reader_shape(s, &f.shape)
            )
        })
        .collect();
    format!("&[{}]", fields.join(", "))
}

/// The return type of the accessor in the generated reader.
fn reader_type(s: &Surface, shape: &Shape) -> String {
    let elem = match shape.elem() {
        Elem::Node(n) | Elem::Enum(n) => format!("{n}<'t>"),
        Elem::Value(n) if s.borrows(n) => format!("{n}<'t>"),
        Elem::Value(n) => n.clone(),
        Elem::Token | Elem::StaticStr | Elem::String => "&'t str".to_string(),
        Elem::Bool => "bool".to_string(),
        Elem::Usize => "usize".to_string(),
        Elem::I32 => "i32".to_string(),
        Elem::TextRange | Elem::Tuple(_) => unreachable!("not on the wire"),
    };
    match shape {
        Shape::One(_) => elem,
        Shape::Option(_) => format!("Option<{elem}>"),
        Shape::Iter(_) => format!("impl Iterator<Item = {elem}> + 't"),
        Shape::Vec(_) => format!("Vec<{elem}>"),
    }
}

fn reader_value_enum(s: &Surface, name: &str, variants: &[Variant], out: &mut String) {
    let lifetime = if s.borrows(name) { "<'t>" } else { "" };
    let docs = crate::facade::value_docs(name);
    if let Some(docs) = docs {
        crate::push_doc(docs.doc, "", out);
    }
    out.push_str(&format!(
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\npub enum {name}{lifetime} {{\n"
    ));
    for v in variants {
        if let Some(variant) = docs.and_then(|d| d.variants.iter().find(|item| item.name == v.name))
        {
            crate::push_doc(variant.doc, "    ", out);
        }
        let types = v.fields.iter().map(|f| (f, reader_type(s, &f.shape)));
        let fields: Vec<String> = types
            .map(|(f, ty)| match v.named {
                true => format!("{}: {ty}", f.name),
                false => ty,
            })
            .collect();
        out.push_str(&match (fields.is_empty(), v.named) {
            (true, _) => format!("{},\n", v.name),
            (false, true) => format!("{} {{ {} }},\n", v.name, fields.join(", ")),
            (false, false) => format!("{}({}),\n", v.name, fields.join(", ")),
        });
    }
    let (tree, fields) = if s.borrows(name) {
        ("tree", "fields")
    } else {
        ("_", "_")
    };
    out.push_str(&format!(
        "}}\n\nimpl<'t> Answer<'t> for {name}{lifetime} {{\n\
         fn answer({tree}: &'t Tree, value: &'t Value) -> Self {{\n\
         let (tag, {fields}) = variant(value);\nmatch tag {{\n"
    ));
    for (tag, v) in variants.iter().enumerate() {
        let fields: Vec<String> = (v.fields.iter().enumerate())
            .map(|(i, f)| {
                let read = format!("Answer::answer(tree, &fields[{i}])");
                match v.named {
                    true => format!("{}: {read}", f.name),
                    false => read,
                }
            })
            .collect();
        let variant = &v.name;
        out.push_str(&match (fields.is_empty(), v.named) {
            (true, _) => format!("{tag} => {name}::{variant},\n"),
            (false, true) => format!("{tag} => {name}::{variant} {{ {} }},\n", fields.join(", ")),
            (false, false) => format!("{tag} => {name}::{variant}({}),\n", fields.join(", ")),
        });
    }
    out.push_str(&format!(
        "_ => unreachable!(\"the reader took {{tag}} for a variant of {name}\"),\n}}\n}}\n}}\n\n"
    ));
}

/// Generates the reader for one schema.
fn reader(s: &Surface, digest: u64) -> String {
    let versions: Vec<String> = s.serves.iter().map(|v| format!("F# {}", v.text)).collect();
    let mut out = format!(
        "{HEADER}// Source: `crates/cst/facades/{module}.lock`.\n\n\
         //! Read syntax trees for {versions}.\n\
         //!\n\
         //! Pass the bytes from the host to [`File::read`], then call [`File::root`].\n\
         //! The nodes have the same names and accessors as `borzoi_cst::syntax::{module}`,\n\
         //! except that the host omits source ranges, and that [`{MARKER}`] can stand in\n\
         //! the place of some of them. The schema is in\n\
         //! `crates/syntax-wire/schemas/{module}.txt`.\n\n\
         use crate::schema::{{Elem, Facade, Field, NodeType, Shape, Variant}};\n\
         use crate::tree::{{Answer, Tree, Value, file, node_enum, node_type, variant}};\n\n",
        module = s.module,
        versions = versions.join(" and "),
    );
    out.push_str(&format!(
        "static FACADE: Facade = Facade {{ schema: {digest:#018x}, nodes: NODES, \
         root: PARSED_INPUT }};\n\nfile!(FACADE);\n\n",
    ));
    for (tag, (name, fields)) in s.nodes.iter().enumerate() {
        let is_marker = name == MARKER;
        let doc = match is_marker {
            true => format!("\n{MARKER_DOC}///\n"),
            false => String::new(),
        };
        out.push_str(&format!("node_type!({doc}{name}, {tag});\n\n"));
        if fields.is_empty() {
            continue;
        }
        out.push_str(&format!("impl<'t> {name}<'t> {{\n"));
        for (i, f) in fields.iter().enumerate() {
            let read = match f.shape {
                Shape::Iter(_) => "iter",
                _ => "get",
            };
            if is_marker {
                out.push_str(MARKER_FIELD_DOCS[i]);
            }
            out.push_str(&format!(
                "pub fn {}(self) -> {} {{ self.0.{read}({i}) }}\n",
                f.name,
                reader_type(s, &f.shape)
            ));
        }
        out.push_str("}\n\n");
    }
    for name in s.enums.keys() {
        out.push_str(&format!("node_enum!({name} {{\n"));
        for (variant, node) in s.variants(name) {
            out.push_str(&format!("    {variant}({node}) = {},\n", s.tag(node)));
        }
        out.push_str("});\n\n");
    }
    for (name, variants) in &s.values {
        reader_value_enum(s, name, variants, &mut out);
    }
    for name in s.enums.keys() {
        let tags: Vec<String> = s.tags(name).iter().map(usize::to_string).collect();
        out.push_str(&format!(
            "const {}: &[u16] = &[{}];\n\n",
            enum_constant_name(name),
            tags.join(", ")
        ));
    }
    // A published lock may list an enum that no accessor returns. Only
    // generate a decoding table if a field can contain that enum.
    let used_in_field = |name: &str| {
        let fields = s.nodes.iter().flat_map(|(_, fields)| fields);
        let carried = s.values.values().flatten().flat_map(|v| &v.fields);
        (fields.chain(carried)).any(|f| matches!(f.shape.elem(), Elem::Value(n) if n == name))
    };
    for (name, variants) in s.values.iter().filter(|(name, _)| used_in_field(name)) {
        let variants: Vec<String> = variants
            .iter()
            .map(|v| format!("Variant {{ fields: {} }}", reader_fields(s, &v.fields)))
            .collect();
        out.push_str(&format!(
            "const {}: &[Variant] = &[{}];\n\n",
            enum_constant_name(name),
            variants.join(", ")
        ));
    }
    out.push_str("static NODES: &[NodeType] = &[\n");
    for (name, fields) in &s.nodes {
        out.push_str(&format!(
            "NodeType {{ name: \"{name}\", fields: {} }},\n",
            reader_fields(s, fields)
        ));
    }
    out.push_str("];\n");
    reformat(&out)
}

/// The reader's module declarations, one for each language version.
fn reader_mod(surfaces: &[Surface]) -> String {
    let mut out =
        format!("{HEADER}//! Readers for the published versions of the F# syntax tree.\n\n");
    let mut served: Vec<(&Version, &str)> = surfaces
        .iter()
        .flat_map(|s| s.serves.iter().map(|v| (v, s.module.as_str())))
        .collect();
    served.sort_by(|(v, _), (w, _)| v.decimal.total_cmp(&w.decimal));
    for (version, head) in &served {
        let module = version.module();
        if module == *head {
            out.push_str(&format!("pub mod {module};\n"));
        } else {
            out.push_str(&format!(
                "/// Read F# {} syntax trees using the same types as [`{head}`].\npub mod {module} {{\n\
                 pub use super::{head}::*;\n}}\n",
                version.text
            ));
        }
    }
    out.push_str("#[cfg(feature = \"write\")]\npub(crate) mod write;\n");
    reformat(&out)
}

// ---- the writer ----

/// Generates the writer for one schema.
fn writer(s: &Surface) -> String {
    let module = &s.module;
    let mut out = format!(
        "{HEADER}// Source: `crates/cst/facades/{module}.lock`.\n\n\
         //! Encode each node by calling its accessors in the order listed\n\
         //! in `crates/syntax-wire/schemas/{module}.txt`.\n\n\
         use borzoi_cst::syntax::{module};\n\n\
         use crate::write::{{Answer, Value, list, write_enum, write_node}};\n\n"
    );
    // No facade has the marker, so no parse can give one to write.
    let nodes = s.nodes.iter().enumerate();
    for (tag, (name, fields)) in nodes.filter(|(_, (name, _))| name != MARKER) {
        let reads: Vec<String> = fields
            .iter()
            .map(|f| match f.shape {
                Shape::Iter(_) => format!("list(n.{}())", f.name),
                _ => format!("n.{}().into_wire()", f.name),
            })
            .collect();
        let node = if reads.is_empty() { "_n" } else { "n" };
        out.push_str(&format!(
            "write_node!({module}::{name} = {tag}, |{node}| [{}]);\n",
            reads.join(", ")
        ));
    }
    out.push('\n');
    for (name, variants) in &s.enums {
        let variants: Vec<&str> = variants.iter().map(|(v, _)| v.as_str()).collect();
        out.push_str(&format!(
            "write_enum!({module}::{name} {{ {} }});\n",
            variants.join(", ")
        ));
    }
    for (name, variants) in &s.values {
        out.push_str(&format!(
            "\nimpl Answer for {module}::{name} {{\nfn into_wire(self) -> Value {{\nmatch self {{\n"
        ));
        for (tag, v) in variants.iter().enumerate() {
            let bound: Vec<String> = v
                .fields
                .iter()
                .map(|f| match v.named {
                    true => f.name.clone(),
                    false => format!("v{}", f.name),
                })
                .collect();
            let pattern = match (bound.is_empty(), v.named) {
                (true, _) => String::new(),
                (false, true) => format!("{{ {} }}", bound.join(", ")),
                (false, false) => format!("({})", bound.join(", ")),
            };
            let values: Vec<String> = bound.iter().map(|b| format!("{b}.into_wire()")).collect();
            out.push_str(&format!(
                "{module}::{name}::{}{pattern} => Value::Variant({tag}, vec![{}]),\n",
                v.name,
                values.join(", ")
            ));
        }
        out.push_str("}\n}\n}\n");
    }
    reformat(&out)
}

/// Generates the code that selects a writer for each language version.
fn writer_mod(surfaces: &[Surface], unpublished: &[&Version]) -> String {
    let mut out = format!(
        "{HEADER}//! Choose a writer for the language version used to parse the file.\n\n\
         use borzoi_cst::language_version::LanguageVersion;\n\
         use borzoi_cst::parser::Parse;\n\n\
         use crate::write::{{Child, root_of}};\n\n"
    );
    for s in surfaces {
        out.push_str(&format!("mod {};\n", s.module));
    }
    out.push_str(
        "\n/// Returns the schema ID and root node for this file, or `None` if\n\
         /// the selected F# version has no published syntax tree format.\n\
         pub(crate) fn root(parse: &Parse) -> Option<(u64, Child)> {\nmatch parse.lang {\n",
    );
    for s in surfaces {
        for v in &s.serves {
            out.push_str(&format!(
                "LanguageVersion::{lang} => Some((\n\
                 crate::{module}::File::SCHEMA,\n\
                 root_of::<borzoi_cst::syntax::{module}::ParsedInput>(parse),\n)),\n",
                lang = v.variant,
                module = s.module,
            ));
        }
    }
    for v in unpublished {
        out.push_str(&format!("LanguageVersion::{} => None,\n", v.variant));
    }
    out.push_str("}\n}\n");
    reformat(&out)
}

// ---- the tests' table ----

/// Generates the cases that compare the parser's tree with the decoded tree.
fn test_cases(surfaces: &[Surface]) -> String {
    let mut out = format!(
        "{HEADER}//! Compare each accessor on the parsed and decoded trees.\n\
         //! The cases cover every node, enum and accessor in each published schema.\n\n"
    );
    out.push_str("use super::Case;\n\n");
    out.push_str("pub const FACADES: &[Case] = &[\n");
    for s in surfaces {
        let served: Vec<&str> = s.serves.iter().map(|v| v.variant).collect();
        out.push_str(&format!(
            "facade_case!({}, [{}]),\n",
            s.module,
            served.join(", ")
        ));
    }
    out.push_str("];\n\n");
    for s in surfaces {
        let module = &s.module;
        for (name, fields) in &s.nodes {
            let fields: Vec<String> = fields
                .iter()
                .map(|f| match f.shape {
                    Shape::Iter(_) => format!("{}: iter", f.name),
                    _ => format!("{}: one", f.name),
                })
                .collect();
            let answers = match name == MARKER {
                true => "marker_answers",
                false => "node_answers",
            };
            out.push_str(&format!(
                "{answers}!({module}, {name}, [{}]);\n",
                fields.join(", ")
            ));
        }
        for (name, variants) in &s.enums {
            let variants: Vec<&str> = variants.iter().map(|(v, _)| v.as_str()).collect();
            let marker = match MARKABLE.contains(&name.as_str()) {
                true => MARKER,
                false => "",
            };
            out.push_str(&format!(
                "enum_answers!({module}, {name}, [{}], [{marker}]);\n",
                variants.join(", ")
            ));
        }
        for (name, variants) in &s.values {
            let variants: Vec<String> = variants
                .iter()
                .map(|v| {
                    let bound: Vec<String> = (v.fields.iter())
                        .map(|f| match v.named {
                            true => f.name.clone(),
                            false => format!("v{}", f.name),
                        })
                        .collect();
                    match (bound.is_empty(), v.named) {
                        (true, _) => v.name.clone(),
                        (false, true) => format!("{} {{ {} }}", v.name, bound.join(", ")),
                        (false, false) => format!("{} ({})", v.name, bound.join(", ")),
                    }
                })
                .collect();
            let borrows = if s.borrows(name) { "'a" } else { "" };
            out.push_str(&format!(
                "value_answers!({module}, {name}, [{borrows}], [{}]);\n",
                variants.join(", ")
            ));
        }
        out.push('\n');
    }
    reformat(&out)
}

/// Generates the schemas, readers, writers and round-trip test cases.
/// Each pair contains a path relative to the repository root and the
/// contents to write there.
///
/// Pass one [`Head`] per distinct published facade in version order. List
/// the remaining versions in `unpublished` so the writer can reject them.
///
/// # Errors
///
/// Returns an error naming the facade if the format cannot represent
/// a type or field in its lock.
pub fn outputs(
    heads: &[Head<'_>],
    unpublished: &[&Version],
) -> Result<Vec<(String, String)>, String> {
    let surfaces = heads
        .iter()
        .map(|h| {
            Surface::from_facade(h).map_err(|e| {
                format!(
                    "cannot generate the syntax tree format for `{}`: {e}",
                    h.module
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for s in &surfaces {
        let schema = schema(s)?;
        let module = &s.module;
        out.push((reader_path(module), reader(s, schema_id(&schema))));
        out.push((writer_path(module), writer(s)));
        out.push((schema_path(module), schema));
    }
    out.push((
        format!("{CRATE}/src/generated/mod.rs"),
        reader_mod(&surfaces),
    ));
    out.push((
        format!("{CRATE}/src/generated/write/mod.rs"),
        writer_mod(&surfaces, unpublished),
    ));
    out.push((TABLE_PATH.to_string(), test_cases(&surfaces)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facade::{PUBLISHED, checked_in_lock, versions};
    use crate::lock;

    #[test]
    fn supported_shapes_match_the_published_locks() {
        let (mut answered, mut carried) = (BTreeSet::new(), BTreeSet::new());
        let locks = versions();
        let locks = (locks.iter()).filter(|v| PUBLISHED.contains(&v.module().as_str()));
        let locks: Vec<Lock> = locks
            .map(|v| lock::parse(&checked_in_lock(v).unwrap()).unwrap())
            .collect();
        for line in locks.iter().flat_map(|lock| &lock.lines) {
            let (seen, shapes) = match line {
                Line::Accessor { shape, .. } => (&mut answered, vec![shape]),
                Line::Value { payload, .. } => match payload {
                    Payload::Unit => continue,
                    Payload::Tuple(shapes) => (&mut carried, shapes.iter().collect()),
                    Payload::Named(fields) => {
                        (&mut carried, fields.iter().map(|(_, s)| s).collect())
                    }
                },
                _ => continue,
            };
            let on_wire = shapes.into_iter().filter_map(|s| shape_on_wire(s).unwrap());
            seen.extend(on_wire.map(|s| shape_kind(&s)));
        }
        assert_eq!(answered.iter().collect::<Vec<_>>(), ANSWERED);
        assert_eq!(carried.iter().collect::<Vec<_>>(), CARRIED);
        for shape in [Shape::Option(Elem::Bool), Shape::Vec(Elem::Token)] {
            let refused = field(ANSWERED, "AppExpr", "fresh", &shape).err().unwrap();
            assert!(refused.contains("`AppExpr::fresh`"), "{refused}");
        }
    }
}
