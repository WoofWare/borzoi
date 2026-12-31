//! The schema of `docs/generator-protocol.md`: its grammar, read from the document,
//! and an encoder, a decoder and a generator that know the format from it. How the
//! document's table writes a number or a string is written out again here: the table
//! is prose, so a row changed there fails no test but the digest's, which covers it.
//!
//! Nothing here names a type of `borzoi-generator`, so what this reads in a message
//! is what a program with the document and no code of ours would.

use std::collections::BTreeMap;
use std::ops::Index;
use std::sync::LazyLock;

use proptest::prelude::*;
use proptest::strategy::Union;

/// The document.
pub const DOCUMENT: &str = include_str!("../../../../../docs/generator-protocol.md");

/// The document's grammar.
pub static SCHEMA: LazyLock<Schema> = LazyLock::new(|| Schema::parse(DOCUMENT));

pub struct Schema {
    /// The digest of the table of values and the grammar.
    pub digest: u64,
    pub defs: BTreeMap<String, Def>,
}

pub enum Def {
    Record(Vec<Field>),
    /// The variants, each with its name.
    Union(Vec<(String, Vec<Field>)>),
}

#[derive(Debug, Clone)]
pub struct Field {
    name: String,
    ty: Ty,
}

#[derive(Debug, Clone)]
pub enum Ty {
    /// A type of the document's table, or of its grammar.
    Name(String),
    /// A list of at least this many.
    List(Box<Ty>, usize),
}

/// A value of the schema. A field has its name beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Uint(u64),
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    List(Vec<Value>),
    Record(Vec<(String, Value)>),
    Variant(String, Vec<(String, Value)>),
}

/// The value of a field, of a record or of whichever variant this is.
impl Index<&str> for Value {
    type Output = Value;

    fn index(&self, name: &str) -> &Value {
        let (Value::Record(fields) | Value::Variant(_, fields)) = self else {
            panic!("{self:?} has no fields");
        };
        let field = fields.iter().find(|(field, _)| field == name);
        &field
            .unwrap_or_else(|| panic!("{self:?} has no `{name}`"))
            .1
    }
}

impl Value {
    pub fn text(&self) -> &str {
        match self {
            Value::Text(text) => text,
            other => panic!("{other:?} is no string"),
        }
    }

    pub fn int(&self) -> i64 {
        match self {
            Value::Int(n) => *n,
            other => panic!("{other:?} is no int"),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Value::Bytes(bytes) => bytes,
            other => panic!("{other:?} is no bytes"),
        }
    }

    pub fn items(&self) -> &[Value] {
        match self {
            Value::List(items) => items,
            other => panic!("{other:?} is no list"),
        }
    }

