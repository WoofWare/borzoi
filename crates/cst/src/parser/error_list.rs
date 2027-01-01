//! The parser's errors, kept so that no rule can count them: a rule asks
//! only whether an error it did not expect was recorded since a mark.

use std::collections::HashSet;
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
#[derive(Default)]
pub(super) struct ParseErrors {
    list: Vec<ParseError>,
    in_place: usize,
    /// The errors of [`Self::push_before_token`]. They are apart from `list`, so that a
    /// rule around one goes on as it would without it.
    before_token: Vec<ParseError>,
}

/// Where the errors stood at some point ([`ParseErrors::mark`]).
#[derive(Clone, Copy)]
pub(super) struct ErrorMark {
    counted: usize,
    before_token: usize,
}

impl ParseErrors {
    /// Record an error.
    pub(super) fn push(&mut self, error: ParseError) {
        self.list.push(error);
    }

    /// Record errors.
    pub(super) fn extend(&mut self, errors: impl IntoIterator<Item = ParseError>) {
        self.list.extend(errors);
    }

    /// Record an error that something is missing before the token at the error's span. An
    /// error that only says that this token is unexpected adds nothing, so [`Self::into_vec`]
    /// leaves it out. Nothing else changes: [`Self::added_since`] doesn't see this error.
    pub(super) fn push_before_token(&mut self, error: ParseError) {
        self.before_token.push(error);
    }

    /// Record an error for a construct FCS's grammar recovers in place.
    pub(super) fn push_in_place(&mut self, error: ParseError) {
        self.list.push(error);
        self.in_place += 1;
    }

    /// Where the errors stand now, for [`Self::added_since`].
    pub(super) fn mark(&self) -> ErrorMark {
        ErrorMark {
            counted: self.list.len() - self.in_place,
            before_token: self.before_token.len(),
        }
    }

    /// Whether an error has been recorded since `mark`, other than one for a
    /// construct FCS recovers in place.
    pub(super) fn added_since(&self, mark: ErrorMark) -> bool {
        self.list.len() - self.in_place != mark.counted
    }

    /// Whether [`Self::added_since`] holds, or an error of [`Self::push_before_token`] has
    /// been recorded since `mark`.
    pub(super) fn added_or_missing_since(&self, mark: ErrorMark) -> bool {
        self.added_since(mark) || self.before_token.len() != mark.before_token
    }

    /// Every error, once parsing is done: those of [`Self::push_before_token`] last, and
    /// each part in the order recorded.
    pub(super) fn into_vec(mut self) -> Vec<ParseError> {
        let explained: HashSet<&Range<usize>> = self.before_token.iter().map(|e| &e.span).collect();
        self.list
            .retain(|e| !says_only_unexpected(e) || !explained.contains(&e.span));
        self.list.append(&mut self.before_token);
        self.list
    }
}

/// Whether `error` says no more than that the parser didn't expect a token.
fn says_only_unexpected(error: &ParseError) -> bool {
    ["unexpected token", "unsupported token"]
        .iter()
        .any(|general| error.message.starts_with(general))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An error before a token takes the place of one that only says that the token is
    /// unexpected, wherever that one comes in the list. Every other error stays.
    #[test]
    fn an_error_before_a_token_replaces_only_a_general_one_on_that_token() {
        let error = |message: &str, span: Range<usize>| ParseError {
            message: message.to_string(),
            span,
        };
        let others = [
            error("unexpected token", 5..5),
            error("unexpected token", 5..7),
            error("unexpected token", 6..8),
            error("expected a name", 5..8),
            error("expected a name", 5..5),
        ];
        let general = [
            error("unexpected token", 5..8),
            error("unsupported token Type", 5..8),
        ];
        let before = error("expected the end before this", 5..8);

        let mut errors = ParseErrors::default();
        errors.extend(general.clone());
        errors.extend(others.clone());
        errors.push_before_token(before.clone());
        errors.extend(general.clone());
        let mut kept = others.to_vec();
        kept.push(before);
        assert_eq!(errors.into_vec(), kept);

        let mut errors = ParseErrors::default();
        errors.extend(general.clone());
        errors.extend(others.clone());
        assert_eq!(errors.into_vec(), [&general[..], &others[..]].concat());
    }
}
