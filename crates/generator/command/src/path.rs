//! File paths and output names in a Doggerel manifest.
//!
//! Doggerel accepts relative paths for inputs and generators. For outputs,
//! the manifest gives one directory name and a file name for each output.
//! These checks apply to the text in the manifest. They don't access the filesystem.

use std::fmt;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

// Limit how much memory we use when copying paths from a manifest.
const MAX_BYTES: usize = 1024;

/// Maximum length of an output file or directory name in the manifest.
const MAX_NAME_BYTES: usize = 255;

/// A problem with a path or name in the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadPath {
    /// The path or name exceeds the given byte limit.
    Long(usize),
    /// The text is empty, starts or ends with `/`, or contains `//`.
    EmptyPart,
    /// The path or name contains a character that the manifest forbids.
    Character(char),
    /// A component is `.`, or the path uses `..` anywhere except in a leading
    /// sequence of `../` components.
    Dots,
    /// The output name starts with `-` or `.`.
    Start(char),
    /// The output file name lacks the `.fs` extension.
    Extension,
}

impl fmt::Display for BadPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BadPath::Long(limit) => write!(f, "the maximum length is {limit} bytes"),
            BadPath::EmptyPart => write!(f, "each path component must be nonempty"),
            BadPath::Character(c) => write!(f, "the character {c:?} is not allowed here"),
            BadPath::Dots => write!(
                f,
                "omit `.` and use `..` only at the start, as in `../A.fs`"
            ),
            BadPath::Start(c) => write!(f, "an output name cannot start with {c:?}"),
            BadPath::Extension => write!(f, "the output file name must end in `.fs`"),
        }
    }
}

/// The path to an input file or generator module, relative to the directory
/// containing the manifest. Use `/` between components. For example, a project
/// can refer to a shared input as `../Shared/Types.fs`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourcePath(String);

impl SourcePath {
    /// Validates a relative path and preserves its spelling. The file need
    /// not exist. Even a valid path may be too long for the filesystem once
    /// the manifest's directory is included.
    ///
    /// # Errors
    ///
    /// Returns an error if the path exceeds 1024 bytes, contains a backslash
    /// or control character, or has an empty component or a `.` component.
    /// The path can start with any number of `../` components, but must
    /// name a file after them. For example, `../../A.fs` is valid, while
    /// `src/../A.fs` and `..` are invalid.
    pub fn new(text: &str) -> Result<SourcePath, BadPath> {
        if text.len() > MAX_BYTES {
            return Err(BadPath::Long(MAX_BYTES));
        }
        if let Some(c) = text.chars().find(|c| c.is_control() || *c == '\\') {
            return Err(BadPath::Character(c));
        }
        let mut saw_name = false;
        for part in text.split('/') {
            match part {
                "" => return Err(BadPath::EmptyPart),
                "." => return Err(BadPath::Dots),
                ".." if saw_name => return Err(BadPath::Dots),
                ".." => {}
                _ => saw_name = true,
            }
        }
        if !saw_name {
            return Err(BadPath::Dots);
        }
        Ok(SourcePath(text.to_owned()))
    }

    /// Returns the path exactly as supplied to [`Self::new`].
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Escapes unusual characters for diagnostics. Use [`SourcePath::as_str`]
/// to get the original text.
impl fmt::Display for SourcePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", Shown(Path::new(&self.0)))
    }
}

/// The name of the output directory or of a file in it. For example,
/// `Generated/Types.fs` consists of two names, `Generated` and `Types.fs`.
///
/// Names start with an ASCII letter, a digit or `_`. Subsequent characters
/// can also be `-` or `.`. A name can be at most 255 bytes long.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputName(String);

impl OutputName {
    /// Validates the name of a generated F# file.
    ///
    /// # Errors
    ///
    /// Returns an error if the name breaks the [`OutputName`] rules or
    /// doesn't end in `.fs`. The extension is case-insensitive.
    pub fn file(text: &str) -> Result<OutputName, BadPath> {
        let name = OutputName::directory(text)?;
        if !has_fs_extension(text) {
            return Err(BadPath::Extension);
        }
        Ok(name)
    }

    /// Validates the name of the directory that holds all generated files.
    ///
    /// # Errors
    ///
    /// Returns an error if the name breaks the [`OutputName`] rules.
    /// For example, `Generated` is valid and `src/Generated` is a path
    /// with two components, so Doggerel rejects it.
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

    /// Returns the original name, preserving case.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn has_fs_extension(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".fs")
}

impl fmt::Display for OutputName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Formats a path on one line for diagnostics, even if the path contains
/// newlines or invalid UTF-8. A literal backslash appears as `\\`, so a
/// file name containing the two characters `\n` looks different from one
/// containing a newline.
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
