//! The schemas of `crates/syntax-wire/schemas/`, read from their text, and an
//! encoder, a decoder and a generator that know the format from them and from
//! `docs/syntax-wire.md` alone. How the document's table writes a number or a
//! string is written out again here: the table is prose, so a row changed there
//! fails no test but the digest's, which covers it.
//!
//! Nothing here names a type of `borzoi-syntax-wire`, so what this reads in a
//! wire is what a program with the schema and no code of ours would.

use std::collections::BTreeMap;

use super::{Answer, Id, Node};

const DOCUMENT: &str = include_str!("../../../../../docs/syntax-wire.md");

#[derive(Debug)]
pub struct Schema {
    /// The digest a wire of this schema starts with.
    pub digest: u64,
    /// Each language version the schema serves, by its tag.
    pub languages: Vec<(u64, String)>,
    /// The node types, each at its tag, with its accessors.
    pub nodes: Vec<(String, Vec<Field>)>,
    /// The value enums, their variants each at its tag.
    pub values: BTreeMap<String, Vec<(String, Vec<Field>)>>,
    /// The dispatch enums' variants, `(variant, node type)`.
    pub enums: BTreeMap<String, Vec<(String, String)>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Bool,
    U32,
    I32,
    Text,
    /// A reference to a node of this type, or of one of this dispatch enum's.
    Ref(String),
    /// A value enum.
    Value(String),
    Option(Box<Ty>),
    List(Box<Ty>),
}

fn parse_ty(text: &str) -> Ty {
    if let Some(inner) = text.strip_suffix('?') {
        return Ty::Option(Box::new(parse_ty(inner)));
    }
    if let Some(inner) = text.strip_prefix('[') {
        let inner = inner.strip_suffix(']').expect("a list ends with `]`");
        return Ty::List(Box::new(parse_ty(inner)));
    }
    match text {
        "bool" => Ty::Bool,
        "u32" => Ty::U32,
        "i32" => Ty::I32,
        "string" => Ty::Text,
        _ => match text.strip_prefix('&') {
            Some(name) => Ty::Ref(name.to_owned()),
            None => Ty::Value(text.to_owned()),
        },
    }
}

fn parse_fields(words: &[&str]) -> Vec<Field> {
    words
        .iter()
        .map(|word| {
            let (name, ty) = word.split_once(':').expect("a field is `name:type`");
            Field {
                name: name.to_owned(),
                ty: parse_ty(ty),
            }
        })
        .collect()
}

/// The 64-bit FNV-1a hash of `bytes`.
pub fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl Schema {
    pub fn parse(text: &str) -> Schema {
        let lines: Vec<Vec<&str>> = text
            .lines()
            .map(|line| line.split("--").next().unwrap_or(line))
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .filter(|words| !words.is_empty())
            .collect();
        let (_, table) = DOCUMENT
            .split_once("| --- | --- |\n")
            .expect("the document has a table of values");
        let table: Vec<&str> = table.lines().take_while(|l| l.starts_with('|')).collect();
        assert!(table.len() > 8, "the table has {} rows", table.len());
        // The languages are no part of a schema's digest: a version may join them.
        let mut in_languages = false;
        let digested = lines.iter().filter(|words| {
            if words.last() == Some(&"=") {
                in_languages = words[0] == "Language";
            }
            !in_languages
        });
        let digested = table
            .iter()
            .flat_map(|row| row.split_whitespace())
            .chain(digested.flatten().copied())
            .flat_map(|word| word.bytes().chain(*b" "));
        let digest = fnv1a(digested);
        let mut schema = Schema {
            digest,
            languages: Vec::new(),
            nodes: Vec::new(),
            values: BTreeMap::new(),
            enums: BTreeMap::new(),
        };
        let mut section = "";
        for words in &lines {
            match (section, words.as_slice()) {
                (_, ["File", "=", fields @ ..]) => assert_eq!(
                    fields,
                    ["schema:digest", "language:Language", "nodes:[Node]"],
                    "the document's `File`"
                ),
                (_, [name, "="]) => section = name,
                ("Language", ["|", tag, name]) => {
                    let tag = tag.parse().expect("a tag");
                    schema.languages.push((tag, (*name).to_owned()));
                }
                ("Node", ["|", tag, name, fields @ ..]) => {
                    assert_eq!(tag.parse(), Ok(schema.nodes.len()), "tags are in order");
                    schema
                        .nodes
                        .push(((*name).to_owned(), parse_fields(fields)));
                }
                (of, ["|", variant, node]) if of.starts_with('&') => {
                    let node = node.strip_prefix('&').expect("a reference");
                    (schema.enums.entry(of[1..].to_owned()).or_default())
                        .push(((*variant).to_owned(), node.to_owned()));
                }
                (of, ["|", tag, name, fields @ ..]) if !of.is_empty() => {
                    let variants = schema.values.entry(of.to_owned()).or_default();
                    assert_eq!(tag.parse(), Ok(variants.len()), "tags are in order");
                    variants.push(((*name).to_owned(), parse_fields(fields)));
                }
                _ => panic!("no line of a schema: {words:?}"),
            }
        }
        schema
    }

    /// The node types, by tag, a reference to `name` may be to.
    pub fn types(&self, name: &str) -> Vec<usize> {
        let tag = |name: &str| self.nodes.iter().position(|(n, _)| n == name);
        match self.enums.get(name) {
            Some(variants) => variants.iter().filter_map(|(_, n)| tag(n)).collect(),
            None => vec![tag(name).expect("a node type of the schema")],
        }
    }
}

