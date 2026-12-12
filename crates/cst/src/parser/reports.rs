//! Diagnostics that report a problem and leave the tree as it is.

use super::ParseError;

/// Diagnostics that report a problem and leave the tree as it is: the tree is
/// the one the parser builds without them.
///
/// The parser can write a report but cannot read one back. Only this module
/// sees the list, and the list leaves it only through [`Reports::into_vec`],
/// which `parse_tree` calls once the tree is finished. So no decision the
/// parser makes can depend on a report. A diagnostic that later decisions
/// should see belongs in `Parser::errors`, which recovery checks such as
/// `parse_module_let`'s cleanliness read.
#[derive(Default)]
pub(super) struct Reports(Vec<ParseError>);

impl Reports {
    /// Record a report.
    pub(super) fn push(&mut self, report: ParseError) {
        #[cfg(test)]
        if super::SUPPRESS_REPORTS.get() {
            return;
        }
        self.0.push(report);
    }

    /// Every report, in the order the parser made them.
    pub(super) fn into_vec(self) -> Vec<ParseError> {
        self.0
    }
}
