//! Differential test (`parser::parse` vs FCS): two module-level declarations
//! in sequence, over every pair of declaration forms, the column the second
//! sits at relative to the first, and the body they share.
//!
//! FCS's `moduleDefns` (`pars.fsy:1273`) lets one definition follow another
//! with no separator between them (`moduleDefnOrDirective moduleDefns`), but
//! an expression needs one before whatever follows it (`declExpr topSeparators
//! moduleDefnsOrExpr`). Whether the lex filter puts a separator there depends
//! on the second declaration's column: aligned with the first it gets an
//! `OBLOCKSEP`, deeper it gets none, and shallower (inside a nested body) it
//! closes the first's block. An attribute list carries its own optional
//! separator (`attributeList: … GREATER_RBRACK opt_OBLOCKSEP`), so it may sit on
//! a line of its own at another column from the declaration it decorates. Each
//! cell is graded by [`assert_parse_verdicts_match`]: the verdicts, and the
//! trees where both accept. Nothing here hard-codes which cells FCS accepts.
//!
//! Every divergent cell is pinned in `tests/manifests/decl_sequence_grid.txt`,
//! and each must be one where `main`'s parser diverges too
//! (`decl_sequence_grid.base.txt`, from `tools/cst-grid-base.sh`), so a parser
//! change can only move cells towards FCS; #648 records the main families.
//! [`every_declaration_pair_streams`] grades the same cells' lex-filter
//! streams, where an agreeing verdict can hide a divergence.

use crate::common::{assert_accepting_reading_agrees, assert_parse_verdicts_and_accepting_match};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Declarations, one `(column offset, text)` per source line, the offset
/// relative to the declaration's column. An attribute list may sit on its own
/// line deeper or shallower than the declaration it decorates.
const DECLS: &[&[(isize, &str)]] = &[
    &[(0, "let x = 1")],
    &[(0, "let f () ="), (4, "1")],
    &[(0, "open System")],
    &[(0, "type T = int")],
    &[(0, "type U ="), (4, "| A"), (4, "| B")],
    &[(0, "exception E")],
    &[(0, "module N = let y = 2")],
    &[(0, "module N ="), (4, "let y = 2")],
    &[(0, "[<AutoOpen>]"), (0, "module N = let y = 2")],
    &[(1, "[<AutoOpen>]"), (0, "module N = let y = 2")],
    &[(0, "[<AutoOpen>]"), (1, "module N = let y = 2")],
    &[(0, "[<Literal>]"), (0, "let L = 1")],
    &[(1, "[<Literal>]"), (0, "let L = 1")],
    &[(0, "[<Literal>] let L = 1")],
    &[(0, "let x = 1 in ()")],
    &[(0, "let x = 1 in")],
    &[(0, "type T = class end")],
    &[(0, "type T with"), (4, "member x.M = 1")],
    &[(0, "exception E with"), (4, "member x.M = 1")],
    &[(0, "module N = begin let y = 1 end")],
    &[(0, "extern int f(int x)")],
    &[(0, "#nowarn \"44\"")],
    &[(0, "do ()")],
    &[(0, "printfn \"x\"")],
    &[(0, "[<assembly: A>] ()")],
    &[(0, "[<assembly: A>] do ()")],
    &[(0, "[<assembly: A>] let x = 1 in ()")],
    // A definition with debris after it, which FCS recovers from only at a
    // separator.
    &[(0, "open System x")],
    &[(0, "open System )")],
    &[(0, "open System and")],
    &[(0, "open type System.String")],
];

/// A body to hold the two declarations: its header, and the column its
/// declarations start at.
const BODIES: &[(&str, usize)] = &[
    ("", 0),
    ("module M\n", 0),
    ("namespace N\n", 0),
    ("module M =\n", 4),
];

/// The second declaration's column relative to the first's, or `None` for the
/// same line (after a single space).
const OFFSETS: &[Option<isize>] = &[None, Some(-1), Some(0), Some(1), Some(4)];

