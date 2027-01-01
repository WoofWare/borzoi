//! Store decoded nodes and expose their fields through typed accessors.

use std::fmt;

use crate::schema::Facade;

/// A field value that the reader has checked against the schema.
#[derive(Debug)]
pub(crate) enum Value {
    Bool(bool),
    U32(u32),
    I32(i32),
    Text(Box<str>),
    /// Index of an earlier node in the same tree.
    Node(usize),
    /// An optional field with no value. We store a present value directly.
    Absent,
    List(Box<[Value]>),
    /// An inline enum value with its variant tag and fields.
    Variant(u16, Box<[Value]>),
}

/// A node's type tag and the values returned by its accessors, in schema order.
#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) ty: u16,
    pub(crate) fields: Box<[Value]>,
}

/// A decoded syntax tree. The last node is the root.
pub(crate) struct Tree {
    pub(crate) facade: &'static Facade,
    pub(crate) nodes: Vec<Node>,
}

impl fmt::Debug for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a syntax tree of {} nodes", self.nodes.len())
    }
}

impl Tree {
    pub(crate) fn root(&self) -> NodeRef<'_> {
        NodeRef {
            tree: self,
            index: self.nodes.len() - 1,
        }
    }
}

/// A handle to one node in a decoded file.
#[derive(Clone, Copy)]
pub(crate) struct NodeRef<'t> {
    tree: &'t Tree,
    index: usize,
}

/// Two handles compare equal only if they refer to the same node in the same tree.
impl PartialEq for NodeRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.tree, other.tree) && self.index == other.index
    }
}

impl Eq for NodeRef<'_> {}

impl std::hash::Hash for NodeRef<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::from_ref(self.tree).hash(state);
        self.index.hash(state);
    }
}

impl fmt::Debug for NodeRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Different accessors can reach the same node. Printing every path
        // to a shared subtree could make the output grow exponentially.
        let ty = &self.tree.facade.nodes[usize::from(self.ty())];
        write!(f, "{}#{}", ty.name, self.index)
    }
}

impl<'t> NodeRef<'t> {
    fn node(self) -> &'t Node {
        &self.tree.nodes[self.index]
    }

    pub(crate) fn ty(self) -> u16 {
        self.node().ty
    }

    /// Returns the value of a single field.
    pub(crate) fn get<T: Answer<'t>>(self, field: usize) -> T {
        T::answer(self.tree, &self.node().fields[field])
    }

    /// Iterates over the elements of a list field.
    pub(crate) fn iter<T: Answer<'t>>(self, field: usize) -> impl Iterator<Item = T> + 't {
        list(&self.node().fields[field])
            .iter()
            .map(move |value| T::answer(self.tree, value))
    }
}

/// A Rust type that a generated accessor can return.
pub(crate) trait Answer<'t>: Sized {
    /// Converts a checked field value to the type the accessor returns.
    fn answer(tree: &'t Tree, value: &'t Value) -> Self;
}

#[cold]
fn unexpected_field_type(value: &Value) -> ! {
    // astgen generates the accessor and the schema from the same lock.
    // If they disagree, the reader or generated code has a bug.
    unreachable!("decoded value {value:?} has the wrong type for this accessor")
}

/// Returns the node referenced by this field.
pub(crate) fn node<'t>(tree: &'t Tree, value: &Value) -> NodeRef<'t> {
    match value {
        Value::Node(index) => NodeRef {
            tree,
            index: *index,
        },
        _ => unexpected_field_type(value),
    }
}

/// Returns the tag and fields of an inline enum value.
pub(crate) fn variant(value: &Value) -> (u16, &[Value]) {
    match value {
        Value::Variant(tag, fields) => (*tag, fields),
        _ => unexpected_field_type(value),
    }
}

fn list(value: &Value) -> &[Value] {
    match value {
        Value::List(items) => items,
        _ => unexpected_field_type(value),
    }
}

impl Answer<'_> for bool {
    fn answer(_: &Tree, value: &Value) -> bool {
        match value {
            Value::Bool(b) => *b,
            _ => unexpected_field_type(value),
        }
    }
}

