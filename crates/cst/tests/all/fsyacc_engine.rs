//! FsYacc's engine (`borzoi_cst::parser::fsyacc::engine`) over the terminals
//! FCS's own lex filter returns for a file
//! ([`crate::common::fcs_terminal_places_at`], under the symbols `ast-batch`
//! reads that kind of file with), graded against F# on two things the engine
//! says without running a grammar action:
//!
//! * where it reports syntax errors, which is where F# reports FS0010: only
//!   pars.fsy's `parse_error_rich` makes FS0010, at the range of the last
//!   terminal the lexer handed the parser, so the two lists are compared
//!   exactly, in the order each reports them;
//! * how the run ends: an engine that throws (`End::Threw`) where F#'s parse
//!   ran to its end is a difference.
//!
//! What the engine cannot say, it does not guess. F#'s parse stops where an
//! action throws (FS0192 for `failwith`, FS0193 for anything else, such as
//! `SynLongIdent.Range` on `open A. .`); such a file is listed as F# stopped,
//! read from F#'s record, and its places are not compared.
//!
//! F# reports FS0010 with the file's `#line` directives applied, and the
//! terminals come without them. No directive is recognised here (that would
//! take a rule from F#'s lexer): the places are compared first, and a file
//! whose places agree agrees, directive or not. One whose places differ,
//! where both sides report the same number of syntax errors and the file
//! holds a `#` anywhere or is not UTF-8, is listed as not compared, with
//! both lists of places. That class can hold a file whose places really
//! differ, with no directive at all; it is listed, not passed.
//!
//! Not seen by any grading, here or in the corpus and deletion sweeps: the
//! number of end-of-file copies (20, prim-parsing.fs's `eofCountDown`) and
//! the threshold below which a copy pops for `error` (10). With 19 copies,
//! or a threshold of 5, the gradings pass all the same.

// The engine (`parser::fsyacc::engine`) is behind the test-only
// `fsyacc-engine` feature, which this crate's tests turn on. A revision that
// predates it has no such feature, so `tools/cst-grid-base.sh`, which
// compiles these tests against an older parser, compiles this group empty.
#![cfg(feature = "fsyacc-engine")]

use std::path::Path;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::fsyacc::engine::{self, End, Run};
use borzoi_cst::parser::fsyacc::tables::IMPLEMENTATION_FILE_START_STATE;

use crate::common::FcsPlace;
use crate::common::is_fcs_script_path;
use crate::parser_corpus_diff::BatchMeta;

/// The engine's run over the file at `path`: over the tags of the terminals
/// FCS's lex filter returns for it, which is all it reads, so the file need
/// not be UTF-8.
pub fn run(path: &Path) -> Run {
    let tags = crate::common::fcs_terminal_tags_at(path, &LanguageVersion::DEFAULT.to_string());
    run_tags(path, &tags, engine::STEP_LIMIT)
}

/// The engine over `tags`, the terminals of the file at `path`, for at most
/// `step_limit` steps. A run that reaches the limit says nothing, so this
/// panics, naming the file, rather than grade it.
fn run_tags(path: &Path, tags: &[usize], step_limit: usize) -> Run {
    let input: Vec<u16> = tags
        .iter()
        .map(|&t| u16::try_from(t).expect("a terminal's tag fits the tables"))
        .collect();
    engine::run(&input, IMPLEMENTATION_FILE_START_STATE, step_limit).unwrap_or_else(|_| {
        panic!(
            "the engine took more than {step_limit} steps over {}: no verdict",
            path.display()
        )
    })
}

/// `source` written to a fresh file with `suffix`.
fn source_file(source: &str, suffix: &str) -> tempfile::NamedTempFile {
    let mut tmp = tempfile::NamedTempFile::with_suffix(suffix).expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    tmp
}

