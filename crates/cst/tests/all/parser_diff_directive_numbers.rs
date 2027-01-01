//! Differential test (`parser::parse` against FCS): numbers among a `#`
//! directive's arguments (part of #2152).
//!
//! F#'s grammar takes only an `INT32` there (`hashDirectiveArg` in
//! `pars.fsy`): an integer with no suffix or with `l`. Any other number is a
//! syntax error over it. We report that error where the directive's
//! arguments stop at such a number, on the directive's own line, with no tab
//! or lone CR before it, unless the directive is `light` or `indent`, an
//! argument before it is a byte string, or another error starts between the
//! `#` and the number's end.
//!
//! One closed grid, for `.fs` and `.fsi`: what comes before the directive,
//! the directive's head, the gap before the number, the number, and what
//! follows it. The test every change runs takes a subset of the gaps,
//! numbers and endings that still reaches every class of difference; the
//! full product is an ignored test, for running by hand. A second grid puts
//! every number after one or two arguments of each kind F# takes.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use tempfile::NamedTempFile;

use crate::common::{fcs_all_diagnostics, fcs_ast_batch_at, fcs_parse_had_errors, par_map};

/// The error we report over such a number.
const DIRECTIVE_NUMBER_ERROR: &str = "only `int32` numbers are allowed in a directive's arguments";

/// What comes before the directive, in an implementation file.
const IMPL_CONTEXTS: &[&str] = &[
    "",
    "module M\n",
    "module M\nlet a = 1\n",
    "module M\ntype T =\n    | A\n",
    "module M\nlet a =\n",
];

/// What comes before the directive, in a signature file.
const SIG_CONTEXTS: &[&str] = &[
    "",
    "module M\n",
    "module M\nval a : int\n",
    "module M\ntype T =\n    | A\n",
    "module M\nval a :\n",
];

/// The directive up to the number: a plain name, the names F#'s lexer reads
/// some forms of itself, a name with each kind of argument F# accepts, one
/// F# rejects and we take (a byte string), a keyword the lex filter
/// swallows, and no name.
const HEADS: &[&str] = &[
    "#foo",
    "#light",
    "#indent",
    "#light \"on\"",
    "#indent \"off\"",
    "#r \"a.dll\"",
    "#foo \"s\"",
    "#foo \"s\"B",
    "#foo 1",
    "#foo 1l",
    "#foo x",
    "#foo type",
    "#foo do",
    "#",
    "# foo",
];

/// Between the head and the number: nothing (so the number is glued to the
/// name), blanks, a lone CR (which F# doesn't take for a line break), CRLF,
/// LF, comments with and without a line break, and `;`.
const GAPS: &[&str] = &[
    " ",
    "",
    "\t",
    "\r",
    "\r\n",
    "\n",
    "\n    ",
    " (* c *) ",
    " (*\r*) ",
    " (*\n*) ",
    " ;",
    " ;\t",
];

/// A number of each kind: the `INT32`s F# takes, integers with other
/// suffixes, big integers, floats, decimals, hex floats, `..`, a folded
/// sign, a value its type can't hold, a malformed number, and two with a
/// non-ASCII digit: a big integer, which F# keeps as text with no error of its
/// own, and an `int64`, whose value F# can't read.
const NUMBERS: &[&str] = &[
    "1",
    "1l",
    "1L",
    "1u",
    "1y",
    "1uy",
    "1I",
    "1N",
    "1.0",
    "1m",
    "1.0f",
    "0x1L",
    "0x1lf",
    "..",
    "-1L",
    "128y",
    "1e",
    "2147483648",
    "\u{663}I",
    "\u{663}L",
];

/// What follows the number.
const ENDINGS: &[&str] = &["\n", "", " 1\n", " \"s\"\n"];

/// The gaps of the quick grid: one of each kind that a class of
/// [`why_we_accept`] or our error depends on.
const QUICK_GAPS: &[&str] = &[" ", "", "\t", "\r", "\r\n", " (*\r*) ", " ;\t"];

