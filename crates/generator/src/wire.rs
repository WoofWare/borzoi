//! The messages as bytes: `docs/generator-protocol.md`.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;

use crate::{Input, Language, MAX_VALUE_DEPTH, Output, Request, SCHEMA, Table, Value};

/// Why bytes are no message, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// How many bytes had been read.
    pub offset: usize,
    /// What was wrong.
    pub why: Malformed,
}

/// How bytes fail to be a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Malformed {
    /// The message is written to another schema, this one.
    Schema(u64),
    /// The bytes end inside a value, or before the end a length claims.
    Truncated,
    /// Bytes follow the message.
    Trailing,
    /// A number is longer than its shortest spelling, or than 64 bits.
    Number,
    /// A string is not UTF-8.
    NotUtf8,
    /// A `need` of no requests.
    NoRequests,
    /// This key of a table is not after the one before it.
    Key(String),
    /// A value is inside more than [`MAX_VALUE_DEPTH`] lists and tables.
    TooDeep,
    /// Two answers are of this request.
    AnsweredTwice(Request),
    /// Nothing that this crate knows of has the name.
    Unknown {
        /// What it would be, by the grammar's name: `Request`, `Result`, `Value` or
        /// `Language`.
        ty: &'static str,
        /// The name.
        name: String,
    },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.why {
            Malformed::Schema(found) => write!(
                f,
                "the message is written to schema {found:#018x}, and this reader reads \
                 {SCHEMA:#018x}"
            ),
            Malformed::Unknown { ty, name } => {
                let what = match *ty {
                    "Request" => "kind of request",
                    "Result" => "kind of result",
                    "Value" => "kind of value",
                    _ => "version of F#",
                };
                write!(f, "no {what} is known by the name {name:?}")
            }
            Malformed::AnsweredTwice(request) => write!(f, "two answers to {request:?}"),
            why => write!(f, "no message: {why:?} at byte {}", self.offset),
        }
    }
}

impl std::error::Error for ReadError {}

fn uint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn length(n: usize, out: &mut Vec<u8>) {
    uint(n as u64, out);
}

/// Twice `n`, or one less than twice its distance from 0 if it is less than that.
fn int(n: i64, out: &mut Vec<u8>) {
    uint(((n << 1) ^ (n >> 63)) as u64, out);
}

fn bytes(bytes: &[u8], out: &mut Vec<u8>) {
    length(bytes.len(), out);
    out.extend(bytes);
}

fn string(text: &str, out: &mut Vec<u8>) {
    bytes(text.as_bytes(), out);
}

fn table(table: &Table, out: &mut Vec<u8>) {
    length(table.len(), out);
    for (key, value) in table {
        string(key, out);
        value.write(out);
    }
}

impl Value {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Value::Text(text) => {
                string("text", out);
                string(text, out);
            }
            Value::Integer(n) => {
                string("integer", out);
                int(*n, out);
            }
            Value::Boolean(value) => string(if *value { "true" } else { "false" }, out),
            Value::List(items) => {
                string("list", out);
                length(items.len(), out);
                items.iter().for_each(|item| item.write(out));
            }
            Value::Table(entries) => {
                string("table", out);
                table(entries, out);
            }
        }
    }

    /// Whether this is inside no more lists and tables than a message has room for, where it
    /// is inside `depth`.
    fn fits(&self, depth: usize) -> bool {
        let inside = |value: &Value| value.fits(depth + 1);
        depth <= MAX_VALUE_DEPTH
            && match self {
                Value::Text(_) | Value::Integer(_) | Value::Boolean(_) => true,
                Value::List(items) => items.iter().all(inside),
                Value::Table(table) => table.values().all(inside),
            }
    }
}

/// Whether no value of `table`, a generator's parameters, is inside more than
/// [`MAX_VALUE_DEPTH`] lists and tables.
pub fn fits(table: &Table) -> bool {
    table.values().all(|value| value.fits(0))
}

impl Request {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Request::SyntaxTree { input, language } => {
                string("syntax-tree", out);
                string(input, out);
                string(language.name(), out);
            }
        }
    }
}

impl Input {
    /// The input as the bytes a generator is given.
    ///
    /// # Panics
    ///
    /// If its parameters do not [fit](fits).
    pub fn write(&self) -> Vec<u8> {
        let mut out = SCHEMA.to_le_bytes().to_vec();
        assert!(fits(&self.parameters), "parameters are too deep");
        table(&self.parameters, &mut out);
        length(self.answers.len(), &mut out);
        for (request, answer) in &self.answers {
            request.write(&mut out);
            bytes(answer, &mut out);
        }
        out
    }

    /// The input that `bytes` are.
    ///
    /// # Errors
    ///
    /// If they are none.
    pub fn read(bytes: &[u8]) -> Result<Input, ReadError> {
        read(bytes, |reader| {
            let parameters = reader.table(0)?;
            let mut answers = BTreeMap::new();
            for _ in 0..reader.length()? {
                let request = reader.request()?;
                match answers.entry(request) {
                    Entry::Vacant(entry) => entry.insert(reader.bytes()?.to_vec()),
                    Entry::Occupied(entry) => {
                        return Err(Malformed::AnsweredTwice(entry.key().clone()));
                    }
                };
            }
            Ok(Input {
                parameters,
                answers,
            })
        })
    }
}