/// What a field holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Number(i64),
    Text(String),
    /// The node at this place in the file.
    Node(usize),
    Option(Option<Box<Value>>),
    List(Vec<Value>),
    Variant(usize, Vec<Value>),
}

/// A `File` of a schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub language: u64,
    /// Each node's type and fields.
    pub nodes: Vec<(usize, Vec<Value>)>,
}

pub fn encode_uint(mut n: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (n % 128) as u8;
        n /= 128;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte + 128);
    }
}

fn encode(value: &Value, ty: &Ty, here: usize, schema: &Schema, out: &mut Vec<u8>) {
    match (value, ty) {
        (Value::Bool(b), Ty::Bool) => encode_uint(u64::from(*b), out),
        (Value::Number(n), Ty::U32) => encode_uint(*n as u64, out),
        (Value::Number(n), Ty::I32) if *n >= 0 => encode_uint(*n as u64 * 2, out),
        (Value::Number(n), Ty::I32) => encode_uint(-(*n + 1) as u64 * 2 + 1, out),
        (Value::Text(s), Ty::Text) => {
            encode_uint(s.len() as u64, out);
            out.extend(s.as_bytes());
        }
        (Value::Node(there), Ty::Ref(_)) => encode_uint((here - there) as u64, out),
        (Value::Option(None), Ty::Option(_)) => encode_uint(0, out),
        (Value::Option(Some(v)), Ty::Option(ty)) => {
            encode_uint(1, out);
            encode(v, ty, here, schema, out);
        }
        (Value::List(items), Ty::List(ty)) => {
            encode_uint(items.len() as u64, out);
            items.iter().for_each(|v| encode(v, ty, here, schema, out));
        }
        (Value::Variant(tag, values), Ty::Value(name)) => {
            encode_uint(*tag as u64, out);
            let fields = &schema.values[name][*tag].1;
            for (v, f) in values.iter().zip(fields) {
                encode(v, &f.ty, here, schema, out);
            }
        }
        _ => panic!("{value:?} is no {ty:?}"),
    }
}

impl File {
    pub fn encoded(&self, schema: &Schema) -> Vec<u8> {
        let mut out = schema.digest.to_le_bytes().to_vec();
        encode_uint(self.language, &mut out);
        encode_uint(self.nodes.len() as u64, &mut out);
        for (here, (ty, values)) in self.nodes.iter().enumerate() {
            encode_uint(*ty as u64, &mut out);
            for (v, f) in values.iter().zip(&schema.nodes[*ty].1) {
                encode(v, &f.ty, here, schema, &mut out);
            }
        }
        out
    }

    /// `bytes` as one `File` of `schema` and no more, or `None` if they are not.
    pub fn decode(schema: &Schema, bytes: &[u8]) -> Option<File> {
        let mut d = Decoder {
            schema,
            bytes,
            types: Vec::new(),
        };
        let digest = d.bytes.split_off(..8)?;
        if digest != schema.digest.to_le_bytes() {
            return None;
        }
        let language = d.uint()?;
        if !schema.languages.iter().any(|(tag, _)| *tag == language) {
            return None;
        }
        let mut nodes = Vec::new();
        for _ in 0..d.uint()? {
            let ty = usize::try_from(d.uint()?).ok()?;
            let fields = &schema.nodes.get(ty)?.1;
            let values = d.fields(fields)?;
            nodes.push((ty, values));
            d.types.push(ty);
        }
        let root = d.types.last()?;
        let is_file = d.bytes.is_empty() && schema.types("ParsedInput").contains(root);
        is_file.then_some(File { language, nodes })
    }