/// The numbers of the quick grid: an `INT32`, numbers of each kind F#
/// rejects, a folded sign, a value its type can't hold, and an `INT32` past
/// `int32` (a `#line` number).
const QUICK_NUMBERS: &[&str] = &["1", "1L", "1.0", "..", "-1L", "128y", "2147483648"];

/// The endings of the quick grid.
const QUICK_ENDINGS: &[&str] = &["\n", " 1\n"];

/// The dimensions of a grid.
struct Grid {
    heads: &'static [&'static str],
    gaps: &'static [&'static str],
    numbers: &'static [&'static str],
    endings: &'static [&'static str],
}

/// One cell of the grid.
struct Cell {
    kind: FileKind,
    context: &'static str,
    head: &'static str,
    gap: &'static str,
    number: &'static str,
    ending: &'static str,
}

impl Cell {
    fn source(&self) -> String {
        format!(
            "{}{}{}{}{}",
            self.context, self.head, self.gap, self.number, self.ending
        )
    }
}

fn cells(grid: &Grid) -> Vec<Cell> {
    let mut cells = Vec::new();
    for (kind, contexts) in [
        (FileKind::Impl, IMPL_CONTEXTS),
        (FileKind::Sig, SIG_CONTEXTS),
    ] {
        for &context in contexts {
            for &head in grid.heads {
                for &gap in grid.gaps {
                    for &number in grid.numbers {
                        for &ending in grid.endings {
                            cells.push(Cell {
                                kind,
                                context,
                                head,
                                gap,
                                number,
                                ending,
                            });
                        }
                    }
                }
            }
        }
    }
    cells
}

/// `source` in a temporary file whose name is a valid module name.
fn temp_source(source: &str, kind: FileKind) -> NamedTempFile {
    let mut tmp = tempfile::Builder::new()
        .prefix("Directive")
        .suffix(match kind {
            FileKind::Impl => ".fs",
            FileKind::Sig => ".fsi",
        })
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    tmp
}

fn parse_at(source: &str, kind: FileKind) -> Parse {
    let symbols = HashSet::new();
    parse_with_options(
        source,
        ParseOptions {
            file_kind: kind,
            symbols: &symbols,
            lang: LanguageVersion::Preview,
        },
    )
}

/// How one cell came out.
struct Graded {
    fcs_rejects: bool,
    we_reject: bool,
    /// Our error over the number is among our errors.
    ours_reported: bool,
    /// Another of our errors starts where ours does.
    shares_a_start: bool,
    /// We report our error more than once.
    ours_twice: bool,
    /// Ours is our only error.
    ours_alone: bool,
    /// Where ours is our only error, F#'s first error, if its span differs
    /// from ours.
    fcs_first_elsewhere: Option<std::ops::Range<usize>>,
}

fn grade(cell: &Cell) -> Graded {
    let source = cell.source();
    let tmp = temp_source(&source, cell.kind);
    let json = fcs_ast_batch_at(tmp.path(), "preview");
    let fcs_rejects = fcs_parse_had_errors(&json);
    let parse = parse_at(&source, cell.kind);
    let ours: Vec<_> = parse
        .errors
        .iter()
        .filter(|e| e.message == DIRECTIVE_NUMBER_ERROR)
        .collect();
    let shares_a_start = ours.iter().any(|o| {
        parse
            .errors
            .iter()
            .filter(|e| e.message != DIRECTIVE_NUMBER_ERROR)
            .any(|e| e.span.start == o.span.start)
    });
    let ours_alone = !ours.is_empty() && ours.len() == parse.errors.len();
    let fcs_first_elsewhere = if ours_alone {
        let fcs_first = fcs_all_diagnostics(&json, &source)
            .into_iter()
            .filter(|(_, _, severity)| severity == "Error")
            .map(|(span, _, _)| span)
            .min_by_key(|span| (span.start, span.end));
        fcs_first.filter(|first| *first != ours[0].span)
    } else {
        None
    };
    Graded {
        fcs_rejects,
        we_reject: !parse.errors.is_empty(),
        ours_reported: !ours.is_empty(),
        shares_a_start,
        ours_twice: ours.len() > 1,
        ours_alone,
        fcs_first_elsewhere,
    }
}

