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
//!   ([`lower_whole`]: no conditional-compilation directive, no declaration
//!   dropped and at least one kept) and that FCS checks alone, as written,
//!   with no error at the version it is lowered at. One keyed line per file
//!   of it: the [`Verdict`] of the two checks, which is one-sided (a
//!   difference is one FCS sees; `same` says only that no record the
//!   comparison holds differs). A file with no line is outside
//!   the population, so one that leaves it (a declaration no longer lowers,
//!   the file no longer checks) moves the manifest as a changed verdict does.
//!   The manifest pins the printer's and the lowering's known defects with
//!   everything else; the pairs in [`super::check_level`] hold the comparison
//!   itself.
//!
//! The decline census the round trip prints (not pinned) ranks what to model
//! next.

use std::collections::{BTreeMap, HashSet};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse, parse_with_options};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_print::print_impl_file;
use borzoi_print::tree::ImplFile;
use borzoi_print::version::DefaultVersion;

use super::check_level::{Check, SourceKind, Verdict, check, compare};
use super::lower::{Decline, Tally, lower_file_lossy};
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

/// The tree whose printing the check-level comparison checks against `src`:
/// `src` parsed at the version the oracle checks a text at
/// ([`super::check_level::check`]) and lowered with no declaration dropped
/// and at least one kept. `None` for a text with no such tree, and for one
/// that holds a conditional-compilation directive: the oracle checks every
/// text as a script's project does, which defines symbols (`INTERACTIVE`)
/// this parse is not given, so the tree need not be of the text checked
/// (#1586).
pub fn lower_whole(src: &str) -> Option<ImplFile<DefaultVersion>> {
    let parse = parse_with_options(
        src,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang: LanguageVersion::DEFAULT,
        },
    );
    if holds_a_conditional_directive(&parse) {
        return None;
    }
    let (tree, tally) = lower_parse(&parse).ok()?;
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

/// The check-level verdict of the corpus file at `path`, or `None` for a file
/// outside the population (the module docs define it).
fn check_level_file(path: &std::path::Path) -> Option<Verdict> {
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
    let tree = lower_whole(&src)?;
    let Check::Clean(original) = check(&src, kind) else {
        return None;
    };
    Some(compare(&original, &check(&print_impl_file(&tree), kind)))
}

/// A file with a conditional-compilation directive is outside the population,
/// whichever branch each reader takes; the same words in a string are no
/// directive.
#[test]
fn a_file_with_a_conditional_directive_has_no_check_level_verdict() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let verdict = |name: &str, text: &str| {
        let path = directory.path().join(name);
        std::fs::write(&path, text).expect("write the file");
        check_level_file(&path).map(|verdict| verdict.to_string())
    };
    assert_eq!(verdict("Plain.fs", "let x = 1\n").as_deref(), Some("same"));
    assert_eq!(
        verdict("Quoted.fs", "let x = \"\"\"\n#if INTERACTIVE\n\"\"\"\n").as_deref(),
        Some("same")
    );
    for text in [
        "#if INTERACTIVE\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
        "#if COMPILED\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
        "let x = 1\n#if UNDEFINED\nlet y = 2\n#endif\n",
    ] {
        assert_eq!(verdict("Conditional.fs", text), None, "{text}");
        assert_eq!(verdict("Conditional.fsx", text), None, "{text}");
    }
}

#[test]
#[ignore = "full-corpus check-level differential (~1.5 min); run with --ignored under nix develop"]
fn every_clean_whole_file_keeps_its_check_level_verdict() {
    let root = corpus_root();
    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    sort_by_corpus_key(&root, &mut files);

    let verdicts = par_map(files.len(), |i| check_level_file(&files[i]));

    let entries: Vec<(String, String)> = files
        .iter()
        .zip(verdicts)
        .filter_map(|(path, verdict)| Some((corpus_relative(&root, path), verdict?.to_string())))
        .collect();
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

    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        "print_check_level_corpus",
        &manifest,
        &regenerate_ignored("print_roundtrip::corpus"),
    );
}
