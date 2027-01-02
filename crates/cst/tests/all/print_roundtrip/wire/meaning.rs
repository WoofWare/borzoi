//! Whether a value of the document's grammar says what a tree holds.
//!
//! That a tree's wire is of the grammar, and is read back as the tree, leaves the
//! crate's writer and reader free to be wrong in the same way: to write one
//! variant under another's tag, or two fields in each other's place. So the
//! value the document's decoder reads is held to the tree here, by the names the
//! grammar and the tree both give their variants and fields.
//!
//! The tree's side is its derived `Debug` output, whose names are the
//! compiler's. [`WRAPPERS`] and [`PREFIX_OPERATORS`] are all this knows of the
//! tree beyond it. Where the tree's fields have no names (`Expr::Sequential`),
//! their order is what the grammar's names stand for.

use std::collections::BTreeSet;

use super::schema::{Field, SCHEMA, Shape, Ty, Value, unzigzag};

/// The tree's types that the grammar has no name for, since each holds one value
/// that means the same without it, and the field that holds it, if it is named.
const WRAPPERS: &[(&str, Option<&str>)] = &[
    ("AliasPat", Some("pat")),
    ("ArrayRank", None),
    ("ExprArg", None),
    ("Float32", None),
    ("Float64", None),
    ("GetterIndex", None),
    ("LinearPat", None),
    ("ListComp", None),
    ("LocalBindings", None),
    ("MemberParams", None),
    ("ModuleBindings", None),
    // Its other field is worked out from this one.
    ("ModuleDecls", Some("decls")),
    ("NamedArgs", None),
    ("NoWarn", None),
    ("Params", None),
    ("PrefixOnly", None),
    ("PrefixOnlyOperator", None),
    ("RecDecls", None),
    ("Sections", None),
    ("SlotIndex", None),
    ("SlotParams", None),
    // Its other field is a marker of its type.
    ("StmtExpr", Some("expr")),
    ("Vec1", None),
    ("Vec2", None),
];

/// The variants of the tree's `PrefixOperator` that hold no text, and what each
/// is written as.
const PREFIX_OPERATORS: &[(&str, &str)] = &[
    ("Minus", "-"),
    ("Plus", "+"),
    ("MinusDot", "-."),
    ("PlusDot", "+."),
    ("Percent", "%"),
    ("PercentPercent", "%%"),
];

/// A value as derived `Debug` writes it.
#[derive(Debug)]
enum Node {
    Text(String),
    List(Vec<Node>),
    /// What a name is given. A number is a name, and a tuple's name is empty.
    Made(String, Vec<Node>),
    /// The same, with a name for each.
    Named(String, Vec<(String, Node)>),
}

struct Parser<'a> {
    text: &'a str,
}

impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        let rest = self.text.strip_prefix(token);
        self.text = rest.unwrap_or(self.text);
        rest.is_some()
    }

    /// The items up to `end`, which is eaten.
    fn until<T>(&mut self, end: &str, item: impl Fn(&mut Self) -> T) -> Vec<T> {
        let mut out = Vec::new();
        while !self.eat(end) {
            assert!(out.is_empty() || self.eat(", "), "no item: {}", self.text);
            out.push(item(self));
        }
        out
    }

    fn word(&mut self) -> String {
        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        let end = self.text.find(|c| !is_word(c)).unwrap_or(self.text.len());
        let (word, rest) = self.text.split_at(end);
        self.text = rest;
        word.to_owned()
    }

    fn string(&mut self) -> String {
        let mut out = String::new();
        let mut chars = self.text.chars();
        loop {
            match chars.next().expect("a string ends") {
                '"' => break,
                '\\' => out.push(match chars.next().expect("an escape") {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    '0' => '\0',
                    'u' => {
                        let digits: String = chars.by_ref().take_while(|c| *c != '}').collect();
                        let digits = digits.strip_prefix('{').expect("an escape's digits");
                        let code = u32::from_str_radix(digits, 16).expect("hexadecimal");
                        char::from_u32(code).expect("a scalar value")
                    }
                    c @ ('"' | '\'' | '\\') => c,
                    c => panic!("no escape: {c}"),
                }),
                c => out.push(c),
            }
        }
        self.text = chars.as_str();
        out
    }

    fn node(&mut self) -> Node {
        if self.eat("\"") {
            return Node::Text(self.string());
        }
        if self.eat("[") {
            return Node::List(self.until("]", Self::node));
        }
        if self.eat("{") {
            // A set, or a map, of which the keys will do: no wire holds either.
            return Node::List(self.until("}", |p| {
                let key = p.node();
                if p.eat(": ") {
                    p.node();
                }
                key
            }));
        }
        let name = self.word();
        if self.eat("<") {
            // The type a marker is of.
            let end = self.text.find('>').expect("a type's arguments end");
            self.text = &self.text[end + 1..];
        }
        if self.eat("(") {
            return Node::Made(name, self.until(")", Self::node));
        }
        if self.eat(" { ") {
            let field = |p: &mut Self| {
                let name = p.word();
                assert!(p.eat(": "), "a field has a value: {}", p.text);
                (name, p.node())
            };
            return Node::Named(name, self.until(" }", field));
        }
        assert!(!name.is_empty(), "no value: {}", self.text);
        Node::Made(name, Vec::new())
    }
}

