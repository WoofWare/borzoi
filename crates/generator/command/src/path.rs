//! The paths that a manifest writes, and the names.
//!
//! A path is relative to the manifest, with `/` between its parts. What is said here of a
//! system is of Linux and macOS, which are the ones that borzoi is for.

use std::fmt;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

/// The longest path that is taken, in bytes, so that reading a manifest takes memory in
/// proportion to it. It is no claim that a system opens one as long: that depends on where
/// the manifest is too.
const MAX_BYTES: usize = 1024;

/// The longest name of a file or a directory that Linux and macOS have, in bytes.
const MAX_NAME_BYTES: usize = 255;

/// Why text is no path of its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadPath {
    /// It is longer than this many bytes.
    Long(usize),
    /// It is empty, starts or ends with `/`, or has two together.
    EmptyPart,
    /// It holds this character, which a path of its kind does not.
    Character(char),
    /// It has the part `.`, or `..` after another part, or `..` where nothing may be
    /// outside.
    Dots,
    /// It starts with this character, and is a name that starts with a letter, a digit or `_`.
    Start(char),
    /// It is an output's, and does not end in `.fs`.
    Extension,
}

impl fmt::Display for BadPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BadPath::Long(most) => write!(f, "it is longer than {most} bytes"),
            BadPath::EmptyPart => write!(f, "it is empty, or has an empty part"),
            BadPath::Character(c) => write!(f, "it holds {c:?}"),
            BadPath::Dots => write!(f, "it has a `.` or a `..` that it may not have"),
            BadPath::Start(c) => write!(f, "it starts with {c:?}"),
            BadPath::Extension => write!(f, "it does not end in `.fs`"),
        }
    }
}

/// The path of a file that is read: an input, or a generator's module. It may start with
/// `..`, any number of times.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourcePath(String);

impl SourcePath {
    /// The path that `text` is.
    ///
    /// # Errors
    ///
    /// If it is none.
    pub fn new(text: &str) -> Result<SourcePath, BadPath> {
        if text.len() > MAX_BYTES {
            return Err(BadPath::Long(MAX_BYTES));
        }
        if let Some(c) = text.chars().find(|c| c.is_control() || *c == '\\') {
            return Err(BadPath::Character(c));
        }
        let mut is_inside = false;
        for part in text.split('/') {
            match part {
                "" => return Err(BadPath::EmptyPart),
                "." => return Err(BadPath::Dots),
                ".." if is_inside => return Err(BadPath::Dots),
                ".." => {}
                _ => is_inside = true,
            }
        }
        if !is_inside {
            return Err(BadPath::Dots);
        }
        Ok(SourcePath(text.to_owned()))
    }

    /// The path's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// As an error says it: with its unusual characters escaped, so that it is said as no other path
/// is. Its text is [`as_str`](SourcePath::as_str).
impl fmt::Display for SourcePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", Shown(Path::new(&self.0)))
    }
}

/// The longest name of a package that NuGet takes.
const MAX_PACKAGE_BYTES: usize = 100;

/// The name of a NuGet package. NuGet does not tell a small letter in one from a capital.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageName(String);

impl PackageName {
    /// The name that `text` is: words of ASCII letters, digits and `_`, with a `.` or a `-`
    /// between each two.
    ///
    /// # Errors
    ///
    /// If it is none.
    pub fn new(text: &str) -> Result<PackageName, BadPath> {
        if text.len() > MAX_PACKAGE_BYTES {
            return Err(BadPath::Long(MAX_PACKAGE_BYTES));
        }
        let is_between = |c: char| matches!(c, '.' | '-');
        let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || is_between(c);
        if let Some(c) = text.chars().find(|c| !allowed(*c)) {
            return Err(BadPath::Character(c));
        }
        if text.split(is_between).any(str::is_empty) {
            return Err(BadPath::EmptyPart);
        }
        Ok(PackageName(text.to_owned()))
    }

    /// The name's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a file that is read is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    /// At this path.
    Path(SourcePath),
    /// It is the generator that this package has.
    Package(PackageName),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Path(path) => write!(f, "{path}"),
            Source::Package(name) => write!(f, "the package {name}"),
        }
    }
}

/// The name of a file that is written, in the directory of the generated files, or of that
/// directory, which is beside the manifest.
///
/// It is of ASCII letters and digits, `_`, `-` and `.`, and starts with neither of the last
/// two. So two of them are one file only if they are one text but for the case of its
/// letters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputName(String);

impl OutputName {
    /// The name of an output that `text` is, which ends in `.fs`.
    ///
    /// # Errors
    ///
    /// If it is none.
    pub fn file(text: &str) -> Result<OutputName, BadPath> {
        let name = OutputName::directory(text)?;
        if !is_fsharp(text) {
            return Err(BadPath::Extension);
        }
        Ok(name)
    }

    /// The name of a directory that `text` is.
    ///
    /// # Errors
    ///
    /// If it is none.
    pub fn directory(text: &str) -> Result<OutputName, BadPath> {
        if text.len() > MAX_NAME_BYTES {
            return Err(BadPath::Long(MAX_NAME_BYTES));
        }
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
        if let Some(c) = text.chars().find(|c| !allowed(*c)) {
            return Err(BadPath::Character(c));
        }
        match text.chars().next() {
            None => Err(BadPath::EmptyPart),
            Some(c @ ('-' | '.')) => Err(BadPath::Start(c)),
            Some(_) => Ok(OutputName(text.to_owned())),
        }
    }

    /// The name's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether a file of this name is an F# implementation file.
fn is_fsharp(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".fs")
}

impl fmt::Display for OutputName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A path as it is said, which is as no other path is, and on one line: a character that is not
/// seen, or would move or colour what is printed, is escaped as Rust escapes it. So are a
/// backslash, and a byte that is of no character.
pub struct Shown<'a>(pub &'a Path);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.as_os_str().as_bytes().utf8_chunks() {
            for c in chunk.valid().chars() {
                match c {
                    '\'' | '"' => write!(f, "{c}")?,
                    _ => write!(f, "{}", c.escape_debug())?,
                }
            }
            for byte in chunk.invalid() {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}