    /// What the accessors of the node at `index` answer.
    pub fn node<'a>(&'a self, schema: &'a Schema, index: usize) -> Node<'a> {
        let (ty, values) = &self.nodes[index];
        let (name, fields) = &schema.nodes[*ty];
        Node {
            ty: name.clone(),
            id: Id::Drawn(index),
            ask: Box::new(move || {
                (values.iter().zip(fields))
                    .map(|(v, f)| (f.name.clone(), self.answer(schema, v, &f.ty)))
                    .collect()
            }),
        }
    }

    /// `value`, of `ty`, as the accessor that gives it answers.
    fn answer<'a>(&'a self, schema: &'a Schema, value: &'a Value, ty: &'a Ty) -> Answer<'a> {
        match (value, ty) {
            (Value::Bool(b), _) => Answer::Bool(*b),
            (Value::Number(n), _) => Answer::Number(*n),
            (Value::Text(s), _) => Answer::Text(s.clone()),
            (Value::Option(v), Ty::Option(ty)) => {
                Answer::Option(v.as_ref().map(|v| Box::new(self.answer(schema, v, ty))))
            }
            (Value::List(vs), Ty::List(ty)) => {
                Answer::List(vs.iter().map(|v| self.answer(schema, v, ty)).collect())
            }
            (Value::Variant(tag, vs), Ty::Value(name)) => {
                let (variant, fields) = &schema.values[name][*tag];
                let carried = vs.iter().zip(fields);
                let carried = carried.map(|(v, f)| self.answer(schema, v, &f.ty));
                Answer::Variant(variant.clone(), carried.collect())
            }
            (Value::Node(index), Ty::Ref(name)) => self.reference(schema, *index, name),
            _ => panic!("{value:?} is no {ty:?}"),
        }
    }

    /// The node at `index`, as an answer of the type `name`: a dispatch enum's
    /// is a variant of it.
    fn reference<'a>(&'a self, schema: &'a Schema, index: usize, name: &str) -> Answer<'a> {
        let node = self.node(schema, index);
        match schema.enums.get(name) {
            None => Answer::Node(node),
            Some(variants) => {
                let (variant, _) = (variants.iter().find(|(_, n)| *n == node.ty))
                    .expect("a node of one of the enum's types");
                Answer::Variant(variant.clone(), vec![Answer::Node(node)])
            }
        }
    }

    /// What the file's root answers as.
    pub fn root<'a>(&'a self, schema: &'a Schema) -> Answer<'a> {
        self.reference(schema, self.nodes.len() - 1, "ParsedInput")
    }
}

struct Decoder<'a> {
    schema: &'a Schema,
    bytes: &'a [u8],
    /// The types of the nodes before this one.
    types: Vec<usize>,
}

impl Decoder<'_> {
    /// The shortest spelling of a number is the one the encoder writes.
    fn uint(&mut self) -> Option<u64> {
        let len = self.bytes.iter().position(|b| *b < 128)? + 1;
        let bytes = self.bytes.split_off(..len)?;
        let n = (bytes.iter().rev()).try_fold(0u64, |n, b| {
            n.checked_mul(128)?.checked_add(u64::from(b % 128))
        })?;
        let mut shortest = Vec::new();
        encode_uint(n, &mut shortest);
        (shortest == bytes).then_some(n)
    }

    fn fields(&mut self, fields: &[Field]) -> Option<Vec<Value>> {
        fields.iter().map(|f| self.value(&f.ty)).collect()
    }

    fn value(&mut self, ty: &Ty) -> Option<Value> {
        Some(match ty {
            Ty::Bool => match self.uint()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return None,
            },
            Ty::U32 => Value::Number(i64::from(u32::try_from(self.uint()?).ok()?)),
            Ty::I32 => {
                let n = i64::from(u32::try_from(self.uint()?).ok()?);
                Value::Number(if n % 2 == 0 { n / 2 } else { -(n / 2) - 1 })
            }
            Ty::Text => {
                let len = usize::try_from(self.uint()?).ok()?;
                let bytes = self.bytes.split_off(..len)?;
                Value::Text(String::from_utf8(bytes.to_vec()).ok()?)
            }
            Ty::Ref(name) => {
                let back = usize::try_from(self.uint()?).ok()?;
                let index = self.types.len().checked_sub(back)?;
                let ty = self.types.get(index)?;
                if !self.schema.types(name).contains(ty) {
                    return None;
                }
                Value::Node(index)
            }
            Ty::Value(name) => {
                let tag = usize::try_from(self.uint()?).ok()?;
                let schema = self.schema;
                let (_, fields) = schema.values[name].get(tag)?;
                Value::Variant(tag, self.fields(fields)?)
            }
            Ty::Option(ty) => match self.uint()? {
                0 => Value::Option(None),
                1 => Value::Option(Some(Box::new(self.value(ty)?))),
                _ => return None,
            },
            Ty::List(ty) => {
                let n = self.uint()?;
                (0..n)
                    .map(|_| self.value(ty))
                    .collect::<Option<_>>()
                    .map(Value::List)?
            }
        })
    }
}

