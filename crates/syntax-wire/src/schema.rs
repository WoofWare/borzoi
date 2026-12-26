//! What a facade's wire may hold, as data: one table for each, generated from
//! its lock, which the one reader checks bytes against.

use crate::Language;

/// A facade's schema.
pub(crate) struct Facade {
    /// The digest a wire of this schema starts with.
    pub(crate) schema: u64,
    /// The versions of F# whose files the facade reads.
    pub(crate) languages: &'static [Language],
    /// The node types, each at its tag.
    pub(crate) nodes: &'static [NodeType],
    /// The types a file's root may be of.
    pub(crate) root: Types,
}

/// Node types by their tags, ascending.
pub(crate) type Types = &'static [u16];

pub(crate) struct NodeType {
    pub(crate) name: &'static str,
    /// Its accessors, in the order of the wire.
    pub(crate) fields: &'static [Field],
}

pub(crate) struct Field {
    pub(crate) name: &'static str,
    pub(crate) shape: Shape,
}

pub(crate) enum Shape {
    One(Elem),
    Option(Elem),
    List(Elem),
}

pub(crate) enum Elem {
    Bool,
    U32,
    I32,
    Text,
    /// A node of one of these types.
    Node(Types),
    /// A value enum of these variants, each at its tag.
    Value(&'static [Variant]),
}

pub(crate) struct Variant {
    /// What it carries.
    pub(crate) fields: &'static [Field],
}
