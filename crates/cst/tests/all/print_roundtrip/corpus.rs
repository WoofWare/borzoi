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
//!   own declarations rather than the module; D also counts each `#nowarn` or
//!   `#warnon` directive the parser read), or why the file has no tree
//!   (a signature file, a parse error) or no grade (`fcs-error`: fcs-dump
//!   cannot serialise the parse of a stress test this deep). Modelling more of F# moves lines, and
//!   the regenerated manifest shows which files gained; losing coverage moves
//!   them back, visibly. A `.fs` or `.fsx` file with a conditional-compilation
//!   directive is read twice, each reading round-tripped and given its line:
//!   with no symbol defined, under the file's key, and as FCS's check reads it
//!   ([`super::symbols`]), under the key with ` (as checked)` after it
//!   ([`AS_CHECKED`]), so that a branch only a defined symbol reads is printed
//!   too. Where the two readings lower to one tree, the second line reuses the
//!   first's outcome.
//! * **The check-level manifest: how each file's printing checks against the
//!   file.** The population is every `.fs` and `.fsx` file that lowers whole
//!   ([`lower_whole`]: nothing dropped, so it holds no warn directive the
//!   parser read, and at least one declaration kept) and that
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

#[derive(Clone)]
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

/// What the tree has no form for: a `#nowarn` or `#warnon` directive the
/// parser read. It sits in no declaration, so each is counted dropped on its
/// own: the printing of a file holding one would report the warnings the
/// file silences.
pub const WARN_DIRECTIVE: Decline = Decline("a #nowarn or #warnon directive");

/// [`lower_source`] of the text `parse` is the parse of, with one
/// [`WARN_DIRECTIVE`] dropped for each warn directive in it. A directive in
/// a branch of an `#if` that is not taken is inactive code, no such token.
fn lower_parse(parse: &Parse) -> Result<(ImplFile<DefaultVersion>, Tally), &'static str> {
    if !parse.errors.is_empty() {
        return Err("parse errors");
    }
    let Ok(root) = catch_unwind_silent(|| normalise_parse(parse)) else {
        return Err("not normalisable");
    };
    let (tree, mut tally) =
        lower_file_lossy::<DefaultVersion>(&root).map_err(|Decline(why)| why)?;
    let directives = parse
        .root
        .descendants_with_tokens()
        .filter(|element| element.kind() == SyntaxKind::WARN_DIRECTIVE)
        .count();
    tally
        .dropped
        .extend(std::iter::repeat_n(WARN_DIRECTIVE, directives));
    Ok((tree, tally))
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
/// with nothing dropped, a warn directive ([`WARN_DIRECTIVE`]) included, and
/// at least one declaration kept. `None` for a text with no such tree.
pub fn lower_whole(src: &str, kind: SourceKind) -> Option<ImplFile<DefaultVersion>> {
    whole_tree(&read_as_checked(src, kind).parse)
}

/// The tree of the text `parse` is the parse of, if lowering it drops
/// nothing and keeps at least one declaration.
fn whole_tree(parse: &Parse) -> Option<ImplFile<DefaultVersion>> {
    let (tree, tally) = lower_parse(parse).ok()?;
    (tally.kept > 0 && tally.dropped.is_empty()).then_some(tree)
}

impl Outcome {
    /// The outcome's manifest value, or why the tree did not round-trip.
    fn line(&self) -> Result<String, &str> {
        match self {
            Outcome::Skipped(why) => Ok((*why).to_owned()),
            Outcome::RoundTripped { kept, dropped } => {
                Ok(format!("kept={kept} dropped={}", dropped.len()))
            }
            Outcome::Failed(why) => Err(why),
        }
    }
}

/// The suffix of the manifest key of a file's line for its reading as FCS's
/// check reads it.
const AS_CHECKED: &str = " (as checked)";

/// What the round trip finds of one corpus file.
struct Swept {
    /// Its outcome read with no symbol defined, under the file's own key.
    plain: Outcome,
    /// For a `.fs` or `.fsx` file in UTF-8 that holds a conditional-compilation
    /// directive, its outcome read as FCS's check reads it, under the key
    /// with [`AS_CHECKED`] after it.
    as_checked: Option<AsChecked>,
}

/// A file's outcome read as FCS's check reads it ([`read_as_checked`]).
struct AsChecked {
    outcome: Outcome,
    /// Whether that reading lowers to another tree or tally than the plain
    /// one. Where it does not, the plain reading's outcome is the outcome,
    /// and FCS is not asked again: the round trip reads nothing but the tree.
    own_tree: bool,
}

impl Swept {
    /// Each outcome with its manifest key, `key` being the file's.
    fn keyed(self, key: &str) -> Vec<(String, Outcome)> {
        let mut keyed = vec![(key.to_owned(), self.plain)];
        if let Some(AsChecked { outcome, .. }) = self.as_checked {
            keyed.push((format!("{key}{AS_CHECKED}"), outcome));
        }
        keyed
    }
}

