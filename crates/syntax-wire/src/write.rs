//! Encode the tree that the parser exposes for the selected F# version.
//! The generated code in `generated/write` lists the accessors for each node.

use std::collections::HashMap;
use std::fmt;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::Parse;
use borzoi_cst::syntax::{Facade, SyntaxNode, SyntaxToken, TextRange};

/// Why the host couldn't encode a syntax tree for the generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// The file has syntax or preprocessing errors. Check [`Parse::errors`]
    /// and the errors in [`Parse::preprocessor`] for details.
    HasErrors,
    /// This F# version has no published syntax tree format.
    NoFacade(LanguageVersion),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::HasErrors => write!(f, "the F# file has syntax or preprocessing errors"),
            WriteError::NoFacade(lang) => {
                write!(f, "F# {lang} has no published syntax tree format")
            }
        }
    }
}

impl std::error::Error for WriteError {}

/// Encodes a parsed file so that a source generator can inspect its syntax tree.
///
/// Choose a published language version when parsing. For example, use
/// [`parse_with_options`](borzoi_cst::parser::parse_with_options) with
/// [`LanguageVersion::V11_0`] if the generator calls
/// [`v11::File::read`](crate::v11::File::read). The shorthand
/// [`parse`](borzoi_cst::parser::parse) selects [`LanguageVersion::Preview`],
/// which has no published format.
///
/// # Errors
///
/// Returns [`WriteError::HasErrors`] for syntax or preprocessing errors.
/// Otherwise, returns [`WriteError::NoFacade`] if the language version
/// has no published format.
pub fn write(parse: &Parse) -> Result<Vec<u8>, WriteError> {
    // After an error the parser can recover a partial tree. A generator
    // might treat a declaration missing from that tree as absent in the file.
    if !parse.errors.is_empty() || !parse.preprocessor.errors.is_empty() {
        return Err(WriteError::HasErrors);
    }
    let Some((schema, root)) = crate::generated::write::root(parse) else {
        return Err(WriteError::NoFacade(parse.lang));
    };
    let mut out = schema.to_le_bytes().to_vec();
    let table = Table::from_root(root);
    write_uint(table.written.len() as u64, &mut out);
    out.extend(table.bytes);
    Ok(out)
}

/// Gets the root node using the syntax tree API for version `V`.
pub(crate) fn root_of<V: Facade + Answer>(parse: &Parse) -> Child {
    let root = parse
        .view::<V>()
        .expect("the selected syntax tree API must support the parsed F# version");
    match root.into_wire() {
        Value::Node(child) => child,
        _ => unreachable!("the root of a parsed file must be a node"),
    }
}

/// The result of calling an accessor on a parsed node.
pub(crate) enum Value {
    Bool(bool),
    U32(u32),
    I32(i32),
    Token(SyntaxToken),
    Name(&'static str),
    Text(String),
    Node(Child),
    Option(Option<Box<Value>>),
    List(Vec<Value>),
    /// An inline enum value with its variant tag and fields.
    Variant(u64, Vec<Value>),
}

/// A syntax node and the information needed to encode it.
#[derive(Clone)]
pub(crate) struct Child {
    node: SyntaxNode,
    /// The numeric tag for this node type.
    ty: u64,
    /// Reads the fields of this node in schema order.
    fields: fn(&SyntaxNode) -> Vec<Value>,
}

/// Encoded nodes and the indices used to refer to them.
#[derive(Default)]
struct Table {
    /// The index assigned to each node when we wrote it.
    written: HashMap<SyntaxNode, u64>,
    bytes: Vec<u8>,
}

/// A node waiting for its children to be written.
struct PendingNode {
    child: Child,
    fields: Vec<Value>,
    /// Children still to visit. Pop the next child from the end.
    remaining_children: Vec<Child>,
}

impl PendingNode {
    fn new(child: Child) -> PendingNode {
        let fields = (child.fields)(&child.node);
        let mut remaining_children = Vec::new();
        for field in &fields {
            field.collect_children(&mut remaining_children);
        }
        // Pop children in the same order as their fields appear in the file.
        remaining_children.reverse();
        PendingNode {
            child,
            fields,
            remaining_children,
        }
    }
}

impl Table {
    /// Encodes each reachable node once, with the root last.
    fn from_root(root: Child) -> Table {
        // A reference points back to a child we've already written. Keep the
        // parents on an explicit stack so nesting doesn't grow the call stack.
        let mut table = Table::default();
        let mut pending = vec![PendingNode::new(root)];
        while let Some(innermost) = pending.last_mut() {
            match innermost.remaining_children.pop() {
                Some(child) if table.written.contains_key(&child.node) => {}
                Some(child) => pending.push(PendingNode::new(child)),
                None => {
                    let done = pending.pop().expect("the current node is on the stack");
                    table.write_node(done);
                }
            }
        }
        table
    }

