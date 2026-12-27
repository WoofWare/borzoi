//! FCS's module-level declarations read off FsYacc's engine
//! (`borzoi_cst::parser::fsyacc::units`), run over the terminals FCS's own lex
//! filter returns ([`crate::common::fcs_terminals_at`]), against the ones
//! FCS's tree holds (`common::recovery::fcs_units`): every unit the engine
//! keeps is one of FCS's, by kind, enclosing modules and start, and every one
//! of FCS's is a unit the engine keeps. Starts are compared in FCS's own
//! spans, at the start of the first terminal at or after them (FCS widens a
//! range over an XML doc comment); a unit FCS starts at the body of an
//! unclosed `begin` matches the engine's unit whose first token is that
//! `begin`.

// The units (`parser::fsyacc::units`) are behind the test-only
// `fsyacc-units` feature, which this crate's tests turn on. A revision that
// predates them has no such feature, so `tools/cst-grid-base.sh`, which
// compiles these tests against an older parser, compiles this group empty.
#![cfg(feature = "fsyacc-units")]

use std::collections::BTreeMap;
use std::path::Path;

use borzoi_cst::parser::fsyacc::engine::{self, Run};
use borzoi_cst::parser::fsyacc::tables::IMPLEMENTATION_FILE_START_STATE;
use borzoi_cst::parser::fsyacc::units::{self, Scope, Unit};

use crate::common::FcsTerminal;
use crate::common::recovery::{self, fcs_units};

/// The engine's run over the file at `path`, whose text is `source`, read
/// from the terminals FCS's lex filter returns for it; its units; and those
/// terminals, which the units index.
pub fn engine_units(path: &Path, source: &str) -> (Run, Vec<Unit>, Vec<FcsTerminal>) {
    let terminals = crate::common::fcs_terminals_at(
        path,
        source,
        &borzoi_cst::language_version::LanguageVersion::DEFAULT.to_string(),
    );
    let input: Vec<u16> = terminals
        .iter()
        .map(|t| u16::try_from(t.tag).expect("a terminal's tag fits the tables"))
        .collect();
    let run = engine::run(&input, IMPLEMENTATION_FILE_START_STATE, engine::STEP_LIMIT)
        .unwrap_or_else(|_| {
            panic!(
                "the engine took more than {} steps over {}: no verdict",
                engine::STEP_LIMIT,
                path.display()
            )
        });
    let names: Vec<&str> = terminals.iter().map(|t| t.name.as_str()).collect();
    let units = units::units(&run, &names);
    (run, units, terminals)
}

/// A unit's place, comparable across the two sides: its enclosing modules
/// (a nested one by the start of its first token), its start (the ordinal of
/// a namespace or top-level module), and its kind.
pub type Key = (Vec<(bool, usize)>, usize, String);

/// The start of the first terminal at or after `at`, or `at` past the last
/// one. `starts` is sorted.
fn first_token(starts: &[usize], at: usize) -> usize {
    starts
        .get(starts.partition_point(|&s| s < at))
        .copied()
        .unwrap_or(at)
}

/// Whether the terminal named `name` is one F#'s lex filter makes rather
/// than one of the source's tokens: the layout's blocks, separators and
/// ends (LexFilter.fs), the high-precedence markers, `EOF`, and the copies
/// it sends ahead of a token (`*_COMING_SOON`, whose token follows as
/// `*_IS_HERE`). Each takes a span it does not own.
fn is_layout(name: &str) -> bool {
    matches!(
        name,
        "OBLOCKBEGIN"
            | "OBLOCKEND"
            | "OBLOCKEND_IS_HERE"
            | "OBLOCKSEP"
            | "ODECLEND"
            | "OEND"
            | "ORIGHT_BLOCK_END"
            | "ODUMMY"
            | "ORESET"
            | "EOF"
    ) || name.starts_with("HIGH_PRECEDENCE_")
        || name.ends_with("_COMING_SOON")
}

/// `key` as `recovery::UnitKey`'s `Display` writes one: its enclosing
/// modules, then its kind and start.
fn show_key((scope, start, kind): &Key) -> String {
    let mut out = String::new();
    for &(nested, at) in scope {
        if nested {
            out.push_str(&format!("nested@{at}/"));
        } else {
            out.push_str(&format!("module[{at}]/"));
        }
    }
    out.push_str(&format!("{kind}@{start}"));
    out
}

