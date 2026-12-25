//! FsYacc's engine (`borzoi_cst::parser::fsyacc::engine`) over the terminal
//! stream `terminals` rebuilds, and the table of what pars.fsy's actions
//! report (`src/parser/fsyacc/verdict.rs`) it reads.
//!
//! * [`four_inputs`]: the engine's answer on four sources whose FCS
//!   verdicts follow from pars.fsy.
//! * [`verdicts_are_pars_fsy_s`]: the checked-in table is what
//!   [`classify`] reads off pars.fsy's actions, so an action that calls a
//!   function of [`REPORTERS`] has an entry.
//!   `BORZOI_REGENERATE_FSYACC_VERDICTS=1` rewrites it.
//! * The gradings against FCS's verdict over the corpus and the recovery
//!   grids live with those cells' groups and pin each source the engine
//!   does not call rejected that FCS rejects, with the productions it reduced
//!   whose reports it makes no claim about.

// The engine (`parser::fsyacc::engine`) is behind the test-only
// `fsyacc-engine` feature, which this crate's tests turn on. A revision that
// predates it has no such feature, so `tools/cst-grid-base.sh`, which
// compiles these tests against an older parser, compiles this group empty.
#![cfg(feature = "fsyacc-engine")]

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::fsyacc::engine::{self, Run};
use borzoi_cst::parser::fsyacc::tables::IMPLEMENTATION_FILE_START_STATE;
use borzoi_cst::parser::fsyacc::terminals::terminals;

use crate::common::pars_fsy::{Production, all_productions};

const REGENERATE: &str = "BORZOI_REGENERATE_FSYACC_VERDICTS=1 nix develop -c cargo test -p borzoi-cst --test all fsyacc_engine::";

/// The symbols the `ast-batch` oracle parses a `.fs` file with, which every
/// hand-written and grid source here is.
fn a_fs_file() -> HashSet<String> {
    crate::common::fcs_parse_symbols(Path::new("a.fs"))
}

/// The engine's run over `source` at the default language version, with the
/// conditional-compilation `symbols` defined.
pub fn run(source: &str, symbols: &HashSet<String>) -> Run {
    let input: Vec<u16> = terminals(source, symbols, LanguageVersion::DEFAULT)
        .iter()
        .map(|t| engine::tag(t.name).unwrap_or_else(|| panic!("{} is not a terminal", t.name)))
        .collect();
    engine::run(&input, IMPLEMENTATION_FILE_START_STATE)
}

/// A `do` with no access modifier reports nothing and raises nothing
/// (`mkSynDoBinding` reports a modifier with `errorR` and returns), so a run
/// through one, at the top of a file or in a class, stays certain and is
/// graded.
#[test]
fn an_ordinary_do_is_certain() {
    for source in ["do ()\n", "type C() =\n    do ()\n"] {
        let run = run(source, &a_fs_file());
        assert!(!run.rejected(), "{source:?}: {:?}", run.rejections);
        assert_eq!(run.uncertain_from, None, "{source:?}");
    }
}

/// `let x = 1`: accepted. `let x = )`: a syntax error at the `)`.
/// `let x = (`: no syntax error, but rejected by an action that reports. `yield`: not rejected, as the production it
/// reaches reports nothing (`parser_diff_operandless_yield_grid.rs`).
#[test]
fn four_inputs() {
    let clean = run("let x = 1\n", &a_fs_file());
    assert!(clean.accepted && !clean.rejected(), "{clean:?}");

    let stray_source = "let x = )\n";
    let stray = run(stray_source, &a_fs_file());
    let names: Vec<&str> = terminals(stray_source, &a_fs_file(), LanguageVersion::DEFAULT)
        .iter()
        .map(|t| t.name)
        .collect();
    let Some(engine::Rejection::Error { input: Some(at) }) = stray.rejections.first() else {
        panic!("{:?}", stray.rejections);
    };
    assert!(
        names[*at].starts_with("RPAREN"),
        "the error is at {}",
        names[*at]
    );

    // No syntax error: the paren reduces with the block end's copies,
    // `parenExpr: LPAREN OBLOCKEND_COMING_SOON`, whose action reports
    // "Unmatched '('" (pars.fsy).
    let open = run("let x = (\n", &a_fs_file());
    assert!(
        !open
            .rejections
            .iter()
            .any(|r| matches!(r, engine::Rejection::Error { .. })),
        "{:?}",
        open.rejections
    );
    let reported: Vec<String> = open
        .rejections
        .iter()
        .filter_map(|r| match r {
            engine::Rejection::Reports { production }
            | engine::Rejection::ChildNotError { production } => Some(production_text(*production)),
            _ => None,
        })
        .collect();
    assert_eq!(reported, ["parenExpr: LPAREN OBLOCKEND_COMING_SOON"]);

    let yield_ = run("yield\n", &a_fs_file());
    assert!(!yield_.rejected(), "{:?}", yield_.rejections);
}

