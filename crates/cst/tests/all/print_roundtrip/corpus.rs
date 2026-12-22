//! The printer over the corpus: every file lowered to a tree (dropping the
//! declarations the tree does not model), printed, and held to the round-trip
//! property ([`super::check_printed`]); and every file the lowering keeps
//! whole and FCS checks with no error, compared with its printing by what
//! FCS's checker says of each ([`super::check_level`]).
//!
//! Three results:
//!
//! * **Hard invariant: every tree round-trips.** A file whose tree prints as
//!   text FCS rejects or reads back differently is a printer bug (or a hole in
//!   the tree's types), whatever else the file holds.
//! * **The manifest: how much of each file the tree models, exactly.** One keyed
//!   line per file, `kept=K dropped=D` (declarations, counting a nested module's
//!   own declarations rather than the module), or why the file has no tree
//!   (a signature file, a parse error) or no grade (`fcs-error`: fcs-dump
//!   cannot serialise the parse of a stress test this deep). Modelling more of F# moves lines, and
//!   the regenerated manifest shows which files gained; losing coverage moves
//!   them back, visibly.
//! * **The check-level manifest: how each file's printing checks against the
//!   file.** The population is every `.fs` and `.fsx` file that lowers whole
//!   ([`lower_whole`]: no declaration dropped and at least one kept) and that
//!   FCS checks alone, as written, with no error at the version it is lowered
//!   at. A file is lowered as the oracle reads it, under the symbols FCS
//!   checks it under ([`super::symbols`]), so the line of a file with a
//!   conditional-compilation directive is of the branch FCS checks. One keyed
//!   line per file of the population: the [`Verdict`] of the two checks,
//!   or, for a file the oracle gives no check because it declares a member
//!   FCS cannot convert a use of ([`Check::Unanswered`]), a line saying so
//!   ([`UNANSWERED_LINE`]); the verdict is one-sided (a difference is one
//!   FCS sees; `same` says only that no record the comparison holds
//!   differs). A file with no line is outside
//!   the population, so one that leaves it (a declaration no longer lowers,
//!   the file no longer checks) moves the manifest as a changed verdict does.
//!   The manifest pins the printer's and the lowering's known defects with
//!   everything else; the pairs in [`super::check_level`] hold the comparison
//!   itself.
//!
//! The decline census the round trip prints (not pinned) ranks what to model
//! next.

use std::collections::{BTreeMap, BTreeSet};

use borzoi_cst::parser::{Parse, parse};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_print::print_impl_file;
use borzoi_print::tree::ImplFile;
use borzoi_print::version::DefaultVersion;

use super::check_level::{Check, Clean, SourceKind, Verdict, check, compare};
use super::lower::{Decline, Tally, lower_file_lossy};
use super::symbols::{hold_branches, read_as_checked};
use super::{CheckFailure, check_printed, panic_message};
use crate::common::corpus_manifest::{
    check_manifest, corpus_relative, regenerate_ignored, sort_by_corpus_key,
};
use crate::common::normalised_ast::normalise_parse;
use crate::common::{
    catch_unwind_silent, collect_fsharp_corpus_files, corpus_root, par_map, read_corpus_source,
};

enum Outcome {
    /// Why the file has no tree at all.
    Skipped(&'static str),
    /// The file's tree round-tripped.
    RoundTripped { kept: usize, dropped: Vec<Decline> },
    /// The file's tree did not round-trip: a printer bug.
    Failed(String),
}

/// `src`, an implementation file's text, as a tree at the corpus's version,
/// with what lowering it kept and dropped; or why it has no tree.
fn lower_source(src: &str) -> Result<(ImplFile<DefaultVersion>, Tally), &'static str> {
    lower_parse(&parse(src))
}

/// [`lower_source`] of the text `parse` is the parse of.
fn lower_parse(parse: &Parse) -> Result<(ImplFile<DefaultVersion>, Tally), &'static str> {
    if !parse.errors.is_empty() {
        return Err("parse errors");
    }
    let Ok(root) = catch_unwind_silent(|| normalise_parse(parse)) else {
        return Err("not normalisable");
    };
    lower_file_lossy::<DefaultVersion>(&root).map_err(|Decline(why)| why)
}

