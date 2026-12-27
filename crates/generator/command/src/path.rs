//! The paths that a manifest writes.
//!
//! Each is relative to the manifest, with `/` between its parts. What is said here of a
//! system is of Linux and macOS, which are the ones that borzoi is for.

use std::fmt;

/// The longest path that is taken, in bytes, so that reading a manifest takes memory in
/// proportion to it. It is no claim that a system opens one as long: that depends on where
/// the manifest is too.
const MAX_BYTES: usize = 1024;

/// Why text is no path of its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadPath {
    /// It is longer than 1024 bytes.
    Long,
    /// It is empty, starts or ends with `/`, or has two together.
    EmptyPart,
    /// It holds this character, which a path of its kind does not.
    Character(char),
    /// It has the part `.`, or `..` after another part, or `..` where nothing may be
    /// outside.
    Dots,
    /// A part starts with this character, and starts with a letter, a digit or `_` in a
    /// path of its kind.
    Start(char),
    /// It is an output's, and its name does not end in `.fs`, or that of a directory it is
    /// in does.
    Extension,
}

impl fmt::Display for BadPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BadPath::Long => write!(f, "it is longer than {MAX_BYTES} bytes"),
            BadPath::EmptyPart => write!(f, "it has an empty part"),
            BadPath::Character(c) => write!(f, "it holds {c:?}"),
            BadPath::Dots => write!(f, "it has a `.` or a `..` that it may not have"),
            BadPath::Start(c) => write!(f, "a part of it starts with {c:?}"),
            BadPath::Extension => write!(f, "`.fs` ends its last part, and no other"),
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
            return Err(BadPath::Long);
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

impl fmt::Display for SourcePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The path of a file that is written, in the directory of the generated files, or of that
/// directory. It leads nowhere outside.
///
/// Its parts are of ASCII letters and digits, `_`, `-` and `.`, and start with none of the
/// last two. So two of them are one file only if they are one text but for
/// the case of its letters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputPath(String);

impl OutputPath {
    /// The path of an output that `text` is, which ends in `.fs`.
    ///
    /// # Errors
    ///
    /// If it is none.
    pub fn file(text: &str) -> Result<OutputPath, BadPath> {
        let path = OutputPath::directory(text)?;
        let mut parts = path.0.rsplit('/');
        let name = parts.next().expect("a part");
        // A directory `a.fs` and a file `a.fs` would be one path.
        if !is_fsharp(name) || parts.any(is_fsharp) {
            return Err(BadPath::Extension);
        }
        Ok(path)
    }

    /// The path of a directory that `text` is.
    ///
    /// # Errors
    ///
    /// If it is none.
    pub fn directory(text: &str) -> Result<OutputPath, BadPath> {
        if text.len() > MAX_BYTES {
            return Err(BadPath::Long);
        }
        for part in text.split('/') {
            let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
            if let Some(c) = part.chars().find(|c| !allowed(*c)) {
                return Err(BadPath::Character(c));
            }
            match part.chars().next() {
                None => return Err(BadPath::EmptyPart),
                Some(c @ ('-' | '.')) => return Err(BadPath::Start(c)),
                Some(_) => {}
            }
        }
        Ok(OutputPath(text.to_owned()))
    }

    /// The path's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether a file of this name is an F# implementation file.
fn is_fsharp(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".fs")
}

impl fmt::Display for OutputPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