/// How the engine's verdict on a source compares with FCS's.
pub enum Graded {
    /// Both reject, or both accept.
    Agree,
    /// The engine does not reject a source FCS rejects: FCS's error numbers
    /// and the value-dependent productions the engine reduced, any of which
    /// may have reported them. Every accepted run reduces one
    /// (`implementationFile`'s), so this is a record, not an explanation.
    Unrejected(String),
    /// The engine rejects a source FCS accepts: a defect.
    FalseRejection(String),
    /// FCS's record has no parse verdict (fcs-dump failed on the file).
    NoFcsVerdict,
}

/// Grade the engine's run over `source`, under the conditional-compilation
/// `symbols` the `ast-batch` oracle parsed it with, against FCS's record
/// `fcs_json` for it.
pub fn grade(source: &str, symbols: &HashSet<String>, fcs_json: &str) -> Graded {
    // A record whose fcs-dump call failed has an `Error` and no verdict.
    // (Its tree is too deep to parse whole just to ask.)
    if !fcs_json.contains("\"ParseHadErrors\":") {
        return Graded::NoFcsVerdict;
    }
    let run = run(source, symbols);
    let fcs_rejects = crate::common::fcs_parse_had_errors(fcs_json);
    match (run.rejected(), fcs_rejects) {
        (true, false) => Graded::FalseRejection(format!("{:?}", run.rejections)),
        (false, true) => {
            let codes: Vec<String> = crate::common::fcs_error_numbers(fcs_json)
                .iter()
                .map(|n| format!("FS{n:04}"))
                .collect();
            let mut value_dependent = run.value_dependent.clone();
            value_dependent.sort_unstable();
            value_dependent.dedup();
            let actions: Vec<String> = value_dependent
                .iter()
                .map(|&p| production_text(p))
                .collect();
            Graded::Unrejected(format!(
                "unrejected fcs({}) may-raise({}) value-dependent({})",
                codes.join(","),
                run.uncertain_from.is_some(),
                actions.join(" | ")
            ))
        }
        _ => Graded::Agree,
    }
}

/// Production `p` as pars.fsy writes it: `lhs: rhs…`.
fn production_text(p: u16) -> String {
    static ALL: std::sync::OnceLock<Vec<Production>> = std::sync::OnceLock::new();
    let p = &ALL.get_or_init(all_productions)[usize::from(p)];
    format!("{}: {}", p.lhs, p.rhs.join(" "))
}

/// The reporting functions [`classify`] knows: whether a call's report can
/// follow from the grammar alone (the rest depend on the compiler's
/// settings, the language version, or the values a function is given), and
/// whether it can start recovery: raise `RecoverableParseError`, which
/// prim-parsing.fs's `interpret` catches to pop to an error state. A function
/// that reports with `errorR` and returns does not; nor does one that catches
/// the error of a parser it runs (the inline-IL ones). The list is kept by
/// hand, by reading DiagnosticsLogger.fs and ParseHelpers.fs at the corpus
/// pin, where `raiseParseErrorAt` is the only raiser: `idOfPat`,
/// `checkForMultipleAugmentations` and `mkSynMemberDefnGetSet` call it, and
/// the closures `mkClassMemberLocalBindings` applies only report. A reporting
/// function that is not here has no entry in the table, and nothing but the
/// gradings' pinned reasons would show it.
const REPORTERS: &[(&str, bool, bool)] = &[
    ("reportParseErrorAt", true, false),
    ("raiseParseErrorAt", true, true),
    ("errorR", true, false),
    ("checkEndOfFileError", false, false),
    ("libraryOnlyError", false, false),
    ("deprecatedWithError", false, false),
    ("deprecatedOperator", false, false),
    ("CheckLanguageFeatureAndRecover", false, false),
    ("failwith", false, false),
    ("ParseAssemblyCodeInstructions", false, false),
    ("ParseAssemblyCodeType", false, false),
    ("checkForMultipleAugmentations", false, true),
    ("idOfPat", false, true),
    ("mkAbstractMember", false, false),
    ("mkClassMemberLocalBindings", false, false),
    ("mkSynDoBinding", false, false),
    ("mkSynMemberDefnGetSet", false, true),
    ("mkSynUnionCase", false, false),
];

