//! Encode and decode the messages defined in `docs/generator-protocol.md`.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;

use crate::{Input, Language, MAX_VALUE_DEPTH, Output, Request, Table, VERSION, Value};

/// An error decoding an [`Input`] or [`Output`] message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// Number of bytes the reader consumed before reporting the error.
    pub offset: usize,
    /// Why the reader rejected the message.
    pub why: Malformed,
}

/// A problem with the format of a generator message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Malformed {
    /// The message is of this version of the protocol instead of [`VERSION`].
    Version(u64),
    /// The message ends before the reader can finish a value or read
    /// the declared number of bytes or elements.
    Truncated,
    /// There are extra bytes after the message.
    Trailing,
    /// An integer exceeds 64 bits or uses more bytes than necessary.
    Number,
    /// A string contains invalid UTF-8.
    NotUtf8,
    /// The generator asked for more input but sent an empty request list.
    NoRequests,
    /// This key in a table doesn't come after the previous one. The keys must be in order,
    /// without duplicates.
    Key(String),
    /// A value is inside more than [`MAX_VALUE_DEPTH`] lists and tables.
    TooDeep,
    /// The host supplied more than one answer to the same request.
    AnsweredTwice(Request),
    /// The reader doesn't recognise a request, result or F# version.
    Unknown {
        /// The protocol type (`Request`, `Result`, `Value` or `Language`).
        ty: &'static str,
        /// The unrecognised name as it appeared in the message.
        name: String,
    },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.why {
            Malformed::Version(found) => write!(
                f,
                "the message uses version {found} of the protocol, but this reader expects \
                 version {VERSION}"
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
            Malformed::AnsweredTwice(request) => write!(f, "duplicate answer to {request:?}"),
            Malformed::Truncated => write!(f, "incomplete message at byte {}", self.offset),
            Malformed::Trailing => write!(
                f,
                "unexpected data after the message at byte {}",
                self.offset
            ),
            Malformed::Number => write!(
                f,
                "invalid unsigned integer encoding at byte {}",
                self.offset
            ),
            Malformed::NotUtf8 => {
                write!(f, "invalid UTF-8 in the string before byte {}", self.offset)
            }
            Malformed::NoRequests => write!(f, "empty request list at byte {}", self.offset),
            Malformed::Key(key) => write!(
                f,
                "the key {key:?} before byte {} is a duplicate or out of order",
                self.offset
            ),
            Malformed::TooDeep => write!(
                f,
                "the value at byte {} is inside more than {MAX_VALUE_DEPTH} lists and tables",
                self.offset
            ),
        }
    }
}

impl std::error::Error for ReadError {}

fn write_uint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn write_length(n: usize, out: &mut Vec<u8>) {
    write_uint(n as u64, out);
}

/// Writes `2 * n` if `n` isn't negative, and otherwise `-2 * n - 1`.
fn write_int(n: i64, out: &mut Vec<u8>) {
    write_uint(((n << 1) ^ (n >> 63)) as u64, out);
}

fn write_bytes(bytes: &[u8], out: &mut Vec<u8>) {
    write_length(bytes.len(), out);
    out.extend(bytes);
}

fn write_string(text: &str, out: &mut Vec<u8>) {
    write_bytes(text.as_bytes(), out);
}

fn write_table(table: &Table, out: &mut Vec<u8>) {
    write_length(table.len(), out);
    for (key, value) in table {
        write_string(key, out);
        value.write(out);
    }
}

impl Value {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Value::Text(text) => {
                write_string("text", out);
                write_string(text, out);
            }
            Value::Integer(n) => {
                write_string("integer", out);
                write_int(*n, out);
            }
            Value::Boolean(value) => write_string(if *value { "true" } else { "false" }, out),
            Value::List(items) => {
                write_string("list", out);
                write_length(items.len(), out);
                items.iter().for_each(|item| item.write(out));
            }
            Value::Table(table) => {
                write_string("table", out);
                write_table(table, out);
            }
        }
    }

    /// Whether a message can hold this value and everything in it, if the value itself is inside
    /// `depth` lists and tables.
    fn fits(&self, depth: usize) -> bool {
        let inner = |value: &Value| value.fits(depth + 1);
        depth <= MAX_VALUE_DEPTH
            && match self {
                Value::Text(_) | Value::Integer(_) | Value::Boolean(_) => true,
                Value::List(items) => items.iter().all(inner),
                Value::Table(table) => table.values().all(inner),
            }
    }
}