    /// The name of the variant this is.
    pub fn variant(&self) -> &str {
        match self {
            Value::Variant(name, _) => name,
            other => panic!("{other:?} is of no union"),
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        let text = |text: &str, out: &mut Vec<u8>| {
            encode_uint(text.len(), out);
            out.extend(text.bytes());
        };
        match self {
            Value::Uint(n) => encode_uint(usize::try_from(*n).expect("64 bits"), out),
            Value::Int(n) => {
                let distance = 2 * u128::from(n.unsigned_abs());
                let spelled = if *n < 0 { distance - 1 } else { distance };
                encode_uint(usize::try_from(spelled).expect("64 bits"), out);
            }
            Value::Bytes(bytes) => {
                encode_uint(bytes.len(), out);
                out.extend(bytes);
            }
            Value::Text(t) => text(t, out),
            Value::List(items) => {
                encode_uint(items.len(), out);
                items.iter().for_each(|item| item.encode(out));
            }
            Value::Record(fields) => fields.iter().for_each(|(_, v)| v.encode(out)),
            Value::Variant(name, fields) => {
                text(name, out);
                fields.iter().for_each(|(_, v)| v.encode(out));
            }
        }
    }

    pub fn encoded(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode(&mut out);
        out
    }
}

fn encode_uint(mut n: usize, out: &mut Vec<u8>) {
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

fn is_primitive(name: &str) -> bool {
    matches!(name, "uint" | "int" | "bytes" | "string")
}

fn parse_ty(text: &str) -> Ty {
    match text.strip_prefix('[') {
        Some(inner) => {
            let inner = inner.strip_suffix(']').expect("a list ends with `]`");
            let (inner, least) = match inner.strip_suffix(" 1") {
                Some(inner) => (inner, 1),
                None => (inner, 0),
            };
            Ty::List(Box::new(parse_ty(inner)), least)
        }
        None => Ty::Name(text.to_owned()),
    }
}

/// The fields `words` spell, each `name:type`, where a type may hold a space
/// (`[T 1]`).
fn parse_fields(words: &[&str]) -> Vec<Field> {
    let mut joined: Vec<String> = Vec::new();
    for word in words {
        match joined.last_mut() {
            Some(last) if last.contains('[') && !last.contains(']') => {
                last.push(' ');
                last.push_str(word);
            }
            _ => joined.push((*word).to_owned()),
        }
    }
    let field = |field: &String| {
        let (name, ty) = field.split_once(':').expect("a field is `name:type`");
        Field {
            name: name.to_owned(),
            ty: parse_ty(ty),
        }
    };
    joined.iter().map(field).collect()
}

impl Ty {
    /// The name inside the type's lists.
    fn name(&self) -> &str {
        match self {
            Ty::Name(name) => name,
            Ty::List(ty, _) => ty.name(),
        }
    }
}

impl Schema {
    pub fn parse(document: &str) -> Schema {
        let (_, rest) = document
            .split_once("```generator-protocol\n")
            .expect("the document has a grammar");
        let (grammar, _) = rest.split_once("```").expect("the grammar ends");
        let lines: Vec<Vec<&str>> = grammar
            .lines()
            .map(|line| line.split("--").next().unwrap_or(line))
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .filter(|words| !words.is_empty())
            .collect();
        let (_, table) = document
            .split_once("| --- | --- |\n")
            .expect("the document has a table of values");
        let table = table.lines().take_while(|line| line.starts_with('|'));
        let table: Vec<Vec<&str>> = table.map(|row| row.split_whitespace().collect()).collect();
        assert_eq!(table.len(), 8, "the rows of the table of values");
        let words = table.iter().chain(&lines).flatten();
        let digest = words
            .flat_map(|word| word.bytes().chain(*b" "))
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
            });

        let mut defs: BTreeMap<String, Def> = BTreeMap::new();
        let mut last = "";
        for words in &lines {
            match words.as_slice() {
                ["|", name, fields @ ..] => match defs.get_mut(last) {
                    Some(Def::Union(variants)) => {
                        assert!(variants.iter().all(|(other, _)| other != name), "{name}");
                        variants.push(((*name).to_owned(), parse_fields(fields)));
                    }
                    _ => panic!("a variant outside a union: {words:?}"),
                },
                [name, "=", fields @ ..] => {
                    last = name;
                    let def = if fields.is_empty() {
                        Def::Union(Vec::new())
                    } else {
                        Def::Record(parse_fields(fields))
                    };
                    let earlier = defs.insert((*name).to_owned(), def);
                    assert!(earlier.is_none(), "{name} is defined twice");
                }
                _ => panic!("no line of the grammar: {words:?}"),
            }
        }
        for def in defs.values() {
            let fields: Vec<&Field> = match def {
                Def::Record(fields) => fields.iter().collect(),
                Def::Union(variants) => variants.iter().flat_map(|(_, f)| f).collect(),
            };
            for name in fields.iter().map(|f| f.ty.name()) {
                assert!(
                    defs.contains_key(name) || is_primitive(name),
                    "{name} is not defined"
                );
            }
        }
        Schema { digest, defs }
    }
}

/// The version that the document is of.
pub const VERSION: u64 = 1;

/// `bytes` as one `message`, `Input` or `Output`, and no more, or `None` if they are
/// not one.
pub fn decode(message: &str, bytes: &[u8]) -> Option<Value> {
    decode_as(&SCHEMA, VERSION, message, bytes)
}