/// A lowering's outcome under the round trip: the tree printed and held to
/// the property ([`check_printed`]).
fn round_trip(lowered: &Result<(ImplFile<DefaultVersion>, Tally), &'static str>) -> Outcome {
    let (tree, tally) = match lowered {
        Ok(lowered) => lowered,
        Err(why) => return Outcome::Skipped(why),
    };
    let printed = print_impl_file(tree);
    match catch_unwind_silent(|| check_printed(&printed, tree)) {
        Ok(Ok(())) => Outcome::RoundTripped {
            kept: tally.kept,
            dropped: tally.dropped.clone(),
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

/// The round trip's findings of the corpus file at `path`: the file read with
/// no symbol defined, and a `.fs` or `.fsx` file with a conditional-compilation
/// directive read as FCS's check reads it as well.
fn sweep_file(path: &std::path::Path) -> Swept {
    let skipped = |why| Swept {
        plain: Outcome::Skipped(why),
        as_checked: None,
    };
    let src = match read_corpus_source(path) {
        Ok(src) => src,
        Err(err) if err.is_non_utf8() => return skipped("non-utf8"),
        Err(err) => panic!("{err}"),
    };
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let kind = match extension.as_deref() {
        Some("fsi") => return skipped("signature file"),
        Some("fs") => Some(SourceKind::File),
        Some("fsx") => Some(SourceKind::Script),
        _ => None,
    };
    let plain = lower_source(&src);
    let plain_outcome = round_trip(&plain);
    let as_checked = kind.and_then(|kind| {
        let reading = read_as_checked(&src, kind);
        if !holds_a_conditional_directive(&reading.parse) {
            return None;
        }
        let lowered = lower_parse(&reading.parse);
        let own_tree = lowered != plain;
        Some(AsChecked {
            outcome: if own_tree {
                round_trip(&lowered)
            } else {
                plain_outcome.clone()
            },
            own_tree,
        })
    });
    Swept {
        plain: plain_outcome,
        as_checked,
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

    let swept = par_map(files.len(), |i| sweep_file(&files[i]));

    let conditional = swept.iter().filter(|s| s.as_checked.is_some()).count();
    let own_tree = swept
        .iter()
        .filter(|s| s.as_checked.as_ref().is_some_and(|a| a.own_tree))
        .count();
    let mut entries = Vec::new();
    let mut failures = Vec::new();
    let mut census: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut kept_total, mut dropped_total) = (0, 0);
    for (path, swept) in files.iter().zip(swept) {
        for (key, outcome) in swept.keyed(&corpus_relative(&root, path)) {
            if let Outcome::RoundTripped { kept, dropped } = &outcome {
                kept_total += kept;
                dropped_total += dropped.len();
                for Decline(why) in dropped {
                    *census.entry(why).or_default() += 1;
                }
            }
            match outcome.line() {
                Ok(verdict) => entries.push((key, verdict)),
                Err(why) => failures.push(format!("{key}: {why}")),
            }
        }
    }

    let mut ranked: Vec<_> = census.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    eprintln!(
        "{} files | {conditional} of them .fs or .fsx files with a conditional directive, \
         read as FCS's check reads them as well, {own_tree} of those to another tree | \
         {kept_total} declarations printed and round-tripped | {dropped_total} dropped",
        files.len()
    );
    eprintln!("dropped declarations and warn directives by reason:");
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

/// A `.fs` or `.fsx` file with a conditional-compilation directive is round
/// tripped on two readings, each with its own line: with no symbol defined,
/// and as FCS's check reads it, which defines `INTERACTIVE` for both kinds
/// ([`ORACLE_DEFINED`]). A file with no directive has one line.
#[test]
fn a_file_with_a_conditional_directive_is_round_tripped_on_both_readings() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    // Each line, and whether the second reading lowered to a tree or tally
    // of its own.
    let lines = |name: &str, text: &str| -> (Vec<(String, String)>, Option<bool>) {
        let path = directory.path().join(name);
        std::fs::write(&path, text).expect("write the file");
        let swept = sweep_file(&path);
        let own_tree = swept.as_checked.as_ref().map(|a| a.own_tree);
        let lines = swept
            .keyed(name)
            .into_iter()
            .map(|(key, outcome)| {
                let line = outcome
                    .line()
                    .unwrap_or_else(|why| panic!("{key} did not round-trip: {why}"));
                (key, line)
            })
            .collect();
        (lines, own_tree)
    };
    let line = |key: &str, value: &str| (key.to_owned(), value.to_owned());
    assert_eq!(
        lines("Plain.fs", "let x = 1\n"),
        (vec![line("Plain.fs", "kept=1 dropped=0")], None)
    );
    for name in ["Conditional.fs", "Conditional.fsx"] {
        assert_eq!(
            lines(name, "#if INTERACTIVE\nlet x = 1\n#endif\n"),
            (
                vec![
                    line(name, "kept=0 dropped=0"),
                    line(&format!("{name}{AS_CHECKED}"), "kept=1 dropped=0"),
                ],
                Some(true)
            ),
            "{name}"
        );
        // Another tree with the same tally: round-tripped again, not reused.
        assert_eq!(
            lines(
                name,
                "#if INTERACTIVE\nlet x = 1\n#else\nlet x = \"a\"\n#endif\n"
            ),
            (
                vec![
                    line(name, "kept=1 dropped=0"),
                    line(&format!("{name}{AS_CHECKED}"), "kept=1 dropped=0"),
                ],
                Some(true)
            ),
            "{name}"
        );
        // Read alike either way: one tree, and the outcome reused.
        assert_eq!(
            lines(name, "#if UNDEFINED\nlet y = 2\n#endif\nlet x = 1\n"),
            (
                vec![
                    line(name, "kept=1 dropped=0"),
                    line(&format!("{name}{AS_CHECKED}"), "kept=1 dropped=0"),
                ],
                Some(false)
            ),
            "{name}"
        );
    }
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