/// What one production's action reports, read off its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Classified {
    Always {
        raises: bool,
    },
    UnlessError {
        child: usize,
        value_dependent: bool,
        may_raise: bool,
    },
    DependsOnValues {
        may_raise: bool,
    },
}

/// The nonterminals whose value says whether they came through `error`.
fn is_recover_like(symbol: &str) -> bool {
    symbol == "recover" || symbol.starts_with("ends_")
}

/// Where `line` calls the function or method `name`: the byte offsets of the
/// name as a whole word.
fn calls(line: &str, name: &str) -> Vec<usize> {
    line.match_indices(name)
        .map(|(at, _)| at)
        .filter(|&at| {
            let before = line[..at].chars().last();
            let after = line[at + name.len()..].chars().next();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
        .collect()
}

/// Classify `p`'s action: `None` when it calls no reporting function. A
/// call is unconditional when its line is one of the action's statements
/// (at the action's own column) and starts with the call; it is guarded by
/// a `recover`-like child when its statement is `if not $k then …` (the
/// call on that line or the next, deeper one) and child `k` is `recover` or
/// `ends_*`. Every other call depends on parsed values.
fn classify(p: &Production) -> Option<Classified> {
    let lines: Vec<&str> = p.action.lines().collect();
    let indent = |i: usize, line: &str| {
        if i == 0 {
            p.action_column
        } else {
            line.len() - line.trim_start().len()
        }
    };
    let mut always = false;
    let mut raises = false;
    let mut unless: Option<usize> = None;
    let mut value_dependent = false;
    let mut may_raise = false;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        for &(name, grammatical, raising) in REPORTERS {
            for at in calls(trimmed, name) {
                if !grammatical {
                    value_dependent = true;
                    may_raise |= raising;
                    continue;
                }
                let statement = indent(i, line) == p.action_column;
                if statement && at == 0 {
                    always = true;
                    raises |= name == "raiseParseErrorAt";
                    continue;
                }
                let guard = if statement {
                    Some(&trimmed[..at])
                } else if at == 0 && i > 0 && indent(i - 1, lines[i - 1]) == p.action_column {
                    Some(lines[i - 1].trim())
                } else {
                    None
                };
                let child = guard
                    .and_then(|g| g.trim().strip_prefix("if not $"))
                    .and_then(|g| g.strip_suffix("then"))
                    .and_then(|k| k.trim().parse::<usize>().ok())
                    .filter(|&k| p.rhs.get(k - 1).is_some_and(|s| is_recover_like(s)));
                match child {
                    Some(k) if unless.is_none_or(|u| u == k) && name != "raiseParseErrorAt" => {
                        unless = Some(k)
                    }
                    _ => {
                        value_dependent = true;
                        may_raise |= raising;
                    }
                }
            }
        }
    }
    if always {
        Some(Classified::Always { raises })
    } else if let Some(child) = unless {
        Some(Classified::UnlessError {
            child,
            value_dependent,
            may_raise,
        })
    } else if value_dependent {
        Some(Classified::DependsOnValues { may_raise })
    } else {
        None
    }
}

/// The text of `src/parser/fsyacc/verdict.rs` for `productions`.
fn render(productions: &[Production]) -> String {
    let mut out = String::from(
        "//! What each production's action in pars.fsy reports, read off its text\n\
         //! by `tests/all/fsyacc_engine.rs`; do not edit. Regenerate with:\n//!\n//! ```text\n",
    );
    writeln!(out, "//! {REGENERATE}\n//! ```\n").unwrap();
    out.push_str(
        "/// What a production's action reports.\n\
         #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n\
         pub enum Reports {\n\
         \x20   /// Every reduction reports an error; `raises` when it also raises\n\
         \x20   /// FsYacc's `RecoverableParseError`, which pops to an error state.\n\
         \x20   Always { raises: bool },\n\
         \x20   /// It reports unless child `child` (from 1), a `recover` or `ends_*`,\n\
         \x20   /// came through `error`; `value_dependent` when it also reports on\n\
         \x20   /// parsed values, `may_raise` when that report may raise.\n\
         \x20   UnlessError { child: u8, value_dependent: bool, may_raise: bool },\n\
         \x20   /// It reports on parsed values, the compiler's settings or the\n\
         \x20   /// language version: no claim. `may_raise` when it may raise.\n\
         \x20   DependsOnValues { may_raise: bool },\n\
         }\n\n\
         /// Each production whose action reports, by production, with its rule.\n\
         pub static REPORTING: &[(u16, Reports)] = &[\n",
    );
    for (i, p) in productions.iter().enumerate() {
        let Some(c) = classify(p) else { continue };
        let entry = match c {
            Classified::Always { raises } => format!("Reports::Always {{ raises: {raises} }}"),
            Classified::UnlessError {
                child,
                value_dependent,
                may_raise,
            } => format!(
                "Reports::UnlessError {{ child: {child}, value_dependent: {value_dependent}, may_raise: {may_raise} }}"
            ),
            Classified::DependsOnValues { may_raise } => {
                format!("Reports::DependsOnValues {{ may_raise: {may_raise} }}")
            }
        };
        writeln!(out, "    ({i}, {entry}), // {}: {}", p.lhs, p.rhs.join(" ")).unwrap();
    }
    out.push_str("];\n");
    out
}

fn verdict_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/parser/fsyacc/verdict.rs")
}

