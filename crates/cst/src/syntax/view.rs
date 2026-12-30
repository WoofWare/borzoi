//! Check that a parse and its typed view use compatible F# versions.

use crate::language_version::LanguageVersion;
use crate::syntax::AstNode;

/// Keeps [`Facade`] implemented only by the generated facades.
pub trait Sealed {}

/// A typed file root for one or more F# versions, such as
/// `syntax::v8::ParsedInput`. Pass it as the type argument to
/// [`Parse::view`](crate::parser::Parse::view). Only the generated
/// file roots implement this trait.
pub trait Facade: AstNode + Sealed {
    /// Language versions this type can read. Versions with identical
    /// syntax can share the same types.
    const VERSIONS: &'static [LanguageVersion];
}

/// The tree was parsed for an F# version the requested view doesn't
/// support. Choose a matching view or parse again with a version in
/// [`Self::facade`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewError {
    /// The version used to parse this file.
    pub parsed: LanguageVersion,
    /// Versions supported by the requested view.
    pub facade: &'static [LanguageVersion],
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let facade: Vec<String> = self.facade.iter().map(|v| v.to_string()).collect();
        write!(
            f,
            "a parse at F# {} read through the facade for F# {}",
            self.parsed,
            facade.join(" / ")
        )
    }
}

impl std::error::Error for ViewError {}
