//! Differential test (`parser::parse` vs FCS): a line led by a sign, written
//! at or left of the block above it, generated as a grid of the signs × the
//! ways a sign is written before its operand × the columns of the block and
//! of the line × the constructs that open the block, at every language
//! version.
//!
//! FCS's lex-filter lets a line led by an infix operator sit left of the
//! block it continues, by up to the operator's length and one column
//! (`LexFilter.fs`, the offside rule for `CtxtSeqBlock`), so that
//!
//! ```fsharp
//! let x =
//!       a
//!     + b
//! ```
//!
//! is `a + b`. It asks whether the token is infix (`isInfix`) after
//! `rulesForBothSoftWhiteAndHardWhite` has rewritten it, and that rule
//! rewrites a sign glued to the token after it and not to an operand before
//! it: with a numeric literal the two become one signed literal, and
//! otherwise the sign becomes `ADJACENT_PREFIX_OP`. Neither is infix. So a
//! line led by `-1` or `-p` ends a block indented two columns, and in the
//! column of the statement that holds the block it is the next statement:
//!
//! ```fsharp
//! if c then e
//! else
//!   f
//! -1
//! ```
//!
//! is the `if` and then `-1`, where `- 1` on the last line would make the
//! `else` branch `f - 1`.
//!
//! # The grid
//!
//! * [`OPS`]: every operator that rule rewrites (`MINUS`, the three
//!   `PLUS_MINUS_OP`s it names, the two `PERCENT_OP`s, `AMP` and `AMP_AMP`).
//!   The `PERCENT_OP`s are not infix however they are written.
//! * [`FORMS`]: the sign glued to a name, to an integer and to a float, and
//!   apart from its operand, which the rule leaves infix.
//! * The columns: the block above the line is indented by one to
//!   [`MAX_INDENT`] columns from the statement that holds it, and the line is
//!   at each column from that statement's to the block's.
//! * [`FRAMES`]: the construct whose block it is (an `else`, a `then`, a
//!   `match` clause, a `let`, a `while`, a lambda), what the block ends with
//!   (a name, or an `if` with an `else`), and where the whole stands (a
//!   function's body, a builder's braces, a list's or an array's brackets).
//!
//! # What is held
//!
//! * **FCS reads the grid as that rule says**
//!   ([`assert_fcs_grants_the_grace_to_infix_only`]). In the holding
//!   statement's column, FCS's answer to a line whose lead is not infix is
//!   the same whatever the block's indent, and its answer to a line whose
//!   lead is infix changes exactly where the indent passes the operator's
//!   length and one. So every frame has cells either side of the rule for
//!   every sign.
//! * **No version reads a cell differently**: each parser's tree and errors
//!   are the same at every version, and neither parser warns on a cell. So a
//!   cell has one verdict.
//! * **Our parser against FCS, cell by cell.** The manifest lists, with its
//!   verdict and FCS's errors, every cell the two do not agree on: where one
//!   accepts and the other rejects, where both accept and the trees differ,
//!   and where both reject. It counts the grid's cells (`(grid)`), so the
//!   cells the two agree on are the rest. (Where both reject, the recovered
//!   trees are the recovery sweeps' to compare, not this grid's.)
//! * **The two differ by two defects and nowhere else**
//!   ([`assert_we_differ_by_the_two_defects_only`]):
//!     * #1590: our lex-filter grants the grace to a glued sign, which it
//!       takes for infix where FCS's has rewritten it
//!       ([`Cell::is_misread_as_infix`]). In the holding statement's column
//!       FCS accepts every such cell and we do not agree with it. Right of
//!       that column FCS rejects every one, and we accept some;
//!     * #951: the body of a `let` on a line right of the `let`
//!       ([`Cell::is_a_let_body_right_of_its_let`]), which FCS rejects
//!       (FS0010 and FS3118) and we accept, with FCS's tree. Where the line
//!       is also misread as infix we do not get that far.
//! * **What we make of a cell we misread is the line continuing the block**
//!   ([`assert_a_misread_line_is_read_as_continuing_the_block`]): `f -1` for
//!   `f` and then `-1`. On each such cell our parser answers as FCS answers
//!   the cell with its line indented past the block, rejecting where FCS
//!   rejects that text and building FCS's tree of it where FCS accepts. So
//!   wherever we accept a cell, our tree is one of two FCS builds.
//! * **The grid holds the text #1590's generated file shrinks to**
//!   ([`the_grid_holds_the_generated_file`]).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseDiagnostic, ParseOptions, parse_with_options};
use borzoi_oracle_harness::manifest::Manifest;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::fcs_record::read_fcs_record;
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_ast_batch_at, fcs_parse_had_errors, par_map};

