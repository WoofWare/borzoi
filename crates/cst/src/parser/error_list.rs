//! The parser's errors, kept so that no rule can count them: a rule asks
//! only whether an error it did not expect was recorded since a mark.

use std::ops::Range;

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
/// ([`Self::reported_at`] is for a rule that would report one place twice.)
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

    /// Whether an error is already at `span`, among those recorded since
    /// parsing came there.
    pub(super) fn reported_at(&self, span: &Range<usize>) -> bool {
        self.list
            .iter()
            .rev()
            .take_while(|error| error.span.start >= span.start)
            .any(|error| error.span == *span)
    }

    /// Every error, in the order recorded, once parsing is done.
    pub(super) fn into_vec(self) -> Vec<ParseError> {
        self.list
    }
}
