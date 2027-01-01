//! Choose which F# code is active for a set of conditional compilation
//! symbols. For a single expression, pass the text after `#if` or `#elif` to
//! [`parse_if_expr`] and test the resulting [`Condition`].
//!
//! For a whole file, [`lex_with_symbols`] yields tokens in active branches.
//! [`lex_with_symbols_full_trivia`] also yields directives and skipped text.
//! If you only need diagnostics and `#line` mappings, use [`preprocess`].

pub mod driver;
pub mod expr;
pub mod line;
pub mod line_store;

pub use driver::{
    Driver, FullTriviaDriver, PreprocError, Preprocessed, TriviaToken, lex_with_symbols,
    lex_with_symbols_full_trivia, lex_with_symbols_full_trivia_at, preprocess, preprocess_at,
};
pub use expr::{Condition, ParseError, ParseErrorKind, parse_if_expr};
pub use line::{
    Directive, DirectiveError, DirectiveErrorKind, DirectiveKind, LightDirective, Recognised,
    WarningArgument, WarningNumber, names_in_conditions, recognise_directive,
    recognise_light_directive, recognise_line_directive_mid_line,
};
pub use line_store::{LineDirective, LineDirectiveStore, Remapped};
