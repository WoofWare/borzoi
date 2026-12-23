//! Differential test (`parser::parse` vs FCS), and a test of the currency the
//! differential compares in: a path whose segments are each a name, the same
//! name in double backticks, an operator or active pattern name in
//! parentheses, or the `global` keyword, generated as a grid of those kinds ×
//! the positions of a path × the places a path is written (an expression, a
//! pattern, a type), at every language version.
//!
//! FCS's tree tells the kinds apart inside a `SynLongIdent`: an operator in
//! parentheses is its compiled name with `OriginalNotationWithParen` trivia
//! (`M.(+)` is `[M; op_Addition]`), an active pattern's name is its text with
//! `HasParenthesis`, and `global` is `` `global` `` with `OriginalNotation`;
//! the same text in double backticks is an identifier with no trivia
//! (``` M.``+`` ``` is `[M; +]`). A name in double backticks is the plain
//! name. The normalised tree spells a segment as a
//! [`Segment`](crate::common::normalised_ast::Segment), and this grid holds it
//! to that.
//!
//! # What is held
//!
//! * **The currency loses nothing FCS's tree holds.** At each version, two
//!   cells whose normalised FCS trees are equal have equal declarations in
//!   FCS's own tree, less ranges ([`syntax_of`]). A plain name and the same
//!   name in backticks are equal in both. The exception is pinned exactly,
//!   [`SYN_IDENT_CONFLATIONS`]: a lone name in a pattern is no path segment.
//! * **Our parser agrees with FCS.** The manifest pins each cell's verdict on
//!   each side at every version, and FCS's normalised tree where both accept;
//!   no cell both accept has differing trees.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_oracle_harness::manifest::Manifest;
use serde_json::Value;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::fcs_record::read_fcs_record;
use crate::common::normalised_ast::{NormalisedRoot, normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_ast_batch_at, fcs_parse_had_errors, par_map};
use crate::parser_diff_prefix_operator_grid::{runs, syntax_of};

/// The hole a path goes in.
const HOLE: &str = "@";

/// Each kind of segment, spelled as a source writes it, beside the same text
/// in double backticks.
const SEGMENTS: &[&str] = &[
    "q",
    "``q``",
    "(+)",
    "``+``",
    "global",
    "``global``",
    "(|A|_|)",
    "``|A|_|``",
];

/// The positions a segment takes in a path: alone, first, last, and between
/// two names.
const SHAPES: &[&str] = &["@", "@.p", "M.@", "M.@.p"];

/// The places a path is written: an expression, a pattern, and a type.
const PLACES: &[&str] = &[
    "let x = @\n",
    "let y = match x with @ -> 0\n",
    "let x : @ = y\n",
];

/// Cells beside the grid: a lone operator applied infix, which FCS's tree
/// holds as a one-segment path with `OriginalNotation`, among them `mod`, the
/// operator spelled as a keyword, and the same text in backticks applied as a
/// function; and an active pattern's name as the member an assignment sets,
/// which FCS's tree holds as a `DotSet` or `DotNamedIndexedPropertySet` path.
const NEIGHBOURS: &[&str] = &[
    "let x = a + b\n",
    "let x = a mod b\n",
    "let x = (+) a b\n",
    "let x = ``+`` a b\n",
    "let x = ``mod`` a b\n",
    "let x = M.``mod``\n",
    "let x = (id 1).(|A|_|) <- 2\n",
    "let x = (id 1).``|A|_|`` <- 2\n",
    "let x = (id 1).(|A|_|) 0 <- 2\n",
    "let x = (id 1).``|A|_|`` 0 <- 2\n",
];

/// Every cell of the grid, each once.
fn cells() -> Vec<String> {
    let mut cells: BTreeSet<String> = NEIGHBOURS.iter().map(|cell| cell.to_string()).collect();
    for place in PLACES {
        for shape in SHAPES {
            for segment in SEGMENTS {
                cells.insert(place.replace(HOLE, &shape.replace(HOLE, segment)));
            }
        }
    }
    cells.into_iter().collect()
}

