//! The parser's errors, kept so that no rule can count them: a rule asks
//! only whether an error it did not expect was recorded since a mark.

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
    /// The first error of [`Self::push_missing_end`]. It isn't in `list`, so a rule around
    /// it goes on as it would without it.
    missing_end: Option<ParseError>,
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

    /// Record that the end of a block is missing. This only says why a file is wrong if
    /// nothing else does: [`Self::into_vec`] has the first of these errors if there is no
    /// other error at all. It never has a second one, or one beside another error, though
    /// FCS may report both.
    pub(super) fn push_missing_end(&mut self, error: ParseError) {
        self.missing_end.get_or_insert(error);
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

    /// Every error, in the order recorded, once parsing is done. If there is none, the
    /// first error of [`Self::push_missing_end`].
    pub(super) fn into_vec(mut self) -> Vec<ParseError> {
        if self.list.is_empty() {
            self.list.extend(self.missing_end);
        }
        self.list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any other error hides every missing end, whichever comes first, and stays as it is.
    /// With no other error, the first missing end is there, and only that one.
    #[test]
    fn the_first_missing_end_is_there_if_no_other_error_is() {
        let error = |message: &str, start: usize| ParseError {
            message: message.to_string(),
            span: start..start + 1,
        };
        let (first, second) = (error("no end", 3), error("no end", 7));

        let mut errors = ParseErrors::default();
        let mark = errors.mark();
        errors.push_missing_end(first.clone());
        errors.push_missing_end(second.clone());
        assert!(!errors.added_since(mark));
        assert_eq!(errors.into_vec(), std::slice::from_ref(&first));

        let others: [fn(&mut ParseErrors, ParseError); 3] = [
            ParseErrors::push,
            ParseErrors::push_in_place,
            |errors, error| errors.extend([error]),
        ];
        for push in others {
            let other = error("another", 3);
            for other_is_first in [false, true] {
                let mut errors = ParseErrors::default();
                if other_is_first {
                    push(&mut errors, other.clone());
                }
                errors.push_missing_end(first.clone());
                errors.push_missing_end(second.clone());
                if !other_is_first {
                    push(&mut errors, other.clone());
                }
                assert_eq!(errors.into_vec(), std::slice::from_ref(&other));
            }
        }
        assert_eq!(ParseErrors::default().into_vec(), []);
    }
}
