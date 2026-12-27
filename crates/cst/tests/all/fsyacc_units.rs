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

/// One declaration on either side: its key, and for the engine's the end of
/// its last terminal, inside which FCS's start may lie.
#[derive(Debug, Clone)]
struct Decl {
    key: Key,
    end: usize,
}

/// How the two sides' declarations of one file differ.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Differences {
    /// FCS's declarations the engine has no counterpart of.
    pub missing: Vec<String>,
    /// The engine's declarations FCS has no counterpart of.
    pub extra: Vec<String>,
    /// Pairs of the same kind in the same (matched) enclosing module where
    /// FCS's start lies inside the engine's declaration, later than its
    /// start: the engine's key, then FCS's start.
    pub starts_later: Vec<String>,
}

impl Differences {
    fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty() && self.starts_later.is_empty()
    }
}

/// Match `fcs`'s declarations with `ours`, parents first: at each depth of
/// enclosing modules, FCS's scopes are first renamed by the nested modules
/// already matched, then declarations with the same key are matched, then
/// the rest are paired where one of ours of the same kind and scope starts
/// before FCS's start and ends at or after it (the latest such start). What
/// is left is missing or extra. A pair is a difference too: it can join an
/// outer declaration of ours to an inner one of FCS's.
fn compare(fcs: Vec<Decl>, ours: Vec<Decl>) -> Differences {
    let mut out = Differences::default();
    let deepest = fcs
        .iter()
        .chain(&ours)
        .map(|d| d.key.0.len())
        .max()
        .unwrap_or(0);
    // FCS's nested module, by its start, to ours it was matched with.
    let mut renamed: BTreeMap<usize, usize> = BTreeMap::new();
    for depth in 0..=deepest {
        let mut theirs: Vec<(Key, Key)> = fcs
            .iter()
            .filter(|d| d.key.0.len() == depth)
            .map(|d| {
                let scope = d
                    .key
                    .0
                    .iter()
                    .map(|&(nested, at)| {
                        (
                            nested,
                            if nested {
                                *renamed.get(&at).unwrap_or(&at)
                            } else {
                                at
                            },
                        )
                    })
                    .collect();
                (d.key.clone(), (scope, d.key.1, d.key.2.clone()))
            })
            .collect();
        let mut mine: Vec<Decl> = ours
            .iter()
            .filter(|d| d.key.0.len() == depth)
            .cloned()
            .collect();
        theirs.retain(
            |(original, key)| match mine.iter().position(|d| d.key == *key) {
                Some(i) => {
                    let matched = mine.remove(i);
                    if key.2 == "NestedModule" {
                        renamed.insert(original.1, matched.key.1);
                    }
                    false
                }
                None => true,
            },
        );
        theirs.retain(|(original, key)| {
            let candidate = mine
                .iter()
                .enumerate()
                .filter(|(_, d)| {
                    d.key.0 == key.0
                        && d.key.2 == key.2
                        && d.key.2 != "Module"
                        && d.key.1 < key.1
                        && key.1 <= d.end
                })
                .max_by_key(|(_, d)| d.key.1)
                .map(|(i, _)| i);
            match candidate {
                Some(i) => {
                    let paired = mine.remove(i);
                    out.starts_later
                        .push(format!("{}\u{2192}{}", show_key(&paired.key), key.1));
                    if key.2 == "NestedModule" {
                        renamed.insert(original.1, paired.key.1);
                    }
                    false
                }
                None => true,
            }
        });
        out.missing
            .extend(theirs.iter().map(|(original, _)| show_key(original)));
        out.extra.extend(mine.iter().map(|d| show_key(&d.key)));
    }
    out.missing.sort();
    out.extra.sort();
    out.starts_later.sort();
    out
}