/// `decl`'s lines with the declaration at column `col`, or `None` when a line
/// would fall left of column 0.
fn render(decl: &[(isize, &str)], col: usize) -> Option<String> {
    let mut out = String::new();
    for &(offset, text) in decl {
        out.push_str(&" ".repeat(col.checked_add_signed(offset)?));
        out.push_str(text);
        out.push('\n');
    }
    Some(out)
}

pub fn cells() -> Vec<String> {
    let mut out = Vec::new();
    for &(header, col) in BODIES {
        for &first in DECLS {
            for &second in DECLS {
                // A namespace takes no expressions or `let`s.
                if header.starts_with("namespace") && (is_value(first) || is_value(second)) {
                    continue;
                }
                for &offset in OFFSETS {
                    let Some(first_src) = render(first, col) else {
                        continue;
                    };
                    let second_src = match offset {
                        // Same line: a one-line declaration after a one-line one.
                        None if first.len() == 1 && second.len() == 1 => {
                            format!(" {}\n", second[0].1)
                        }
                        None => continue,
                        Some(o) => {
                            let Some(c) = col.checked_add_signed(o) else {
                                continue;
                            };
                            let Some(s) = render(second, c) else {
                                continue;
                            };
                            s
                        }
                    };
                    let mut source = String::from(header);
                    source.push_str(&first_src);
                    if offset.is_none() {
                        source.pop();
                    }
                    source.push_str(&second_src);
                    out.push(source);
                }
            }
        }
    }
    out
}

/// A declaration a namespace does not take.
fn is_value(decl: &[(isize, &str)]) -> bool {
    let head = decl.last().map_or("", |&(_, text)| text);
    head.starts_with("let ")
        || head.starts_with("do ")
        || head.starts_with("printfn")
        || head.starts_with("[<assembly")
}

#[test]
fn every_declaration_pair_in_every_layout() {
    use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
    use borzoi_oracle_harness::manifest::Manifest;
    let mut total = 0;
    let mut accepted = 0;
    let mut wins = 0;
    let mut divergent = Vec::new();
    for source in cells() {
        total += 1;
        let won = std::cell::Cell::new(false);
        let graded =
            catch_unwind_silent(|| assert_parse_verdicts_and_accepting_match(&source, &won));
        if won.get() {
            wins += 1;
        }
        match graded {
            Ok(verdict) => {
                if verdict {
                    accepted += 1;
                }
            }
            Err(_) => {
                // Only the differential's own verdict and tree mismatches are
                // divergences to pin; any other panic (the parser's, or the
                // harness's) is a failure of its own, never hidden behind a
                // pinned cell.
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                assert!(
                    message.contains("parse-verdict divergence for")
                        || message.contains("AST divergence for source"),
                    "{source:?} panicked outside the differential: {message}"
                );
                divergent.push(format!("{source:?}"));
            }
        }
    }
    eprintln!("decl_sequence_grid: the accepting reading wins on {wins} of {total} cells");
    let actual = Manifest::from_entries(divergent.clone()).expect("one line per cell");
    check_manifest(
        "decl_sequence_grid",
        &actual,
        &regenerate("parser_diff_decl_sequence_grid::"),
    );
    check_no_worse_than_base("decl_sequence_grid", &divergent, &[]);
    // All-accept or all-reject would pass every cell while testing nothing.
    assert!(
        accepted > 0 && accepted < total,
        "{accepted} of {total} cells accepted: the grid has degenerated"
    );
}