/// [`decode`], for a format like the document's with this grammar and version.
pub fn decode_as(schema: &Schema, version: u64, message: &str, bytes: &[u8]) -> Option<Value> {
    let mut decoder = Decoder { schema, bytes };
    let value = decoder.ty(&Ty::Name(message.to_owned()))?;
    let whole = decoder.bytes.is_empty() && value["version"] == Value::Uint(version);
    let is_one = whole && !answers_twice(message, &value) && has_right_tables(&value, 0);
    is_one.then_some(value)
}

/// What the document says of an `Input` beneath its grammar.
fn answers_twice(message: &str, value: &Value) -> bool {
    message == "Input" && {
        let requests: Vec<&Value> = value["answers"]
            .items()
            .iter()
            .map(|a| &a["request"])
            .collect();
        (1..requests.len()).any(|i| requests[..i].contains(&requests[i]))
    }
}

/// Checks what the document says about tables after its grammar: the order of their keys, and how
/// deeply values are nested. `value` is inside `depth` lists and tables.
fn has_right_tables(value: &Value, depth: usize) -> bool {
    match value {
        Value::Uint(_) | Value::Int(_) | Value::Bytes(_) | Value::Text(_) => true,
        Value::List(items) => {
            let key = |item: &Value| match item {
                Value::Record(fields) if fields[0].0 == "key" => {
                    Some(fields[0].1.text().as_bytes().to_vec())
                }
                _ => None,
            };
            let keys: Vec<Vec<u8>> = items.iter().filter_map(key).collect();
            keys.windows(2).all(|two| two[0] < two[1])
                && items.iter().all(|item| has_right_tables(item, depth))
        }
        Value::Record(fields) => fields.iter().all(|(_, v)| has_right_tables(v, depth)),
        Value::Variant(name, fields) => {
            let inside = depth + usize::from(matches!(name.as_str(), "list" | "table"));
            depth <= 64 && fields.iter().all(|(_, v)| has_right_tables(v, inside))
        }
    }
}

struct Decoder<'a> {
    schema: &'a Schema,
    bytes: &'a [u8],
}

impl Decoder<'_> {
    fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        let (taken, rest) = self.bytes.split_at_checked(n)?;
        self.bytes = rest;
        Some(taken.to_vec())
    }

    /// A number, which must be spelled as [`encode_uint`] spells it.
    fn uint(&mut self) -> Option<usize> {
        let end = self.bytes.iter().position(|b| *b < 128)?;
        let spelled = self.take(end + 1)?;
        let mut n: usize = 0;
        for byte in spelled.iter().rev() {
            n = n.checked_mul(128)?.checked_add(usize::from(byte % 128))?;
        }
        let mut shortest = Vec::new();
        encode_uint(n, &mut shortest);
        (shortest == spelled).then_some(n)
    }

    fn text(&mut self) -> Option<String> {
        let n = self.uint()?;
        String::from_utf8(self.take(n)?).ok()
    }

    fn fields(&mut self, fields: &[Field]) -> Option<Vec<(String, Value)>> {
        let field = |field: &Field| Some((field.name.clone(), self.ty(&field.ty)?));
        fields.iter().map(field).collect()
    }

    fn ty(&mut self, ty: &Ty) -> Option<Value> {
        let name = match ty {
            Ty::List(inner, least) => {
                let n = self.uint()?;
                let items: Option<Vec<Value>> = (0..n).map(|_| self.ty(inner)).collect();
                return items.filter(|_| n >= *least).map(Value::List);
            }
            Ty::Name(name) => name.as_str(),
        };
        match name {
            "uint" => self.uint().map(|n| Value::Uint(n as u64)),
            "bytes" => {
                let n = self.uint()?;
                self.take(n).map(Value::Bytes)
            }
            "string" => self.text().map(Value::Text),
            "int" => {
                let n = self.uint()? as i128;
                let n = if n % 2 == 0 { n / 2 } else { -(n + 1) / 2 };
                Some(Value::Int(i64::try_from(n).expect("64 bits")))
            }
            _ => match &self.schema.defs[name] {
                Def::Record(fields) => self.fields(fields).map(Value::Record),
                Def::Union(variants) => {
                    let name = self.text()?;
                    let (_, fields) = variants.iter().find(|(variant, _)| *variant == name)?;
                    Some(Value::Variant(name, self.fields(fields)?))
                }
            },
        }
    }
}

