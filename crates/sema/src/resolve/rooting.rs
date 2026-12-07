//! Where a long identifier's lookup starts: from the root, after F#'s
//! `global` marker, or relative to the scope it is written in.

use borzoi_cst::syntax::SyntaxToken;

/// Where a long identifier's lookup starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rooting {
    /// Written after a leading `global` marker: read from the root alone,
    /// past every open and enclosing namespace (FCS's `MangledGlobalName`
    /// head, looked up `FullyQualified`).
    Rooted,
    /// Read through the opens in scope and the enclosing namespace, then from
    /// the root.
    Relative,
}

/// Splits a long identifier into where its lookup starts and the
/// identifiers that lookup reads.
///
/// The marker is the raw keyword `global` heading a path with an identifier
/// after it, and is dropped from the identifiers. The check is on the raw
/// token text: an escaped ``` ``global`` ``` is an ordinary identifier (its
/// `id_text` is also `global`), so a path it heads is relative, and so is a
/// bare `global`, which roots nothing.
pub(super) fn split_root(tokens: &[SyntaxToken]) -> (Rooting, &[SyntaxToken]) {
    match tokens.split_first() {
        Some((first, rest)) if first.text() == "global" && !rest.is_empty() => {
            (Rooting::Rooted, rest)
        }
        _ => (Rooting::Relative, tokens),
    }
}
