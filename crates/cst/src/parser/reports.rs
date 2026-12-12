//! Diagnostics that report a problem and perform no recovery.

use super::ParseError;

/// Diagnostics that report a problem and perform no recovery: the parser has
/// already built the tree FCS builds there, and the diagnostic only says so.
///
/// The parser can write a report but cannot read one back. Only this module
/// sees the list, and the list leaves it only through [`Reports::into_vec`],
/// which `parse_inner` calls once the tree is finished. So no decision the
/// parser makes can depend on a report, and a report never changes the tree.
/// A diagnostic that some later decision should see (a recovery, which leaves
/// what follows less certain) belongs in `Parser::errors`, which recovery
/// checks such as `parse_module_let`'s cleanliness read.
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
