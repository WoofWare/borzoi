//! Document a declaration, so that editors show the documentation where the
//! declaration is used.
//!
//! ```
//! use borzoi_print::doc::{DocComment, DocError, DocText, DocXml};
//!
//! let text = DocText::new("Adds one.\nReturns List<int>.").unwrap();
//! let xml = DocXml::new("<summary>Adds one.</summary>").unwrap();
//! let docs = [DocComment::Text(text), DocComment::Xml(xml)];
//!
//! // F# would read this text as XML.
//! assert_eq!(DocText::new("<none>"), Err(DocError::ReadAsXml));
//! # assert_eq!(docs[0].lines().count(), 2);
//! ```

/// The `///` comment before a declaration.
///
/// F# decides whether a comment is plain text or XML by looking at how it
/// starts. The two types here make sure that F# reads the comment as you
/// intended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocComment {
    /// Plain text. F# escapes characters such as `<` and `&`, and puts the
    /// text inside a `<summary>` element.
    Text(DocText),
    /// XML, such as `<summary>…</summary><param name="x">…</param>`.
    Xml(DocXml),
}

impl DocComment {
    /// The lines of the comment, without the `///` at the start of each one.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        match self {
            DocComment::Text(DocText(text)) | DocComment::Xml(DocXml(text)) => text.split('\n'),
        }
    }
}

/// Plain text for a [`DocComment`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocText(String);

impl DocText {
    /// Checks that F# reads `text` as plain text. Separate lines with `\n`.
    ///
    /// # Errors
    ///
    /// Returns [`DocError::Blank`] or [`DocError::Character`] if the text can't
    /// be in a comment. Returns [`DocError::ReadAsXml`] if its first line that
    /// isn't empty starts with `<`, after any spaces. To document something
    /// with text like that, escape it and use [`DocXml`].
    pub fn new(text: &str) -> Result<DocText, DocError> {
        if is_read_as_xml(text)? {
            return Err(DocError::ReadAsXml);
        }
        Ok(DocText(text.to_owned()))
    }

    /// Returns the text exactly as supplied to [`Self::new`].
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// XML for a [`DocComment`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocXml(String);

impl DocXml {
    /// Checks that F# reads `xml` as XML. Separate lines with `\n`.
    ///
    /// This doesn't check that the XML is well formed, or that any parameters it
    /// describes exist. F# only checks those if you enable warning FS3390.
    ///
    /// # Errors
    ///
    /// Returns [`DocError::Blank`] or [`DocError::Character`] if the text can't
    /// be in a comment. Returns [`DocError::ReadAsText`] if its first line that
    /// isn't empty doesn't start with `<`, after any spaces.
    pub fn new(xml: &str) -> Result<DocXml, DocError> {
        if !is_read_as_xml(xml)? {
            return Err(DocError::ReadAsText);
        }
        Ok(DocXml(xml.to_owned()))
    }

    /// Returns the XML exactly as supplied to [`Self::new`].
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why some text can't be a [`DocText`] or a [`DocXml`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocError {
    /// There is nothing in the text except whitespace.
    Blank,
    /// The text contains a carriage return, or a character that XML 1.0 can't
    /// represent, such as a null character.
    Character(char),
    /// F# would read the text as XML.
    ReadAsXml,
    /// F# would read the XML as plain text.
    ReadAsText,
}

/// Whether F# reads a comment as XML, if it can be a comment at all.
fn is_read_as_xml(text: &str) -> Result<bool, DocError> {
    // F# ends the comment at a carriage return, and reads what follows it as code.
    let allowed = |c| matches!(c, '\t' | '\n' | ' '..='\u{FFFD}' | '\u{10000}'..);
    if let Some(c) = text.chars().find(|c| !allowed(*c)) {
        return Err(DocError::Character(c));
    }
    if text.trim().is_empty() {
        return Err(DocError::Blank);
    }
    // F# only skips spaces here, and not other whitespace such as tabs.
    let mut lines = text.split('\n').map(|line| line.trim_start_matches(' '));
    let first = lines.find(|line| !line.is_empty());
    Ok(first.is_some_and(|line| line.starts_with('<')))
}