/// The same cells graded one level down: our lex-filter's token stream and
/// FS0058s against the stream FCS's parser reads, at the default language
/// version. A verdict that agrees with FCS on a different stream agrees by
/// accident, and is a lex-filter defect a parser change can expose; a
/// stream divergence is local and exact where the verdict is neither. Each
/// divergent cell is pinned, keyed by its source, in
/// `tests/manifests/decl_sequence_grid_streams.txt` (`stream@<i>` at the first
/// differing token, or `fs0058`), and under the filter's FCS layout
/// ([`borzoi_cst::lexfilter::Layout::Fcs`]), graded against the same FCS
/// reply, in `decl_sequence_grid_streams_fcs.txt`. Ignored for its cost (one
/// FCS round trip per cell for the stream and one for the diagnostics); CI
/// runs it. The cells are independent, so they are graded on every core (and
/// every child of the two `fcs-dump` pools), and come back in cell order.
#[test]
#[ignore]
fn every_declaration_pair_streams() {
    use crate::common::corpus_manifest::{check_manifest, regenerate_ignored};
    use crate::common::{filtered_stream_divergences, par_map};
    use borzoi_oracle_harness::manifest::Manifest;
    let cells = cells();
    let graded = par_map(cells.len(), |i| {
        let source = &cells[i];
        let (recovering, fcs) = filtered_stream_divergences(source);
        let key = format!("{source:?}");
        (
            recovering.map(|how| (key.clone(), how)),
            fcs.map(|how| (key, how)),
        )
    });
    let (recovering, fcs): (Vec<_>, Vec<_>) = graded.into_iter().unzip();
    for (name, divergent) in [
        ("decl_sequence_grid_streams", recovering),
        ("decl_sequence_grid_streams_fcs", fcs),
    ] {
        let actual =
            Manifest::from_keyed(divergent.into_iter().flatten()).expect("one entry per cell");
        check_manifest(
            name,
            &actual,
            &regenerate_ignored("parser_diff_decl_sequence_grid"),
        );
    }
}

/// The same cells graded at the parser's input: the terminal stream
/// `borzoi_cst::parser::fsyacc::terminals` rebuilds from ours against the one
/// FCS's parser reads (`crate::fsyacc_terminals`). Each divergent cell is
/// pinned in `tests/manifests/fsyacc_terminals_grid.txt` with its first
/// differing terminal and FCS's verdict, and must be one whose lex-filter
/// stream already differs: at a token of ours no later in the source than
/// the terminal of ours where the terminal streams part, unless either
/// side's terminal there is a `*_COMING_SOON` or `*_IS_HERE` copy, which the
/// lex-filter stream does not hold. So the adaptor adds no divergence of
/// its own, in a terminal the lex-filter stream holds, before the lex
/// filter's. Ignored
/// for its cost, like [`every_declaration_pair_streams`], whose sweep step
/// runs it.
#[test]
#[ignore]
fn every_declaration_pair_streams_fcs_terminals() {
    use crate::common::corpus_manifest::{check_manifest, regenerate_ignored};
    use crate::common::{filtered_stream_divergence_start, par_map, terminal_divergence_at};
    use borzoi_oracle_harness::manifest::Manifest;
    let cells = cells();
    let graded: Vec<Option<(String, String, Option<String>)>> = par_map(cells.len(), |i| {
        let source = &cells[i];
        let (how, terminal_start) = terminal_divergence_at(source)?;
        // A `*_COMING_SOON` or `*_IS_HERE` copy has no place in the
        // lex-filter stream, which drops them, so a divergence there is the
        // lex filter's however late its own stream parts.
        let at_a_copy = how.contains("_COMING_SOON") || how.contains("_IS_HERE");
        let unexplained = match filtered_stream_divergence_start(source) {
            Some(_) if at_a_copy => None,
            Some(stream_start) if stream_start <= terminal_start => None,
            Some(stream_start) => Some(format!(
                "{source:?}: its terminals part at {terminal_start}, its lex-filter streams at {stream_start}"
            )),
            None => Some(format!("{source:?}: its lex-filter streams agree")),
        };
        Some((
            format!("{source:?}"),
            crate::fsyacc_terminals::pin(source, how),
            unexplained,
        ))
    });
    let mut pinned = Vec::new();
    let mut unexplained = Vec::new();
    for (key, value, why) in graded.into_iter().flatten() {
        pinned.push((key, value));
        unexplained.extend(why);
    }
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    check_manifest(
        "fsyacc_terminals_grid",
        &actual,
        &regenerate_ignored("parser_diff_decl_sequence_grid"),
    );
    assert!(
        unexplained.is_empty(),
        "{} cells' terminal streams differ from FCS's before their lex-filter streams do:\n{}",
        unexplained.len(),
        unexplained.join("\n")
    );
}

