//! FCS's module-level declarations read off FsYacc's engine
//! (`borzoi_cst::parser::fsyacc::units`) against the ones FCS's tree holds
//! (`common::recovery::fcs_units`): every unit the engine keeps is one of
//! FCS's, by kind, enclosing modules and start, and every one of FCS's is a
//! unit the engine keeps. Starts are compared at the first significant token
//! at or after them (FCS widens a range over an XML doc comment); a unit
//! FCS starts at the body of an unclosed `begin` matches the engine's unit
//! whose first token is that `begin`.

use std::collections::{BTreeMap, HashSet};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::fsyacc::engine;
use borzoi_cst::parser::fsyacc::tables::IMPLEMENTATION_FILE_START_STATE;
use borzoi_cst::parser::fsyacc::terminals::{Terminal, terminals};
use borzoi_cst::parser::fsyacc::units::{self, Scope, Unit};
use borzoi_cst::tokens::{RawKind, lex_full_trivia_at};

use crate::common::recovery::{self, fcs_units};

/// The engine's units for `source`, and the terminals they index.
pub fn engine_units(source: &str) -> (Vec<Unit>, Vec<Terminal>) {
    let terminals = terminals(source, LanguageVersion::DEFAULT);
    let names: Vec<&str> = terminals.iter().map(|t| t.name).collect();
    let input: Vec<u16> = names
        .iter()
        .map(|n| engine::tag(n).expect("a terminal"))
        .collect();
    let run = engine::run(&input, IMPLEMENTATION_FILE_START_STATE);
    (units::units(&run, &names), terminals)
}

/// A unit's place, comparable across the two sides: its enclosing modules
/// (a nested one by the start of its first token), its start (the ordinal of
/// a namespace or top-level module), and its kind.
pub type Key = (Vec<(bool, usize)>, usize, String);

/// The start of the first significant token at or after `at`, or `at`
/// past the last one.
fn first_token(starts: &[usize], at: usize) -> usize {
    starts
        .get(starts.partition_point(|&s| s < at))
        .copied()
        .unwrap_or(at)
}

/// Where the two sides' units for `source` differ: FCS's units the engine
/// does not keep (`missing`), and units it keeps that FCS lacks (`extra`).
pub fn unit_differences(source: &str, fcs_json: &str) -> (Vec<String>, Vec<String>) {
    let raw = lex_full_trivia_at(source, &HashSet::new(), LanguageVersion::DEFAULT).tokens;
    let starts: Vec<usize> = (0..raw.len())
        .filter(|&i| match raw.kind(i) {
            RawKind::Lexed(k) => !RawKind::Lexed(k).is_trivia(),
            RawKind::UnterminatedString | RawKind::UnterminatedComment | RawKind::UnknownToken => {
                true
            }
            _ => false,
        })
        .map(|i| raw.span(i).start)
        .collect();
    let (ours, terminals) = engine_units(source);
    let at = |i: usize| first_token(&starts, terminals[i].span.start);
    let engine_key = |u: &Unit| -> Key {
        let scope = u
            .scope
            .iter()
            .map(|s| match *s {
                Scope::Module(i) => (false, i),
                Scope::Nested(i) => (true, at(i)),
            })
            .collect();
        let start = if u.kind == "Module" {
            u.first
        } else {
            at(u.first)
        };
        (scope, start, u.kind.to_string())
    };
    let fcs: Vec<Key> = fcs_units(fcs_json, source)
        .iter()
        .map(|u| {
            let scope = u
                .key
                .scope
                .iter()
                .map(|s| match *s {
                    recovery::Scope::Module(i) => (false, i),
                    recovery::Scope::Nested(at) => (true, first_token(&starts, at)),
                })
                .collect();
            let start = if u.key.kind == "Module" {
                u.key.start
            } else {
                first_token(&starts, u.key.start)
            };
            (scope, start, u.key.kind.clone())
        })
        .collect();
    let kept: Vec<&Unit> = ours.iter().filter(|u| u.kept).collect();
    let engine: Vec<Key> = kept
        .iter()
        .map(|u| {
            // An unclosed `begin`: FCS starts the declaration at its body.
            let key = engine_key(u);
            if u.kind != "Module" && terminals[u.first].name == "BEGIN" && u.first < u.last {
                let mut moved = key.clone();
                moved.1 = at(u.first + 1);
                if fcs.contains(&moved) && !fcs.contains(&key) {
                    return moved;
                }
            }
            key
        })
        .collect();
    // Each side's units as a multiset, so a unit counted twice shows.
    let count = |keys: &[Key]| -> BTreeMap<Key, usize> {
        let mut counts = BTreeMap::new();
        for k in keys {
            *counts.entry(k.clone()).or_insert(0) += 1;
        }
        counts
    };
    let (fcs_counts, engine_counts) = (count(&fcs), count(&engine));
    let less = |a: &BTreeMap<Key, usize>, b: &BTreeMap<Key, usize>| -> Vec<String> {
        a.iter()
            .flat_map(|(k, &n)| {
                let extra = n.saturating_sub(b.get(k).copied().unwrap_or(0));
                std::iter::repeat_n(format!("{}@{}", k.2, k.1), extra)
            })
            .collect()
    };
    (
        less(&fcs_counts, &engine_counts),
        less(&engine_counts, &fcs_counts),
    )
}

