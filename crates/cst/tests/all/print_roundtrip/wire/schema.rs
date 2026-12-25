//! The schema of `docs/print-wire.md`: its grammar, read from the document, and an
//! encoder, a decoder and a generator that know the format from it. How the
//! document's table of values writes a number or a string is written out again
//! here ([`encode_uint`], [`integer`], [`fixed`]): the table is prose, so a row
//! changed there fails no test but the digest's, which covers it.
//!
//! Nothing here names a type of `borzoi-print` or `borzoi-print-wire`, so what
//! this encodes is what a program with the document and no code of ours would.

use std::collections::{BTreeMap, VecDeque};
use std::iter::Peekable;
use std::sync::LazyLock;

/// The document.
pub const DOCUMENT: &str = include_str!("../../../../../../docs/print-wire.md");

/// The document's grammar.
pub static SCHEMA: LazyLock<Schema> = LazyLock::new(|| Schema::parse(DOCUMENT));

#[derive(Debug)]
pub struct Schema {
    /// The digest a wire of this schema starts with.
    pub digest: u64,
    pub defs: BTreeMap<String, Def>,
}

#[derive(Debug)]
pub struct Def {
    /// Whether a value of the type counts as a level.
    pub is_level: bool,
    pub shape: Shape,
}

#[derive(Debug)]
pub enum Shape {
    Record(Vec<Field>),
    /// The variants, each at its tag.
    Union(Vec<Variant>),
}

#[derive(Debug)]
pub struct Variant {
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Debug)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    /// A type of the document's table, or of its grammar.
    Name(String),
    Option(Box<Ty>),
    /// A list of at least this many.
    List(Box<Ty>, usize),
}

/// A value of the schema, by how it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Uint(u64),
    /// `digest`, `bits32` and `bits64`.
    Fixed(Vec<u8>),
    Text(String),
    Option(Option<Box<Value>>),
    List(Vec<Value>),
    Record(Vec<Value>),
    Variant(usize, Vec<Value>),
}

/// The 64-bit FNV-1a hash of `bytes`.
fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl Schema {
    fn parse(document: &str) -> Schema {
        let (_, rest) = document
            .split_once("```print-wire\n")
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
        assert!(
            table.len() > 10,
            "the table of values has {} rows",
            table.len()
        );
        let digest = fnv1a(
            table
                .iter()
                .chain(&lines)
                .flatten()
                .flat_map(|word| word.bytes().chain(*b" ")),
        );

        let mut defs: BTreeMap<String, Def> = BTreeMap::new();
        let mut last = String::new();
        for words in &lines {
            match words.as_slice() {
                ["|", tag, name, fields @ ..] => {
                    let Some(Def {
                        shape: Shape::Union(variants),
                        ..
                    }) = defs.get_mut(&last)
                    else {
                        panic!("a variant outside a union: {words:?}");
                    };
                    assert_eq!(
                        tag.parse(),
                        Ok(variants.len()),
                        "{last}'s tags are in order"
                    );
                    variants.push(Variant {
                        name: (*name).to_owned(),
                        fields: parse_fields(fields),
                    });
                }
                [name, "=", fields @ ..] => {
                    let is_level = name.ends_with('*');
                    last = name.trim_end_matches('*').to_owned();
                    let shape = if fields.is_empty() {
                        Shape::Union(Vec::new())
                    } else {
                        Shape::Record(parse_fields(fields))
                    };
                    let earlier = defs.insert(last.clone(), Def { is_level, shape });
                    assert!(earlier.is_none(), "{last} is defined twice");
                }
                _ => panic!("no line of the grammar: {words:?}"),
            }
        }
        let schema = Schema { digest, defs };
        for def in schema.defs.values() {
            for field in def.fields() {
                let name = field.ty.name();
                assert!(
                    schema.defs.contains_key(name) || is_primitive(name),
                    "{name} is not defined"
                );
            }
        }
        schema
    }

    pub fn def(&self, name: &str) -> Option<&Def> {
        self.defs.get(name)
    }

    /// The variant `variant` of the union `name`, and its tag.
    pub fn variant(&self, name: &str, variant: &str) -> (usize, &Variant) {
        let Some(Shape::Union(variants)) = self.def(name).map(|d| &d.shape) else {
            panic!("{name} is no union");
        };
        variants
            .iter()
            .enumerate()
            .find(|(_, v)| v.name == variant)
            .unwrap_or_else(|| panic!("{name} has no variant {variant}"))
    }
}