/// Draws a file of a schema from a tape of choices: zeros give the smallest, and
/// so does a tape that has run out.
pub struct Draw<'a> {
    schema: &'a Schema,
    tape: std::slice::Iter<'a, u16>,
    nodes: Vec<(usize, Vec<Value>)>,
}

/// Texts a token might have, the empty one and one no token has among them.
const TEXTS: &[&str] = &["x", "", "``a b``", "é→𝄞", "\0", "\"a\\n\"", "0x1Fuy"];
const NUMBERS: &[i64] = &[0, 1, 63, 64, 127, 128, 65_536, 2_147_483_647];

impl<'a> Draw<'a> {
    /// The file `tape` draws.
    pub fn file(schema: &'a Schema, tape: &'a [u16]) -> File {
        let mut draw = Draw {
            schema,
            tape: tape.iter(),
            nodes: Vec::new(),
        };
        let language = schema.languages[draw.below(schema.languages.len())].0;
        draw.node("ParsedInput", 0);
        File {
            language,
            nodes: draw.nodes,
        }
    }

    fn below(&mut self, n: usize) -> usize {
        usize::from(self.tape.next().copied().unwrap_or(0)) % n
    }

    fn spent(&self) -> bool {
        self.tape.as_slice().is_empty()
    }

    /// The place of a node a reference to `name` may be to: one drawn already, or
    /// a new one.
    fn node(&mut self, name: &str, depth: usize) -> usize {
        let types = self.schema.types(name);
        let mut there = (0..self.nodes.len()).rev();
        let earlier = there.find(|i| types.contains(&self.nodes[*i].0));
        if let Some(earlier) = earlier
            && (self.spent() || depth > 40 || self.below(4) == 1)
        {
            return earlier;
        }
        let ty = types[self.below(types.len())];
        let schema = self.schema;
        let fields = schema.nodes[ty].1.iter();
        let values = fields.map(|f| self.value(&f.ty, depth)).collect();
        self.nodes.push((ty, values));
        self.nodes.len() - 1
    }

    fn value(&mut self, ty: &Ty, depth: usize) -> Value {
        match ty {
            Ty::Bool => Value::Bool(self.below(2) == 1),
            Ty::U32 => Value::Number(match self.below(NUMBERS.len() + 1) {
                n if n == NUMBERS.len() => i64::from(u32::MAX),
                n => NUMBERS[n],
            }),
            Ty::I32 => {
                let n = NUMBERS[self.below(NUMBERS.len())];
                Value::Number(if self.below(2) == 1 { -n - 1 } else { n })
            }
            Ty::Text => Value::Text(TEXTS[self.below(TEXTS.len())].to_owned()),
            Ty::Ref(name) => Value::Node(self.node(name, depth + 1)),
            Ty::Value(name) => {
                let schema = self.schema;
                let variants = &schema.values[name];
                // Past the tape's end, the last that needs no node.
                let tag = match self.spent() {
                    true => smallest(variants),
                    false => self.below(variants.len()),
                };
                let fields = variants[tag].1.iter();
                Value::Variant(tag, fields.map(|f| self.value(&f.ty, depth)).collect())
            }
            Ty::Option(ty) => Value::Option(match depth < 40 && self.below(2) == 1 {
                true => Some(Box::new(self.value(ty, depth))),
                false => None,
            }),
            Ty::List(ty) => {
                let n = if depth < 40 { self.below(4) } else { 0 };
                Value::List((0..n).map(|_| self.value(ty, depth)).collect())
            }
        }
    }
}

/// The tag of a variant that holds no node, if there is one.
fn smallest(variants: &[(String, Vec<Field>)]) -> usize {
    let holds_one = |fields: &[Field]| fields.iter().any(|f| matches!(f.ty, Ty::Ref(_)));
    let without = variants.iter().position(|(_, fields)| !holds_one(fields));
    without.unwrap_or(0)
}