/// Where the two sides' units for the file at `path`, whose text is
/// `source` and whose FCS record is `fcs_json`, differ: FCS's units the
/// engine does not keep (`missing`), and units it keeps that FCS lacks
/// (`extra`); and the engine's run.
pub fn unit_differences(
    path: &Path,
    source: &str,
    fcs_json: &str,
) -> (Vec<String>, Vec<String>, Run) {
    let (run, ours, terminals) = engine_units(path, source);
    // The starts of the source's own tokens: a terminal the lex filter
    // inserts for the layout takes a neighbour's span (a separator the span
    // of the XML comment before a `let`, say), so it would snap a start to a
    // place no token of the source has.
    let mut starts: Vec<usize> = terminals
        .iter()
        .filter(|t| !is_layout(&t.name))
        .map(|t| t.span.start)
        .collect();
    starts.sort_unstable();
    starts.dedup();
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
    let engine: Vec<Key> = ours
        .iter()
        .map(|u| {
            // An unclosed `begin`: FCS starts the declaration at its body,
            // and a body that opens with another unclosed `begin` at that
            // one's body, and so on. Each `begin` the unit opens with is
            // followed, and the first body FCS starts a declaration at is
            // taken, where FCS starts none at the unit's own start.
            let key = engine_key(u);
            if u.kind == "Module" || fcs.contains(&key) {
                return key;
            }
            let mut first = u.first;
            while first < u.last && terminals[first].name == "BEGIN" {
                first += 1;
                let mut moved = key.clone();
                moved.1 = at(first);
                if fcs.contains(&moved) {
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
                std::iter::repeat_n(show_key(k), extra)
            })
            .collect()
    };
    (
        less(&fcs_counts, &engine_counts),
        less(&engine_counts, &fcs_counts),
        run,
    )
}

/// How the units of the file at `path`, whose text is `source`, differ from
/// FCS's record `fcs_json`, or `None` when they agree: the missing and the
/// extra units. Every difference counts: the engine runs no action, so it
/// has no reason to give for one.
pub fn pin(path: &Path, source: &str, fcs_json: &str) -> Option<String> {
    let (missing, extra, _) = unit_differences(path, source, fcs_json);
    if missing.is_empty() && extra.is_empty() {
        return None;
    }
    Some(format!(
        "differs missing({}) extra({})",
        missing.join(" "),
        extra.join(" ")
    ))
}

/// `source`'s unit differences as a `.fs` file, read against FCS.
fn differences(source: &str) -> (Vec<String>, Vec<String>) {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let (missing, extra, _) = unit_differences(
        tmp.path(),
        source,
        &crate::common::fcs_ast_batch(tmp.path()),
    );
    (missing, extra)
}

/// Sources that need recovery, from #1493 and the plan's first test, and
/// module abbreviations, which no grid holds (FCS reads `module M = A.B`,
/// indented or with a `;` after it, as an abbreviation, but two lines of
/// names, or one name applied to another, as a module of expressions), and
/// two unclosed `begin`s, one inside the other, whose declaration FCS starts
/// at the inner one's body, and XML comments before declarations at the top
/// and in a nested module (each starts its declaration in FCS's tree, and
/// the layout's separator shares its span).
#[test]
fn recovered_declarations_are_fcs_s() {
    for source in [
        "module M\nlet x = a\n  let y = 1\nlet z = 2\n",
        "module M =\n    let a = 1\n      let b = 2\n  let c = 2\n",
        "module M = System.Collections\n",
        "module M =\n    System.Collections\n",
        "module M = global.System\n",
        "module M =\n    System.Collections;\n",
        "module M =\n    A.B.\n",
        "module M =\n    A\n    B\n",
        "module M = A B\n",
        "module M =\n    A.B C\n",
        "module M = A.(+)\n",
        "module M =\n    A.B\n    private\n",
        "let a = 1\n    do ()\n    let c = 2\n",
        "begin begin a\n",
        "module M\n/// d\nlet a = 1\n/// e\nlet b = 2\n",
        "module M =\n    /// d\n    let a = 1\n    /// e\n    let b = 2\n",
        "begin // c\n  begin a\n",
        "let x = 1\ntype T = int\nmodule N =\n    let y = 2\nopen System\n",
        "module M\nlet x = 1\n[<A>]\n",
        "[<A>]\n",
    ] {
        let (missing, extra) = differences(source);
        assert!(
            missing.is_empty() && extra.is_empty(),
            "{source:?}: FCS's units missing {missing:?}, extra {extra:?}"
        );
    }
}

/// `module M = <first><rest>`, on its line and on the next, for each first
/// name (plain, `global`, `base`, an operator's, a backticked one) and each
/// qualification after it (none, a name, `global`, `global` and a name, an
/// operator's, a backticked name, two names, a bare dot, and a path then an
/// error that leaves no declaration): the units agree with FCS's in every cell, so a
/// path is an abbreviation exactly where pars.fsy's action makes one.
#[test]
fn module_abbreviations_are_fcs_s() {
    let firsts = ["A", "global", "base", "(+)", "``a b``"];
    let rests = [
        "",
        ".B",
        ".global",
        ".global.B",
        ".(+)",
        ".``c d``",
        ".B.C",
        ".",
        ".B\n    private",
        ".( * )",
    ];
    let mut failures = Vec::new();
    for first in firsts {
        for rest in rests {
            for layout in ["module M = @\n", "module M =\n    @\n"] {
                let source = layout.replace('@', &format!("{first}{rest}"));
                let (missing, extra) = differences(&source);
                if !missing.is_empty() || !extra.is_empty() {
                    failures.push(format!("{source:?}: missing {missing:?}, extra {extra:?}"));
                }
            }
        }
    }
    // Attributes before the path make two declarations, so no abbreviation.
    let source = "module M =\n    [<A>]\n    A.B\n";
    let (missing, extra) = differences(source);
    if !missing.is_empty() || !extra.is_empty() {
        failures.push(format!("{source:?}: missing {missing:?}, extra {extra:?}"));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The share of graded sources whose units disagree with FCS's above which
/// the plan stops at this stage (its go or no-go).
pub const NO_GO_SHARE: f64 = 0.01;

/// The units over every cell of the operand-less-yield, unclosed-`begin`,
/// bracket-leftovers and declaration-sequence grids, each cell's record
/// checked first (`parser_corpus_diff::fcs_verdict`). A cell whose units
/// differ is pinned with [`pin`]'s difference, and one with no verdict with
/// why, in `tests/manifests/fsyacc_units.txt`. At most [`NO_GO_SHARE`] of the
/// cells may differ.
#[test]
fn units_over_the_recovery_grids() {
    use crate::common::corpus_manifest::{check_manifest, regenerate};
    use crate::common::{fcs_ast_batch, par_map};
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
    let pinned: Vec<(String, String)> = par_map(cells.len(), |i| {
        let source = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let why = match crate::parser_corpus_diff::fcs_verdict(tmp.path(), &json) {
            crate::parser_corpus_diff::FcsVerdict::None(why) => {
                Some(format!("no-fcs-verdict: {why}"))
            }
            _ => pin(tmp.path(), source, &json),
        };
        why.map(|why| (format!("{source:?}"), why))
    })
    .into_iter()
    .flatten()
    .collect();
    let differing = pinned
        .iter()
        .filter(|(_, why)| why.starts_with("differs"))
        .count();
    let no_verdict = pinned
        .iter()
        .filter(|(_, why)| why.starts_with("no-fcs-verdict"))
        .count();
    // The share is of the cells whose units are compared.
    let compared = cells.len() - no_verdict;
    eprintln!(
        "{} cells, {compared} compared, {differing} differing",
        cells.len()
    );
    assert!(compared > 0, "no cell's units were compared");
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    check_manifest("fsyacc_units", &actual, &regenerate("fsyacc_units::"));
    assert!(
        (differing as f64) <= NO_GO_SHARE * compared as f64,
        "{differing} of {compared} compared cells disagree: more than the plan's go or \
         no-go allows"
    );
}
