//! FsYacc's engine (`borzoi_cst::parser::fsyacc::engine`) over the terminals
//! FCS's own lex filter returns for a file ([`crate::common::fcs_terminals_at`],
//! under the symbols `ast-batch` reads that kind of file with), and the table
//! of what pars.fsy's actions report (`src/parser/fsyacc/verdict.rs`) it reads.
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

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::fsyacc::engine::{self, Run};
use borzoi_cst::parser::fsyacc::tables::IMPLEMENTATION_FILE_START_STATE;

use crate::common::pars_fsy::{Production, all_productions};

const REGENERATE: &str = "BORZOI_REGENERATE_FSYACC_VERDICTS=1 nix develop -c cargo test -p borzoi-cst --test all fsyacc_engine::";

/// The terminals FCS's lex filter returns for the file at `path`, whose text
/// is `source`, at the default language version, under the symbols
/// `ast-batch` reads that kind of file with, which `fcs-dump` picks by the
/// path.
pub fn fcs_terminals(path: &Path, source: &str) -> Vec<crate::common::FcsTerminal> {
    crate::common::fcs_terminals_at(path, source, &LanguageVersion::DEFAULT.to_string())
}

/// The engine's run over the file at `path`: over the tags of the terminals
/// FCS's lex filter returns for it ([`fcs_terminals`]), which is all it
/// reads, so the file need not be UTF-8.
pub fn run(path: &Path) -> Run {
    run_within(path, engine::STEP_LIMIT)
}

/// [`run`] for at most `step_limit` steps. A run that reaches the limit has
/// no verdict, so this panics, naming the file, rather than grade it.
fn run_within(path: &Path, step_limit: usize) -> Run {
    let input: Vec<u16> =
        crate::common::fcs_terminal_tags_at(path, &LanguageVersion::DEFAULT.to_string())
            .into_iter()
            .map(|t| u16::try_from(t).expect("a terminal's tag fits the tables"))
            .collect();
    engine::run(&input, IMPLEMENTATION_FILE_START_STATE, step_limit).unwrap_or_else(|_| {
        panic!(
            "the engine took more than {step_limit} steps over {}: no verdict",
            path.display()
        )
    })
}

/// [`run`] over `source` as a `.fs` file.
fn run_source(source: &str) -> Run {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    run(tmp.path())
}

/// A `do` with no access modifier reports nothing and raises nothing
/// (`mkSynDoBinding` reports a modifier with `errorR` and returns), so a run
/// through one, at the top of a file or in a class, stays certain and is
/// graded.
#[test]
fn an_ordinary_do_is_certain() {
    for source in ["do ()\n", "type C() =\n    do ()\n"] {
        let run = run_source(source);
        assert!(!run.rejected(), "{source:?}: {:?}", run.rejections);
        assert_eq!(run.uncertain_from, None, "{source:?}");
    }
}

/// Inline IL that is no type (`(# "" #)`) makes the inline-IL parser that
/// `ParseAssemblyCodeType` runs fail with an exception it does not catch, and
/// FCS's parse stops there (FS0192). So the run is uncertain from the
/// reduction of the inline-IL representation's production, which the engine
/// goes on past.
#[test]
fn an_inline_il_type_may_stop_fcs_s_parse() {
    let source = "type T = (# \"\" #) member x.P = 1\n";
    let inline_il = (0..u16::try_from(all_productions().len()).expect("productions fit u16"))
        .find(|&p| {
            production_text(p)
                == "tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access LPAREN HASH string HASH rparen"
        })
        .expect("pars.fsy has the inline-IL representation");
    let run = run_source(source);
    let reduced = run
        .events
        .iter()
        .position(
            |e| matches!(e, engine::Event::Reduce { production, .. } if *production == inline_il),
        )
        .expect("the run reduces the inline-IL representation");
    assert_eq!(run.uncertain_from, Some(reduced), "{:?}", run.events);
    assert!(
        run.events.len() > reduced + 1,
        "no events after the reduction"
    );
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let json = crate::common::fcs_ast_batch(tmp.path());
    assert!(crate::common::fcs_parse_had_errors(&json), "{json}");
    assert!(
        crate::common::fcs_error_numbers(&json).contains(&192),
        "{json}"
    );
}