    fn write_node(&mut self, done: PendingNode) {
        let here = self.written.len() as u64;
        write_uint(done.child.ty, &mut self.bytes);
        for field in &done.fields {
            field.write_field(here, &self.written, &mut self.bytes);
        }
        self.written.insert(done.child.node, here);
    }
}

impl Value {
    /// Appends the nodes referenced by this field in the order they appear.
    fn collect_children(&self, out: &mut Vec<Child>) {
        match self {
            Value::Node(child) => out.push(child.clone()),
            Value::Option(Some(value)) => value.collect_children(out),
            Value::List(values) | Value::Variant(_, values) => {
                values.iter().for_each(|v| v.collect_children(out));
            }
            Value::Option(None)
            | Value::Bool(_)
            | Value::U32(_)
            | Value::I32(_)
            | Value::Token(_)
            | Value::Name(_)
            | Value::Text(_) => {}
        }
    }

    /// Encodes a field of the node at index `here`.
    fn write_field(&self, here: u64, written: &HashMap<SyntaxNode, u64>, out: &mut Vec<u8>) {
        match self {
            Value::Bool(b) => write_uint(u64::from(*b), out),
            Value::U32(n) => write_uint(u64::from(*n), out),
            Value::I32(n) => write_uint(zigzag(i64::from(*n)), out),
            Value::Token(token) => write_string(token.text(), out),
            Value::Name(name) => write_string(name, out),
            Value::Text(text) => write_string(text, out),
            Value::Node(child) => {
                let there = written
                    .get(&child.node)
                    .expect("a child must be written before its parent");
                write_uint(here - there, out);
            }
            Value::Option(None) => write_uint(0, out),
            Value::Option(Some(value)) => {
                write_uint(1, out);
                value.write_field(here, written, out);
            }
            Value::List(values) => {
                write_uint(values.len() as u64, out);
                values
                    .iter()
                    .for_each(|v| v.write_field(here, written, out));
            }
            Value::Variant(tag, values) => {
                write_uint(*tag, out);
                values
                    .iter()
                    .for_each(|v| v.write_field(here, written, out));
            }
        }
    }
}

fn write_uint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn zigzag(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}

fn write_string(s: &str, out: &mut Vec<u8>) {
    write_uint(s.len() as u64, out);
    out.extend(s.as_bytes());
}

/// Converts the result of an accessor into a value the writer can encode.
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
        // Counts cannot exceed the source file's byte length, which fits in u32.
        Value::U32(self.try_into().expect("the count must fit in a u32"))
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

impl Answer for String {
    fn into_wire(self) -> Value {
        Value::Text(self)
    }
}

/// Encodes a compiler-generated name and omits its source range.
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

/// Defines how to encode a node with tag `$ty` and read its fields in schema order.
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
                            .expect("the node must still have its original type");
                        vec![$($field),*]
                    },
                ))
            }
        }
    };
}

/// Encodes each enum variant as the node it contains.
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