/// Whether the text `parse` is the parse of holds a conditional-compilation
/// directive, so that what it declares depends on the symbols defined where
/// it is read. Every such dependence starts at an `#if`.
fn holds_a_conditional_directive(parse: &Parse) -> bool {
    parse
        .root
        .descendants_with_tokens()
        .any(|element| element.kind() == SyntaxKind::HASH_IF)
}

/// The tree whose printing the check-level comparison checks against `src`,
/// a text of `kind`: `src` parsed as the oracle reads it
/// ([`read_as_checked`]: at its version and under its symbols) and lowered
/// with no declaration dropped and at least one kept. `None` for a text with
/// no such tree.
pub fn lower_whole(src: &str, kind: SourceKind) -> Option<ImplFile<DefaultVersion>> {
    whole_tree(&read_as_checked(src, kind).parse)
}

/// The tree of the text `parse` is the parse of, if lowering it drops no
/// declaration and keeps at least one.
fn whole_tree(parse: &Parse) -> Option<ImplFile<DefaultVersion>> {
    let (tree, tally) = lower_parse(parse).ok()?;
    (tally.kept > 0 && tally.dropped.is_empty()).then_some(tree)
}

fn sweep_file(path: &std::path::Path) -> Outcome {
    let src = match read_corpus_source(path) {
        Ok(src) => src,
        Err(err) if err.is_non_utf8() => return Outcome::Skipped("non-utf8"),
        Err(err) => panic!("{err}"),
    };
    if path.extension().and_then(|e| e.to_str()) == Some("fsi") {
        return Outcome::Skipped("signature file");
    }
    let (tree, tally) = match lower_source(&src) {
        Ok(lowered) => lowered,
        Err(why) => return Outcome::Skipped(why),
    };
    let printed = print_impl_file(&tree);
    match catch_unwind_silent(|| check_printed(&printed, &tree)) {
        Ok(Ok(())) => Outcome::RoundTripped {
            kept: tally.kept,
            dropped: tally.dropped,
        },
        // fcs-dump could not grade the text; `parser_corpus_diff` buckets the
        // same files' sources the same way.
        Ok(Err(CheckFailure::FcsError(_))) => Outcome::Skipped("fcs-error"),
        Ok(Err(why)) => Outcome::Failed(format!("{why}\n--- printed ---\n{printed}--- end ---")),
        Err(payload) => {
            Outcome::Failed(format!("the check panicked: {}", panic_message(&*payload)))
        }
    }
}

#[test]
#[ignore = "full-corpus print round trip (~30 s); run with --ignored under nix develop"]
fn every_corpus_tree_round_trips() {
    let root = corpus_root();
    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    assert!(!files.is_empty(), "no F# files under {root:?}");
    sort_by_corpus_key(&root, &mut files);

    let outcomes = par_map(files.len(), |i| sweep_file(&files[i]));

    let mut entries = Vec::new();
    let mut failures = Vec::new();
    let mut census: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut kept_total, mut dropped_total) = (0, 0);
    for (path, outcome) in files.iter().zip(outcomes) {
        let key = corpus_relative(&root, path);
        let verdict = match outcome {
            Outcome::Skipped(why) => why.to_owned(),
            Outcome::RoundTripped { kept, dropped } => {
                kept_total += kept;
                dropped_total += dropped.len();
                for Decline(why) in &dropped {
                    *census.entry(why).or_default() += 1;
                }
                format!("kept={kept} dropped={}", dropped.len())
            }
            Outcome::Failed(why) => {
                failures.push(format!("{key}: {why}"));
                continue;
            }
        };
        entries.push((key, verdict));
    }

    let mut ranked: Vec<_> = census.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    eprintln!(
        "{} files | {kept_total} declarations printed and round-tripped | {dropped_total} dropped",
        files.len()
    );
    eprintln!("dropped declarations by reason:");
    for (why, n) in &ranked {
        eprintln!("  {n:>6}  {why}");
    }

    assert!(
        failures.is_empty(),
        "{} corpus trees did not round-trip:\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        "print_roundtrip_corpus",
        &manifest,
        &regenerate_ignored("print_roundtrip::corpus"),
    );
}

/// What the check-level sweep finds of one `.fs` or `.fsx` file.
struct CheckLevel {
    /// What the file is checked as.
    kind: SourceKind,
    /// Whether the file holds a conditional-compilation directive.
    conditional: bool,
    /// Each symbol asked of the oracle to read the file, with its answer
    /// ([`super::symbols::Reading::asked`]).
    asked: BTreeMap<String, bool>,
    /// Whether the file lowers whole.
    whole: bool,
    /// What the file is graded, if it is of the population (the module docs
    /// define it).
    verdict: Option<Graded>,
}

