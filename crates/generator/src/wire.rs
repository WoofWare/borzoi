//! The messages as bytes: `docs/generator-protocol.md`.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;

use crate::{Input, Language, Output, Request, SCHEMA};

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
    /// Two answers are of this request.
    AnsweredTwice(Request),
    /// Nothing that this crate knows of has the name.
    Unknown {
        /// What it would be, by the grammar's name: `Request`, `Result` or `Language`.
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

fn uint(mut n: usize, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn bytes(bytes: &[u8], out: &mut Vec<u8>) {
    uint(bytes.len(), out);
    out.extend(bytes);
}

fn string(text: &str, out: &mut Vec<u8>) {
    bytes(text.as_bytes(), out);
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
    pub fn write(&self) -> Vec<u8> {
        let mut out = SCHEMA.to_le_bytes().to_vec();
        bytes(&self.parameters, &mut out);
        uint(self.answers.len(), &mut out);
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
            let parameters = reader.bytes()?.to_vec();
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
                uint(1 + rest.len(), &mut out);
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
