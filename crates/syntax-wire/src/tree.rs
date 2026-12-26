//! The table of nodes a wire holds, whichever facade it is of, and the values
//! their accessors answer from.

use std::fmt;

use crate::Language;
use crate::schema::Facade;

/// What an accessor answers, as read: of the shape the schema gives it, which
/// the reader has checked.
#[derive(Debug)]
pub(crate) enum Value {
    Bool(bool),
    U32(u32),
    I32(i32),
    Text(Box<str>),
    /// The node of this index, whose type is one the schema allows here.
    Node(usize),
    /// An option of nothing. An option of something is that thing.
    Absent,
    List(Box<[Value]>),
    /// A value enum's variant, and what it carries.
    Variant(u16, Box<[Value]>),
}

/// A node: its type, by its place in the facade's list, and an answer for each
/// of its accessors.
#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) ty: u16,
    pub(crate) fields: Box<[Value]>,
}

/// A wire, read. Its last node is the root.
pub(crate) struct Tree {
    pub(crate) facade: &'static Facade,
    pub(crate) language: Language,
    pub(crate) nodes: Vec<Node>,
}

impl fmt::Debug for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a syntax tree of {} nodes at {:?}",
            self.nodes.len(),
            self.language
        )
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

/// A node of a tree.
#[derive(Clone, Copy)]
pub(crate) struct NodeRef<'t> {
    tree: &'t Tree,
    index: usize,
}

/// Two are equal when they are one node of one tree, as the facade's are.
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

/// The node's type and its place in the table: a node may be reached many ways,
/// so printing what is under it could take time exponential in the tree.
impl fmt::Debug for NodeRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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

    /// The answer of the accessor at `field`.
    pub(crate) fn get<T: Answer<'t>>(self, field: usize) -> T {
        T::answer(self.tree, &self.node().fields[field])
    }

    /// The answers of the accessor at `field`, which gives any number.
    pub(crate) fn iter<T: Answer<'t>>(self, field: usize) -> impl Iterator<Item = T> + 't {
        list(&self.node().fields[field])
            .iter()
            .map(move |value| T::answer(self.tree, value))
    }
}

/// A type an accessor answers in.
pub(crate) trait Answer<'t>: Sized {
    /// `value` as this type, which the schema says it is of.
    fn answer(tree: &'t Tree, value: &'t Value) -> Self;
}

/// The schema a facade's reader checks a wire against and the accessors that
/// read it are generated from one lock, so a value is of the type its accessor
/// answers in.
#[cold]
fn mistyped(value: &Value) -> ! {
    unreachable!("the reader took {value:?} for a field of another type")
}

/// The node `value` is.
pub(crate) fn node<'t>(tree: &'t Tree, value: &Value) -> NodeRef<'t> {
    match value {
        Value::Node(index) => NodeRef {
            tree,
            index: *index,
        },
        _ => mistyped(value),
    }
}

/// The variant `value` is, and what it carries.
pub(crate) fn variant(value: &Value) -> (u16, &[Value]) {
    match value {
        Value::Variant(tag, fields) => (*tag, fields),
        _ => mistyped(value),
    }
}

fn list(value: &Value) -> &[Value] {
    match value {
        Value::List(items) => items,
        _ => mistyped(value),
    }
}

impl Answer<'_> for bool {
    fn answer(_: &Tree, value: &Value) -> bool {
        match value {
            Value::Bool(b) => *b,
            _ => mistyped(value),
        }
    }
}

impl Answer<'_> for usize {
    fn answer(_: &Tree, value: &Value) -> usize {
        match value {
            Value::U32(n) => *n as usize,
            _ => mistyped(value),
        }
    }
}

impl Answer<'_> for i32 {
    fn answer(_: &Tree, value: &Value) -> i32 {
        match value {
            Value::I32(n) => *n,
            _ => mistyped(value),
        }
    }
}

impl<'t> Answer<'t> for &'t str {
    fn answer(_: &'t Tree, value: &'t Value) -> &'t str {
        match value {
            Value::Text(text) => text,
            _ => mistyped(value),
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

/// A facade's node type, the one at `$ty` in its list.
macro_rules! node_type {
    ($name:ident, $ty:literal) => {
        #[doc = concat!("`borzoi_cst`'s `", stringify!($name), "`, with its accessors.")]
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

/// A facade's dispatch enum, over the node types at each `$ty`.
macro_rules! node_enum {
    ($name:ident { $($variant:ident($node:ident) = $ty:literal,)+ }) => {
        #[doc = concat!("`borzoi_cst`'s `", stringify!($name), "`.")]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name<'t> {
            $($variant($node<'t>),)+
        }

        impl<'t> $name<'t> {
            fn of(node: crate::tree::NodeRef<'t>) -> Self {
                match node.ty() {
                    $($ty => $name::$variant($node(node)),)+
                    _ => unreachable!(
                        "the reader took {node:?} for a {}",
                        stringify!($name)
                    ),
                }
            }
        }

        impl<'t> crate::tree::Answer<'t> for $name<'t> {
            fn answer(tree: &'t crate::tree::Tree, value: &'t crate::tree::Value) -> Self {
                $name::of(crate::tree::node(tree, value))
            }
        }
    };
}

/// A facade's file: a wire of it, read.
macro_rules! file {
    ($facade:expr) => {
        /// A syntax tree at one of this facade's language versions.
        #[derive(Debug)]
        pub struct File(crate::tree::Tree);

        impl File {
            /// The digest of the schema this reads
            /// ([`Malformed::Schema`](crate::Malformed::Schema)).
            pub const SCHEMA: u64 = $facade.schema;

            /// The tree `bytes` hold.
            ///
            /// # Errors
            ///
            /// If `bytes` are no wire of this facade: the reason, and where.
            pub fn read(bytes: &[u8]) -> Result<File, crate::ReadError> {
                crate::read::read(&$facade, bytes).map(File)
            }

            /// The version of F# the file was read as.
            pub fn language(&self) -> crate::Language {
                self.0.language
            }

            /// The file's root.
            pub fn root(&self) -> ParsedInput<'_> {
                ParsedInput::of(self.0.root())
            }
        }
    };
}

pub(crate) use {file, node_enum, node_type};
