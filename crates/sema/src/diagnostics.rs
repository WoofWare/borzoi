//! Report semantic errors the resolver can establish without full type
//! inference. For example, combining `use` and `rec` on a binding gives FS0821.
//! An unknown type or a deferred name alone doesn't justify a diagnostic.

use borzoi_cst::syntax::TextRange;

/// An error in one file. Match on [`Self::kind`] to select a response or use
/// [`SemaDiagnosticKind::message`] for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemaDiagnostic {
    /// Byte range to highlight. For `use rec` this covers the `use` keyword.
    pub range: TextRange,
    /// What the diagnostic reports.
    pub kind: SemaDiagnosticKind,
}

/// Kinds of errors the resolver can report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemaDiagnosticKind {
    /// The same binding group has both `use` and `rec` (FS0821).
    UseAndRec,
}

impl SemaDiagnosticKind {
    /// Text to show the user. For programmatic checks, compare the enum
    /// variants.
    pub fn message(self) -> &'static str {
        match self {
            SemaDiagnosticKind::UseAndRec => "A binding cannot be marked both 'use' and 'rec'",
        }
    }
}