impl Def {
    /// Every field, of every variant.
    fn fields(&self) -> Vec<&Field> {
        match &self.shape {
            Shape::Record(fields) => fields.iter().collect(),
            Shape::Union(variants) => variants.iter().flat_map(|v| &v.fields).collect(),
        }
    }
}

impl Ty {
    /// The name inside the type's options and lists.
    pub fn name(&self) -> &str {
        match self {
            Ty::Name(name) => name,
            Ty::Option(ty) | Ty::List(ty, _) => ty.name(),
        }
    }
}

/// The fields `words` spell, each `name:type`, where a type may hold a space
/// (`[T 1]`).
fn parse_fields(words: &[&str]) -> Vec<Field> {
    let mut joined: Vec<String> = Vec::new();
    for word in words {
        match joined.last_mut() {
            Some(last) if last.matches('[').count() > last.matches(']').count() => {
                last.push(' ');
                last.push_str(word);
            }
            _ => joined.push((*word).to_owned()),
        }
    }
    joined
        .iter()
        .map(|field| {
            let (name, ty) = field.split_once(':').expect("a field is `name:type`");
            Field {
                name: name.to_owned(),
                ty: parse_ty(ty),
            }
        })
        .collect()
}

fn parse_ty(text: &str) -> Ty {
    if let Some(inner) = text.strip_suffix('?') {
        return Ty::Option(Box::new(parse_ty(inner)));
    }
    if let Some(inner) = text.strip_prefix('[') {
        let inner = inner.strip_suffix(']').expect("a list ends with `]`");
        let least = inner.rsplit_once(' ');
        let least = least.and_then(|(ty, least)| Some((ty, least.parse().ok()?)));
        let (ty, least) = least.unwrap_or((inner, 0));
        return Ty::List(Box::new(parse_ty(ty)), least);
    }
    Ty::Name(text.to_owned())
}

/// The range of an integer type of the document's table: its bits, and whether
/// it is signed.
fn integer(name: &str) -> Option<(u32, bool)> {
    Some(match name {
        "uint" => (64, false),
        "u8" => (8, false),
        "u16" => (16, false),
        "u32" => (32, false),
        "sint" => (64, true),
        "i8" => (8, true),
        "i16" => (16, true),
        "i32" => (32, true),
        _ => return None,
    })
}

/// How many bytes a fixed-size type of the document's table takes.
fn fixed(name: &str) -> Option<usize> {
    match name {
        "digest" | "bits64" => Some(8),
        "bits32" => Some(4),
        _ => None,
    }
}

fn is_primitive(name: &str) -> bool {
    integer(name).is_some() || fixed(name).is_some() || matches!(name, "bool" | "string")
}

