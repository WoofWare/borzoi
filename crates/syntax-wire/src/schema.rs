//! Tables that tell the reader how to decode each version of the syntax tree.
//! `tools/astgen` builds them from the locks in `crates/cst/facades`.

/// Describes the syntax tree shared by one or more F# versions.
pub(crate) struct Facade {
    /// The identifier in the first eight bytes of an encoded file.
    pub(crate) schema: u64,
    /// Node types indexed by their numeric tags.
    pub(crate) nodes: &'static [NodeType],
    /// Allowed types for the root node.
    pub(crate) root: Types,
}

/// Node type tags in ascending order for binary search.
pub(crate) type Types = &'static [u16];

pub(crate) struct NodeType {
    pub(crate) name: &'static str,
    /// Fields in the order the writer encodes them.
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
    /// A reference to a node with one of these tags.
    Node(Types),
    /// An enum stored inline. Its tag indexes this list of variants.
    Value(&'static [Variant]),
}

pub(crate) struct Variant {
    /// Fields that follow the variant tag.
    pub(crate) fields: &'static [Field],
}