/// Why `source`'s units differ from FCS's record `fcs_json`, or `None`
/// when they agree: `uncertain` when the engine passed a reduction that may
/// raise on parsed values (`Run::uncertain_from`), `unexplained` otherwise,
/// then the missing and extra units.
pub fn pin(source: &str, fcs_json: &str) -> Option<String> {
    let (missing, extra) = unit_differences(source, fcs_json);
    if missing.is_empty() && extra.is_empty() {
        return None;
    }
    let terminals = terminals(source, LanguageVersion::DEFAULT);
    let input: Vec<u16> = terminals
        .iter()
        .map(|t| engine::tag(t.name).expect("a terminal"))
        .collect();
    let run = engine::run(&input, IMPLEMENTATION_FILE_START_STATE);
    let reason = if run.uncertain_from.is_some() {
        "uncertain"
    } else {
        "unexplained"
    };
    Some(format!(
        "{reason} missing({}) extra({})",
        missing.join(" "),
        extra.join(" ")
    ))
}

/// `source`'s unit differences, read against FCS.
fn differences(source: &str) -> (Vec<String>, Vec<String>) {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    unit_differences(source, &crate::common::fcs_ast_batch(tmp.path()))
}

/// Sources that need recovery, from #1493 and the plan's first test, and
/// module abbreviations, which no grid holds (FCS reads `module M = A.B`,
/// indented or with a `;` after it, as an abbreviation, but two lines of
/// names, or one name applied to another, as a module of expressions). The
/// first two are outside the claim: our lex filter writes an `ODECLEND`
/// where FCS's parser reads `LET` (the deeper `let`), so the engine reads
/// another stream; they are listed so that a lex-filter fix moves them in.
/// So are the last two, abbreviations `is_abbreviation` does not recognise:
/// an operator's name in the path, and a path before an error that leaves no
/// declaration.
#[test]
fn recovered_declarations_are_fcs_s() {
    for (source, divergence) in [
        (
            "module M\nlet x = a\n  let y = 1\nlet z = 2\n",
            "terminal@33 ours ODECLEND fcs LET",
        ),
        (
            "module M =\n    let a = 1\n      let b = 2\n  let c = 2\n",
            "terminal@34 ours ODECLEND fcs LET",
        ),
    ] {
        assert_eq!(
            crate::common::terminal_divergence(source).as_deref(),
            Some(divergence)
        );
    }
    for source in [
        "module M = System.Collections\n",
        "module M =\n    System.Collections\n",
        "module M = global.System\n",
        "module M =\n    System.Collections;\n",
        "module M =\n    A.B.\n",
        "module M =\n    A\n    B\n",
        "module M = A B\n",
        "module M =\n    A.B C\n",
        "let a = 1\n    do ()\n    let c = 2\n",
        "let x = 1\ntype T = int\nmodule N =\n    let y = 2\nopen System\n",
    ] {
        assert_eq!(
            crate::common::terminal_divergence(source),
            None,
            "{source:?}"
        );
        let (missing, extra) = differences(source);
        assert!(
            missing.is_empty() && extra.is_empty(),
            "{source:?}: FCS's units missing {missing:?}, extra {extra:?}"
        );
    }
    for (source, expr) in [
        ("module M = A.(+)\n", "Expr@11"),
        ("module M =\n    A.B\n    private\n", "Expr@15"),
    ] {
        assert_eq!(
            crate::common::terminal_divergence(source),
            None,
            "{source:?}"
        );
        let (missing, extra) = differences(source);
        assert_eq!(missing, ["ModuleAbbrev@0"], "{source:?}");
        assert_eq!(extra, ["NestedModule@0", expr], "{source:?}");
    }
}