fn encode_uint(mut n: u64, out: &mut Vec<u8>) {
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

/// The document's `sint`, as the `uint` it is written as.
pub fn zigzag(n: i64) -> u64 {
    if n >= 0 {
        n as u64 * 2
    } else {
        (-(n + 1)) as u64 * 2 + 1
    }
}

/// The number that [`zigzag`] writes as `n`.
pub fn unzigzag(n: u64) -> i64 {
    let half = (n / 2) as i64;
    if n.is_multiple_of(2) { half } else { -half - 1 }
}

impl Value {
    pub fn encode(&self, out: &mut Vec<u8>) {
        let all = |values: &[Value], out: &mut Vec<u8>| values.iter().for_each(|v| v.encode(out));
        match self {
            Value::Uint(n) => encode_uint(*n, out),
            Value::Fixed(bytes) => out.extend(bytes),
            Value::Text(s) => {
                encode_uint(s.len() as u64, out);
                out.extend(s.as_bytes());
            }
            Value::Option(None) => encode_uint(0, out),
            Value::Option(Some(v)) => {
                encode_uint(1, out);
                v.encode(out);
            }
            Value::List(items) => {
                encode_uint(items.len() as u64, out);
                all(items, out);
            }
            Value::Record(fields) => all(fields, out),
            Value::Variant(tag, fields) => {
                encode_uint(*tag as u64, out);
                all(fields, out);
            }
        }
    }

    pub fn encoded(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode(&mut out);
        out
    }
}

/// Whether some `File` starts with `bytes`: they are one, or end inside one.
pub fn begins_a_file(bytes: &[u8]) -> bool {
    let mut decoder = Decoder::new(bytes);
    let file = decoder.ty(&Ty::Name("File".to_owned()));
    let digest = SCHEMA.digest.to_le_bytes();
    let compared = digest.len().min(bytes.len());
    let whole = file.is_some() && decoder.bytes.is_empty();
    bytes[..compared] == digest[..compared] && (whole || decoder.ran_out)
}

/// `bytes` as one `File` and no more, or `None` if they are not.
pub fn decode_file(bytes: &[u8]) -> Option<Value> {
    let mut decoder = Decoder::new(bytes);
    let file = decoder.ty(&Ty::Name("File".to_owned()))?;
    let Value::Record(fields) = &file else {
        unreachable!("`File` is a record")
    };
    (decoder.bytes.is_empty() && fields[0] == Value::Fixed(SCHEMA.digest.to_le_bytes().to_vec()))
        .then_some(file)
}

struct Decoder<'a> {
    bytes: &'a [u8],
    /// A value was not decoded because the bytes ended inside it.
    ran_out: bool,
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Decoder {
            bytes,
            ran_out: false,
        }
    }

    fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        let Some((taken, rest)) = self.bytes.split_at_checked(n) else {
            self.ran_out = true;
            return None;
        };
        self.bytes = rest;
        Some(taken.to_vec())
    }

    /// A number, which must be spelled as [`encode_uint`] spells it.
    fn uint(&mut self) -> Option<u64> {
        let Some(end) = self.bytes.iter().position(|b| *b < 128) else {
            self.ran_out = true;
            return None;
        };
        let spelled = self.take(end + 1)?;
        let mut n: u128 = 0;
        for byte in spelled.iter().rev() {
            n = n.checked_mul(128)? + u128::from(byte % 128);
        }
        let n = u64::try_from(n).ok()?;
        (Value::Uint(n).encoded() == spelled).then_some(n)
    }

    fn all<'t>(&mut self, tys: impl Iterator<Item = &'t Ty>) -> Option<Vec<Value>> {
        tys.map(|ty| self.ty(ty)).collect()
    }

    fn ty(&mut self, ty: &Ty) -> Option<Value> {
        let name = match ty {
            Ty::Option(inner) => {
                return Some(Value::Option(match self.uint()? {
                    0 => None,
                    1 => Some(Box::new(self.ty(inner)?)),
                    _ => return None,
                }));
            }
            Ty::List(inner, least) => {
                let n = self.uint()?;
                if n < *least as u64 {
                    return None;
                }
                let items: Option<Vec<Value>> = (0..n).map(|_| self.ty(inner)).collect();
                return items.map(Value::List);
            }
            Ty::Name(name) => name.as_str(),
        };
        if let Some((bits, signed)) = integer(name) {
            let n = self.uint()?;
            let least = if signed {
                zigzag(i64::MIN >> (64 - bits))
            } else {
                u64::MAX >> (64 - bits)
            };
            return (n <= least).then_some(Value::Uint(n));
        }
        if let Some(n) = fixed(name) {
            return self.take(n).map(Value::Fixed);
        }
        match name {
            "bool" => return self.uint().filter(|n| *n < 2).map(Value::Uint),
            "string" => {
                let n = usize::try_from(self.uint()?).ok()?;
                return String::from_utf8(self.take(n)?).ok().map(Value::Text);
            }
            _ => {}
        }
        match &SCHEMA.def(name)?.shape {
            Shape::Record(fields) => self.all(fields.iter().map(|f| &f.ty)).map(Value::Record),
            Shape::Union(variants) => {
                let tag = usize::try_from(self.uint()?).ok()?;
                let fields = &variants.get(tag)?.fields;
                self.all(fields.iter().map(|f| &f.ty))
                    .map(|fields| Value::Variant(tag, fields))
            }
        }
    }
}

