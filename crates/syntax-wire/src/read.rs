//! Decode a syntax tree using the schema for the requested F# version.

use std::fmt;

use crate::schema::{Elem, Facade, Field, Shape, Types};
use crate::tree::{Node, Tree, Value};

/// Where decoding stopped and why.
///
/// For example, if an array rank is too large to fit in its field, the
/// message identifies `ArrayType.rank`, the node index and the byte offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// Zero-based node index and type name. The name is absent if the reader
    /// couldn't decode the node tag. The whole pair is absent for errors
    /// outside a node, such as an invalid file header.
    pub node: Option<(usize, Option<&'static str>)>,
    /// Name of the accessor for the field being decoded, if any.
    pub field: Option<&'static str>,
    /// Number of bytes consumed before the reader detected the error.
    pub offset: usize,
    /// The problem with the encoded file.
    pub why: Malformed,
}

/// Why the reader rejected the encoded syntax tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Malformed {
    /// The file and the reader use different schemas.
    Schema {
        /// The schema ID in the file header.
        found: u64,
        /// The schema ID this reader expects.
        reads: u64,
    },
    /// The input ended inside a value or was too short for a declared length.
    Truncated,
    /// Extra bytes follow the last node.
    Trailing,
    /// An integer needs more than 64 bits or uses more bytes than necessary.
    Number,
    /// An integer fits in 64 bits but falls outside its field's range.
    OutOfRange,
    /// This tag is invalid here. For example, a boolean must have tag 0 or 1.
    UnknownTag(u64),
    /// A string contains invalid UTF-8.
    NotUtf8,
    /// A node reference points to itself (distance zero) or before the first
    /// node. The number is the distance back from the current node.
    NoSuchNode(u64),
    /// The root or a referenced node has a type the schema doesn't allow
    /// here. The string names the type the reader found.
    WrongNode(&'static str),
    /// The file contains no nodes.
    NoRoot,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.why {
            Malformed::Schema { found, reads } => {
                return write!(
                    f,
                    "the file uses schema {found:#018x}, but this reader expects {reads:#018x}"
                );
            }
            Malformed::Truncated => write!(f, "unexpected end of input")?,
            Malformed::Trailing => write!(f, "unexpected data after the last node")?,
            Malformed::Number => write!(f, "invalid integer encoding")?,
            Malformed::OutOfRange => write!(f, "integer out of range")?,
            Malformed::UnknownTag(tag) => write!(f, "unknown tag {tag}")?,
            Malformed::NotUtf8 => write!(f, "invalid UTF-8 in string")?,
            Malformed::NoSuchNode(0) => write!(f, "node refers to itself")?,
            Malformed::NoSuchNode(distance) => write!(
                f,
                "reference points before the first node (distance {distance})"
            )?,
            Malformed::WrongNode(name) => write!(f, "unexpected node type {name}")?,
            Malformed::NoRoot => write!(f, "the syntax tree has no root node")?,
        }
        write!(f, " at byte {}", self.offset)?;
        if let Some((index, ty)) = self.node {
            write!(f, " (node {index}")?;
            if let Some(ty) = ty {
                write!(f, ", {ty}")?;
            }
            if let Some(field) = self.field {
                write!(f, ".{field}")?;
            }
            write!(f, ")")?;
        }
        Ok(())
    }
}

impl std::error::Error for ReadError {}

type Read<T> = Result<T, Malformed>;

struct Reader<'a> {
    bytes: &'a [u8],
    /// Offset of the next unread byte.
    at: usize,
    facade: &'static Facade,
    nodes: Vec<Node>,
    /// Current node and field for [`ReadError`].
    node: Option<(usize, Option<&'static str>)>,
    field: Option<&'static str>,
}

/// Decodes `bytes` using the selected schema.
pub(crate) fn read(facade: &'static Facade, bytes: &[u8]) -> Result<Tree, ReadError> {
    let mut reader = Reader {
        bytes,
        at: 0,
        facade,
        nodes: Vec::new(),
        node: None,
        field: None,
    };
    match reader.read_file() {
        Ok(()) => Ok(Tree {
            facade,
            nodes: reader.nodes,
        }),
        Err(why) => Err(ReadError {
            node: reader.node,
            field: reader.field,
            offset: reader.at,
            why,
        }),
    }
}