/// The share of graded sources whose units disagree with FCS's for no
/// named reason above which the plan stops at this stage (its go or no-go).
pub const NO_GO_SHARE: f64 = 0.01;

/// The units over the operand-less-yield, unclosed-`begin`,
/// bracket-leftovers and declaration-sequence grids. A cell whose terminal
/// stream is not FCS's is outside the claim and pinned with where; a cell
/// whose units differ is pinned with [`pin`]'s reason, in
/// `tests/manifests/fsyacc_units.txt`. At most [`NO_GO_SHARE`] of the cells
/// with equal streams may differ for no named reason.
#[test]
fn units_over_the_recovery_grids() {
    use crate::common::corpus_manifest::{check_manifest, regenerate};
    use crate::common::{fcs_ast_batch, par_map, terminal_divergence};
    use borzoi_oracle_harness::manifest::Manifest;
    let mut cells: Vec<String> = crate::parser_diff_operandless_yield_grid::position_cells();
    cells.extend(crate::parser_diff_operandless_yield_grid::context_cells());
    cells.extend(
        crate::parser_diff_unclosed_begin_grid::cells()
            .into_iter()
            .map(|(source, _)| source),
    );
    cells.extend(
        crate::parser_diff_recovery::bracket_leftover_cells()
            .into_iter()
            .map(|(source, ..)| source),
    );
    cells.extend(crate::parser_diff_decl_sequence_grid::cells());
    cells.sort();
    cells.dedup();
    let graded: Vec<(String, Option<String>, bool)> = par_map(cells.len(), |i| {
        let source = &cells[i];
        let key = format!("{source:?}");
        if let Some(how) = terminal_divergence(source) {
            return (key, Some(format!("stream {how}")), false);
        }
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        (key, pin(source, &fcs_ast_batch(tmp.path())), true)
    });
    let equal_streams = graded.iter().filter(|(_, _, equal)| *equal).count();
    let unexplained = graded
        .iter()
        .filter(|(_, why, _)| why.as_deref().is_some_and(|w| w.starts_with("unexplained")))
        .count();
    let pinned: Vec<(String, String)> = graded
        .into_iter()
        .filter_map(|(key, why, _)| why.map(|w| (key, w)))
        .collect();
    eprintln!("{equal_streams} cells with FCS's stream, {unexplained} unexplained");
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    check_manifest("fsyacc_units", &actual, &regenerate("fsyacc_units::"));
    assert!(
        (unexplained as f64) <= NO_GO_SHARE * equal_streams as f64,
        "{unexplained} of {equal_streams} cells with FCS's stream disagree for no named reason: \
         more than the plan's go or no-go allows"
    );
}