/// First declarations of the three-declaration grid, one `(column offset,
/// text)` per source line as in [`DECLS`]. The last three are unfinished.
const THIRD_FIRSTS: &[&[(isize, &str)]] = &[
    &[(0, "open System")],
    &[(0, "type T = int")],
    &[(0, "type U ="), (4, "| A"), (4, "| B")],
    &[(0, "exception E")],
    &[(0, "module N = let y = 2")],
    &[(0, "[<AutoOpen>]"), (0, "module N ="), (4, "let y = 2")],
    &[(0, "[<Literal>] let L = 1")],
    &[(0, "let x = 1 in")],
    &[(0, "#I \"/tmp\"")],
    &[(0, "open")],
    &[(0, "type T =")],
    &[(0, "module N =")],
];

/// Second declarations of the three-declaration grid.
const THIRD_SECONDS: &[&[(isize, &str)]] = &[
    &[(0, "let x = 1")],
    &[(0, "let f () ="), (4, "1")],
    &[(0, "open System")],
    &[(0, "type T = int")],
    &[(0, "exception E")],
    &[(0, "module N = let y = 2")],
    &[(0, "[<AutoOpen>]"), (0, "module N = let y = 2")],
    &[(0, "[<Literal>] let L = 1")],
    &[(0, "#I \"/tmp\"")],
    &[(0, "let x = 1 in ()")],
];

/// Third declarations of the three-declaration grid, each one line.
const THIRD_THIRDS: &[&str] = &[
    "let z = 0",
    "open System.IO",
    "type V = int",
    "module P = let q = 3",
    "()",
];

/// The bodies of the three-declaration grid: header and declaration column.
const THIRD_BODIES: &[(&str, usize)] =
    &[("module M\n", 0), ("module M =\n", 4), ("namespace N\n", 0)];

/// The second declaration's column relative to the first's, or `None` for the
/// same line; `-1` only inside the nested body.
const THIRD_OFFSETS: &[Option<isize>] = &[None, Some(-1), Some(1), Some(4)];

/// Whether a source line is a `let` or an expression, which a namespace does
/// not take.
fn third_is_value(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("let ") || line.starts_with("[<Literal>] let") || line == "()"
}

/// The cells of the three-declaration grid: each first and second
/// declaration, the second at each offset, and a third at the body's column
/// and at the second's.
fn third_cells() -> Vec<String> {
    let mut out = Vec::new();
    for &(header, col) in THIRD_BODIES {
        let namespace = header.starts_with("namespace");
        for &first in THIRD_FIRSTS {
            for &second in THIRD_SECONDS {
                // A declaration's own lines are those at its column; a
                // nested module's indented `let` is not one.
                if namespace
                    && first
                        .iter()
                        .chain(second)
                        .any(|&(offset, text)| offset == 0 && third_is_value(text))
                {
                    continue;
                }
                for &offset in THIRD_OFFSETS {
                    if offset == Some(-1) && col == 0 {
                        continue;
                    }
                    let Some(first_src) = render(first, col) else {
                        continue;
                    };
                    let mut source = String::from(header);
                    source.push_str(&first_src);
                    let second_col = match offset {
                        None => {
                            if first.len() != 1 || second.len() != 1 {
                                continue;
                            }
                            source.pop();
                            let line_start = source.rfind('\n').map_or(0, |i| i + 1);
                            let second_col = source.len() - line_start + 1;
                            source.push(' ');
                            source.push_str(second[0].1);
                            source.push('\n');
                            second_col
                        }
                        Some(o) => {
                            let Some(c) = col.checked_add_signed(o) else {
                                continue;
                            };
                            let Some(s) = render(second, c) else {
                                continue;
                            };
                            source.push_str(&s);
                            // The declaration's own column, not its
                            // attribute list's.
                            c
                        }
                    };
                    let mut third_cols = vec![col];
                    if second_col != col {
                        third_cols.push(second_col);
                    }
                    for &third in THIRD_THIRDS {
                        if namespace && third_is_value(third) {
                            continue;
                        }
                        for &third_col in &third_cols {
                            let mut cell = source.clone();
                            cell.push_str(&" ".repeat(third_col));
                            cell.push_str(third);
                            cell.push('\n');
                            out.push(cell);
                        }
                    }
                }
            }
        }
    }
    out
}