/// The smallest value of each type, which every drawn value ends in: a name the
/// tree takes everywhere it takes one, and the variants that hold nothing the
/// tree refuses beside another.
pub fn smallest(ty: &Ty) -> Value {
    let name = match ty {
        Ty::Option(_) => return Value::Option(None),
        Ty::List(inner, least) => return Value::List(vec![smallest(inner); *least]),
        Ty::Name(name) => name.as_str(),
    };
    if name == "bool" || integer(name).is_some() {
        // 1 is an array's rank, and true or false are as good as each other.
        return Value::Uint(u64::from(name == "u8"));
    }
    if name == "digest" {
        return Value::Fixed(SCHEMA.digest.to_le_bytes().to_vec());
    }
    if let Some(n) = fixed(name) {
        return Value::Fixed(vec![0; n]);
    }
    if let Some(good) = names(name) {
        return Value::Record(vec![Value::Text(good.good[0].to_owned())]);
    }
    if name == "string" {
        return Value::Text(String::new());
    }
    let def = SCHEMA.def(name).expect("a defined type");
    let all = |fields: &[Field]| fields.iter().map(|f| smallest(&f.ty)).collect();
    match &def.shape {
        Shape::Record(fields) => Value::Record(all(fields)),
        Shape::Union(_) => {
            let (tag, variant) = SCHEMA.variant(name, smallest_variant(name));
            Value::Variant(tag, all(&variant.fields))
        }
    }
}

/// The variant [`smallest`] takes of a union.
fn smallest_variant(name: &str) -> &str {
    match name {
        "Language" => "Preview",
        "ModuleDecl" => "Expr",
        "Expr" | "Pat" => "Null",
        "Type" => "Name",
        "TypeRepr" => "Slots",
        // Not `Expr`, of which a list's body is no comprehension.
        "Stmt" => "Yield",
        // Not `Var`, whose name a pattern may bind once only.
        "AsAlias" => "Pat",
        "ListBody" => "Elements",
        _ => {
            let Some(Shape::Union(variants)) = SCHEMA.def(name).map(|d| &d.shape) else {
                panic!("{name} is no union")
            };
            &variants[0].name
        }
    }
}

/// A step from a type of the grammar to one its value holds: a field of a
/// record, or of a union's variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Step {
    pub from: &'static str,
    /// The variant's tag.
    pub variant: Option<usize>,
    pub field: usize,
    pub to: &'static str,
}

impl Step {
    pub fn fields(self) -> &'static [Field] {
        match (&SCHEMA.defs[self.from].shape, self.variant) {
            (Shape::Record(fields), None) => fields,
            (Shape::Union(variants), Some(tag)) => &variants[tag].fields,
            _ => unreachable!("a step is of its type"),
        }
    }

    pub fn name(self) -> String {
        let field = &self.fields()[self.field].name;
        match (&SCHEMA.defs[self.from].shape, self.variant) {
            (Shape::Union(variants), Some(tag)) => {
                format!("{}.{}.{field}", self.from, variants[tag].name)
            }
            _ => format!("{}.{field}", self.from),
        }
    }

    /// What is written before and after the value stepped to, with the smallest
    /// value in every other place.
    pub fn around(self) -> (Vec<u8>, Vec<u8>) {
        fn within(ty: &Ty) -> (Vec<u8>, Vec<u8>) {
            let one = Value::Uint(1).encoded();
            match ty {
                Ty::Name(_) => (Vec::new(), Vec::new()),
                Ty::Option(inner) => {
                    let (before, after) = within(inner);
                    ([one, before].concat(), after)
                }
                Ty::List(inner, least) => {
                    let (before, mut after) = within(inner);
                    let n = (*least).max(1);
                    for _ in 1..n {
                        smallest(inner).encode(&mut after);
                    }
                    ([Value::Uint(n as u64).encoded(), before].concat(), after)
                }
            }
        }
        let mut before = Vec::new();
        if let Some(tag) = self.variant {
            Value::Uint(tag as u64).encode(&mut before);
        }
        let fields = self.fields();
        for field in &fields[..self.field] {
            smallest(&field.ty).encode(&mut before);
        }
        let (inner_before, mut after) = within(&fields[self.field].ty);
        before.extend(inner_before);
        for field in &fields[self.field + 1..] {
            smallest(&field.ty).encode(&mut after);
        }
        (before, after)
    }
}

