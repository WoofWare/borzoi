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

/// A long identifier whose only identifier is the root marker: a bare
/// `global`. It roots nothing and names nothing. FCS rejects it wherever it
/// reads a long identifier (FS1126, `nrGlobalUsedOnlyAsFirstName`, raised by
/// `ResolveLongIdentAsModuleOrNamespace`, `ResolveExprLongIdentPrim`,
/// `ResolveTypeLongIdentPrim` and `ResolvePatternLongIdentPrim`) and records
/// no use of it, so it has no reading, and a site that meets it declines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BareMarker;

/// Splits a long identifier into where its lookup starts and the
/// identifiers that lookup reads, or [`BareMarker`] for a bare `global`.
///
/// The marker is the raw keyword `global` heading the path, and is dropped
/// from the identifiers. The check is on the raw token text: an escaped
/// ``` ``global`` ``` is an ordinary identifier (its `id_text` is also
/// `global`), so a path it heads is relative.
///
/// This is the one reading of the marker: a site asks it, and handles the
/// bare marker as the type makes it, rather than testing the head token.
pub(super) fn split_root(tokens: &[SyntaxToken]) -> Result<(Rooting, &[SyntaxToken]), BareMarker> {
    match tokens.split_first() {
        Some((first, rest)) if first.text() == "global" => {
            if rest.is_empty() {
                Err(BareMarker)
            } else {
                Ok((Rooting::Rooted, rest))
            }
        }
        _ => Ok((Rooting::Relative, tokens)),
    }
}

/// The one identifier of a long identifier that is a single relative name,
/// read in scope: not a path, not one rooted after the marker, and not a
/// bare `global` ([`split_root`]). A site that reads a long identifier as a
/// one-identifier name in scope (a type, a case, a value) asks this.
pub(super) fn relative_single(tokens: &[SyntaxToken]) -> Option<&SyntaxToken> {
    match split_root(tokens) {
        Ok((Rooting::Relative, [only])) => Some(only),
        _ => None,
    }
}
