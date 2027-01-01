//! The numbers F# rejects among a directive's arguments, which the parser
//! remembers and `parse_tree` reports once the parse is over
//! ([`directive_number_errors`]).

use super::*;
use crate::tokens::lex_full_trivia;

/// A parse that starts over keeps none of the directive numbers the first
/// parse found, so it can't report one twice, or one it no longer reaches.
#[test]
fn a_restarted_parse_starts_with_no_directive_numbers() {
    let src = "#foo 1L\n";
    let symbols = HashSet::new();
    let raw = lex_full_trivia(src, &symbols).tokens;
    let run = filter_collect(&raw, LanguageVersion::Preview);
    let mut parser = Parser::new(
        src,
        raw,
        run.tokens,
        run.adjacent_prefix_ops,
        run.rbraces,
        TREE_HEIGHT_STOP,
    );
    parser.parse_impl_file();
    assert_eq!(parser.directive_numbers, [(0, 5..7)]);
    let parser = parser.restart(TREE_HEIGHT_STOP);
    assert!(parser.directive_numbers.is_empty());
}

/// Deciding which numbers to report looks each one up among the file's
/// errors by binary search, so a file of many directives, each number with
/// an error of its own (`#foo 129y`), costs a logarithm per directive, not a
/// pass over every error.
#[test]
fn deciding_costs_a_logarithm_per_directive() {
    let lines = 4096;
    let src = "#foo 129y\n".repeat(lines);
    let symbols = HashSet::new();
    DIRECTIVE_NUMBER_COMPARISONS.with(|c| c.set(0));
    let parsed = parse_inner(&src, &symbols, FileKind::Impl, LanguageVersion::Preview);
    let comparisons = DIRECTIVE_NUMBER_COMPARISONS.with(std::cell::Cell::get);
    assert_eq!(parsed.errors.len(), lines, "one range error per line");
    assert!(
        parsed
            .errors
            .iter()
            .all(|e| e.message != "only `int32` numbers are allowed in a directive's arguments"),
        "a number with a range error gets no second error"
    );
    // `partition_point` compares at most ceil(log2(n + 1)) starts.
    let per_directive = usize::BITS - lines.leading_zeros() + 1;
    assert!(
        comparisons <= lines * per_directive as usize,
        "{comparisons} comparisons for {lines} directives"
    );
}