#[test]
fn verdicts_are_pars_fsy_s() {
    let text = render(&all_productions());
    if std::env::var_os("BORZOI_REGENERATE_FSYACC_VERDICTS").is_some() {
        std::fs::write(verdict_path(), &text).expect("write verdict.rs");
        return;
    }
    assert_eq!(
        std::fs::read_to_string(verdict_path()).expect("read verdict.rs"),
        text,
        "verdict.rs is not what pars.fsy's actions say. Regenerate it:\n  {REGENERATE}"
    );
}

/// Each of [`REPORTERS`] is called by some action, so none of its rows is
/// one that [`classify`] can never match.
#[test]
fn every_reporter_is_called() {
    let productions = all_productions();
    let uncalled: Vec<&str> = REPORTERS
        .iter()
        .map(|&(name, ..)| name)
        .filter(|name| {
            !productions
                .iter()
                .any(|p| p.action.lines().any(|line| !calls(line, name).is_empty()))
        })
        .collect();
    assert!(uncalled.is_empty(), "no action calls {uncalled:?}");
}

/// `let (.[,]) …`: FCS rejects it with FS0035, which the action of
/// `operatorName: FUNKY_OPERATOR_NAME` reports for every spelling but three.
/// The engine makes no claim, and names that production.
#[test]
fn a_deprecated_operator_name_is_value_dependent() {
    let run = run(
        "module TestModule\nlet (.[,]) v1 v2 = v1 + v2\n",
        &a_fs_file(),
    );
    assert!(!run.rejected(), "{:?}", run.rejections);
    let named: Vec<String> = run
        .value_dependent
        .iter()
        .map(|&p| production_text(p))
        .collect();
    assert!(
        named.contains(&"operatorName: FUNKY_OPERATOR_NAME".to_string()),
        "{named:?}"
    );
}

/// The engine over the operand-less-yield, unclosed-`begin` and
/// bracket-leftovers grids' cells whose terminal streams are FCS's, graded
/// against FCS's verdict ([`grade`]): it rejects no cell FCS accepts, and
/// each cell FCS rejects that it does not is pinned in
/// `tests/manifests/fsyacc_grids.txt` as [`Graded::Unrejected`]. A cell whose terminal stream
/// differs is outside the claim and pinned with where.
#[test]
fn engine_over_the_recovery_grids() {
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
    cells.sort();
    cells.dedup();
    let graded: Vec<(String, Option<Result<String, String>>)> = par_map(cells.len(), |i| {
        let source = &cells[i];
        let key = format!("{source:?}");
        if let Some(how) = terminal_divergence(source, &a_fs_file()) {
            return (key, Some(Ok(how)));
        }
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let graded = match grade(source, &a_fs_file(), &fcs_ast_batch(tmp.path())) {
            Graded::Agree => None,
            Graded::NoFcsVerdict => Some(Ok("no-fcs-verdict".to_string())),
            Graded::Unrejected(why) => Some(Ok(why)),
            Graded::FalseRejection(why) => Some(Err(why)),
        };
        (key, graded)
    });
    let mut pinned = Vec::new();
    let mut false_rejections = Vec::new();
    for (key, g) in graded {
        match g {
            None => {}
            Some(Ok(why)) => pinned.push((key, why)),
            Some(Err(why)) => false_rejections.push(format!("{key}: {why}")),
        }
    }
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    check_manifest("fsyacc_grids", &actual, &regenerate("fsyacc_engine::"));
    assert!(
        false_rejections.is_empty(),
        "the engine rejects {} cells FCS accepts:\n{}",
        false_rejections.len(),
        false_rejections.join("\n")
    );
}