/// What is written before and after the value `way` leads to.
pub fn around(way: &[Step]) -> (Vec<u8>, Vec<u8>) {
    let mut before = Vec::new();
    let mut after = Vec::new();
    for step in way {
        let (b, a) = step.around();
        before.extend(b);
        after = [a, after].concat();
    }
    (before, after)
}

/// Every step of the grammar from one of its types to another.
pub fn steps() -> Vec<Step> {
    let mut out = Vec::new();
    for (from, def) in &SCHEMA.defs {
        let mut of = |variant, fields: &'static [Field]| {
            for (field, f) in fields.iter().enumerate() {
                if SCHEMA.def(f.ty.name()).is_some() {
                    out.push(Step {
                        from,
                        variant,
                        field,
                        to: f.ty.name(),
                    });
                }
            }
        };
        match &def.shape {
            Shape::Record(fields) => of(None, fields),
            Shape::Union(variants) => variants
                .iter()
                .enumerate()
                .for_each(|(tag, v)| of(Some(tag), &v.fields)),
        }
    }
    out
}

/// The shortest way from `from` to `to`, of the steps `allowed` takes; empty if
/// they are the same type.
pub fn way(
    steps: &[Step],
    from: &'static str,
    to: &'static str,
    allowed: impl Fn(Step) -> bool,
) -> Option<Vec<Step>> {
    let mut reached: BTreeMap<&str, Vec<Step>> = BTreeMap::from([(from, Vec::new())]);
    let mut left = VecDeque::from([from]);
    while let Some(at) = left.pop_front() {
        if at == to {
            return reached.remove(at);
        }
        for step in steps.iter().filter(|s| s.from == at && allowed(**s)) {
            if !reached.contains_key(step.to) {
                let so_far = [reached[at].as_slice(), &[*step]].concat();
                reached.insert(step.to, so_far);
                left.push_back(step.to);
            }
        }
    }
    None
}

/// Texts for a type of the grammar that is a name.
struct Names {
    /// Ones the type takes.
    good: &'static [&'static str],
    /// Ones it does not.
    bad: &'static [&'static str],
}

fn names(ty: &str) -> Option<Names> {
    const NOT_IDENTS: &[&str] = &["", "_", "a`b", "a\nb", "x@1", "+", ".[]"];
    Some(match ty {
        "Ident" => Names {
            good: &[
                "x",
                "y",
                "z",
                "f",
                "A",
                "B",
                "C",
                "type",
                "a b",
                "é",
                "op_Addition",
            ],
            bad: NOT_IDENTS,
        },
        "EntityName" => Names {
            good: &["A", "B", "C", "D", "t", "module"],
            bad: &["", "_", "a.b", "A+B", "\"", "@"],
        },
        "UnionCaseName" => Names {
            good: &["A", "B", "C", "D", "op_Nil", "op_ColonColon"],
            bad: &["", "a", "A.B", "Āb"],
        },
        "ExceptionName" => Names {
            good: &["E", "F", "G", "Error1"],
            bad: &["", "e", "op_Nil", "E.F"],
        },
        "VarName" => Names {
            good: &["x", "y", "v", "w", "_a"],
            bad: &["", "X", "|A|", "ā"],
        },
        "TyparName" => Names {
            good: &["a", "b", "T"],
            bad: &["", "1", "a'", "type"],
        },
        "Operator" => Names {
            good: &["+", "~-", "!", ">>=", ":=", "*"],
            bad: &["", "a", "//", "~~a", "~*", "->"],
        },
        "InfixOperator" => Names {
            good: &["+", "=", ">>=", "|>"],
            bad: &["", "~-", "!", "x"],
        },
        "PrefixOperator" => Names {
            good: &["-", "+", "!", "~~~", "%"],
            bad: &["", "~-", "&", "?+", "*", "a"],
        },
        _ => return None,
    })
}

