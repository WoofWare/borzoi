//! The parser's errors, kept so that no rule can count them: a rule asks
//! only whether an error it did not expect was recorded since a mark.

use std::collections::HashSet;

use super::ParseError;

/// Every error the productions have recorded so far, and how many of them
/// report a construct FCS's grammar recovers in place
/// ([`Self::push_in_place`]): an unfinished operator, a guardless `when`, a
/// pattern path ending in a dot, an expression `let` with nothing between
/// its bindings and its body, an invalid prefix operator (FS1208). FCS's
/// parser reduces these without entering an error state, so they leave the
/// rule around them as clean as FCS's for what follows. It does enter one
/// for the `let`. Where the lex filter gave that `let` a block, FCS keeps
/// it, its body and the declarations after it; elsewhere (`e, let x = 1⏎
/// x`) FCS drops it, and we keep it and read on as if it were clean.
///
/// The fields are private to this module and nothing here counts the list,
/// so a rule that asks whether a part of it failed can only ask
/// [`Self::added_since`], which leaves out the errors recovered in place.
#[derive(Default)]
pub(super) struct ParseErrors {
    list: Vec<ParseError>,
    in_place: usize,
}

/// Where the errors stood at some point ([`ParseErrors::mark`]).
#[derive(Clone, Copy)]
pub(super) struct ErrorMark(usize);

impl ParseErrors {
    /// Record an error.
    pub(super) fn push(&mut self, error: ParseError) {
        self.list.push(error);
    }

    /// Record errors.
    pub(super) fn extend(&mut self, errors: impl IntoIterator<Item = ParseError>) {
        self.list.extend(errors);
    }

    /// Record an error for a construct FCS's grammar recovers in place.
    pub(super) fn push_in_place(&mut self, error: ParseError) {
        self.list.push(error);
        self.in_place += 1;
    }

    /// Where the errors stand now, for [`Self::added_since`].
    pub(super) fn mark(&self) -> ErrorMark {
        ErrorMark(self.list.len() - self.in_place)
    }

    /// Whether an error has been recorded since `mark`, other than one for a
    /// construct FCS recovers in place.
    pub(super) fn added_since(&self, mark: ErrorMark) -> bool {
        self.list.len() - self.in_place != mark.0
    }

    /// Every error, in the order recorded, once parsing is done. One that says only
    /// that a token is unexpected is left out if another error at that token says why.
    pub(super) fn into_vec(mut self) -> Vec<ParseError> {
        let explained: HashSet<usize> = self
            .list
            .iter()
            .filter(|e| !says_only_unexpected(e))
            .map(|e| e.span.start)
            .collect();
        self.list
            .retain(|e| !says_only_unexpected(e) || !explained.contains(&e.span.start));
        self.list
    }
}

/// Whether `error` says no more than that the parser didn't expect a token.
fn says_only_unexpected(error: &ParseError) -> bool {
    ["unexpected token", "unsupported token"]
        .iter()
        .any(|general| error.message.starts_with(general))
}