/// A run cut off by the step limit is no verdict: on `let x = )`, which FCS
/// rejects, grading with too few steps panics, naming the file, where a
/// rejection would agree with FCS.
#[test]
fn running_out_of_steps_is_no_verdict() {
    let source = "let x = )\n";
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let json = crate::common::fcs_ast_batch(tmp.path());
    assert!(crate::common::fcs_parse_had_errors(&json), "{json}");
    assert!(matches!(grade(tmp.path(), &json), Graded::Agree));
    let cut_off = {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            grade_within(tmp.path(), &json, 3)
        }))
    };
    let message = cut_off.expect_err("a run cut off is not graded");
    let message = message
        .downcast_ref::<String>()
        .expect("a formatted panic message");
    assert!(
        message.contains(&tmp.path().display().to_string()),
        "{message}"
    );
}

/// `let x = 1`: accepted. `let x = )`: a syntax error at the `)`.
/// `let x = (`: no syntax error, but rejected by an action that reports. `yield`: not rejected, as the production it
/// reaches reports nothing (`parser_diff_operandless_yield_grid.rs`).
#[test]
fn four_inputs() {
    let clean = run_source("let x = 1\n");
    assert!(clean.accepted && !clean.rejected(), "{clean:?}");

    let stray_source = "let x = )\n";
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, stray_source.as_bytes()).expect("write source");
    let stray = run(tmp.path());
    let names: Vec<String> = fcs_terminals(tmp.path(), stray_source)
        .into_iter()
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
    let open = run_source("let x = (\n");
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

    let yield_ = run_source("yield\n");
    assert!(!yield_.rejected(), "{:?}", yield_.rejections);
}

/// A stray `)` under `#if INTERACTIVE` or `#if COMPILED`, in a `.fs` and in
/// a `.fsx` file: the engine, over FCS's terminals for each, rejects just the
/// files `ast-batch` rejects, those where the symbol is the file kind's.
#[test]
fn a_conditional_error_is_read_under_the_files_symbols() {
    for symbol in ["INTERACTIVE", "COMPILED"] {
        let source = format!("#if {symbol}\nlet x = )\n#endif\n");
        for suffix in [".fs", ".fsx"] {
            let mut tmp = tempfile::NamedTempFile::with_suffix(suffix).expect("create tempfile");
            std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
            let fcs_rejects =
                crate::common::fcs_parse_had_errors(&crate::common::fcs_ast_batch(tmp.path()));
            let run = run(tmp.path());
            assert_eq!(
                run.rejected(),
                fcs_rejects,
                "{source:?} as {suffix}: {:?}",
                run.rejections
            );
            assert_eq!(fcs_rejects, (symbol == "INTERACTIVE") == (suffix == ".fsx"));
        }
    }
}

/// How the engine's verdict on a source compares with FCS's.
#[derive(Debug)]
pub enum Graded {
    /// Both reject, or both accept.
    Agree,
    /// The engine does not reject a source FCS rejects: FCS's error numbers
    /// and the productions the engine reduced that make no claim, any of
    /// which may have reported them. Every accepted run reduces one
    /// (`implementationFile`'s), so this is a record, not an explanation.
    Unrejected(String),
    /// The engine rejects a source FCS accepts: a defect.
    FalseRejection(String),
    /// FCS's record has no parse verdict (fcs-dump failed on the file).
    NoFcsVerdict,
}

/// Grade the engine's run over the file at `path` ([`run`]) against FCS's
/// record `fcs_json` for it.
pub fn grade(path: &Path, fcs_json: &str) -> Graded {
    grade_within(path, fcs_json, engine::STEP_LIMIT)
}

