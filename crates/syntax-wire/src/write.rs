//! Writing a parse, through the facade of its language version.
//!
//! The nodes are written as the accessors reach them from the root, each after
//! every node it refers to and once however many accessors reach it. What each
//! node type's accessors are is generated from the facade's lock
//! (`generated/write/`).

use std::collections::HashMap;
use std::fmt;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::Parse;
use borzoi_cst::syntax::{Facade, SyntaxNode, SyntaxToken, TextRange};

/// Why a parse has no wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// The parse has an error, so its tree is of what the parser made of a file
    /// that is not F#, and is no answer to give a generator. The errors are
    /// [`Parse::errors`] and those of [`Parse::preprocessor`].
    HasErrors,
    /// No published facade is of the parse's language version.
    NoFacade(LanguageVersion),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::HasErrors => write!(f, "the file does not parse"),
            WriteError::NoFacade(lang) => {
                write!(f, "no published syntax tree is of F# {lang}")
            }
        }
    }
}

impl std::error::Error for WriteError {}

/// `parse` as a wire of the facade of its language version, for that facade's
/// `File::read`.
///
/// # Errors
///
/// If the parse has an error, or is of a version with no published facade.
pub fn write(parse: &Parse) -> Result<Vec<u8>, WriteError> {
    if !parse.errors.is_empty() || !parse.preprocessor.errors.is_empty() {
        return Err(WriteError::HasErrors);
    }
    let Some((schema, root)) = crate::generated::write::root(parse) else {
        return Err(WriteError::NoFacade(parse.lang));
    };
    let mut out = schema.to_le_bytes().to_vec();
    let table = Table::of(root);
    uint(table.written.len() as u64, &mut out);
    out.extend(table.bytes);
    Ok(out)
}

/// The root of `parse`, as the facade of `V` reads it.
pub(crate) fn root_of<V: Facade + Answer>(parse: &Parse) -> Child {
    let root = parse.view::<V>().expect("a facade of the parse's version");
    match root.into_wire() {
        Value::Node(child) => child,
        _ => unreachable!("a file's root is a node"),
    }
}

/// What an accessor answers.
pub(crate) enum Value {
    Bool(bool),
    U32(u32),
    I32(i32),
    Token(SyntaxToken),
    Name(&'static str),
    Node(Child),
    Option(Option<Box<Value>>),
    List(Vec<Value>),
    /// A value enum's variant, by its tag, and what it carries.
    Variant(u64, Vec<Value>),
}

/// A node, read as one of a facade's types.
#[derive(Clone)]
pub(crate) struct Child {
    node: SyntaxNode,
    /// The type's tag.
    ty: u64,
    /// What the type's accessors answer on the node.
    fields: fn(&SyntaxNode) -> Vec<Value>,
}

/// The nodes written so far.
#[derive(Default)]
struct Table {
    /// Each node's place.
    written: HashMap<SyntaxNode, u64>,
    bytes: Vec<u8>,
}

/// A node some of whose fields' nodes are still to be written.
struct Open {
    child: Child,
    fields: Vec<Value>,
    /// The nodes the fields hold, the next last.
    ahead: Vec<Child>,
}

impl Open {
    fn new(child: Child) -> Open {
        let fields = (child.fields)(&child.node);
        let mut ahead = Vec::new();
        for field in &fields {
            field.nodes(&mut ahead);
        }
        ahead.reverse();
        Open {
            child,
            fields,
            ahead,
        }
    }
}

impl Table {
    /// Every node `root` reaches, `root` last. The walk keeps its own stack, so a
    /// deep tree needs no more of the thread's.
    fn of(root: Child) -> Table {
        let mut table = Table::default();
        let mut open = vec![Open::new(root)];
        while let Some(innermost) = open.last_mut() {
            match innermost.ahead.pop() {
                Some(child) if table.written.contains_key(&child.node) => {}
                Some(child) => open.push(Open::new(child)),
                None => {
                    let done = open.pop().expect("the innermost");
                    table.push(done);
                }
            }
        }
        table
    }

    fn push(&mut self, done: Open) {
        let here = self.written.len() as u64;
        uint(done.child.ty, &mut self.bytes);
        for field in &done.fields {
            field.write(here, &self.written, &mut self.bytes);
        }
        self.written.insert(done.child.node, here);
    }
}

impl Value {
    /// Adds the nodes this holds to `out`, in the order of the wire.
    fn nodes(&self, out: &mut Vec<Child>) {
        match self {
            Value::Node(child) => out.push(child.clone()),
            Value::Option(Some(value)) => value.nodes(out),
            Value::List(values) | Value::Variant(_, values) => {
                values.iter().for_each(|v| v.nodes(out));
            }
            Value::Option(None)
            | Value::Bool(_)
            | Value::U32(_)
            | Value::I32(_)
            | Value::Token(_)
            | Value::Name(_) => {}
        }
    }