impl Output {
    /// The output as the bytes a generator gives.
    pub fn write(&self) -> Vec<u8> {
        let mut out = SCHEMA.to_le_bytes().to_vec();
        match self {
            Output::Need(first, rest) => {
                string("need", &mut out);
                length(1 + rest.len(), &mut out);
                first.write(&mut out);
                rest.iter().for_each(|request| request.write(&mut out));
            }
            Output::Done(file) => {
                string("done", &mut out);
                bytes(file, &mut out);
            }
            Output::Refuse(why) => {
                string("refuse", &mut out);
                string(why, &mut out);
            }
        }
        out
    }

    /// The output that `bytes` are.
    ///
    /// # Errors
    ///
    /// If they are none.
    pub fn read(bytes: &[u8]) -> Result<Output, ReadError> {
        read(bytes, |reader| {
            Ok(match reader.string()? {
                "need" => {
                    let rest = reader
                        .length()?
                        .checked_sub(1)
                        .ok_or(Malformed::NoRequests)?;
                    let first = reader.request()?;
                    let rest = (0..rest).map(|_| reader.request()).collect::<Read<_>>()?;
                    Output::Need(first, rest)
                }
                "done" => Output::Done(reader.bytes()?.to_vec()),
                "refuse" => Output::Refuse(reader.string()?.to_owned()),
                name => return Err(unknown("Result", name)),
            })
        })
    }
}

fn unknown(ty: &'static str, name: &str) -> Malformed {
    Malformed::Unknown {
        ty,
        name: name.to_owned(),
    }
}

type Read<T> = Result<T, Malformed>;

struct Reader<'a> {
    bytes: &'a [u8],
    /// How many of `bytes` have been read.
    at: usize,
}

/// The message `bytes` are, whose parts after the schema `message` reads.
fn read<'a, T>(
    bytes: &'a [u8],
    message: impl FnOnce(&mut Reader<'a>) -> Read<T>,
) -> Result<T, ReadError> {
    let mut reader = Reader { bytes, at: 0 };
    let read = reader.schema().and_then(|()| message(&mut reader));
    let read = read.and_then(|value| {
        let ended = reader.at == bytes.len();
        ended.then_some(value).ok_or(Malformed::Trailing)
    });
    read.map_err(|why| ReadError {
        offset: reader.at,
        why,
    })
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Read<&'a [u8]> {
        let taken = self.bytes[self.at..].get(..n).ok_or(Malformed::Truncated)?;
        self.at += n;
        Ok(taken)
    }

    fn schema(&mut self) -> Read<()> {
        let found = u64::from_le_bytes(self.take(8)?.try_into().expect("eight bytes"));
        if found == SCHEMA {
            Ok(())
        } else {
            Err(Malformed::Schema(found))
        }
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

    /// The length of a string or a list. Each byte or element takes a byte or
    /// more, so one longer than what is left is refused before any is read.
    fn length(&mut self) -> Read<usize> {
        let n = usize::try_from(self.uint()?).map_err(|_| Malformed::Truncated)?;
        if n > self.bytes.len() - self.at {
            return Err(Malformed::Truncated);
        }
        Ok(n)
    }

    fn bytes(&mut self) -> Read<&'a [u8]> {
        let n = self.length()?;
        self.take(n)
    }

    fn string(&mut self) -> Read<&'a str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Malformed::NotUtf8)
    }

    fn int(&mut self) -> Read<i64> {
        let n = self.uint()?;
        Ok((n >> 1) as i64 ^ -((n & 1) as i64))
    }

    /// The entries of a table, whose values are inside `depth` lists and tables.
    fn table(&mut self, depth: usize) -> Read<Table> {
        let mut table = Table::new();
        for _ in 0..self.length()? {
            let key = self.string()?;
            if table
                .last_key_value()
                .is_some_and(|(last, _)| **last >= *key)
            {
                return Err(Malformed::Key(key.to_owned()));
            }
            table.insert(key.to_owned(), self.value(depth)?);
        }
        Ok(table)
    }

    fn value(&mut self, depth: usize) -> Read<Value> {
        if depth > MAX_VALUE_DEPTH {
            return Err(Malformed::TooDeep);
        }
        Ok(match self.string()? {
            "text" => Value::Text(self.string()?.to_owned()),
            "integer" => Value::Integer(self.int()?),
            "true" => Value::Boolean(true),
            "false" => Value::Boolean(false),
            "list" => {
                let items = self.length()?;
                let items = (0..items).map(|_| self.value(depth + 1));
                Value::List(items.collect::<Read<_>>()?)
            }
            "table" => Value::Table(self.table(depth + 1)?),
            name => return Err(unknown("Value", name)),
        })
    }

    fn request(&mut self) -> Read<Request> {
        match self.string()? {
            "syntax-tree" => Ok(Request::SyntaxTree {
                input: self.string()?.to_owned(),
                language: self.language()?,
            }),
            name => Err(unknown("Request", name)),
        }
    }

    fn language(&mut self) -> Read<Language> {
        let name = self.string()?;
        let named = Language::ALL.into_iter().find(|l| l.name() == name);
        named.ok_or_else(|| unknown("Language", name))
    }
}