impl Request {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Request::SyntaxTree { input, language } => {
                write_string("syntax-tree", out);
                write_string(input, out);
                write_string(language.name(), out);
            }
            Request::FileBytes { input } => {
                write_string("file-bytes", out);
                write_string(input, out);
            }
        }
    }
}

/// The start of every message.
fn new_message() -> Vec<u8> {
    let mut out = Vec::new();
    write_uint(VERSION.into(), &mut out);
    out
}

impl Input {
    /// Encodes the parameters and answers for a call to the generator.
    ///
    /// # Panics
    ///
    /// Panics if a parameter is inside more than [`MAX_VALUE_DEPTH`] lists and tables.
    pub fn write(&self) -> Vec<u8> {
        let mut out = new_message();
        assert!(
            self.parameters.values().all(|value| value.fits(0)),
            "a parameter is inside too many lists and tables"
        );
        write_table(&self.parameters, &mut out);
        write_length(self.answers.len(), &mut out);
        for (request, answer) in &self.answers {
            request.write(&mut out);
            write_bytes(answer, &mut out);
        }
        out
    }

    /// Decodes one complete message from the host. The answers remain raw
    /// bytes until the generator decodes them.
    ///
    /// # Errors
    ///
    /// Returns a [`ReadError`] for another version of the protocol, a malformed
    /// message, a duplicate answer or extra bytes after the message.
    pub fn read(bytes: &[u8]) -> Result<Input, ReadError> {
        read_message(bytes, |reader| {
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
    /// Encodes the generator's response for the host.
    pub fn write(&self) -> Vec<u8> {
        let mut out = new_message();
        match self {
            Output::Need(first, rest) => {
                write_string("need", &mut out);
                write_length(1 + rest.len(), &mut out);
                first.write(&mut out);
                rest.iter().for_each(|request| request.write(&mut out));
            }
            Output::Done(file) => {
                write_string("done", &mut out);
                write_bytes(file, &mut out);
            }
            Output::Refuse(why) => {
                write_string("refuse", &mut out);
                write_string(why, &mut out);
            }
        }
        out
    }

    /// Decodes one complete response from a generator. For [`Output::Done`],
    /// the caller still needs to decode the file with `borzoi-print-wire`.
    ///
    /// # Errors
    ///
    /// Returns a [`ReadError`] for another version of the protocol, a malformed
    /// response or extra bytes after the response.
    pub fn read(bytes: &[u8]) -> Result<Output, ReadError> {
        read_message(bytes, |reader| {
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
    /// Offset of the next unread byte.
    at: usize,
}

/// Checks the version, calls `read_body` and rejects any trailing bytes.
fn read_message<'a, T>(
    bytes: &'a [u8],
    read_body: impl FnOnce(&mut Reader<'a>) -> Read<T>,
) -> Result<T, ReadError> {
    let mut reader = Reader { bytes, at: 0 };
    let read = reader.version().and_then(|()| read_body(&mut reader));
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

    fn version(&mut self) -> Read<()> {
        let found = self.uint()?;
        if found == u64::from(VERSION) {
            Ok(())
        } else {
            Err(Malformed::Version(found))
        }
    }

    /// Reads an unsigned 64-bit integer in its shortest LEB128 encoding.
    fn uint(&mut self) -> Read<u64> {
        let mut n: u64 = 0;
        let mut shift = 0;
        loop {
            // Each byte carries seven bits, least significant group first.
            // The high bit tells us whether another byte follows.
            let byte = self.take(1)?[0];
            let bits = u64::from(byte & 0x7f);
            let last = byte & 0x80 == 0;
            // The final group can overflow u64 even if the shift itself fits.
            // A final zero group is redundant unless it encodes zero by itself.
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

    /// Reads a byte count or a list length.
    fn length(&mut self) -> Read<usize> {
        let n = usize::try_from(self.uint()?).map_err(|_| Malformed::Truncated)?;
        // Even the smallest list element takes one byte. Reject impossible
        // lengths before the caller allocates space for the list.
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

    /// Reads an integer that [`write_int`] wrote.
    fn int(&mut self) -> Read<i64> {
        let n = self.uint()?;
        Ok((n >> 1) as i64 ^ -((n & 1) as i64))
    }

    /// Reads a table. Its values are inside `depth` lists and tables.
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
            "file-bytes" => Ok(Request::FileBytes {
                input: self.string()?.to_owned(),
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