/// Every language version, oldest first.
fn versions() -> Vec<LanguageVersion> {
    LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .collect()
}

/// The first value of `v` whose case is `case`, in the order the record
/// lists it.
fn first_case<'a>(v: &'a Value, case: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => {
            if map.get("Case").and_then(Value::as_str) == Some(case) {
                return Some(v);
            }
            map.values().find_map(|v| first_case(v, case))
        }
        Value::Array(items) => items.iter().find_map(|v| first_case(v, case)),
        _ => None,
    }
}

/// The index of `decls` among `SynModuleOrNamespace`'s fields. The module's
/// own name is the file's, which differs from cell to cell.
const MODULE_DECLS: usize = 3;

/// One cell at one version.
struct Graded {
    /// The numbers of the errors FCS's parser reports, sorted, each once;
    /// empty when it accepts.
    fcs_errors: Vec<i64>,
    /// Whether our parser reports an error.
    we_reject: bool,
    /// Whether our normalised tree equals FCS's.
    same_tree: bool,
    /// FCS's normalised tree.
    fcs: NormalisedRoot,
    /// The declarations of FCS's own tree, as [`syntax_of`] keeps them.
    fcs_raw: String,
    /// Both normalised trees, for a failure's message.
    both: String,
}

impl Graded {
    fn fcs_rejects(&self) -> bool {
        !self.fcs_errors.is_empty()
    }

    /// The cell's manifest value: each side's verdict, and FCS's tree where
    /// ours is compared with it.
    fn pin(&self) -> String {
        let codes = self
            .fcs_errors
            .iter()
            .map(|n| format!("FS{n:04}"))
            .collect::<Vec<_>>()
            .join(",");
        match (self.fcs_rejects(), self.we_reject) {
            (false, false) => format!("agree: {:?}", self.fcs),
            (false, true) => format!("fcs-accepts we-reject: {:?}", self.fcs),
            (true, true) => format!("both-reject({codes})"),
            (true, false) => format!("fcs-rejects({codes}) we-accept"),
        }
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
    let fcs_errors: BTreeSet<i64> = record["Diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics for {source:?} at {lang}: {json}"))
        .iter()
        .filter(|d| d["Severity"] == "Error")
        .map(|d| d["ErrorNumber"].as_i64().expect("an error number"))
        .collect();
    assert_eq!(
        fcs_parse_had_errors(&json),
        !fcs_errors.is_empty(),
        "FCS's verdict on {source:?} at {lang} is not its errors: {json}"
    );
    let fcs_raw = first_case(&record["ParseTree"], "SynModuleOrNamespace")
        .map(|module| syntax_of(&module["Fields"][MODULE_DECLS]).to_string())
        .unwrap_or_else(|| panic!("FCS's tree of {source:?} at {lang} has no module"));
    let fcs = normalise_fcs_dump(&json);

    let parse = parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    // The normaliser reads only a tree our parser accepted.
    let we_reject = !parse.errors.is_empty();
    let ours = (!we_reject).then(|| normalise_parse(&parse));
    Graded {
        fcs_errors: fcs_errors.into_iter().collect(),
        we_reject,
        same_tree: ours.as_ref() == Some(&fcs),
        both: format!("ours: {ours:?}\n  fcs:  {fcs:?}"),
        fcs,
        fcs_raw,
    }
}

/// The currency loses nothing: two cells whose normalised FCS trees are equal
/// have equal declarations in FCS's own tree ([`syntax_of`]).
fn assert_currency_keeps_fcs_trees_apart(lang: LanguageVersion, cells: &[String], at: &[Graded]) {
    let mut by_normalised: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, graded) in at.iter().enumerate() {
        by_normalised
            .entry(format!("{:?}", graded.fcs))
            .or_default()
            .push(i);
    }
    let conflated: Vec<String> = by_normalised
        .values()
        .filter(|same| {
            same.iter()
                .map(|&i| at[i].fcs_raw.as_str())
                .collect::<BTreeSet<_>>()
                .len()
                > 1
        })
        .map(|same| {
            let texts: Vec<&str> = same.iter().map(|&i| cells[i].as_str()).collect();
            format!("{texts:?}")
        })
        .collect();
    let known: Vec<String> = SYN_IDENT_CONFLATIONS
        .iter()
        .map(|group| format!("{group:?}"))
        .collect();
    assert!(
        conflated == known,
        "at {lang} the normalised tree spells alike these groups of cells whose FCS trees differ, \
         where only {known:?} are expected:\n{}",
        conflated.join("\n"),
    );
}