// These methods decode the primitive values in `docs/syntax-wire.md`.
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Read<&'a [u8]> {
        let taken = self.bytes[self.at..].get(..n).ok_or(Malformed::Truncated)?;
        self.at += n;
        Ok(taken)
    }

    /// Reads an unsigned integer in its shortest LEB128 encoding.
    fn unsigned_integer(&mut self) -> Read<u64> {
        // Each byte contributes seven bits, least significant group first.
        // The high bit indicates that another byte follows.
        let mut n: u64 = 0;
        let mut shift = 0;
        loop {
            let byte = self.take(1)?[0];
            let bits = u64::from(byte & 0x7f);
            let last = byte & 0x80 == 0;
            let fits = shift < 64 && (bits << shift) >> shift == bits;
            if !fits || (last && byte == 0 && shift > 0) {
                return Err(Malformed::Number);
            }
            n |= bits << shift;
            if last {
                return Ok(n);
            }
            shift += 7;
        }
    }

    fn signed_integer(&mut self) -> Read<i64> {
        let n = self.unsigned_integer()?;
        Ok((n >> 1) as i64 ^ -((n & 1) as i64))
    }

    /// Reads the byte count for a string or the element count for a list.
    fn length(&mut self) -> Read<usize> {
        // Every element takes at least one byte. Reject impossible lengths
        // before the caller tries to read any elements.
        let n = usize::try_from(self.unsigned_integer()?).map_err(|_| Malformed::Truncated)?;
        if n > self.bytes.len() - self.at {
            return Err(Malformed::Truncated);
        }
        Ok(n)
    }

    /// Reads a tag in `0..tags`.
    fn tag(&mut self, tags: usize) -> Read<u16> {
        let tag = self.unsigned_integer()?;
        match u16::try_from(tag) {
            Ok(small) if usize::from(small) < tags => Ok(small),
            _ => Err(Malformed::UnknownTag(tag)),
        }
    }

    fn string(&mut self) -> Read<&'a str> {
        let n = self.length()?;
        std::str::from_utf8(self.take(n)?).map_err(|_| Malformed::NotUtf8)
    }
}

impl Reader<'_> {
    fn read_file(&mut self) -> Read<()> {
        let found = u64::from_le_bytes(self.take(8)?.try_into().expect("eight bytes"));
        let reads = self.facade.schema;
        if found != reads {
            return Err(Malformed::Schema { found, reads });
        }
        // Each reference points to an earlier node, so we can check it
        // immediately without recursing down the tree. Grow the table as we
        // go instead of allocating space for an untrusted node count.
        let nodes = self.length()?;
        for index in 0..nodes {
            self.node = Some((index, None));
            self.field = None;
            let ty = self.tag(self.facade.nodes.len())?;
            let node_type = &self.facade.nodes[usize::from(ty)];
            self.node = Some((index, Some(node_type.name)));
            let fields = self.read_fields(node_type.fields)?;
            self.nodes.push(Node { ty, fields });
        }
        self.node = None;
        self.field = None;
        let root = self.nodes.last().ok_or(Malformed::NoRoot)?.ty;
        self.check_type(root, self.facade.root)?;
        if self.at < self.bytes.len() {
            return Err(Malformed::Trailing);
        }
        Ok(())
    }

    fn read_fields(&mut self, fields: &'static [Field]) -> Read<Box<[Value]>> {
        // For a field inside an enum variant, report the accessor the
        // caller used to get the enum, such as TupleType.segments.
        let outer = self.field;
        let mut values = Vec::with_capacity(fields.len());
        for field in fields {
            self.field = outer.or(Some(field.name));
            values.push(self.read_field(&field.shape)?);
        }
        self.field = outer;
        Ok(values.into())
    }

    fn read_field(&mut self, shape: &'static Shape) -> Read<Value> {
        match shape {
            Shape::One(elem) => self.read_element(elem),
            Shape::Option(elem) => match self.tag(2)? {
                0 => Ok(Value::Absent),
                _ => self.read_element(elem),
            },
            Shape::List(elem) => {
                let n = self.length()?;
                let mut items = Vec::new();
                for _ in 0..n {
                    items.push(self.read_element(elem)?);
                }
                Ok(Value::List(items.into()))
            }
        }
    }

    fn read_element(&mut self, elem: &'static Elem) -> Read<Value> {
        Ok(match elem {
            Elem::Bool => Value::Bool(self.tag(2)? == 1),
            Elem::U32 => Value::U32(
                self.unsigned_integer()?
                    .try_into()
                    .map_err(|_| Malformed::OutOfRange)?,
            ),
            Elem::I32 => Value::I32(
                self.signed_integer()?
                    .try_into()
                    .map_err(|_| Malformed::OutOfRange)?,
            ),
            Elem::Text => Value::Text(self.string()?.into()),
            Elem::Node(types) => {
                let back = self.unsigned_integer()?;
                let here = self.nodes.len();
                let index = usize::try_from(back)
                    .ok()
                    .filter(|back| *back > 0)
                    .and_then(|back| here.checked_sub(back))
                    .ok_or(Malformed::NoSuchNode(back))?;
                self.check_type(self.nodes[index].ty, types)?;
                Value::Node(index)
            }
            Elem::Value(variants) => {
                let tag = self.tag(variants.len())?;
                let fields = self.read_fields(variants[usize::from(tag)].fields)?;
                Value::Variant(tag, fields)
            }
        })
    }

    fn check_type(&self, ty: u16, types: Types) -> Read<()> {
        match types.binary_search(&ty) {
            Ok(_) => Ok(()),
            Err(_) => {
                let name = self.facade.nodes[usize::from(ty)].name;
                Err(Malformed::WrongNode(name))
            }
        }
    }
}