/// How the declarations of the file at `path`, whose text is `source` and
/// whose FCS record is `fcs_json`, differ from the engine's units
/// ([`compare`]); and the engine's run. FCS's module abbreviation is read
/// as the engine's units read it: a nested module, with one expression at
/// the first name of its path (`recovery::fcs_abbreviation_paths`).
pub fn unit_differences(path: &Path, source: &str, fcs_json: &str) -> (Differences, Run) {
    let (run, ours, terminals) = engine_units(path, source);
    // The starts of the source's own tokens: a terminal the lex filter
    // inserts for the layout takes a neighbour's span (a separator the span
    // of the XML comment before a `let`, say), so it would snap a start to a
    // place no token of the source has.
    let source_tokens: Vec<&FcsTerminal> =
        terminals.iter().filter(|t| !is_layout(&t.name)).collect();
    let mut starts: Vec<usize> = source_tokens.iter().map(|t| t.span.start).collect();
    starts.sort_unstable();
    starts.dedup();
    let at = |i: usize| first_token(&starts, terminals[i].span.start);
    let engine: Vec<Decl> = ours
        .iter()
        .map(|u| {
            let scope = u
                .scope
                .iter()
                .map(|s| match *s {
                    Scope::Module(i) => (false, i),
                    Scope::Nested(i) => (true, at(i)),
                })
                .collect();
            let (start, end) = if u.kind == "Module" {
                (u.first, u.first)
            } else {
                (at(u.first), terminals[u.last].span.end)
            };
            Decl {
                key: (scope, start, u.kind.to_string()),
                end,
            }
        })
        .collect();
    let paths = recovery::fcs_abbreviation_paths(fcs_json, source);
    let mut fcs: Vec<Decl> = Vec::new();
    for u in fcs_units(fcs_json, source) {
        let scope: Vec<(bool, usize)> = u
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
        if u.key.kind == "ModuleAbbrev" {
            fcs.push(Decl {
                key: (scope.clone(), start, "NestedModule".to_string()),
                end: start,
            });
            let path = paths
                .iter()
                .find(|&&(decl, _)| decl == u.key.start)
                .map(|&(_, path)| first_token(&starts, path))
                .expect("FCS's abbreviation has a path");
            let mut inner = scope;
            inner.push((true, start));
            fcs.push(Decl {
                key: (inner, path, "Expr".to_string()),
                end: path,
            });
        } else {
            fcs.push(Decl {
                key: (scope, start, u.key.kind.clone()),
                end: start,
            });
        }
    }
    (compare(fcs, engine), run)
}

/// How the units of the file at `path`, whose text is `source`, differ from
/// FCS's record `fcs_json`, or `None` when they agree: `differs` with the
/// missing, extra and later-starting units where a declaration is missing
/// or extra, `starts-later` with the pairs where only starts differ.
pub fn pin(path: &Path, source: &str, fcs_json: &str) -> Option<String> {
    let (d, _) = unit_differences(path, source, fcs_json);
    if d.is_empty() {
        return None;
    }
    let later = format!("starts-later({})", d.starts_later.join(" "));
    if d.missing.is_empty() && d.extra.is_empty() {
        return Some(later);
    }
    let mut why = format!(
        "differs missing({}) extra({})",
        d.missing.join(" "),
        d.extra.join(" ")
    );
    if !d.starts_later.is_empty() {
        why.push(' ');
        why.push_str(&later);
    }
    Some(why)
}

/// [`pin`] for `source` as a `.fs` file.
fn pin_source(source: &str) -> Option<String> {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    pin(
        tmp.path(),
        source,
        &crate::common::fcs_ast_batch(tmp.path()),
    )
}