/// The cells the currency spells alike although FCS's trees differ: a lone
/// operator or active pattern name in a pattern, which FCS reads as a
/// `SynPat.Named` whose `SynIdent` holds the trivia, against the same text in
/// double backticks. A name held in a `SynIdent` is not a path segment, so it
/// is left out of what this grid holds; the list is exact, so a currency that
/// comes to tell them apart fails here until it is emptied.
const SYN_IDENT_CONFLATIONS: &[&[&str]] = &[
    &[
        "let y = match x with (+) -> 0\n",
        "let y = match x with ``+`` -> 0\n",
    ],
    &[
        "let y = match x with (|A|_|) -> 0\n",
        "let y = match x with ``|A|_|`` -> 0\n",
    ],
];

/// Every cell at every version: the currency keeps FCS's trees apart, our
/// parser's tree is FCS's wherever both accept, and each cell's verdicts are
/// pinned.
#[test]
fn diff_path_segment_grid() {
    let cells = cells();
    let versions = versions();
    let mut failures = Vec::new();
    // Each cell's pin at each version, in `versions`' order.
    let mut pins: Vec<Vec<String>> = vec![Vec::new(); cells.len()];
    for &lang in &versions {
        let at = par_map(cells.len(), |i| grade(&cells[i], lang));
        assert_currency_keeps_fcs_trees_apart(lang, &cells, &at);
        for ((source, graded), pins) in cells.iter().zip(&at).zip(&mut pins) {
            if !graded.fcs_rejects() && !graded.we_reject && !graded.same_tree {
                failures.push(format!("{source:?} at {lang}\n  {}", graded.both));
            }
            pins.push(graded.pin());
        }
    }
    assert!(
        failures.is_empty(),
        "{} cells both parsers accept have different trees:\n{}",
        failures.len(),
        failures.join("\n"),
    );

    let entries = cells.iter().zip(&pins).flat_map(|(source, pins)| {
        let runs = runs(&versions, pins);
        let whole = runs.len() == 1;
        runs.into_iter().map(move |(first, last, pin)| {
            let key = match (whole, first == last) {
                (true, _) => format!("{source:?}"),
                (false, true) => format!("{source:?} at {first}"),
                (false, false) => format!("{source:?} at {first}..{last}"),
            };
            (key, pin)
        })
    });
    let manifest = Manifest::from_keyed(entries).expect("one line per cell and run of versions");
    check_manifest(
        "path_segment_grid",
        &manifest,
        &regenerate("parser_diff_path_segment_grid::"),
    );
}

/// Our normalised tree of `source` at the latest numbered version.
fn ours(source: &str) -> String {
    let parse = parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang: LanguageVersion::NUMBERED[LanguageVersion::NUMBERED.len() - 1],
        },
    );
    assert!(parse.errors.is_empty(), "{source:?}: {:?}", parse.errors);
    format!("{:?}", normalise_parse(&parse))
}

/// Our normaliser keeps an operator or `global` segment apart from the name
/// of the same spelling in double backticks, with no SDK.
#[test]
fn our_normalised_tree_keeps_notation_apart_from_a_quoted_name() {
    for (notation, quoted) in [
        ("let x = M.(+)\n", "let x = M.``+``\n"),
        ("let x = global.p\n", "let x = ``global``.p\n"),
    ] {
        assert_ne!(
            ours(notation),
            ours(quoted),
            "{notation:?} against {quoted:?}"
        );
    }
}