/// [`grade`] with the engine run for at most `step_limit` steps
/// ([`run_within`]).
fn grade_within(path: &Path, fcs_json: &str, step_limit: usize) -> Graded {
    // A record whose fcs-dump call failed has an `Error` and no verdict.
    // (Its tree is too deep to parse whole just to ask.)
    if !fcs_json.contains("\"ParseHadErrors\":") {
        return Graded::NoFcsVerdict;
    }
    let run = run_within(path, step_limit);
    let fcs_rejects = crate::common::fcs_parse_had_errors(fcs_json);
    match (run.rejected(), fcs_rejects) {
        (true, false) => Graded::FalseRejection(format!("{:?}", run.rejections)),
        (false, true) => {
            let codes: Vec<String> = crate::common::fcs_error_numbers(fcs_json)
                .iter()
                .map(|n| format!("FS{n:04}"))
                .collect();
            let mut no_claim = run.no_claim.clone();
            no_claim.sort_unstable();
            no_claim.dedup();
            let actions: Vec<String> = no_claim.iter().map(|&p| production_text(p)).collect();
            Graded::Unrejected(format!(
                "unrejected fcs({}) may-raise({}) no-claim({})",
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
/// whether it may raise instead of returning. A raise is either
/// `RecoverableParseError`, which prim-parsing.fs's `interpret` catches to pop
/// to an error state, or any other exception, which stops FCS's parse (FS0192):
/// either way FCS does not go on as the engine does, and its parse reports an
/// error. A function that reports with `errorR` and returns does not raise;
/// nor does one that catches every error of a parser it runs
/// (`ParseAssemblyCodeInstructions`, `with _`). The list is kept by hand, by
/// reading DiagnosticsLogger.fs and ParseHelpers.fs at the corpus pin:
/// - `raiseParseErrorAt` is the only raiser of `RecoverableParseError`, and
///   `idOfPat`, `checkForMultipleAugmentations` and `mkSynMemberDefnGetSet`
///   call it; the closures `mkClassMemberLocalBindings` applies only report;
/// - `ParseAssemblyCodeType` catches only `RecoverableParseError`, so the
///   inline-IL parser's own `failwith "parse error"` escapes it;
/// - `failwith` raises wherever it is reached. pars.fsy's one call in code,
///   `failwith "huh?"` in the union representation's action, is reached only
///   for an enum case, and that branch of the action is taken only when there
///   is none; the reader of the actions does not know that, so it counts.
///
/// The other ways an action could fail to return do not, on any input: the
/// `List.head`s and `.Head`s take a path checked singleton just before (a
/// raise otherwise), a `pathOp` or `path` (never empty), a tuple (two
/// expressions or more) or a record binding list with the `inherit`'s dummy
/// field prepended (`rebindRanges`), and the one `List.last` that is not a
/// tuple's is guarded by `IsEmpty`; `rangeOfLongIdent` is given an
/// exception's `path`; and the three `assert`s hold of the pattern built on
/// the line before (and are F#'s `assert`, `Debug.Assert`, which a release
/// build such as the FSharp.Compiler.Service package compiles out). A
/// reporting function that is not here has no entry in the table, and
/// nothing but the gradings' pinned reasons would show it.
const REPORTERS: &[(&str, bool, bool)] = &[
    ("reportParseErrorAt", true, false),
    ("raiseParseErrorAt", true, true),
    ("errorR", true, false),
    ("checkEndOfFileError", false, false),
    ("libraryOnlyError", false, false),
    ("deprecatedWithError", false, false),
    ("deprecatedOperator", false, false),
    ("CheckLanguageFeatureAndRecover", false, false),
    ("failwith", false, true),
    ("ParseAssemblyCodeInstructions", false, false),
    ("ParseAssemblyCodeType", false, true),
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
        no_claim: bool,
        may_raise: bool,
    },
    NoClaim {
        may_raise: bool,
    },
}

/// The nonterminals whose value says whether they came through `error`.
fn is_recover_like(symbol: &str) -> bool {
    symbol == "recover" || symbol.starts_with("ends_")
}

/// `action` with the text of its string and character literals and its
/// comments blanked to spaces, keeping each byte offset and line break, so
/// that a word in a string (`ident("failwith", …)`) or a comment is not read
/// as a call. Strings are F#'s regular (`"…"` with `\` escapes), verbatim
/// (`@"…"` with `""`) and triple-quoted (`"""…"""`) ones; comments are `//` to
/// the end of the line and nested `(* … *)` (but not the operator `(*)`).
fn code_of(action: &str) -> String {
    let b = action.as_bytes();
    let mut out = b.to_vec();
    let blank = |from: usize, to: usize, out: &mut Vec<u8>| {
        for c in &mut out[from..to] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        let rest = &b[i..];
        if rest.starts_with(b"\"\"\"") {
            let end = action[i + 3..]
                .find("\"\"\"")
                .map_or(b.len(), |e| i + 3 + e);
            blank(i + 3, end, &mut out);
            i = (end + 3).min(b.len());
        } else if rest.starts_with(b"@\"") {
            let mut j = i + 2;
            while j < b.len() && !(b[j] == b'"' && b.get(j + 1) != Some(&b'"')) {
                j += if b[j] == b'"' { 2 } else { 1 };
            }
            blank(i + 2, j, &mut out);
            i = j + 1;
        } else if rest[0] == b'"' {
            let mut j = i + 1;
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let j = j.min(b.len());
            blank(i + 1, j, &mut out);
            i = j + 1;
        } else if rest.starts_with(b"'\\")
            || (rest.len() >= 3 && rest[0] == b'\'' && rest[2] == b'\'')
        {
            // A character literal (`'"'`, `'\''`); any other `'` is a type
            // variable's or a name's.
            let end = action[i + 2..].find('\'').map_or(b.len(), |e| i + 2 + e);
            let end = if rest[1] == b'\\' && b.get(i + 2) == Some(&b'\'') {
                i + 3
            } else {
                end
            };
            blank(i + 1, end, &mut out);
            i = end + 1;
        } else if rest.starts_with(b"//") {
            let end = action[i..].find('\n').map_or(b.len(), |e| i + e);
            blank(i, end, &mut out);
            i = end;
        } else if rest.starts_with(b"(*") && !rest.starts_with(b"(*)") {
            let (mut j, mut depth) = (i + 2, 1);
            while j < b.len() && depth > 0 {
                if b[j..].starts_with(b"(*") {
                    depth += 1;
                    j += 2;
                } else if b[j..].starts_with(b"*)") {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            blank(i, j, &mut out);
            i = j;
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).expect("only whole characters are blanked")
}

/// Where `line` calls the function or method `name`: the byte offsets of the
/// name as a whole word. `line` is code ([`code_of`]).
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
/// `ends_*`. Every other call makes no claim: whether it reports depends
/// on values the engine does not compute, or it stands inside a function
/// the action returns (`fun mKeyword -> …`), whose body sits deeper than the
/// action's statements and which is applied, if at all, by another action.
fn classify(p: &Production) -> Option<Classified> {
    let code = code_of(&p.action);
    let lines: Vec<&str> = code.lines().collect();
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
    let mut no_claim = false;
    let mut may_raise = false;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        for &(name, grammatical, raising) in REPORTERS {
            for at in calls(trimmed, name) {
                if !grammatical {
                    no_claim = true;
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
                        no_claim = true;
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
            no_claim,
            may_raise,
        })
    } else if no_claim {
        Some(Classified::NoClaim { may_raise })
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
         \x20   /// came through `error`; `no_claim` when it may also report as\n\
         \x20   /// `NoClaim` does, `may_raise` when it may raise instead of returning\n\
         \x20   /// (`RecoverableParseError`, which pops to an error state, or any\n\
         \x20   /// other exception, which stops FCS's parse).\n\
         \x20   UnlessError { child: u8, no_claim: bool, may_raise: bool },\n\
         \x20   /// It makes no claim: its report depends on values the engine does\n\
         \x20   /// not compute (parsed values, the compiler's settings, the language\n\
         \x20   /// version), or stands inside a function the action returns.\n\
         \x20   /// `may_raise` as for `UnlessError`.\n\
         \x20   NoClaim { may_raise: bool },\n\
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
                no_claim,
                may_raise,
            } => format!(
                "Reports::UnlessError {{ child: {child}, no_claim: {no_claim}, may_raise: {may_raise} }}"
            ),
            Classified::NoClaim { may_raise } => {
                format!("Reports::NoClaim {{ may_raise: {may_raise} }}")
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

/// A reporter's name in a string, a character's neighbour or a comment is
/// no call (production 442, `cPrototype`, builds `ident("failwith", …)`);
/// one in code after them still is, at its own offset.
#[test]
fn strings_and_comments_are_not_calls() {
    for (action, at) in [
        ("ident(\"failwith\", rhs parseState 6)", None),
        ("@\"say \"\"failwith\"\" x\" + failwith y", Some(24)),
        ("\"\"\"failwith \" \"\"\" failwith", Some(18)),
        ("'\"' :: failwith \"\\\" failwith\"", Some(7)),
        ("'\\'' // failwith\nfailwith", Some(17)),
        ("(* a (* failwith *) failwith *) (*) failwith", Some(36)),
    ] {
        let code = code_of(action);
        assert_eq!(code.len(), action.len(), "{action:?}");
        let found: Vec<usize> = code
            .lines()
            .scan(0, |start, line| {
                let here = *start;
                *start += line.len() + 1;
                Some(calls(line, "failwith").into_iter().map(move |c| here + c))
            })
            .flatten()
            .collect();
        assert_eq!(
            found,
            at.into_iter().collect::<Vec<_>>(),
            "{action:?} as {code:?}"
        );
    }
    let p442 = &all_productions()[442];
    assert!(p442.action.contains("\"failwith\""), "{}", p442.action);
    assert_eq!(classify(p442), None, "{}", p442.action);
}

/// Each of [`REPORTERS`] is called by some action, outside its strings and
/// comments ([`code_of`]), so none of its rows is one that [`classify`] can
/// never match.
#[test]
fn every_reporter_is_called() {
    let productions = all_productions();
    let uncalled: Vec<&str> = REPORTERS
        .iter()
        .map(|&(name, ..)| name)
        .filter(|name| {
            !productions.iter().any(|p| {
                code_of(&p.action)
                    .lines()
                    .any(|line| !calls(line, name).is_empty())
            })
        })
        .collect();
    assert!(uncalled.is_empty(), "no action calls {uncalled:?}");
}

/// `let (.[,]) …`: FCS rejects it with FS0035, which the action of
/// `operatorName: FUNKY_OPERATOR_NAME` reports for every spelling but three.
/// The engine makes no claim, and names that production.
#[test]
fn a_deprecated_operator_name_makes_no_claim() {
    let run = run_source("module TestModule\nlet (.[,]) v1 v2 = v1 + v2\n");
    assert!(!run.rejected(), "{:?}", run.rejections);
    let named: Vec<String> = run.no_claim.iter().map(|&p| production_text(p)).collect();
    assert!(
        named.contains(&"operatorName: FUNKY_OPERATOR_NAME".to_string()),
        "{named:?}"
    );
}

/// Sources F# rejects where the engine makes no claim, because the report
/// stands inside a function the action returns rather than among its
/// statements: `whileExprCore: declExpr recover` returns
/// `fun mKeyword -> reportParseErrorAt mKeyword …` (FS3122), which each
/// `WHILE` production applies, and the empty `atomicExprQualification`
/// returns `fun e mLhs mDot -> reportParseErrorAt mDot …` (FS0599), which
/// the qualified expression applies. Following those functions through
/// the productions that apply them would settle these; until then each is
/// pinned here as unrejected, naming the production, so that doing so
/// fails this test.
#[test]
fn a_report_in_a_returned_function_makes_no_claim() {
    for (source, production) in [
        ("while true\n", "whileExprCore: declExpr recover"),
        ("let x = a.\n", "atomicExprQualification: "),
    ] {
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let json = crate::common::fcs_ast_batch(tmp.path());
        let graded = grade(tmp.path(), &json);
        let Graded::Unrejected(why) = graded else {
            panic!("{source:?}: expected no claim where FCS rejects, got {graded:?}");
        };
        assert!(why.contains(production), "{source:?}: {why}");
    }
}

/// The engine over every cell of the operand-less-yield, unclosed-`begin`
/// and bracket-leftovers grids, read from FCS's own terminals and graded
/// against FCS's verdict ([`grade`]): it rejects no cell FCS accepts, and
/// each cell FCS rejects that it does not is pinned in
/// `tests/manifests/fsyacc_grids.txt` as [`Graded::Unrejected`].
#[test]
fn engine_over_the_recovery_grids() {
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
    cells.sort();
    cells.dedup();
    let graded: Vec<(String, Option<Result<String, String>>)> = par_map(cells.len(), |i| {
        let source = &cells[i];
        let key = format!("{source:?}");
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let graded = match grade(tmp.path(), &fcs_ast_batch(tmp.path())) {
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