/// The operators FCS's `rulesForBothSoftWhiteAndHardWhite` rewrites where
/// one is glued to the token after it.
const OPS: &[&str] = &["-", "+", "-.", "+.", "%", "%%", "&", "&&"];

/// Whether FCS's `isInfix` holds of `op`'s token: of each but the
/// `PERCENT_OP`s.
fn is_infix(op: &str) -> bool {
    !matches!(op, "%" | "%%")
}

/// The hole a form's operator goes in.
const HOLE: &str = "@";

/// How a sign is written before its operand.
struct Form {
    text: &'static str,
    /// Whether the sign is glued to its operand, so that FCS's lex-filter
    /// rewrites it.
    glued: bool,
}

const FORMS: &[Form] = &[
    Form {
        text: "@p",
        glued: true,
    },
    Form {
        text: "@1",
        glued: true,
    },
    Form {
        text: "@1.0",
        glued: true,
    },
    Form {
        text: "@ p",
        glued: false,
    },
];

/// The deepest a block is indented from the statement that holds it: one
/// column past the longest grace, that of a sign of two characters.
const MAX_INDENT: usize = 4;

/// A construct that opens a block on the line after it, with the line led
/// by a sign after the block.
struct Frame {
    name: &'static str,
    /// The text: `{I}` is the block's indent from the statement that holds
    /// it, `{L}` the line's, and `{LEAD}` the sign and its operand.
    template: &'static str,
    /// Whether the statement that holds the block is a `let`, whose body a
    /// line that ends the block is.
    holder_is_let: bool,
}

const fn frame(name: &'static str, template: &'static str) -> Frame {
    Frame {
        name,
        template,
        holder_is_let: false,
    }
}

const fn let_frame(name: &'static str, template: &'static str) -> Frame {
    Frame {
        name,
        template,
        holder_is_let: true,
    }
}

const FRAMES: &[Frame] = &[
    frame(
        "else",
        "let x () =\n  if c then e\n  else\n  {I}f\n  {L}{LEAD}\n",
    ),
    frame(
        "else, nested",
        "let x () =\n  if c then e\n  else\n  {I}if d then g\n  {I}else f\n  {L}{LEAD}\n",
    ),
    frame("then", "let x () =\n  if c then\n  {I}f\n  {L}{LEAD}\n"),
    frame(
        "match",
        "let x () =\n  match c with\n  | _ ->\n  {I}f\n  {L}{LEAD}\n",
    ),
    let_frame("let", "let x () =\n  let y =\n  {I}f\n  {L}{LEAD}\n"),
    frame("while", "let x () =\n  while c do\n  {I}f\n  {L}{LEAD}\n"),
    let_frame(
        "lambda",
        "let x () =\n  let g = fun () ->\n  {I}f\n  {L}{LEAD}\n",
    ),
    frame(
        "builder else",
        "let x () =\n  b { if c then return e\n      else\n      {I}return f\n      {L}{LEAD} }\n",
    ),
    frame(
        "builder else, nested",
        "let x () =\n  b { if c then return e\n      else\n      {I}if d then 'x'\n      {I}else return f\n      {L}{LEAD} }\n",
    ),
    frame(
        "list else",
        "let x () =\n  [ if c then yield e\n    else\n    {I}yield f\n    {L}{LEAD} ]\n",
    ),
    frame(
        "list else, nested",
        "let x () =\n  [ if c then yield e\n    else\n    {I}if d then yield g\n    {I}else yield f\n    {L}{LEAD} ]\n",
    ),
    frame(
        "array else",
        "let x () =\n  [| if c then yield e\n     else\n     {I}yield f\n     {L}{LEAD} |]\n",
    ),
];

/// One text of the grid.
#[derive(Clone, Copy)]
struct Cell {
    frame: usize,
    op: usize,
    form: usize,
    /// The block's indent from the statement that holds it.
    indent: usize,
    /// The line's, at most `indent`.
    column: usize,
}