/// The numbers in [`NUMBERS`] that F# takes as an `INT32` argument.
const INT32S: &[&str] = &["1", "1l", "2147483648"];

/// Why F# rejects a file we accept, for each such file the grid has. None of
/// these is about a number we should report:
///
/// - after `#light` or `#indent`, we report nothing, as F#'s lexer reads
///   some forms of them itself (#2459);
/// - on a later line, layout can make the number a declaration of its own,
///   and we report nothing there (#2459);
/// - `#foo do` ends the directive at `do`, before the number (#2459);
/// - we stop the arguments at an integer with `l`, which F# takes as an
///   `INT32`, so we don't reach a number after it (`#foo 1l 1L`, #2459);
/// - F# rejects a byte string among the arguments, which we take, and we
///   report nothing after one (#2459);
/// - F# rejects `..` among the arguments, and we report nothing (#2459);
/// - F# reports a tab or a lone CR between the `#` and the number itself,
///   where we report nothing;
/// - F# reads `#foo-1L` with the sign glued to the name, where we read `-`
///   and stop the arguments there.
fn why_we_accept(cell: &Cell) -> Option<&'static str> {
    let int32 = INT32S.contains(&cell.number);
    Some(match cell {
        Cell {
            head: "#light" | "#indent" | "#light \"on\"" | "#indent \"off\"",
            ..
        } => "after `light` or `indent`",
        Cell { gap, .. } if gap.contains('\n') => "on a later line",
        Cell {
            head: "#foo do", ..
        } => "after `do`",
        Cell {
            head: "#foo 1l", ..
        } if !int32 => "after `1l`",
        Cell { gap, .. } if gap.contains('\t') => "a tab before the number",
        Cell { gap, .. } if gap.contains('\r') => "a lone CR before the number",
        Cell {
            head: "#foo \"s\"B",
            ..
        } => "a byte string argument",
        Cell { number: "..", .. } => "`..`",
        Cell {
            gap: "",
            number: "-1L",
            ..
        } => "a sign glued to what precedes it",
        _ => return None,
    })
}

/// How many files of the quick grid each class of [`why_we_accept`] has,
/// and how many we reject by our error over the number alone. Pinned, so
/// that a change to either moves a count.
const QUICK_EXPECTED: &[(&str, usize)] = &[
    ("`..`", 48),
    ("a byte string argument", 88),
    ("a lone CR before the number", 528),
    ("a sign glued to what precedes it", 48),
    ("a tab before the number", 576),
    ("after `1l`", 172),
    ("after `do`", 156),
    ("after `light` or `indent`", 851),
    ("on a later line", 72),
    ("our error alone", 192),
];

/// [`QUICK_EXPECTED`] for the full grid.
const FULL_EXPECTED: &[(&str, usize)] = &[
    ("`..`", 144),
    ("a byte string argument", 976),
    ("a lone CR before the number", 3216),
    ("a sign glued to what precedes it", 96),
    ("a tab before the number", 3424),
    ("after `1l`", 1272),
    ("after `do`", 1184),
    ("after `light` or `indent`", 8022),
    ("on a later line", 5056),
    ("our error alone", 2800),
];

/// The quick grid against F# ([`check_grid`]): every head and context, with
/// [`QUICK_GAPS`], [`QUICK_NUMBERS`] and [`QUICK_ENDINGS`].
#[test]
fn directive_numbers_read_as_fcs_reads_them() {
    check_grid(
        &Grid {
            heads: HEADS,
            gaps: QUICK_GAPS,
            numbers: QUICK_NUMBERS,
            endings: QUICK_ENDINGS,
        },
        QUICK_EXPECTED,
    );
}

/// The full grid against F# ([`check_grid`]): every head, context, gap,
/// number and ending. About a minute, so run by hand.
#[test]
#[ignore = "the full product, about a minute: run by hand"]
fn directive_numbers_read_as_fcs_reads_them_in_full() {
    check_grid(
        &Grid {
            heads: HEADS,
            gaps: GAPS,
            numbers: NUMBERS,
            endings: ENDINGS,
        },
        FULL_EXPECTED,
    );
}