/// What the check-level sweep grades a file of its population.
enum Graded {
    /// The verdict of the two checks, with how many of the file's branches
    /// the reading printed was held to the oracle on, or how the two
    /// readings differ ([`hold_branches`]).
    Compared(Verdict, Result<usize, String>),
    /// The oracle gives the file no check ([`Check::Unanswered`]), so there
    /// is nothing to compare its printing's with.
    Unanswered,
}

/// The manifest's line for a file the oracle gives no check.
const UNANSWERED_LINE: &str = "unanswered: declares a member FCS cannot convert a use of";

/// What the sweep grades a file of whose text `original` is FCS's check,
/// comparing its printing's by `compared`: nothing for a text with errors,
/// which is no file of the population.
fn graded(
    original: Check,
    compared: impl FnOnce(&Clean) -> (Verdict, Result<usize, String>),
) -> Option<Graded> {
    match original {
        Check::Rejected(_) => None,
        Check::Unanswered(_) => Some(Graded::Unanswered),
        Check::Clean(original) => {
            let (verdict, branches) = compared(&original);
            Some(Graded::Compared(verdict, branches))
        }
    }
}

impl Graded {
    /// The file's line in the manifest.
    fn line(&self) -> String {
        match self {
            Graded::Compared(verdict, _) => verdict.to_string(),
            Graded::Unanswered => UNANSWERED_LINE.to_owned(),
        }
    }
}

/// A file the oracle gives no check, a union with a null case and equality
/// the compiler makes, is of the population, with a line of its own and no
/// comparison.
#[test]
fn a_file_the_oracle_refuses_has_a_line_of_its_own() {
    let text = "[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]\n\
                type U =\n    | A\n    | B of string\n";
    let found = graded(check(text, SourceKind::File), |_| {
        panic!("a file the oracle refuses is compared")
    })
    .expect("a file of the population");
    assert_eq!(found.line(), UNANSWERED_LINE);
    let refused = graded(check("let x : int = \"\"\n", SourceKind::File), |_| {
        panic!("a file FCS reports an error in is compared")
    });
    assert!(
        refused.is_none(),
        "a file FCS reports an error in is graded"
    );
}

/// The check-level sweep's findings of the corpus file at `path`, or `None`
/// for a file that is no `.fs` or `.fsx` file in UTF-8.
fn check_level_file(path: &std::path::Path) -> Option<CheckLevel> {
    let extension = path.extension().and_then(|e| e.to_str())?;
    let kind = match extension.to_ascii_lowercase().as_str() {
        "fs" => SourceKind::File,
        "fsx" => SourceKind::Script,
        _ => return None,
    };
    let src = match read_corpus_source(path) {
        Ok(src) => src,
        Err(err) if err.is_non_utf8() => return None,
        Err(err) => panic!("{err}"),
    };
    let reading = read_as_checked(&src, kind);
    let tree = whole_tree(&reading.parse);
    let verdict = tree.as_ref().and_then(|tree| {
        graded(check(&src, kind), |original| {
            (
                compare(original, &check(&print_impl_file(tree), kind)),
                hold_branches(&src, kind, &reading),
            )
        })
    });
    Some(CheckLevel {
        kind,
        conditional: holds_a_conditional_directive(&reading.parse),
        asked: reading.asked,
        whole: tree.is_some(),
        verdict,
    })
}

/// A file with a conditional-compilation directive is of the population, as
/// a `.fs` file and as a `.fsx` one, whichever branch the oracle takes, and
/// its reading is held to the oracle on each branch: the text of #1586, and
/// its like for a symbol the oracle does not define.
#[test]
fn a_file_with_a_conditional_directive_has_a_check_level_verdict() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let grade = |name: &str, text: &str| {
        let path = directory.path().join(name);
        std::fs::write(&path, text).expect("write the file");
        let found = check_level_file(&path).expect("a source file");
        let Some(Graded::Compared(verdict, held)) = found.verdict else {
            panic!("{name} is no file of the population the oracle checks")
        };
        (found.conditional, verdict.to_string(), held)
    };
    assert_eq!(
        grade("Plain.fs", "let x = 1\n"),
        (false, "same".to_owned(), Ok(0))
    );
    for (text, branches) in [
        (
            "#if INTERACTIVE\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            2,
        ),
        (
            "#if COMPILED\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            2,
        ),
        ("let x = 1\n#if UNDEFINED\nlet y = 2\n#endif\n", 1),
    ] {
        for name in ["Conditional.fs", "Conditional.fsx"] {
            assert_eq!(
                grade(name, text),
                (true, "same".to_owned(), Ok(branches)),
                "{name}: {text}"
            );
        }
    }
}