impl Cell {
    fn op(&self) -> &'static str {
        OPS[self.op]
    }

    fn lead(&self) -> String {
        FORMS[self.form].text.replace(HOLE, self.op())
    }

    /// Whether FCS's offside rules see the line's first token as infix: a
    /// sign that is infix and that the lex-filter has not rewritten.
    fn lead_is_infix(&self) -> bool {
        !FORMS[self.form].glued && is_infix(self.op())
    }

    /// How far left of the block the line is.
    fn undent(&self) -> usize {
        self.indent - self.column
    }

    /// How far left of a block FCS lets the line be and continue it: its
    /// `infixTokenLength` and one where its offside rules see the lead as
    /// infix, and nothing otherwise.
    fn fcs_grace(&self) -> usize {
        if self.lead_is_infix() {
            self.op().len() + 1
        } else {
            0
        }
    }

    /// How far left our lex-filter lets it be: as FCS does, but of a sign
    /// that is infix however it is written.
    fn our_grace(&self) -> usize {
        if is_infix(self.op()) {
            self.op().len() + 1
        } else {
            0
        }
    }

    /// #1590: the line is where FCS's lex-filter ends the block and ours
    /// does not, past FCS's grace and within ours.
    fn is_misread_as_infix(&self) -> bool {
        (self.fcs_grace() + 1..=self.our_grace()).contains(&self.undent())
    }

    /// #951: FCS ends the block of a `let` at the line, so that the line is
    /// the `let`'s body, and the line is right of the `let`.
    fn is_a_let_body_right_of_its_let(&self) -> bool {
        FRAMES[self.frame].holder_is_let && self.column > 0 && self.undent() > self.fcs_grace()
    }

    /// The frame with the block at this cell's indent and the line at
    /// `line`, each counted from the statement that holds the block.
    fn text(&self, line: usize) -> String {
        format!(
            "module M\n{}",
            FRAMES[self.frame]
                .template
                .replace("{I}", &" ".repeat(self.indent))
                .replace("{L}", &" ".repeat(line))
                .replace("{LEAD}", &self.lead())
        )
    }

    fn source(&self) -> String {
        self.text(self.column)
    }

    /// The cell with its line a column right of the block, where the line
    /// continues the block's last expression whatever leads it.
    fn continued(&self) -> String {
        self.text(self.indent + 1)
    }

    fn key(&self) -> String {
        format!(
            "{} / {} / indent {} column {}",
            FRAMES[self.frame].name,
            self.lead(),
            self.indent,
            self.column
        )
    }
}

/// Every cell: the frames × the operators × the forms × the columns.
fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for frame in 0..FRAMES.len() {
        for op in 0..OPS.len() {
            for form in 0..FORMS.len() {
                for indent in 1..=MAX_INDENT {
                    for column in 0..=indent {
                        out.push(Cell {
                            frame,
                            op,
                            form,
                            indent,
                            column,
                        });
                    }
                }
            }
        }
    }
    out
}

/// Every language version, oldest first.
fn versions() -> Vec<LanguageVersion> {
    LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .collect()
}

/// How the two parsers' answers on one cell compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Agree,
    BothReject,
    FcsAcceptsWeReject,
    FcsAcceptsWeAcceptAnotherTree,
    FcsRejectsWeAcceptItsTree,
    FcsRejectsWeAcceptAnotherTree,
}

impl Verdict {
    fn name(self) -> &'static str {
        match self {
            Verdict::Agree => "agree",
            Verdict::BothReject => "fcs-rejects we-reject",
            Verdict::FcsAcceptsWeReject => "fcs-accepts we-reject",
            Verdict::FcsAcceptsWeAcceptAnotherTree => "fcs-accepts we-accept-another-tree",
            Verdict::FcsRejectsWeAcceptItsTree => "fcs-rejects we-accept-its-tree",
            Verdict::FcsRejectsWeAcceptAnotherTree => "fcs-rejects we-accept-another-tree",
        }
    }

    /// Whether the two parsers differ: one accepts what the other rejects,
    /// or both accept and build different trees.
    fn differs(self) -> bool {
        !matches!(self, Verdict::Agree | Verdict::BothReject)
    }
}