/// Sources that need recovery, and module abbreviations, which no grid
/// holds, each with what [`pin`] gives: none where the declarations agree.
/// FCS's abbreviation is read as a nested module with its path's
/// expression, so an abbreviation and a module of one expression agree
/// alike, and only a body that is empty, extra or elsewhere shows. A start
/// FCS puts inside our declaration is a pair: after an access (`private
/// module N = A.B`, at the `module`), after an unclosed `begin` (at the
/// body), and in an unfinished `match` (at its operand). Attributes before a
/// `let` are inside FCS's declaration too (`[<A>]⏎let x`), so it agrees.
#[test]
fn recovered_declarations_are_fcs_s() {
    let cases: &[(&str, Option<&str>)] = &[
        ("module M\nlet x = a\n  let y = 1\nlet z = 2\n", None),
        (
            "module M =\n    let a = 1\n      let b = 2\n  let c = 2\n",
            None,
        ),
        ("module M = System.Collections\n", None),
        ("module M =\n    System.Collections\n", None),
        ("module M = global.System\n", None),
        ("module M =\n    System.Collections;\n", None),
        ("module M =\n    A.B.\n", None),
        ("module M =\n    A\n    B\n", None),
        ("module M = A B\n", None),
        ("module M =\n    A.B C\n", None),
        ("module M = A.(+)\n", None),
        ("module M =\n    A.B\n    private\n", None),
        ("module M = A.global.B\n", None),
        ("module M = base.X\n", None),
        ("module M =\n    #\n    A.B\n", None),
        ("module M = ``\n", None),
        ("module M = A.( *; )\n", None),
        ("let a = 1\n    do ()\n    let c = 2\n", None),
        ("module M\n/// d\nlet a = 1\n/// e\nlet b = 2\n", None),
        (
            "module M =\n    /// d\n    let a = 1\n    /// e\n    let b = 2\n",
            None,
        ),
        (
            "let x = 1\ntype T = int\nmodule N =\n    let y = 2\nopen System\n",
            None,
        ),
        ("module M\nlet x = 1\n[<A>]\n", None),
        ("[<A>]\n", None),
        ("[<A>]\nlet x = 1\n", None),
        (
            "private module N = A.B\n",
            Some("starts-later(module[0]/NestedModule@0\u{2192}8)"),
        ),
        ("match 3\n", Some("starts-later(module[0]/Expr@0\u{2192}6)")),
        (
            "begin begin a\n",
            Some("starts-later(module[0]/Expr@0\u{2192}12)"),
        ),
        (
            "begin // c\n  begin a\n",
            Some("starts-later(module[0]/Expr@0\u{2192}19)"),
        ),
    ];
    let mut failures = Vec::new();
    for &(source, want) in cases {
        let got = pin_source(source);
        if got.as_deref() != want {
            failures.push(format!("{source:?}: {got:?}, not {want:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The share of the corpus's compared files whose declarations disagree
/// with FCS's, by kind, enclosing module or start, above which the plan
/// stops at this stage (its go or no-go).
pub const NO_GO_SHARE: f64 = 0.01;

/// The units over every cell of the operand-less-yield, unclosed-`begin`,
/// bracket-leftovers and declaration-sequence grids, each cell's record
/// checked first (`parser_corpus_diff::fcs_verdict`). A cell whose units
/// differ is pinned with [`pin`]'s difference, and one with no verdict with
/// why, in `tests/manifests/fsyacc_units.txt`, which is exact.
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
    let later = pinned
        .iter()
        .filter(|(_, why)| why.starts_with("starts-later"))
        .count();
    let no_verdict = pinned
        .iter()
        .filter(|(_, why)| why.starts_with("no-fcs-verdict"))
        .count();
    let compared = cells.len() - no_verdict;
    eprintln!(
        "{} cells, {compared} compared, {differing} differing, {later} differing only in a start",
        cells.len()
    );
    assert!(compared > 0, "no cell's units were compared");
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    check_manifest("fsyacc_units", &actual, &regenerate("fsyacc_units::"));
}

/// `units::RULES` has one row for each production of pars.fsy's module
/// family (the 13 nonterminals from `implementationFile` to
/// `wrappedNamedModuleDefn`), read off pars.fsy (`$BORZOI_CORPUS`), and no
/// other; and each of those productions' actions is pinned in
/// `tests/manifests/fsyacc_units_actions.txt`. A new, changed or missed
/// production, or a changed action, fails here.
#[test]
fn every_production_of_the_module_family_has_a_row() {
    use crate::common::corpus_manifest::{check_manifest, regenerate};
    use borzoi_oracle_harness::manifest::Manifest;
    use std::collections::BTreeSet;
    let corpus = std::env::var("BORZOI_CORPUS").expect("BORZOI_CORPUS (nix develop sets it)");
    let text = std::fs::read_to_string(Path::new(&corpus).join("src/Compiler/pars.fsy"))
        .expect("read pars.fsy");
    let (_, productions) = crate::fsyacc_tables::pars_fsy_productions(&text);
    let family: BTreeSet<&str> = units::RULES.iter().map(|&(l, ..)| l).collect();
    assert_eq!(family.len(), 13, "{family:?}");
    let grammar: Vec<&crate::fsyacc_tables::Production> = productions
        .iter()
        .filter(|p| family.contains(p.lhs.as_str()))
        .collect();
    let show = |lhs: &str, rhs: &[&str]| {
        if rhs.is_empty() {
            format!("{lhs}: /* empty */")
        } else {
            format!("{lhs}: {}", rhs.join(" "))
        }
    };
    let from_grammar: Vec<String> = grammar
        .iter()
        .map(|p| {
            show(
                &p.lhs,
                &p.rhs.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        })
        .collect();
    let from_rules: Vec<String> = units::RULES.iter().map(|&(l, r, _)| show(l, r)).collect();
    let (g, r): (BTreeSet<&String>, BTreeSet<&String>) =
        (from_grammar.iter().collect(), from_rules.iter().collect());
    assert_eq!(
        g.len(),
        from_grammar.len(),
        "a production twice in pars.fsy"
    );
    assert_eq!(r.len(), from_rules.len(), "a row twice in RULES");
    assert_eq!(
        g.difference(&r).collect::<Vec<_>>(),
        Vec::<&&String>::new(),
        "productions with no row"
    );
    assert_eq!(
        r.difference(&g).collect::<Vec<_>>(),
        Vec::<&&String>::new(),
        "rows with no production"
    );
    let actions: Vec<(String, String)> = grammar
        .iter()
        .zip(&from_grammar)
        .map(|(p, key)| (key.clone(), format!("{:?}", p.action)))
        .collect();
    let actual = Manifest::from_keyed(actions).expect("one entry per production");
    check_manifest(
        "fsyacc_units_actions",
        &actual,
        &regenerate("fsyacc_units::every_production_of_the_module_family_has_a_row"),
    );
}
