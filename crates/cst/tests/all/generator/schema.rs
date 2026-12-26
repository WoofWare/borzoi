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
    /// The digest a message of this schema starts with.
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
    Digest(u64),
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
            Value::Digest(digest) => out.extend(digest.to_le_bytes()),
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
    matches!(name, "digest" | "bytes" | "string")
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
    fn parse(document: &str) -> Schema {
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

/// `bytes` as one `message`, `Input` or `Output`, and no more, or `None` if they are
/// not one.
pub fn decode(message: &str, bytes: &[u8]) -> Option<Value> {
    let mut decoder = Decoder { bytes };
    let value = decoder.ty(&Ty::Name(message.to_owned()))?;
    let whole = decoder.bytes.is_empty() && value["schema"] == Value::Digest(SCHEMA.digest);
    (whole && !answers_twice(message, &value)).then_some(value)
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

struct Decoder<'a> {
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
            "digest" => {
                let bytes = self.take(8)?.try_into().expect("eight bytes");
                Some(Value::Digest(u64::from_le_bytes(bytes)))
            }
            "bytes" => {
                let n = self.uint()?;
                self.take(n).map(Value::Bytes)
            }
            "string" => self.text().map(Value::Text),
            _ => match &SCHEMA.defs[name] {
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
/// of one request, which the document refuses.
pub fn any(name: &str) -> BoxedStrategy<Value> {
    any_of(&Ty::Name(name.to_owned()))
}

fn any_of(ty: &Ty) -> BoxedStrategy<Value> {
    fn fields(fields: &[Field]) -> BoxedStrategy<Vec<(String, Value)>> {
        let named = |f: &Field| (Just(f.name.clone()), any_of(&f.ty));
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
            let items = prop::collection::vec(any_of(inner), *least..least + 4);
            return items.prop_map(Value::List).boxed();
        }
        Ty::Name(name) => name.as_str(),
    };
    match name {
        "digest" => Just(Value::Digest(SCHEMA.digest)).boxed(),
        "bytes" => prop::sample::select(BYTES)
            .prop_map(|bytes| Value::Bytes(bytes.to_vec()))
            .boxed(),
        "string" => prop::sample::select(TEXTS)
            .prop_map(|text| Value::Text(text.to_owned()))
            .boxed(),
        _ => match &SCHEMA.defs[name] {
            Def::Record(of) => fields(of).prop_map(Value::Record).boxed(),
            Def::Union(variants) => {
                let variant = |(name, of): &(String, Vec<Field>)| {
                    let name = name.clone();
                    let variant = move |fields| Value::Variant(name.clone(), fields);
                    fields(of).prop_map(variant).boxed()
                };
                Union::new(variants.iter().map(variant)).boxed()
            }
        },
    }
}