/// One cell at one version.
#[derive(PartialEq, Eq)]
struct Graded {
    /// The numbers of the errors FCS's parser reports, sorted, each once;
    /// empty when it accepts.
    fcs_errors: Vec<i64>,
    /// How many warnings FCS's parser reports.
    fcs_warnings: usize,
    /// The errors our parser reports, each with its span; empty when it
    /// accepts.
    our_errors: Vec<ParseDiagnostic>,
    /// How many warnings it reports.
    our_warnings: usize,
    /// FCS's normalised tree.
    fcs_tree: String,
    /// Ours.
    our_tree: String,
}

impl Graded {
    fn fcs_rejects(&self) -> bool {
        !self.fcs_errors.is_empty()
    }

    fn we_reject(&self) -> bool {
        !self.our_errors.is_empty()
    }

    fn verdict(&self) -> Verdict {
        match (
            self.fcs_rejects(),
            self.we_reject(),
            self.fcs_tree == self.our_tree,
        ) {
            (false, false, true) => Verdict::Agree,
            (false, false, false) => Verdict::FcsAcceptsWeAcceptAnotherTree,
            (false, true, _) => Verdict::FcsAcceptsWeReject,
            (true, true, _) => Verdict::BothReject,
            (true, false, true) => Verdict::FcsRejectsWeAcceptItsTree,
            (true, false, false) => Verdict::FcsRejectsWeAcceptAnotherTree,
        }
    }

    /// What FCS says of the cell: its errors, and its tree.
    fn fcs_answer(&self) -> (&[i64], &str) {
        (&self.fcs_errors, &self.fcs_tree)
    }

    /// The manifest value of a cell: the verdict, with FCS's errors.
    fn pin(&self) -> String {
        if !self.fcs_rejects() {
            return self.verdict().name().to_string();
        }
        let codes = self
            .fcs_errors
            .iter()
            .map(|n| format!("FS{n:04}"))
            .collect::<Vec<_>>()
            .join(",");
        self.verdict()
            .name()
            .replacen("fcs-rejects", &format!("fcs-rejects({codes})"), 1)
    }
}

/// `source` through FCS and our parser at `lang`.
fn grade(source: &str, lang: LanguageVersion) -> Graded {
    let mut tmp = tempfile::Builder::new()
        .prefix("Cell")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch_at(tmp.path(), &lang.to_string());
    let record = read_fcs_record(&json);
    let diagnostics = record["Diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics for {source:?} at {lang}: {json}"));
    let of_severity = |severity: &'static str| -> Vec<i64> {
        diagnostics
            .iter()
            .filter(|d| d["Severity"] == severity)
            .map(|d| d["ErrorNumber"].as_i64().expect("an error number"))
            .collect()
    };
    let (errors, warnings) = (of_severity("Error"), of_severity("Warning"));
    assert_eq!(
        errors.len() + warnings.len(),
        diagnostics.len(),
        "FCS has a diagnostic on {source:?} at {lang} that is neither an error nor a warning: {json}"
    );
    let fcs_errors: BTreeSet<i64> = errors.into_iter().collect();
    let fcs_warnings = warnings.len();
    assert_eq!(
        fcs_parse_had_errors(&json),
        !fcs_errors.is_empty(),
        "FCS's verdict on {source:?} at {lang} is not its errors: {json}"
    );
    let fcs = normalise_fcs_dump(&json);

    let parse = parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    Graded {
        fcs_errors: fcs_errors.into_iter().collect(),
        fcs_warnings,
        our_warnings: parse.warnings.len(),
        fcs_tree: format!("{fcs:?}"),
        our_tree: format!("{:?}", normalise_parse(&parse)),
        our_errors: parse.errors,
    }
}