/// A value of the schema drawn from a tape of choices. The tape running out, or
/// a choice of zero, takes what [`smallest`] does, so a shorter tape draws a
/// smaller value.
pub struct Draw<'a> {
    tape: std::iter::Copied<std::slice::Iter<'a, u16>>,
}

impl<'a> Draw<'a> {
    pub fn new(tape: &'a [u16]) -> Self {
        Draw {
            tape: tape.iter().copied(),
        }
    }

    fn next(&mut self) -> Option<u16> {
        self.tape.next().filter(|n| *n > 0)
    }

    /// The bytes of a file of any language version. The first choices are the
    /// version and a type of the grammar, and the file is the smallest that
    /// holds a value of the type, with that value drawn: drawn from the file
    /// down, hardly one would reach the types far below it.
    pub fn file(&mut self) -> Vec<u8> {
        /// Each type an `ImplFile` holds, with what is written before and after
        /// a value of it, from the `ImplFile` down.
        type Around = (&'static str, Vec<u8>, Vec<u8>);
        static AROUND: LazyLock<Vec<Around>> = LazyLock::new(|| {
            let steps = steps();
            let of = |name: &'static String| {
                let way = way(&steps, "ImplFile", name, |_| true)?;
                let (before, after) = around(&way);
                Some((name.as_str(), before, after))
            };
            SCHEMA.defs.keys().filter_map(of).collect()
        });
        let mut bytes = smallest(&Ty::Name("digest".to_owned())).encoded();
        self.ty(&Ty::Name("Language".to_owned())).encode(&mut bytes);
        let choice = self.next().map_or(0, usize::from);
        let (name, before, after) = &AROUND[choice % AROUND.len()];
        bytes.extend(before);
        self.ty(&Ty::Name((*name).to_owned())).encode(&mut bytes);
        bytes.extend(after);
        bytes
    }

    fn all(&mut self, fields: &[Field]) -> Vec<Value> {
        fields.iter().map(|f| self.ty(&f.ty)).collect()
    }

    fn ty(&mut self, ty: &Ty) -> Value {
        let Some(choice) = self.next().map(usize::from) else {
            return smallest(ty);
        };
        let name = match ty {
            Ty::Option(inner) => {
                return Value::Option((choice % 2 == 1).then(|| Box::new(self.ty(inner))));
            }
            Ty::List(inner, least) => {
                let n = least + choice % 3;
                return Value::List((0..n).map(|_| self.ty(inner)).collect());
            }
            Ty::Name(name) => name.as_str(),
        };
        if let Some((bits, _)) = integer(name) {
            // The numbers at each end of the type's range, and one between.
            let greatest = u64::MAX >> (64 - bits);
            let between = choice as u64 % 100;
            return Value::Uint([0, 1, 2, between, greatest - 1, greatest][choice % 6]);
        }
        if let Some(n) = fixed(name) {
            // No two bytes alike, so that their order shows.
            return Value::Fixed(
                (0..n)
                    .map(|i| (choice as u8).wrapping_add(i as u8))
                    .collect(),
            );
        }
        if let Some(Names { good, bad }) = names(name) {
            let pool = if choice % 64 == 63 { bad } else { good };
            return Value::Record(vec![Value::Text(pool[choice / 64 % pool.len()].to_owned())]);
        }
        match name {
            "bool" => return Value::Uint(choice as u64 % 2),
            "string" => {
                let texts = ["", "a", "\"\\\n", "\u{0}", "é\u{10ffff}"];
                return Value::Text(texts[choice % texts.len()].to_owned());
            }
            _ => {}
        }
        match &SCHEMA.def(name).expect("a defined type").shape {
            Shape::Record(fields) => Value::Record(self.all(fields)),
            Shape::Union(variants) => {
                let tag = choice % variants.len();
                Value::Variant(tag, self.all(&variants[tag].fields))
            }
        }
    }
}