    /// Writes this, in the node at `here`.
    fn write(&self, here: u64, written: &HashMap<SyntaxNode, u64>, out: &mut Vec<u8>) {
        match self {
            Value::Bool(b) => uint(u64::from(*b), out),
            Value::U32(n) => uint(u64::from(*n), out),
            Value::I32(n) => uint(zigzag(i64::from(*n)), out),
            Value::Token(token) => string(token.text(), out),
            Value::Name(name) => string(name, out),
            Value::Node(child) => {
                let there = written.get(&child.node).expect("a node is after its own");
                uint(here - there, out);
            }
            Value::Option(None) => uint(0, out),
            Value::Option(Some(value)) => {
                uint(1, out);
                value.write(here, written, out);
            }
            Value::List(values) => {
                uint(values.len() as u64, out);
                values.iter().for_each(|v| v.write(here, written, out));
            }
            Value::Variant(tag, values) => {
                uint(*tag, out);
                values.iter().for_each(|v| v.write(here, written, out));
            }
        }
    }
}

fn uint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn zigzag(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}

fn string(s: &str, out: &mut Vec<u8>) {
    uint(s.len() as u64, out);
    out.extend(s.as_bytes());
}

/// A type an accessor answers in.
pub(crate) trait Answer {
    fn into_wire(self) -> Value;
}

impl Answer for bool {
    fn into_wire(self) -> Value {
        Value::Bool(self)
    }
}

impl Answer for usize {
    fn into_wire(self) -> Value {
        // A count of something in a source file, whose length is a `u32`.
        Value::U32(
            self.try_into()
                .expect("a file has fewer than 2^32 of these"),
        )
    }
}

impl Answer for i32 {
    fn into_wire(self) -> Value {
        Value::I32(self)
    }
}

impl Answer for SyntaxToken {
    fn into_wire(self) -> Value {
        Value::Token(self)
    }
}

/// A name FCS makes up, beside the range it is for, which no wire holds.
impl Answer for (&'static str, TextRange) {
    fn into_wire(self) -> Value {
        Value::Name(self.0)
    }
}

impl<T: Answer> Answer for Option<T> {
    fn into_wire(self) -> Value {
        Value::Option(self.map(|v| Box::new(v.into_wire())))
    }
}

impl<T: Answer> Answer for Vec<T> {
    fn into_wire(self) -> Value {
        list(self)
    }
}

pub(crate) fn list<T: Answer>(items: impl IntoIterator<Item = T>) -> Value {
    Value::List(items.into_iter().map(Answer::into_wire).collect())
}

impl Child {
    pub(crate) fn new(node: &SyntaxNode, ty: u64, fields: fn(&SyntaxNode) -> Vec<Value>) -> Child {
        Child {
            node: node.clone(),
            ty,
            fields,
        }
    }
}

/// A facade's node type, the one at `$ty` in its list, and its accessors in the
/// order of the wire.
macro_rules! write_node {
    ($facade:ident::$name:ident = $ty:literal, |$node:ident| [$($field:expr),* $(,)?]) => {
        impl crate::write::Answer for ::borzoi_cst::syntax::$facade::$name {
            fn into_wire(self) -> crate::write::Value {
                crate::write::Value::Node(crate::write::Child::new(
                    ::borzoi_cst::syntax::AstNode::syntax(&self),
                    $ty,
                    |node| {
                        let $node = <::borzoi_cst::syntax::$facade::$name as
                            ::borzoi_cst::syntax::AstNode>::cast(node.clone())
                            .expect("a node casts as it did");
                        vec![$($field),*]
                    },
                ))
            }
        }
    };
}

/// A facade's dispatch enum.
macro_rules! write_enum {
    ($facade:ident::$name:ident { $($variant:ident),+ $(,)? }) => {
        impl crate::write::Answer for ::borzoi_cst::syntax::$facade::$name {
            fn into_wire(self) -> crate::write::Value {
                match self {
                    $(::borzoi_cst::syntax::$facade::$name::$variant(node) => node.into_wire(),)+
                }
            }
        }
    };
}

pub(crate) use {write_enum, write_node};
