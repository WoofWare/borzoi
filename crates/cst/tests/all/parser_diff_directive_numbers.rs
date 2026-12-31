//! Differential test (`parser::parse` against FCS): numbers among a `#`
//! directive's arguments (part of #2152).
//!
//! F#'s grammar takes only an `INT32` there (`hashDirectiveArg` in
//! `pars.fsy`): an integer with no suffix or with `l`. Any other number, and
//! `..`, is a syntax error over it. We report that error where the
//! directive's arguments stop at such a number on the directive's own line,
//! unless the directive is `light` or `indent`, and unless another error
//! starts between the `#` and the number's end.
//!
//! One closed grid, for `.fs` and `.fsi`: what comes before the directive,
//! the directive's head, the gap before the number, the number, and what
//! follows it.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use tempfile::NamedTempFile;

use crate::common::{
    catch_unwind_silent, fcs_ast_batch_at, fcs_parse_had_errors, normalised_ast, par_map,
};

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
/// some forms of itself, a name with each kind of argument F# accepts, a
/// keyword the lex filter swallows, and no name.
const HEADS: &[&str] = &[
    "#foo",
    "#light",
    "#indent",
    "#light \"on\"",
    "#indent \"off\"",
    "#r \"a.dll\"",
    "#foo \"s\"",
    "#foo 1",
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
/// sign, a value its type can't hold, and a malformed number.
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
];

/// What follows the number.
const ENDINGS: &[&str] = &["\n", "", " 1\n", " \"s\"\n"];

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

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for (kind, contexts) in [
        (FileKind::Impl, IMPL_CONTEXTS),
        (FileKind::Sig, SIG_CONTEXTS),
    ] {
        for &context in contexts {
            for &head in HEADS {
                for &gap in GAPS {
                    for &number in NUMBERS {
                        for &ending in ENDINGS {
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
    /// Ours is our only error.
    ours_alone: bool,
}

fn grade(cell: &Cell) -> Graded {
    let source = cell.source();
    let tmp = temp_source(&source, cell.kind);
    let fcs_rejects = fcs_parse_had_errors(&fcs_ast_batch_at(tmp.path(), "preview"));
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
    Graded {
        fcs_rejects,
        we_reject: !parse.errors.is_empty(),
        ours_reported: !ours.is_empty(),
        shares_a_start,
        ours_alone: !ours.is_empty() && ours.len() == parse.errors.len(),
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
/// - F# rejects a tab that we don't: one after `#foo ;`, or one before an
///   `INT32` argument;
/// - F# rejects a lone CR before an `INT32` argument, which we don't;
/// - F# reads `#foo-1L` with the sign glued to the name, where we read `-`
///   and stop the arguments there;
/// - F# reads `#2147483648` as a `#line` directive whose number doesn't fit
///   an `int32`, which we read as 0 (`parse_line_number` in
///   `directives/line.rs`).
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
        Cell { gap: " ;\t", .. } => "a tab after `;`",
        Cell { gap: "\t", .. } if int32 => "a tab before an `INT32`",
        Cell { gap: "\r", .. } if int32 => "a lone CR before an `INT32`",
        Cell {
            gap: "",
            number: "-1L",
            ..
        } => "a sign glued to what precedes it",
        Cell {
            head: "#",
            number: "2147483648",
            ..
        } => "a `#line` number past `int32`",
        _ => return None,
    })
}

/// How many files of the grid each class of [`why_we_accept`] has, and how
/// many we reject by our error over the number alone. Pinned, so that a
/// change to either moves a count.
const EXPECTED: &[(&str, usize)] = &[
    ("a `#line` number past `int32`", 32),
    ("a lone CR before an `INT32`", 384),
    ("a sign glued to what precedes it", 96),
    ("a tab after `;`", 1392),
    ("a tab before an `INT32`", 400),
    ("after `do`", 1184),
    ("after `light` or `indent`", 8146),
    ("on a later line", 3328),
    ("our error alone", OURS_ALONE),
];

/// Files that F# rejects, where our error over the number is our only error.
const OURS_ALONE: usize = 6544;

/// Every cell of the grid against F#. Our error over a number never appears
/// in a file F# accepts, and never starts where another of our errors
/// starts. Every file F# rejects and we accept is in a class
/// ([`why_we_accept`]), and each class has the count in [`EXPECTED`].
#[test]
fn directive_numbers_read_as_fcs_reads_them() {
    let cells = cells();
    let started = std::time::Instant::now();
    let graded = par_map(cells.len(), |i| grade(&cells[i]));
    let mut where_fcs_accepts = Vec::new();
    let mut shared = Vec::new();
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
        unexplained.is_empty(),
        "F# rejects and we accept {} files in no class:\n{}",
        unexplained.len(),
        unexplained.join("\n")
    );
    let expected: BTreeMap<&str, usize> = EXPECTED.iter().copied().collect();
    assert_eq!(counts, expected, "the classes' counts moved");
}

/// An integer with `l` is an `INT32` argument, in every radix, after a sign,
/// out of range, and followed by more arguments: we read the same tree as F#,
/// and reject where F# does.
#[test]
fn l_integers_are_arguments_as_in_fcs() {
    let sources = [
        "#foo 1l\n",
        "#foo 1l 1L\n",
        "#foo 1l 1l \"s\"\n",
        "#foo 0x1l\n",
        "#foo 0o7l 0b1l\n",
        "#foo -1l\n",
        "#foo 1l ..\n",
        "module M\n#foo 1l 1.0\nlet x = 0\n",
        "#foo 1ul\n",
        "#foo 1L\n",
    ];
    let mut failures = Vec::new();
    for source in sources {
        let tmp = temp_source(source, FileKind::Impl);
        let json = fcs_ast_batch_at(tmp.path(), "preview");
        let parse = parse_at(source, FileKind::Impl);
        if fcs_parse_had_errors(&json) != !parse.errors.is_empty() {
            failures.push(format!("{source:?}: verdicts differ"));
            continue;
        }
        if fcs_parse_had_errors(&json) {
            continue;
        }
        let fcs = catch_unwind_silent(|| normalised_ast::normalise_fcs_dump(&json));
        let ours = catch_unwind_silent(|| normalised_ast::normalise_parse(&parse));
        if format!("{fcs:?}") != format!("{ours:?}") {
            failures.push(format!(
                "{source:?}: trees differ\n  F#: {fcs:?}\n  we: {ours:?}"
            ));
        }
    }
    // F# reads `2147483648` as `-2147483648` with a mark that only its
    // parser's expressions report, so a directive takes it; we report a range
    // error, with `l` as without (#2459).
    for source in ["#foo 2147483648\n", "#foo 2147483648l\n"] {
        let tmp = temp_source(source, FileKind::Impl);
        let fcs_rejects = fcs_parse_had_errors(&fcs_ast_batch_at(tmp.path(), "preview"));
        let we_reject = !parse_at(source, FileKind::Impl).errors.is_empty();
        if fcs_rejects || !we_reject {
            failures.push(format!(
                "{source:?}: F# should accept and we reject, but F# rejects: {fcs_rejects}, \
                 we reject: {we_reject}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