/// `text` as a value of `ty`, in a notation that leaves out what the schema
/// says already:
///
/// - `Variant`, or `(Variant field field)`;
/// - `{field field}`, and of a record of one field that field alone;
/// - `[item item]`, `-` for none and `+value` for some;
/// - a number, `true` or `false`, and `"text"` with Rust's escapes for `\n`,
///   `\"` and `\\`.
pub fn value(ty: &str, text: &str) -> Value {
    let mut words = words(text).into_iter().peekable();
    let value = parse_value(&parse_ty(ty), &mut words);
    assert_eq!(words.next(), None, "text after the value in {text}");
    value
}

fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let mut word = String::from('"');
                loop {
                    match chars.next().expect("a string ends") {
                        '"' => break,
                        '\\' => word.push(match chars.next() {
                            Some('n') => '\n',
                            Some(c @ ('"' | '\\')) => c,
                            other => panic!("no escape: {other:?}"),
                        }),
                        c => word.push(c),
                    }
                }
                out.push(word);
            }
            '(' | ')' | '[' | ']' | '{' | '}' | '+' => out.push(c.to_string()),
            c if c.is_whitespace() => {}
            c => {
                let mut word = String::from(c);
                while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
                    word.push(c);
                }
                out.push(word);
            }
        }
    }
    out
}

fn parse_value(ty: &Ty, words: &mut Peekable<std::vec::IntoIter<String>>) -> Value {
    let expect = |words: &mut Peekable<std::vec::IntoIter<String>>, wanted: &str| {
        assert_eq!(
            words.next().as_deref(),
            Some(wanted),
            "in a value of {ty:?}"
        );
    };
    let name = match ty {
        Ty::Option(inner) => {
            return match words.next().as_deref() {
                Some("-") => Value::Option(None),
                Some("+") => Value::Option(Some(Box::new(parse_value(inner, words)))),
                other => panic!("{other:?} is no option"),
            };
        }
        Ty::List(inner, _) => {
            expect(words, "[");
            let mut items = Vec::new();
            while words.next_if(|w| w == "]").is_none() {
                items.push(parse_value(inner, words));
            }
            return Value::List(items);
        }
        Ty::Name(name) => name.as_str(),
    };
    if is_primitive(name) {
        let word = words.next().expect("a value");
        return match word.as_str() {
            "true" => Value::Uint(1),
            "false" => Value::Uint(0),
            text if text.starts_with('"') => Value::Text(text[1..].to_owned()),
            number => Value::Uint(number.parse().expect("a number")),
        };
    }
    match &SCHEMA.def(name).expect("a defined type").shape {
        Shape::Record(fields) => {
            let braced = words.next_if(|w| w == "{").is_some();
            assert!(braced || fields.len() == 1, "{name} has several fields");
            let fields = fields.iter().map(|f| parse_value(&f.ty, words)).collect();
            if braced {
                expect(words, "}");
            }
            Value::Record(fields)
        }
        Shape::Union(_) => {
            let grouped = words.next_if(|w| w == "(").is_some();
            let (tag, variant) = SCHEMA.variant(name, &words.next().expect("a variant"));
            let fields = variant
                .fields
                .iter()
                .map(|f| parse_value(&f.ty, words))
                .collect();
            if grouped {
                expect(words, ")");
            }
            Value::Variant(tag, fields)
        }
    }
}