/// The symbols FCS defines where it checks a corpus file, of those the
/// corpus's directives read: its answers, pinned, so that a file comes to be
/// read on another branch only with a change here.
const ORACLE_DEFINED: [&str; 1] = ["INTERACTIVE"];

#[test]
#[ignore = "full-corpus check-level differential (~1.5 min); run with --ignored under nix develop"]
fn every_clean_whole_file_keeps_its_check_level_verdict() {
    let root = corpus_root();
    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    sort_by_corpus_key(&root, &mut files);

    let found = par_map(files.len(), |i| check_level_file(&files[i]));

    let mut entries: Vec<(String, String)> = Vec::new();
    let mut misread: Vec<String> = Vec::new();
    let mut held = 0;
    for (path, found) in files.iter().zip(&found) {
        let Some(graded) = found.as_ref().and_then(|found| found.verdict.as_ref()) else {
            continue;
        };
        let key = corpus_relative(&root, path);
        if let Graded::Compared(_, branches) = graded {
            match branches {
                Ok(branches) => held += branches,
                Err(why) => misread.push(format!("{key}: {why}")),
            }
        }
        entries.push((key, graded.line()));
    }
    let mut census: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, verdict) in &entries {
        *census.entry(verdict).or_default() += 1;
    }
    let mut ranked: Vec<_> = census.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    eprintln!(
        "{} files | {} lower whole and check with no error",
        files.len(),
        entries.len()
    );
    for (verdict, n) in &ranked {
        eprintln!("  {n:>6}  {verdict}");
    }

    let conditional: Vec<&CheckLevel> = found
        .iter()
        .flatten()
        .filter(|found| found.conditional)
        .collect();
    let whole = conditional.iter().filter(|found| found.whole).count();
    let graded = conditional
        .iter()
        .filter(|found| matches!(found.verdict, Some(Graded::Compared(..))))
        .count();
    let on_a_defined_symbol = conditional
        .iter()
        .filter(|found| {
            matches!(found.verdict, Some(Graded::Compared(..)))
                && found.asked.values().any(|&defined| defined)
        })
        .count();
    // Each answer of the oracle's, by the kind of file it was asked for.
    let answers: BTreeSet<(SourceKind, &str, bool)> = found
        .iter()
        .flatten()
        .flat_map(|found| {
            found
                .asked
                .iter()
                .map(|(symbol, &defined)| (found.kind, symbol.as_str(), defined))
        })
        .collect();
    let symbols: BTreeSet<&str> = answers.iter().map(|&(_, symbol, _)| symbol).collect();
    let defined: BTreeSet<&str> = answers
        .iter()
        .filter(|&&(_, _, defined)| defined)
        .map(|&(_, symbol, _)| symbol)
        .collect();
    eprintln!(
        "{} files hold a conditional directive | {whole} of them lower whole | {graded} of those \
         check with no error, {on_a_defined_symbol} of them read under a symbol the oracle defines",
        conditional.len()
    );
    eprintln!(
        "the corpus's directives read {} symbols, of which the oracle defines {defined:?} | \
         {} answers taken from it, two checks each the first time the process asks for one | \
         {held} branches held to it, a check each",
        symbols.len(),
        answers.len()
    );
    assert!(
        misread.is_empty(),
        "the oracle does not read {} files as they are lowered:\n{}",
        misread.len(),
        misread.join("\n")
    );
    assert!(
        graded > 0,
        "no file with a conditional directive has a verdict"
    );
    assert!(
        held > 0,
        "no branch of a file with a verdict was held to the oracle"
    );
    assert!(
        defined.iter().eq(&ORACLE_DEFINED),
        "of the symbols the corpus's directives read FCS defines {defined:?}, not {ORACLE_DEFINED:?}"
    );

    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        "print_check_level_corpus",
        &manifest,
        &regenerate_ignored("print_roundtrip::corpus"),
    );
}