impl Node {
    fn parse(text: &str) -> Node {
        let mut parser = Parser { text };
        let node = parser.node();
        assert_eq!(parser.text, "", "text after the value");
        node
    }

    /// `self` out of its [`WRAPPERS`].
    fn unwrapped(&self) -> &Node {
        let (Node::Made(name, _) | Node::Named(name, _)) = self else {
            return self;
        };
        let Some((_, field)) = WRAPPERS.iter().find(|(wrapper, _)| wrapper == name) else {
            return self;
        };
        match (self, field) {
            (Node::Made(_, held), None) if held.len() == 1 => held[0].unwrapped(),
            (Node::Named(_, held), Some(field)) => {
                let held = held.iter().find(|(name, _)| name == field);
                held.unwrap_or_else(|| panic!("{name} holds its {field}"))
                    .1
                    .unwrapped()
            }
            _ => panic!("{name} is no such wrapper: {self:?}"),
        }
    }

    /// What `self` holds for each of `fields`, in their order.
    fn fields(&self, fields: &[Field]) -> Result<Vec<&Node>, String> {
        // The proof that the language version has a construct.
        let is_gate = |n: &Node| matches!(n, Node::Made(name, _) if name == "Available");
        match self {
            Node::Made(_, held) => {
                let held: Vec<&Node> = held.iter().filter(|n| !is_gate(n)).collect();
                match held.as_slice() {
                    // A variant that holds a struct, whose fields are the
                    // grammar's fields of the variant.
                    [one] if fields.len() > 1 => one.fields(fields),
                    held if held.len() == fields.len() => Ok(held.to_vec()),
                    _ => Err(format!("{} fields are {self:?}", fields.len())),
                }
            }
            Node::Named(_, held) => {
                let held: Vec<_> = held.iter().filter(|(_, n)| !is_gate(n)).collect();
                if held.len() != fields.len() {
                    return Err(format!("{} fields are {self:?}", fields.len()));
                }
                let of = |field: &Field| {
                    let held = held.iter().find(|(name, _)| *name == field.name);
                    held.map(|(_, node)| node)
                        .ok_or_else(|| format!("no {} in {self:?}", field.name))
                };
                fields.iter().map(of).collect()
            }
            _ => Err(format!("{} fields are {self:?}", fields.len())),
        }
    }