/// Values of the type `name`, any of the grammar's. An `Input` may have two answers
/// of one request, and a table entries in any order, which the document refuses.
pub fn any(name: &str) -> BoxedStrategy<Value> {
    any_of(&Ty::Name(name.to_owned()), 2)
}

/// Values of the type `ty`, with values inside values to `depth`.
fn any_of(ty: &Ty, depth: usize) -> BoxedStrategy<Value> {
    fn fields(fields: &[Field], depth: usize) -> BoxedStrategy<Vec<(String, Value)>> {
        let named = |f: &Field| (Just(f.name.clone()), any_of(&f.ty, depth));
        fields.iter().map(named).collect::<Vec<_>>().boxed()
    }
    // A length of more than one byte, and texts that are not what they look like.
    const LONG: &str = "a/path/of/more/than/one/hundred/and/twenty/seven/bytes/which/is/how/\
                        many/a/length/of/one/byte/can/say/there/are/and/so/this/has/two.fs";
    const TEXTS: &[&str] = &[
        "",
        "a.fs",
        "./a.fs",
        "A.fs",
        "é\0\u{10ffff}",
        "need",
        "9.0",
        LONG,
    ];
    const BYTES: &[&[u8]] = &[&[], &[0], &[0xff, 0x80], b"done", LONG.as_bytes()];
    let name = match ty {
        Ty::List(inner, least) => {
            let items = prop::collection::vec(any_of(inner, depth), *least..least + 4);
            if inner.name() == "Entry" {
                // As they are to be, as often as not.
                let in_order = |(mut entries, is_right): (Vec<Value>, bool)| {
                    if is_right {
                        entries.sort_by_key(|entry| entry["key"].text().to_owned());
                        entries.dedup_by_key(|entry| entry["key"].text().to_owned());
                    }
                    Value::List(entries)
                };
                return (items, prop::bool::ANY).prop_map(in_order).boxed();
            }
            return items.prop_map(Value::List).boxed();
        }
        Ty::Name(name) => name.as_str(),
    };
    match name {
        // The only one is a message's version.
        "uint" => Just(Value::Uint(VERSION)).boxed(),
        "bytes" => prop::sample::select(BYTES)
            .prop_map(|bytes| Value::Bytes(bytes.to_vec()))
            .boxed(),
        "int" => prop::sample::select(vec![0, 1, -1, 63, 64, -64, -65, i64::MAX, i64::MIN])
            .prop_map(Value::Int)
            .boxed(),
        "string" => prop::sample::select(TEXTS)
            .prop_map(|text| Value::Text(text.to_owned()))
            .boxed(),
        _ => match &SCHEMA.defs[name] {
            Def::Record(of) => fields(of, depth).prop_map(Value::Record).boxed(),
            Def::Union(variants) => {
                // A value inside a value is one less deep, and one that is as deep as is drawn
                // holds none.
                let is_value = name == "Value";
                let depth = if is_value {
                    depth.wrapping_sub(1)
                } else {
                    depth
                };
                let variants = variants.iter();
                let variants = variants.filter(|(name, _)| {
                    !is_value || depth != usize::MAX || !matches!(name.as_str(), "list" | "table")
                });
                let variant = |(name, of): &(String, Vec<Field>)| {
                    let name = name.clone();
                    let variant = move |fields| Value::Variant(name.clone(), fields);
                    fields(of, depth).prop_map(variant).boxed()
                };
                Union::new(variants.map(variant)).boxed()
            }
        },
    }
}