/// Directives whose arguments so far are each of a kind F# takes: a string,
/// an identifier and an `INT32`, one or two of them.
const LATER_HEADS: &[&str] = &[
    "#foo \"s\"",
    "#foo x",
    "#foo 1",
    "#foo \"s\" \"s\"",
    "#foo \"s\" x",
    "#foo \"s\" 1",
    "#foo x \"s\"",
    "#foo x x",
    "#foo x 1",
    "#foo 1 \"s\"",
    "#foo 1 x",
    "#foo 1 1",
];

/// [`QUICK_EXPECTED`] for the grid of [`LATER_HEADS`].
const LATER_EXPECTED: &[(&str, usize)] = &[("`..`", 96), ("our error alone", 2304)];

/// Every number of the full grid as a directive's second and third argument,
/// after each kind of argument F# takes ([`LATER_HEADS`]), against F#
/// ([`check_grid`]).
#[test]
fn numbers_after_other_arguments_read_as_fcs_reads_them() {
    check_grid(
        &Grid {
            heads: LATER_HEADS,
            gaps: &[" "],
            numbers: NUMBERS,
            endings: ENDINGS,
        },
        LATER_EXPECTED,
    );
}

/// Every cell of `grid` against F#. Our error over a number never appears in
/// a file F# accepts, never starts where another of our errors starts, and
/// appears at most once.
/// Where it is our only error, its span is F#'s first error's. Every file F#
/// rejects and we accept is in a class ([`why_we_accept`]), and each class
/// has the count in `expected`, as does "our error alone".
fn check_grid(grid: &Grid, expected: &[(&str, usize)]) {
    let cells = cells(grid);
    let started = std::time::Instant::now();
    let graded = par_map(cells.len(), |i| grade(&cells[i]));
    let mut where_fcs_accepts = Vec::new();
    let mut shared = Vec::new();
    let mut twice = Vec::new();
    let mut elsewhere = Vec::new();
    let mut unexplained = Vec::new();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (cell, g) in cells.iter().zip(&graded) {
        let source = cell.source();
        if g.ours_reported && !g.fcs_rejects {
            where_fcs_accepts.push(format!("{source:?}"));
        }
        if g.shares_a_start {
            shared.push(format!("{source:?}"));
        }
        if g.ours_twice {
            twice.push(format!("{source:?}"));
        }
        if let Some(first) = &g.fcs_first_elsewhere {
            elsewhere.push(format!(
                "{:?} {source:?}: F#'s first error is at {first:?}",
                cell.kind
            ));
        }
        if g.ours_reported && g.fcs_rejects && g.ours_alone {
            *counts.entry("our error alone").or_default() += 1;
        }
        if g.fcs_rejects && !g.we_reject {
            match why_we_accept(cell) {
                Some(class) => *counts.entry(class).or_default() += 1,
                None => unexplained.push(format!("{:?} {source:?}", cell.kind)),
            }
        }
    }
    eprintln!("{} cells in {:?}", cells.len(), started.elapsed());
    assert!(
        where_fcs_accepts.is_empty(),
        "our error where F# accepts, in {} files:\n{}",
        where_fcs_accepts.len(),
        where_fcs_accepts.join("\n")
    );
    assert!(
        shared.is_empty(),
        "our error starts where another error starts, in {} files:\n{}",
        shared.len(),
        shared.join("\n")
    );
    assert!(
        twice.is_empty(),
        "our error more than once, in {} files:\n{}",
        twice.len(),
        twice.join("\n")
    );
    assert!(
        elsewhere.is_empty(),
        "our only error is not where F#'s first error is, in {} files:\n{}",
        elsewhere.len(),
        elsewhere.join("\n")
    );
    assert!(
        unexplained.is_empty(),
        "F# rejects and we accept {} files in no class:\n{}",
        unexplained.len(),
        unexplained.join("\n")
    );
    let expected: BTreeMap<&str, usize> = expected.iter().copied().collect();
    assert_eq!(counts, expected, "the classes' counts moved");
}