    /// The text of a name, which the tree holds in one type or several.
    fn text(&self) -> Option<&str> {
        match self.unwrapped() {
            Node::Text(text) => Some(text),
            Node::Made(name, held) => match held.as_slice() {
                [] => PREFIX_OPERATORS
                    .iter()
                    .find(|(variant, _)| variant == name)
                    .map(|(_, text)| *text),
                [one] => one.text(),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Hold `file`, a `File` of the grammar, to the tree whose `Debug` output is
/// `debug`: each value of the one says what the other holds there.
pub fn check(file: &Value, debug: &str) -> Result<(), String> {
    let Value::Record(values) = file else {
        unreachable!("`File` is a record")
    };
    let [language, file] = values.as_slice() else {
        unreachable!("a `File` is a language version and a tree")
    };
    // `V8_0(tree)`.
    let node = Node::parse(debug);
    let Node::Made(version, held) = &node else {
        return Err(format!("no file: {node:?}"));
    };
    let named = |name: &str| Ty::Name(name.to_owned());
    agree(
        language,
        &named("Language"),
        &Node::Made(version.clone(), Vec::new()),
    )?;
    agree(file, &named("ImplFile"), &held[0])
}

fn agree(value: &Value, ty: &Ty, node: &Node) -> Result<(), String> {
    let node = node.unwrapped();
    let other = || Err(format!("a {ty:?} is {value:?} on the wire, of {node:?}"));
    let is = |same: bool| if same { Ok(()) } else { other() };
    let all = |values: &[Value], fields: &[Field], node: &Node| {
        let held = node.fields(fields)?;
        let each = values.iter().zip(fields).zip(held);
        each.into_iter()
            .try_for_each(|((value, field), node)| agree(value, &field.ty, node))
    };
    let name = match (ty, value, node) {
        (Ty::Name(name), ..) => name.as_str(),
        (Ty::Option(_), Value::Option(None), Node::Made(none, _)) => return is(none == "None"),
        (Ty::Option(ty), Value::Option(Some(value)), Node::Made(some, held)) if some == "Some" => {
            return agree(value, ty, &held[0]);
        }
        (Ty::List(ty, _), Value::List(values), Node::List(nodes))
            if values.len() == nodes.len() =>
        {
            let mut each = values.iter().zip(nodes);
            return each.try_for_each(|(value, node)| agree(value, ty, node));
        }
        _ => return other(),
    };
    let word = match node {
        Node::Made(word, held) if held.is_empty() => word.as_str(),
        _ => "",
    };
    match (value, SCHEMA.def(name).map(|def| &def.shape)) {
        (Value::Variant(tag, values), Some(Shape::Union(variants))) => {
            let variant = &variants[*tag];
            match node {
                Node::Made(name, _) | Node::Named(name, _) if *name == variant.name => {
                    all(values, &variant.fields, node)
                }
                _ => other(),
            }
        }
        (Value::Record(values), Some(Shape::Record(fields))) => match values.as_slice() {
            [Value::Text(text)] => is(node.text() == Some(text)),
            _ => match node {
                // A tuple has no name.
                Node::Made(made, _) | Node::Named(made, _) if made.is_empty() || made == name => {
                    all(values, fields, node)
                }
                _ => other(),
            },
        },
        (Value::Text(text), None) => is(matches!(node, Node::Text(t) if t == text)),
        (Value::Fixed(bytes), None) => {
            let bits = bytes.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b));
            is(word == bits.to_string())
        }
        (Value::Uint(n), None) => is(word
            == match name {
                "bool" => (*n == 1).to_string(),
                "sint" | "i8" | "i16" | "i32" => unzigzag(*n).to_string(),
                _ => n.to_string(),
            }),
        _ => other(),
    }
}

/// The two of a type that an exchange puts in each other's place.
type Pair = (String, String);

fn pair(ty: &str, a: &str, b: &str) -> Pair {
    let (a, b) = (a.min(b), a.max(b));
    (format!("{ty}.{a}"), format!("{ty}.{b}"))
}

/// Whether the variants with these fields are written alike but for their tags.
fn alike(a: &[Field], b: &[Field]) -> bool {
    a.iter().map(|f| &f.ty).eq(b.iter().map(|f| &f.ty))
}

/// Every two fields of one type side by side in the grammar, and every two
/// variants of one union with fields of the same types: what a writer and a
/// reader could exchange, and still write files of the grammar and read them
/// back.
pub fn exchangeable() -> BTreeSet<Pair> {
    let mut out = BTreeSet::new();
    let mut of = |ty: &str, fields: &[Field]| {
        for (i, a) in fields.iter().enumerate() {
            for b in fields[i + 1..].iter().filter(|b| b.ty == a.ty) {
                out.insert(pair(ty, &a.name, &b.name));
            }
        }
    };
    for (name, def) in &SCHEMA.defs {
        match &def.shape {
            Shape::Record(fields) => of(name, fields),
            Shape::Union(variants) => variants
                .iter()
                .for_each(|v| of(&format!("{name}.{}", v.name), &v.fields)),
        }
    }
    for (name, def) in &SCHEMA.defs {
        if let Shape::Union(variants) = &def.shape {
            for (i, a) in variants.iter().enumerate() {
                for b in variants[i + 1..].iter() {
                    if alike(&a.fields, &b.fields) {
                        out.insert(pair(name, &a.name, &b.name));
                    }
                }
            }
        }
    }
    out
}

/// `value` with one exchange made at one place, for each that makes another
/// value of it.
pub fn exchanged(value: &Value, ty: &Ty) -> Vec<(Pair, Value)> {
    let of_fields = |name: &str, values: &[Value], fields: &[Field]| {
        let mut out: Vec<(Pair, Vec<Value>)> = Vec::new();
        for i in 0..fields.len() {
            let mut put = |pair: Pair, new: Value| {
                let mut values = values.to_vec();
                values[i] = new;
                out.push((pair, values));
            };
            for (pair, new) in exchanged(&values[i], &fields[i].ty) {
                put(pair, new);
            }
            for j in i + 1..fields.len() {
                if fields[i].ty == fields[j].ty && values[i] != values[j] {
                    let mut values = values.to_vec();
                    values.swap(i, j);
                    out.push((pair(name, &fields[i].name, &fields[j].name), values));
                }
            }
        }
        out
    };
    let name = match (ty, value) {
        (Ty::Option(ty), Value::Option(Some(v))) => {
            let some = |(pair, v)| (pair, Value::Option(Some(Box::new(v))));
            return exchanged(v, ty).into_iter().map(some).collect();
        }
        (Ty::List(ty, _), Value::List(items)) => {
            let at = |i: usize| {
                exchanged(&items[i], ty).into_iter().map(move |(pair, v)| {
                    let mut items = items.clone();
                    items[i] = v;
                    (pair, Value::List(items))
                })
            };
            return (0..items.len()).flat_map(at).collect();
        }
        (Ty::Name(name), _) => name.as_str(),
        _ => return Vec::new(),
    };
    match (value, SCHEMA.def(name).map(|def| &def.shape)) {
        (Value::Record(values), Some(Shape::Record(fields))) => of_fields(name, values, fields)
            .into_iter()
            .map(|(pair, values)| (pair, Value::Record(values)))
            .collect(),
        (Value::Variant(tag, values), Some(Shape::Union(variants))) => {
            let this = &variants[*tag];
            let within = of_fields(&format!("{name}.{}", this.name), values, &this.fields);
            let within = within
                .into_iter()
                .map(|(pair, values)| (pair, Value::Variant(*tag, values)));
            let others = variants.iter().enumerate();
            let others = others.filter(|(t, v)| t != tag && alike(&v.fields, &this.fields));
            let others = others.map(|(t, v)| {
                let pair = pair(name, &this.name, &v.name);
                (pair, Value::Variant(t, values.clone()))
            });
            within.chain(others).collect()
        }
        _ => Vec::new(),
    }
}

/// A name of the tree that this takes for a wrapper, and the grammar has a
/// meaning for, would hide what the grammar says of it.
#[test]
fn no_wrapper_is_a_name_of_the_grammar() {
    for (wrapper, _) in WRAPPERS {
        assert!(SCHEMA.def(wrapper).is_none(), "{wrapper} is a type");
        for (name, def) in &SCHEMA.defs {
            if let Shape::Union(variants) = &def.shape {
                let is_variant = variants.iter().any(|v| v.name == *wrapper);
                assert!(!is_variant, "{wrapper} is a variant of {name}");
            }
        }
    }
}