/// How our parse of `source` diverges from FCS's: `we-reject` (FCS accepts),
/// `we-accept` (FCS rejects) or `tree` (both accept, with different trees);
/// `None` when they agree. With it, whether the accepting reading won, graded
/// by [`assert_accepting_reading_agrees`] against the same FCS record.
fn parse_divergence_kind(source: &str) -> (Option<&'static str>, bool) {
    use crate::common::{fcs_ast_batch, fcs_parse_had_errors, normalised_ast};
    use std::io::Write as _;
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let won = assert_accepting_reading_agrees(source, &json);
    let parse = borzoi_cst::parser::parse(source);
    let kind = match (parse.errors.is_empty(), fcs_parse_had_errors(&json)) {
        (false, false) => Some("we-reject"),
        (true, true) => Some("we-accept"),
        (false, true) => None,
        (true, false) => {
            let fcs = normalised_ast::normalise_fcs_dump(&json);
            let rust = normalised_ast::normalise_parse(&parse);
            (rust != fcs).then_some("tree")
        }
    };
    (kind, won)
}

/// Three module-level declarations in a row: a third declaration after each
/// adjacent pair of a narrower set of forms, at the body's column and at the
/// second's. FCS accepts a definition after a definition with no separator,
/// but an expression only after a separator, so the pair alone does not
/// decide whether the third parses. Every cell where we diverge from FCS is
/// pinned with its kind in `tests/manifests/decl_sequence_third.txt`, and
/// each must be a cell where `main`'s parser diverges too
/// (`decl_sequence_third.base.txt`, from `tools/cst-grid-base.sh`). The cells
/// are independent, so they are graded on every core.
#[test]
fn every_declaration_triple_in_every_layout() {
    use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
    use crate::common::par_map;
    use borzoi_oracle_harness::manifest::Manifest;
    let cells = third_cells();
    let graded: Vec<(Option<&'static str>, bool)> = par_map(cells.len(), |i| {
        let source = &cells[i];
        catch_unwind_silent(|| parse_divergence_kind(source)).unwrap_or_else(|_| {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            panic!("{source:?} panicked while graded: {message}")
        })
    });
    let divergent: Vec<(String, String)> = cells
        .iter()
        .zip(&graded)
        .filter_map(|(source, (kind, _))| Some((format!("{source:?}"), (*kind)?.to_owned())))
        .collect();
    let keys: Vec<String> = divergent.iter().map(|(k, _)| k.clone()).collect();
    let actual = Manifest::from_keyed(divergent).expect("one entry per cell");
    check_manifest(
        "decl_sequence_third",
        &actual,
        &regenerate("parser_diff_decl_sequence_grid::"),
    );
    check_no_worse_than_base("decl_sequence_third", &keys, &[]);
    // Cells later stages are graded on: the pair FCS accepts alone, with a
    // third after a separator; the pair both reject (FS0058 at the `let`);
    // and an expression after a directive, which FCS rejects. Checked after
    // the base file is written, so `tools/cst-grid-base.sh` writes it over
    // any parser.
    for (cell, kind) in [
        (
            "module M\nopen System\n    type T = int\nlet z = 0\n",
            Some("we-reject"),
        ),
        ("module M\ntype T = int\n let x = 1\nlet z = 0\n", None),
        ("module M\nopen System\n    #I \"/tmp\"\n    ()\n", None),
    ] {
        let i = cells.iter().position(|c| c == cell);
        let i = i.unwrap_or_else(|| panic!("{cell:?} is not a cell of the grid"));
        if let Some(kind) = kind {
            assert_eq!(graded[i].0, Some(kind), "{cell:?}");
        }
    }
    let agreeing = graded.iter().filter(|(k, _)| k.is_none()).count();
    let wins = graded.iter().filter(|(_, won)| *won).count();
    eprintln!(
        "decl_sequence_third: the accepting reading wins on {wins} of {} cells",
        cells.len()
    );
    assert!(
        agreeing > 0 && !keys.is_empty(),
        "{agreeing} of {} cells agree: the grid has degenerated",
        cells.len()
    );
}