/// How the engine's run over a file compares with F#'s parse of it.
#[derive(Debug, PartialEq, Eq)]
pub enum Graded {
    /// The engine accepts, F#'s parse ran to its end, and the engine's
    /// syntax errors are F#'s FS0010s, place for place.
    Agree,
    /// They differ, as the text says: in the places (with F#'s other error
    /// numbers), or the engine threw where F#'s parse ran to its end.
    Differs(String),
    /// F#'s parse stopped on an exception (FS0192 or FS0193, from F#'s own
    /// record), which the engine does not model: no place is compared. The
    /// text has F#'s numbers and how the engine ended.
    FsharpStopped(String),
    /// The places differ, but as many on each side, in a file that holds a
    /// `#` or is not UTF-8, so a `#line` directive may have moved F#'s: not
    /// compared, with both lists of places in the text. A file whose places
    /// really differ can be here too.
    NotCompared(String),
    /// fcs-dump's record has no parse to grade against, as the text says:
    /// its own error for this file, a record that does not read, or one with
    /// no parse status.
    NoFcsVerdict(&'static str),
}

/// `place` as `line:col-line:col`.
fn show(place: &FcsPlace) -> String {
    let ((sl, sc), (el, ec)) = place;
    format!("{sl}:{sc}-{el}:{ec}")
}

/// Grade the engine's run over the file at `path` against `fcs_json`, F#'s
/// `ast-batch` record for it. The record is checked first, as
/// `parser_corpus_diff`'s `classify` checks it: it must be for this path
/// and this kind of file, and carry either its own error or a parse status.
pub fn grade(path: &Path, fcs_json: &str) -> Graded {
    grade_within(path, fcs_json, engine::STEP_LIMIT)
}

/// [`grade`] with the engine run for at most `step_limit` steps.
fn grade_within(path: &Path, fcs_json: &str, step_limit: usize) -> Graded {
    let Ok(meta) = serde_json::from_str::<BatchMeta>(fcs_json) else {
        return Graded::NoFcsVerdict("fcs-record-malformed");
    };
    assert_eq!(
        Path::new(&meta.path),
        path,
        "fcs-dump ast-batch response path did not match request"
    );
    if meta.error.is_some() {
        return Graded::NoFcsVerdict("fcs-error");
    }
    assert_eq!(
        meta.is_script,
        Some(is_fcs_script_path(path)),
        "fcs-dump ast-batch script classification did not match request"
    );
    if meta.parse_had_errors.is_none() {
        return Graded::NoFcsVerdict("fcs-missing-parse-status");
    }
    let terminals =
        crate::common::fcs_terminal_places_at(path, &LanguageVersion::DEFAULT.to_string());
    let tags: Vec<usize> = terminals.iter().map(|&(tag, _)| tag).collect();
    let run = run_tags(path, &tags, step_limit);
    let ended = match run.end {
        End::Accepted => "engine-accepted".to_string(),
        End::Threw(why) => format!("engine-threw({why})"),
    };
    let numbers = crate::common::fcs_error_numbers(fcs_json);
    let stopped: Vec<String> = numbers
        .iter()
        .filter(|&&n| n == 192 || n == 193)
        .map(|n| format!("FS{n:04}"))
        .collect();
    if !stopped.is_empty() {
        return Graded::FsharpStopped(format!("fsharp-stopped({}) {ended}", stopped.join(",")));
    }
    if let End::Threw(why) = run.end {
        return Graded::Differs(format!("differs end engine-threw({why}) fsharp-finished"));
    }
    let ours: Vec<FcsPlace> = run
        .syntax_errors()
        .into_iter()
        .map(|i| terminals[i].1)
        .collect();
    // In the order each reports them: `interpret` reports in the order it
    // meets them, and F# lists its diagnostics in the order they were
    // reported, so a place moved past another shows.
    let theirs = crate::common::fcs_syntax_error_places(fcs_json);
    if ours == theirs {
        Graded::Agree
    } else {
        let list = |places: &[FcsPlace]| -> String {
            places.iter().map(show).collect::<Vec<_>>().join(" ")
        };
        // A `#line` directive moves F#'s places but not how many there are,
        // and no directive is without a `#`; a file that is not UTF-8 (a
        // UTF-16 one, say) is not searched for one.
        if ours.len() == theirs.len() {
            let bytes =
                std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            if bytes.contains(&b'#') || std::str::from_utf8(&bytes).is_err() {
                return Graded::NotCompared(format!(
                    "not-compared: may hold a line directive fsharp[{}] engine[{}]",
                    list(&theirs),
                    list(&ours)
                ));
            }
        }
        // F#'s other errors, as a lead: an action that raises
        // `RecoverableParseError` reports its own error and pops to an error
        // state, which the engine does not, and its places part from there.
        let others: Vec<String> = numbers
            .iter()
            .filter(|&&n| n != 10)
            .map(|n| format!("FS{n:04}"))
            .collect();
        Graded::Differs(format!(
            "differs places fsharp[{}] engine[{}] fsharp-also({})",
            list(&theirs),
            list(&ours),
            others.join(",")
        ))
    }
}

/// [`grade`] over `source` as a file with `suffix`.
fn grade_source(source: &str, suffix: &str) -> Graded {
    let tmp = source_file(source, suffix);
    grade(tmp.path(), &crate::common::fcs_ast_batch(tmp.path()))
}

/// The places of the engine's syntax errors over `source` as a `.fs` file,
/// asserting that it accepts.
fn places(source: &str) -> Vec<FcsPlace> {
    let tmp = source_file(source, ".fs");
    let terminals =
        crate::common::fcs_terminal_places_at(tmp.path(), &LanguageVersion::DEFAULT.to_string());
    let tags: Vec<usize> = terminals.iter().map(|&(tag, _)| tag).collect();
    let run = run_tags(tmp.path(), &tags, engine::STEP_LIMIT);
    assert_eq!(run.end, End::Accepted, "{source:?}");
    run.syntax_errors()
        .into_iter()
        .map(|i| terminals[i].1)
        .collect()
}

/// `let x = 1`: accepted, no syntax error. `let x = )`: one, at the `)`.
/// `let x = (`: none, though F# rejects it: the paren reduces with the
/// block end's copies, `parenExpr: LPAREN OBLOCKEND_COMING_SOON`, whose
/// action reports "Unmatched '('", which is no FS0010. `yield`: none. Each
/// agrees with F#.
#[test]
fn four_inputs() {
    assert_eq!(places("let x = 1\n"), []);
    assert_eq!(places("let x = )\n"), [((1, 8), (1, 9))]);
    assert_eq!(places("let x = (\n"), []);
    assert_eq!(places("yield\n"), []);
    for source in ["let x = 1\n", "let x = )\n", "let x = (\n", "yield\n"] {
        assert_eq!(grade_source(source, ".fs"), Graded::Agree, "{source:?}");
    }
}

/// A stray `)` under `#if INTERACTIVE` or `#if COMPILED`, in a `.fs` and in
/// a `.fsx` file: the engine, over FCS's terminals for each, reports a
/// syntax error in just the files where the symbol is the file kind's, and
/// agrees with F# in all four.
#[test]
fn a_conditional_error_is_read_under_the_files_symbols() {
    for symbol in ["INTERACTIVE", "COMPILED"] {
        let source = format!("#if {symbol}\nlet x = )\n#endif\n");
        for suffix in [".fs", ".fsx"] {
            let tmp = source_file(&source, suffix);
            let errors = run(tmp.path()).syntax_errors().len();
            let active = (symbol == "INTERACTIVE") == (suffix == ".fsx");
            assert_eq!(errors, usize::from(active), "{source:?} as {suffix}");
            assert_eq!(
                grade(tmp.path(), &crate::common::fcs_ast_batch(tmp.path())),
                Graded::Agree,
                "{source:?} as {suffix}"
            );
        }
    }
}

/// A run cut off by the step limit says nothing: on `let x = )`, which
/// agrees with F# in full, grading with too few steps panics, naming the
/// file, rather than grade it.
#[test]
fn running_out_of_steps_is_no_verdict() {
    let tmp = source_file("let x = )\n", ".fs");
    let json = crate::common::fcs_ast_batch(tmp.path());
    assert_eq!(grade(tmp.path(), &json), Graded::Agree);
    let message = panic_message(|| {
        grade_within(tmp.path(), &json, 3);
    });
    assert!(
        message.contains("steps over") && message.contains(&tmp.path().display().to_string()),
        "{message}"
    );
}

/// Where an action throws, F#'s parse stops and the engine, which runs no
/// action, goes on: `open A. .` (FS0193, from `SynLongIdent.Range` on a
/// path with two dots and one name), `type T() =⏎  inherit A. .` (the
/// same), and inline IL that is no type (FS0192, from the IL parser's
/// `failwith` that `ParseAssemblyCodeType` does not catch). Each is listed
/// as F# stopped, read from F#'s record.
#[test]
fn where_fsharp_stops_nothing_is_compared() {
    for (source, stopped) in [
        ("open A. .\n", "FS0193"),
        ("type T() =\n  inherit A. .\n", "FS0193"),
        ("type T = (# \"\" #) member x.P = 1\n", "FS0192"),
    ] {
        let graded = grade_source(source, ".fs");
        let Graded::FsharpStopped(why) = &graded else {
            panic!("{source:?}: {graded:?}");
        };
        assert!(why.contains(stopped), "{source:?}: {why}");
    }
}

/// A `#line` directive that moves F#'s places (`# 1`, `#line 3`, one with
/// no blank after the `#`, one after other text on its line) leaves the
/// file not compared, with both lists of places; one that moves nothing
/// (`# 2` on line 1 names line 2 for the line after it) agrees, as does a
/// file with a directive and no syntax error.
#[test]
fn a_line_directive_leaves_the_places_not_compared() {
    for source in [
        "# 1 \"a.fs\"\nlet x = )\n",
        "#line 3\nlet x = )\n",
        "#42 \"x.fs\"\nlet x = )\n",
        "let a = 1 # 7 \"b.fs\"\nlet x = )\n",
    ] {
        let graded = grade_source(source, ".fs");
        let Graded::NotCompared(why) = &graded else {
            panic!("{source:?}: {graded:?}");
        };
        assert!(why.contains("engine[2:8-2:9]"), "{source:?}: {why}");
    }
    // Two directives that swap the lines F# reports the two errors on: as
    // sets the places are equal, in order they are not.
    let graded = grade_source("# 4 \"a.fs\"\nlet x = )\n# 2 \"a.fs\"\nlet y = )\n", ".fs");
    let Graded::NotCompared(why) = &graded else {
        panic!("swapped: {graded:?}");
    };
    assert!(
        why.contains("fsharp[4:8-4:9 2:8-2:9] engine[2:8-2:9 4:8-4:9]"),
        "{why}"
    );
    for source in ["# 2 \"a.fs\"\nlet x = )\n", "# 1 \"a.fs\"\nlet x = 1\n"] {
        assert_eq!(grade_source(source, ".fs"), Graded::Agree, "{source:?}");
    }
    // UTF-16 with a byte-order mark: its `#` is no byte `#` of its own, and
    // it is not UTF-8.
    let utf16: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(
            "# 1 \"a.fs\"\nlet x = )\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, &utf16).expect("write source");
    let graded = grade(tmp.path(), &crate::common::fcs_ast_batch(tmp.path()));
    assert!(
        matches!(graded, Graded::NotCompared(_)),
        "UTF-16: {graded:?}"
    );
}

/// A place that differs, as many on each side, is not compared only where
/// the file holds a `#`: `let x = )` graded against a record of F#'s whose
/// one FS0010 sits elsewhere differs, and the same with a `#` in a comment
/// is not compared. (No file of the gradings has places that move without a
/// directive, so the record is written here.)
#[test]
fn a_moved_place_is_not_compared_only_beside_a_hash() {
    for (source, compared) in [("let x = )\n", true), ("let x = ) // #\n", false)] {
        let tmp = source_file(source, ".fs");
        let path = serde_json::Value::from(tmp.path().display().to_string());
        let record = format!(
            "{{\"Path\":{path},\"IsScript\":false,\"ParseHadErrors\":true,\"Diagnostics\":\
             [{{\"ErrorNumber\":10,\"Severity\":\"Error\",\"Message\":\"\",\"Range\":\
             {{\"Start\":{{\"Line\":1,\"Col\":0}},\"End\":{{\"Line\":1,\"Col\":3}}}}}}]}}"
        );
        let graded = grade(tmp.path(), &record);
        let differs = matches!(&graded, Graded::Differs(why) if why.contains("fsharp[1:0-1:3]"));
        let not_compared = matches!(&graded, Graded::NotCompared(_));
        assert!(
            if compared { differs } else { not_compared },
            "{source:?}: {graded:?}"
        );
    }
}

/// [`grade`] over each hostile source text (`hostile::source`, the
/// `fsyacc_engine_source` census): a few fixed sources under every mutation
/// of the alphabet, then [`arb_source`]'s, a mutation mixed into one in
/// `hostile::RATE`. The engine reads F#'s own terminals, so any text will
/// do: each must agree, or be one the grading lists for a reason it names
/// (not compared, F# stopped, no verdict from fcs-dump), which is listed in
/// `tests/manifests/fsyacc_hostile.txt` by its text, with both lists of
/// places. A text that differs fails the sweep, naming it.
#[test]
fn the_grading_holds_over_hostile_source() {
    use borzoi_oracle_harness::hostile::{coverage, source};
    use borzoi_oracle_harness::manifest::Manifest;
    let census = coverage::open(file!(), "fsyacc_engine_source", &[]);
    let mut listed: Vec<(String, String)> = Vec::new();
    let fixed = [
        "",
        "let x = )\n",
        "module M\nlet a = 1\n  let b = 2\nlet c = (\n#if X\nlet d = ]\n#endif\n",
    ];
    source::sweep(
        census,
        &crate::common::corpus_manifest::regenerate(
            "fsyacc_engine::the_grading_holds_over_hostile_source",
        ),
        &fixed,
        arb_source(),
        |text| {
            let graded = grade_source(text, ".fs");
            let outcome = match &graded {
                Graded::Agree => "agrees",
                Graded::NotCompared(_) => "not compared",
                Graded::FsharpStopped(_) => "F# stopped",
                Graded::NoFcsVerdict(_) => "no verdict from fcs-dump",
                Graded::Differs(why) => return Err(why.clone()),
            };
            if let Some(why) = pin(graded) {
                listed.push((format!("{text:?}"), why));
            }
            Ok(outcome)
        },
    );
    listed.sort();
    listed.dedup();
    let actual = Manifest::from_keyed(listed).expect("one entry per text");
    crate::common::corpus_manifest::check_manifest(
        "fsyacc_hostile",
        &actual,
        &crate::common::corpus_manifest::regenerate(
            "fsyacc_engine::the_grading_holds_over_hostile_source",
        ),
    );
}

/// Source made of declarations, expressions and the tokens that break them:
/// stray closers, unclosed openers, cut-short keywords, offside lines,
/// conditionals and comments.
fn arb_source() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::prelude::*;
    let fragment = prop_oneof![
        Just("let x = 1"),
        Just("let x ="),
        Just(")"),
        Just("("),
        Just("]"),
        Just("[|"),
        Just("begin"),
        Just("end"),
        Just("match a with"),
        Just("| _ ->"),
        Just("if a then"),
        Just("fun x ->"),
        Just("type T ="),
        Just("module N ="),
        Just("open System"),
        Just("x.Y"),
        Just("a +"),
        Just(","),
        Just(";;"),
        Just("\n"),
        Just("\n    "),
        Just("\n  "),
        Just("// c"),
        Just("(* c *)"),
        Just("\"s\""),
        Just("\n#if X\nlet y = )\n#endif\n"),
    ];
    proptest::collection::vec(fragment, 1..12).prop_map(|frags| frags.join(" "))
}

/// `f`'s panic message, which must come.
fn panic_message(f: impl FnOnce()) -> String {
    let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("a panic");
    caught
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| caught.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .expect("a panic message")
}

/// The record is checked before anything is graded: one for another path,
/// or for the other kind of file, panics; one with fcs-dump's own error for
/// the file, or none that reads, or none with a parse status, is no verdict.
#[test]
fn the_record_is_checked_before_grading() {
    let tmp = source_file("let x = 1\n", ".fs");
    let path = serde_json::Value::from(tmp.path().display().to_string());
    let record = |fields: &str| format!("{{\"Path\":{path},{fields}}}");
    assert_eq!(
        grade(tmp.path(), &record("\"Error\":\"boom\"")),
        Graded::NoFcsVerdict("fcs-error")
    );
    assert_eq!(
        grade(tmp.path(), &record("\"IsScript\":false")),
        Graded::NoFcsVerdict("fcs-missing-parse-status")
    );
    assert_eq!(
        grade(tmp.path(), "not json"),
        Graded::NoFcsVerdict("fcs-record-malformed")
    );
    // Each would grade, with the check taken out: a whole record, with its
    // diagnostics, of a file with no error.
    for (wrong, says) in [
        (
            "{\"Path\":\"elsewhere.fs\",\"IsScript\":false,\"ParseHadErrors\":false,\
             \"Diagnostics\":[]}"
                .to_string(),
            "path did not match",
        ),
        (
            record("\"IsScript\":true,\"ParseHadErrors\":false,\"Diagnostics\":[]"),
            "script classification did not match",
        ),
    ] {
        let message = panic_message(|| {
            grade(tmp.path(), &wrong);
        });
        assert!(message.contains(says), "{wrong}: {message}");
    }
    assert_eq!(
        grade(
            tmp.path(),
            &record("\"IsScript\":false,\"ParseHadErrors\":false,\"Diagnostics\":[]")
        ),
        Graded::Agree
    );
}

/// Each grading that is not [`Graded::Agree`], as a manifest's value.
pub fn pin(graded: Graded) -> Option<String> {
    match graded {
        Graded::Agree => None,
        Graded::Differs(why) | Graded::FsharpStopped(why) | Graded::NotCompared(why) => Some(why),
        Graded::NoFcsVerdict(why) => Some(why.to_string()),
    }
}

/// The engine over every cell of the operand-less-yield, unclosed-`begin`
/// and bracket-leftovers grids, read from FCS's own terminals and graded
/// ([`grade`]): each cell that does not agree is listed in
/// `tests/manifests/fsyacc_grids.txt`, with why.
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
    let pinned: Vec<(String, String)> = par_map(cells.len(), |i| {
        let source = &cells[i];
        let tmp = source_file(source, ".fs");
        pin(grade(tmp.path(), &fcs_ast_batch(tmp.path()))).map(|why| (format!("{source:?}"), why))
    })
    .into_iter()
    .flatten()
    .collect();
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    check_manifest("fsyacc_grids", &actual, &regenerate("fsyacc_engine::"));
}
