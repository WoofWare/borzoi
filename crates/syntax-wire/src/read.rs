//! Reading a wire of any facade, by its schema.
//!
//! A wire is a list of nodes in which each refers only to nodes before it, so
//! one pass over the list reads it, however deep the tree. The recursion here is
//! over the shape of one field, which the schema bounds.

use std::fmt;

use crate::Language;
use crate::schema::{Elem, Facade, Field, Shape, Types};
use crate::tree::{Node, Tree, Value};

/// Why bytes are no wire of a facade, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// The node being read, by its place in the wire's list, and the name of its
    /// type if that was read. None if it is not in a node that the bytes fail.
    pub node: Option<(usize, Option<&'static str>)>,
    /// The accessor being read.
    pub field: Option<&'static str>,
    /// How many bytes had been read.
    pub offset: usize,
    /// What was wrong.
    pub why: Malformed,
}

/// How bytes fail to be a wire of a facade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Malformed {
    /// The wire is written to another schema, `found`.
    Schema {
        /// The wire's.
        found: u64,
        /// The reader's.
        reads: u64,
    },
    /// The file's language version is none the facade serves.
    Language(u64),
    /// The bytes end inside a value, or before the end a length claims.
    Truncated,
    /// Bytes follow the file.
    Trailing,
    /// A number is longer than its shortest spelling, or than 64 bits.
    Number,
    /// A number is outside its type's range.
    OutOfRange,
    /// Nothing of the type has this tag.
    UnknownTag(u64),
    /// A string is not UTF-8.
    NotUtf8,
    /// A reference to this many nodes back, where there are not so many, or to
    /// the node itself.
    NoSuchNode(u64),
    /// A reference to a node of a type that does not stand there: this one.
    WrongNode(&'static str),
    /// A file of no nodes.
    NoRoot,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Malformed::Schema { found, reads } = self.why {
            return write!(
                f,
                "the wire is written to schema {found:#018x}, and this reader reads {reads:#018x}"
            );
        }
        write!(f, "no syntax tree: {:?} at byte {}", self.why, self.offset)?;
        if let Some((index, ty)) = self.node {
            write!(f, ", in node {index}")?;
            if let Some(ty) = ty {
                write!(f, ", a {ty}")?;
            }
        }
        if let Some(field) = self.field {
            write!(f, ", its `{field}`")?;
        }
        Ok(())
    }
}

impl std::error::Error for ReadError {}

type Read<T> = Result<T, Malformed>;

struct Reader<'a> {
    bytes: &'a [u8],
    /// How many of `bytes` have been read.
    at: usize,
    facade: &'static Facade,
    nodes: Vec<Node>,
    /// What is being read, for an error.
    node: Option<(usize, Option<&'static str>)>,
    field: Option<&'static str>,
}

/// The tree of `facade` that `bytes` hold.
pub(crate) fn read(facade: &'static Facade, bytes: &[u8]) -> Result<Tree, ReadError> {
    let mut reader = Reader {
        bytes,
        at: 0,
        facade,
        nodes: Vec::new(),
        node: None,
        field: None,
    };
    match reader.file() {
        Ok(language) => Ok(Tree {
            facade,
            language,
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

/// How a value is written: the table in `docs/syntax-wire.md`.
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Read<&'a [u8]> {
        let taken = self.bytes[self.at..].get(..n).ok_or(Malformed::Truncated)?;
        self.at += n;
        Ok(taken)
    }

    /// Seven bits a byte, the lowest first, the top bit set on every byte but the
    /// last, and the last not zero unless it is the first.
    fn uint(&mut self) -> Read<u64> {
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

    fn sint(&mut self) -> Read<i64> {
        let n = self.uint()?;
        Ok((n >> 1) as i64 ^ -((n & 1) as i64))
    }

    /// The length of a string or a list. Each byte or element takes a byte or
    /// more, so one longer than what is left is refused before any is read.
    fn length(&mut self) -> Read<usize> {
        let n = usize::try_from(self.uint()?).map_err(|_| Malformed::Truncated)?;
        if n > self.bytes.len() - self.at {
            return Err(Malformed::Truncated);
        }
        Ok(n)
    }

    /// A tag below `tags`.
    fn tag(&mut self, tags: usize) -> Read<u16> {
        let tag = self.uint()?;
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
    fn file(&mut self) -> Read<Language> {
        let found = u64::from_le_bytes(self.take(8)?.try_into().expect("eight bytes"));
        let reads = self.facade.schema;
        if found != reads {
            return Err(Malformed::Schema { found, reads });
        }
        let tag = self.uint()?;
        let served = self.facade.languages.iter().find(|l| **l as u64 == tag);
        let language = *served.ok_or(Malformed::Language(tag))?;
        // Nothing is set aside for the length: the list grows as nodes are read.
        let nodes = self.length()?;
        for index in 0..nodes {
            self.node = Some((index, None));
            self.field = None;
            let ty = self.tag(self.facade.nodes.len())?;
            let node_type = &self.facade.nodes[usize::from(ty)];
            self.node = Some((index, Some(node_type.name)));
            let fields = self.fields(node_type.fields)?;
            self.nodes.push(Node { ty, fields });
        }
        self.node = None;
        self.field = None;
        let root = self.nodes.last().ok_or(Malformed::NoRoot)?.ty;
        self.check_type(root, self.facade.root)?;
        if self.at < self.bytes.len() {
            return Err(Malformed::Trailing);
        }
        Ok(language)
    }

    fn fields(&mut self, fields: &'static [Field]) -> Read<Box<[Value]>> {
        // A value enum's fields are inside an accessor's, which is the one named.
        let outer = self.field;
        let mut values = Vec::with_capacity(fields.len());
        for field in fields {
            self.field = outer.or(Some(field.name));
            values.push(self.shape(&field.shape)?);
        }
        self.field = outer;
        Ok(values.into())
    }

    fn shape(&mut self, shape: &'static Shape) -> Read<Value> {
        match shape {
            Shape::One(elem) => self.elem(elem),
            Shape::Option(elem) => match self.tag(2)? {
                0 => Ok(Value::Absent),
                _ => self.elem(elem),
            },
            Shape::List(elem) => {
                let n = self.length()?;
                let mut items = Vec::new();
                for _ in 0..n {
                    items.push(self.elem(elem)?);
                }
                Ok(Value::List(items.into()))
            }
        }
    }

    fn elem(&mut self, elem: &'static Elem) -> Read<Value> {
        Ok(match elem {
            Elem::Bool => Value::Bool(self.tag(2)? == 1),
            Elem::U32 => Value::U32(self.uint()?.try_into().map_err(|_| Malformed::OutOfRange)?),
            Elem::I32 => Value::I32(self.sint()?.try_into().map_err(|_| Malformed::OutOfRange)?),
            Elem::Text => Value::Text(self.string()?.into()),
            Elem::Node(types) => {
                let back = self.uint()?;
                let here = self.nodes.len();
                let index = usize::try_from(back)
                    .ok()
                    .filter(|back| *back > 0)
                    .and_then(|back| here.checked_sub(back))
                    .ok_or(Malformed::NoSuchNode(back))?;
                self.check_type(self.nodes[index].ty, types)?;
                Value::Node(index.try_into().map_err(|_| Malformed::OutOfRange)?)
            }
            Elem::Value(variants) => {
                let tag = self.tag(variants.len())?;
                let fields = self.fields(variants[usize::from(tag)].fields)?;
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