/// FCS grants the grace to an infix lead and to no other. Of the cells whose
/// line is in the column of the statement that holds the block, which differ
/// only in the block's indent: FCS's answer to a lead that is not infix is one
/// answer, and its answers to an infix lead are two, one at the indents up to
/// the lead's grace and one at those past it.
fn assert_fcs_grants_the_grace_to_infix_only(cells: &[Cell], graded: &[Graded]) {
    // Of each frame's and lead's cells in the holding statement's column,
    // the indents FCS gives each answer at.
    type Answer<'a> = (&'a [i64], &'a str);
    type IndentsByAnswer<'a> = BTreeMap<Answer<'a>, Vec<usize>>;
    let mut indents: BTreeMap<(usize, usize, usize), (Cell, IndentsByAnswer<'_>)> = BTreeMap::new();
    for (cell, graded) in cells.iter().zip(graded) {
        if cell.column == 0 {
            let (_, by_answer) = indents
                .entry((cell.frame, cell.op, cell.form))
                .or_insert_with(|| (*cell, BTreeMap::new()));
            by_answer
                .entry(graded.fcs_answer())
                .or_default()
                .push(cell.indent);
        }
    }
    let mut failures = Vec::new();
    for (cell, by_answer) in indents.values() {
        let grace = cell.fcs_grace();
        assert!(
            grace < MAX_INDENT,
            "no indent is past {}'s grace",
            cell.op()
        );
        let alike: BTreeSet<Vec<usize>> = by_answer.values().cloned().collect();
        let expected: BTreeSet<Vec<usize>> =
            [(1..=grace).collect(), (grace + 1..=MAX_INDENT).collect()]
                .into_iter()
                .filter(|indents: &Vec<usize>| !indents.is_empty())
                .collect();
        if alike != expected {
            failures.push(format!(
                "{} / {}: one answer at each of the indents {alike:?}, not {expected:?}",
                FRAMES[cell.frame].name,
                cell.lead()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "FCS's reading of {} leads does not follow the grace:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}

/// Where our parser differs from FCS, and how:
///
/// * #1590, a cell [`Cell::is_misread_as_infix`]. In the holding statement's
///   column FCS accepts it and we differ; right of that column FCS rejects
///   it, and what we do is pinned;
/// * #951, any other cell [`Cell::is_a_let_body_right_of_its_let`]. FCS
///   rejects it with FS0010 and FS3118, and we accept it with FCS's tree;
/// * nowhere else.
fn assert_we_differ_by_the_two_defects_only(cells: &[Cell], graded: &[Graded]) {
    let failures: Vec<String> = cells
        .iter()
        .zip(graded)
        .filter(|(cell, graded)| {
            let verdict = graded.verdict();
            let as_expected = if cell.is_misread_as_infix() {
                if cell.column == 0 {
                    !graded.fcs_rejects() && verdict.differs()
                } else {
                    graded.fcs_rejects()
                }
            } else if cell.is_a_let_body_right_of_its_let() {
                verdict == Verdict::FcsRejectsWeAcceptItsTree && graded.fcs_errors == [10, 3118]
            } else {
                !verdict.differs()
            };
            !as_expected
        })
        .map(|(cell, graded)| format!("{}\t{}", cell.key(), graded.pin()))
        .collect();
    assert!(
        failures.is_empty(),
        "{} cells are not as the two defects say:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}

/// What our parser makes of a cell it misreads: the line as continuing the
/// block. On each such cell it answers as FCS answers the cell with its line
/// a column right of the block ([`Cell::continued`]): it rejects where FCS
/// rejects that text, and where FCS accepts it, ours accepts the cell and
/// builds the tree FCS builds for that text. So where we accept a cell, our
/// tree is FCS's of the cell or FCS's of the cell continued, and no other.
///
/// Our answer is the same at every version, so one version's FCS holds it.
fn assert_a_misread_line_is_read_as_continuing_the_block(
    cells: &[Cell],
    graded: &[Graded],
    lang: LanguageVersion,
) {
    let misread: Vec<usize> = (0..cells.len())
        .filter(|&i| cells[i].is_misread_as_infix())
        .collect();
    let continued = par_map(misread.len(), |n| {
        grade(&cells[misread[n]].continued(), lang)
    });
    let failures: Vec<String> = misread
        .iter()
        .zip(&continued)
        .filter(|&(&i, continued)| {
            let ours = &graded[i];
            let as_fcs_reads_it_continued = if continued.fcs_rejects() {
                ours.we_reject()
            } else {
                !ours.we_reject() && ours.our_tree == continued.fcs_tree
            };
            !as_fcs_reads_it_continued
        })
        .map(|(&i, continued)| {
            format!(
                "{}\t{}; continued, FCS {}",
                cells[i].key(),
                graded[i].pin(),
                if continued.fcs_rejects() {
                    "rejects"
                } else {
                    "accepts"
                }
            )
        })
        .collect();
    assert!(
        failures.is_empty(),
        "on {} of {} misread cells we do not answer as FCS answers the line continued:\n{}",
        failures.len(),
        misread.len(),
        failures.join("\n"),
    );
}

/// The text #1590's generated file shrinks to is a cell: a builder's `else`
/// whose block, two columns in, ends with an `if` and its `else`, before a
/// negative float in the builder's own column.
#[test]
fn the_grid_holds_the_generated_file() {
    let text = concat!(
        "module M\n",
        "let x () =\n",
        "  b { if c then return e\n",
        "      else\n",
        "        if d then 'x'\n",
        "        else return f\n",
        "      -1.0 }\n",
    );
    let holders: Vec<String> = cells()
        .iter()
        .filter(|cell| cell.source() == text)
        .map(Cell::key)
        .collect();
    assert_eq!(
        holders,
        ["builder else, nested / -1.0 / indent 2 column 0"],
        "the cells whose text is {text:?}"
    );
}

/// Every cell at every version: no version reads one differently and no
/// parser warns, FCS grants the grace to infix leads only, our parser
/// differs from FCS by the two known defects only, it reads a line it
/// misreads as continuing the block, and each cell the two do not agree on
/// is pinned.
///
/// The cost is 55,488 FCS requests: 5,376 cells at each of ten versions, and
/// the 1,728 misread cells continued. A run takes about 20 seconds at a load
/// average of 34 on 18 cores, and about 2 minutes at one of 300. It runs in
/// the ordinary suite, as `parser_diff_prefix_operator_grid` does with about
/// 13,700 requests of the same kind, and not as an ignored sweep: every
/// version of every cell is the claim, and a lex-filter change is graded by
/// it in the loop that makes the change.
#[test]
fn diff_leading_sign_grid() {
    let cells = cells();
    let versions = versions();
    let (&oldest, later) = versions.split_first().expect("a version");
    let graded = par_map(cells.len(), |i| grade(&cells[i].source(), oldest));
    let mut moved = Vec::new();
    for &lang in later {
        let at = par_map(cells.len(), |i| grade(&cells[i].source(), lang));
        for ((cell, first), now) in cells.iter().zip(&graded).zip(&at) {
            if first != now {
                moved.push(format!("{} at {lang}", cell.key()));
            }
        }
    }
    assert!(
        moved.is_empty(),
        "{} cells are read differently than at {oldest}:\n{}",
        moved.len(),
        moved.join("\n"),
    );
    let warned: Vec<String> = cells
        .iter()
        .zip(&graded)
        .filter(|(_, graded)| graded.fcs_warnings + graded.our_warnings > 0)
        .map(|(cell, graded)| {
            format!(
                "{}: FCS {}, ours {}",
                cell.key(),
                graded.fcs_warnings,
                graded.our_warnings
            )
        })
        .collect();
    assert!(
        warned.is_empty(),
        "{} cells draw a warning, which the verdicts do not hold:\n{}",
        warned.len(),
        warned.join("\n"),
    );
    assert_fcs_grants_the_grace_to_infix_only(&cells, &graded);

    assert_we_differ_by_the_two_defects_only(&cells, &graded);
    assert_a_misread_line_is_read_as_continuing_the_block(&cells, &graded, oldest);

    // The cells the two agree on are the grid's less the listed ones, so the
    // manifest counts the grid and not the verdicts.
    let listed: Vec<(String, String)> = cells
        .iter()
        .zip(&graded)
        .filter(|(_, graded)| graded.verdict() != Verdict::Agree)
        .map(|(cell, graded)| (cell.key(), graded.pin()))
        .collect();
    let agreed = graded
        .iter()
        .filter(|graded| graded.verdict() == Verdict::Agree)
        .count();
    assert_eq!(
        listed.len() + agreed,
        cells.len(),
        "each cell has one verdict"
    );
    let grid = ("(grid)".to_string(), format!("cells={}", cells.len()));
    let manifest = Manifest::from_keyed(std::iter::once(grid).chain(listed))
        .expect("one line for the grid and one per listed cell");
    check_manifest(
        "leading_sign_grid",
        &manifest,
        &regenerate("parser_diff_leading_sign_grid::"),
    );
}