impl Answer<'_> for usize {
    fn answer(_: &Tree, value: &Value) -> usize {
        match value {
            Value::U32(n) => *n as usize,
            _ => unexpected_field_type(value),
        }
    }
}

impl Answer<'_> for i32 {
    fn answer(_: &Tree, value: &Value) -> i32 {
        match value {
            Value::I32(n) => *n,
            _ => unexpected_field_type(value),
        }
    }
}

impl<'t> Answer<'t> for &'t str {
    fn answer(_: &'t Tree, value: &'t Value) -> &'t str {
        match value {
            Value::Text(text) => text,
            _ => unexpected_field_type(value),
        }
    }
}

impl<'t, T: Answer<'t>> Answer<'t> for Option<T> {
    fn answer(tree: &'t Tree, value: &'t Value) -> Option<T> {
        match value {
            Value::Absent => None,
            value => Some(T::answer(tree, value)),
        }
    }
}

impl<'t, T: Answer<'t>> Answer<'t> for Vec<T> {
    fn answer(tree: &'t Tree, value: &'t Value) -> Vec<T> {
        list(value).iter().map(|v| T::answer(tree, v)).collect()
    }
}

/// Defines the handle for a node with type tag `$ty`, with any documentation of its own.
macro_rules! node_type {
    ($(#[$doc:meta])* $name:ident, $ty:literal) => {
        $(#[$doc])*
        #[doc = concat!("A borrowed `", stringify!($name), "` node in the decoded syntax tree.")]
        ///
        /// Copying this handle gives you another reference to the same node.
        /// Two nodes with identical contents can still compare unequal.
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name<'t>(crate::tree::NodeRef<'t>);

        impl ::std::fmt::Debug for $name<'_> {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Debug::fmt(&self.0, f)
            }
        }

        impl<'t> crate::tree::Answer<'t> for $name<'t> {
            fn answer(tree: &'t crate::tree::Tree, value: &'t crate::tree::Value) -> Self {
                let node = crate::tree::node(tree, value);
                debug_assert_eq!(node.ty(), $ty);
                $name(node)
            }
        }
    };
}

/// Defines an enum that selects a variant by the node's type tag.
macro_rules! node_enum {
    ($name:ident { $($variant:ident($node:ident) = $ty:literal,)+ }) => {
        #[doc = concat!("The possible forms of `", stringify!($name), "` in this version of F#.")]
        ///
        /// Match on the variant to access the underlying node.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name<'t> {
            $($variant($node<'t>),)+
        }

        impl<'t> $name<'t> {
            fn from_node(node: crate::tree::NodeRef<'t>) -> Self {
                match node.ty() {
                    $($ty => $name::$variant($node(node)),)+
                    _ => unreachable!(
                        "unexpected node {node:?} in {}",
                        stringify!($name)
                    ),
                }
            }
        }

        impl<'t> crate::tree::Answer<'t> for $name<'t> {
            fn answer(tree: &'t crate::tree::Tree, value: &'t crate::tree::Value) -> Self {
                $name::from_node(crate::tree::node(tree, value))
            }
        }
    };
}

/// Defines the reader and root accessor for one schema.
macro_rules! file {
    ($facade:expr) => {
        /// The decoded syntax tree of an F# implementation or signature file.
        #[derive(Debug)]
        pub struct File(crate::tree::Tree);

        impl File {
            /// The schema ID this reader expects in the first eight bytes.
            pub const SCHEMA: u64 = $facade.schema;

            /// Decodes one complete syntax tree from the host.
            ///
            /// The file owns the decoded data. You can discard `bytes` after
            /// this call and use [`File::root`] to inspect the tree.
            ///
            /// # Errors
            ///
            /// Returns a [`ReadError`](crate::ReadError) if the file is malformed
            /// or uses a different [schema](Self::SCHEMA).
            pub fn read(bytes: &[u8]) -> Result<File, crate::ReadError> {
                crate::read::read(&$facade, bytes).map(File)
            }

            /// Returns [`ParsedInput::ImplFile`] for an implementation file or
            /// [`ParsedInput::SigFile`] for a signature file.
            pub fn root(&self) -> ParsedInput<'_> {
                ParsedInput::from_node(self.0.root())
            }
        }
    };
}

pub(crate) use {file, node_enum, node_type};