/// Directives whose lines hold a number with a non-ASCII digit: every head of
/// the grid, and the directives the preprocessor reads itself.
const NON_ASCII_HEADS: &[&str] = &[
    "#foo",
    "#light",
    "#indent",
    "#light \"on\"",
    "#indent \"off\"",
    "#r \"a.dll\"",
    "#r",
    "#foo \"s\"",
    "#foo \"s\"B",
    "#foo 1",
    "#foo 1l",
    "#foo x",
    "#foo type",
    "#foo do",
    "#",
    "# foo",
    "#line",
    "#line 1",
    "#nowarn",
    "#nowarn \"40\"",
];

/// A number of each kind with a non-ASCII digit.
const NON_ASCII_NUMBERS: &[&str] = &[
    "\u{663}",
    "\u{663}I",
    "\u{663}N",
    "\u{663}L",
    "\u{663}uy",
    "1.\u{663}",
    "\u{663}m",
    "\u{663}.0f",
    "-\u{663}I",
];

/// On a directive's line, a number with a non-ASCII digit is an error in F#,
/// and in ours: the number has a lexical error of its own, or (a big
/// integer) it isn't an argument F# takes. So every such file is rejected, by
/// both, whatever the directive and whatever comes before the number. The
/// exception is `#light` with a string after it (`#light "on"`), which F#'s
/// lexer reads itself, so that what follows is code. There we keep the
/// differences `3I` has too (#2459), pinned in [`LIGHT_ON_DIFFERENCES`].
#[test]
fn a_directive_line_with_a_non_ascii_number_is_rejected() {
    let mut cells = Vec::new();
    for (kind, contexts) in [
        (FileKind::Impl, IMPL_CONTEXTS),
        (FileKind::Sig, SIG_CONTEXTS),
    ] {
        for &context in contexts {
            for &head in NON_ASCII_HEADS {
                for &number in NON_ASCII_NUMBERS {
                    for ending in ["\n", " \"s\"\n", ""] {
                        cells.push((kind, head, format!("{context}{head} {number}{ending}")));
                    }
                }
            }
        }
    }
    let graded = par_map(cells.len(), |i| {
        let (kind, _, source) = &cells[i];
        let tmp = temp_source(source, *kind);
        let fcs_rejects = fcs_parse_had_errors(&fcs_ast_batch_at(tmp.path(), "preview"));
        let we_reject = !parse_at(source, *kind).errors.is_empty();
        (fcs_rejects, we_reject)
    });
    let mut not_rejected = Vec::new();
    let mut light_on: BTreeMap<&str, usize> = BTreeMap::new();
    for ((kind, head, source), (fcs_rejects, we_reject)) in cells.iter().zip(graded) {
        if *head == "#light \"on\"" {
            match (fcs_rejects, we_reject) {
                (true, false) => *light_on.entry("F# rejects, we accept").or_default() += 1,
                (false, true) => *light_on.entry("F# accepts, we reject").or_default() += 1,
                _ => {}
            }
        } else if !(fcs_rejects && we_reject) {
            not_rejected.push(format!(
                "{kind:?} {source:?}: F# rejects: {fcs_rejects}, we reject: {we_reject}"
            ));
        }
    }
    assert!(
        not_rejected.is_empty(),
        "{} of {} files are not rejected by both:\n{}",
        not_rejected.len(),
        cells.len(),
        not_rejected.join("\n")
    );
    let expected: BTreeMap<&str, usize> = LIGHT_ON_DIFFERENCES.iter().copied().collect();
    assert_eq!(
        light_on, expected,
        "the differences after `#light \"on\"` moved"
    );
}

/// After `#light "on"`, the files where our verdict differs from F#'s, as it
/// does for `3I` (#2459).
const LIGHT_ON_DIFFERENCES: &[(&str, usize)] =
    &[("F# accepts, we reject", 15), ("F# rejects, we accept", 9)];
