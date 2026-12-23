//! Which corpus files parse differently at different language versions, and
//! how (`docs/ast-versioning-plan.md`, D10).
//!
//! Walks the corpus rooted at `BORZOI_CORPUS`, as `parser_corpus` does, and
//! parses every file at every [`LanguageVersion`]. Each version's parse is
//! compared with the preview one's and graded by the first of these that
//! holds:
//!
//! * `S` — the tree differs;
//! * `R` — the tree is the same, but a [`DiagnosticClass::Recovery`]
//!   error differs;
//! * `L` — only [`DiagnosticClass::Legality`] diagnostics or warnings
//!   differ (a warning's `#nowarn` scope can hide it at some versions only,
//!   which no consumer of a guessed reading reads);
//! * `.` — the parse is the same.
//!
//! A file's verdict is one letter per numbered version, oldest first (the
//! manifest's `(columns)` line names them). A verdict with an `S` or an `R` is
//! a version-dependent file: a parse at a guessed version may not read as one
//! at the real version would. A guess is held to the versions from some
//! numbered version up (the lower of the guess and the floor of the compiler
//! that checks the file), and the letters from that column on say whether the
//! file depends on the version there, as `diagnostics_are_invariant_over`
//! must say. One with only `L`s is a file whose newer constructs are
//! faithfully gated at older versions over an unchanged tree, and which a
//! guess may read all the same. Every file whose verdict is not all `.` is
//! listed in `tests/manifests/version_dependence_census.txt`, two-sided like
//! the other corpus manifests:
//!
//! ```text
//! BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all version_dependence_census:: -- --ignored
//! ```
//!
//! Three properties are asserted on every file first, which regeneration
//! cannot bless:
//!
//! * a legality diagnostic at a version names a feature that version lacks;
//! * two versions that agree on every feature whose gate is `Recovery` (the
//!   feature table's `Reshape` and `Severity` rows) parse to the same tree
//!   with the same recovery diagnostics, so no `Diagnose` gate moves either
//!   corpus-wide;
//! * `diagnostics_are_invariant_over`, which parses at two or three
//!   versions only, agrees with the verdict read off all of them, over the
//!   range from every numbered version up to preview.
//!
//! Symbols are empty, as in `parser_corpus`.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use borzoi_cst::language_version::{LanguageFeature, LanguageVersion};
use borzoi_cst::parser::{
    DiagnosticClass, FileKind, Parse, ParseDiagnostic, ParseOptions,
    diagnostics_are_invariant_over, parse_with_options,
};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::par_map::par_map;

use crate::common::corpus_manifest::{
    check_manifest, corpus_count_item, corpus_relative, regenerate_ignored, sort_by_corpus_key,
};
use crate::common::{collect_fsharp_corpus_files, corpus_root, read_corpus_source};

/// The versions a verdict grades, oldest first; each is compared with
/// [`LanguageVersion::Preview`].
const GRADED: [LanguageVersion; 9] = LanguageVersion::NUMBERED;

/// What one file's census found.
enum Outcome {
    NonUtf8,
    Graded {
        /// One letter per [`GRADED`] version.
        verdict: String,
        /// Breaches of the asserted properties.
        breaches: Vec<String>,
    },
}

/// The features whose gates report `Recovery` diagnostics: two versions that
/// support the same ones are in the same band.
fn recovery_features() -> Vec<LanguageFeature> {
    LanguageFeature::ALL
        .into_iter()
        .filter(|&f| DiagnosticClass::of_gate(f) == DiagnosticClass::Recovery)
        .collect()
}

fn band(lang: LanguageVersion, recovery_features: &[LanguageFeature]) -> Vec<bool> {
    recovery_features
        .iter()
        .map(|&f| lang.supports(f))
        .collect()
}

fn same_recovery_errors(a: &Parse, b: &Parse) -> bool {
    a.recovery_errors().eq(b.recovery_errors())
}

/// A parse's recovery errors and warnings, with the parse's own version
/// written out of their messages: a gate's FS3350 names the version it was
/// parsed at (`Feature … is not available in F# 6.0`), so two versions in one
/// band report it in words that differ only there.
fn recovery_up_to_version(p: &Parse) -> [Vec<(Range<usize>, String)>; 2] {
    let pinned = format!("F# {}.", p.lang);
    let normalise = |ds: Vec<&ParseDiagnostic>| {
        ds.into_iter()
            .map(|d| (d.span.clone(), d.message.replace(&pinned, "F# <pinned>.")))
            .collect()
    };
    [
        normalise(p.recovery_errors().collect()),
        normalise(p.recovery_warnings().collect()),
    ]
}

fn grade(p: &Parse, preview: &Parse) -> char {
    if !p.root.structurally_eq(&preview.root) {
        'S'
    } else if !same_recovery_errors(p, preview) {
        'R'
    } else if p.errors != preview.errors || p.warnings != preview.warnings {
        'L'
    } else {
        '.'
    }
}

fn census_file(path: &Path, src: &str, recovery_features: &[LanguageFeature]) -> Outcome {
    let file_kind = if path.extension().and_then(|s| s.to_str()) == Some("fsi") {
        FileKind::Sig
    } else {
        FileKind::Impl
    };
    let symbols = HashSet::new();
    let parse_at = |lang| {
        parse_with_options(
            src,
            ParseOptions {
                file_kind,
                symbols: &symbols,
                lang,
            },
        )
    };
    let parses: Vec<Parse> = GRADED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .map(parse_at)
        .collect();
    let (preview, graded) = parses.split_last().expect("the ladder is not empty");
    let mut breaches = Vec::new();
    for p in &parses {
        for d in p.errors.iter().chain(&p.warnings) {
            if let DiagnosticClass::Legality { feature } = d.class
                && p.lang.supports(feature)
            {
                breaches.push(format!(
                    "a legality diagnostic at {} names {feature:?}, which it supports: {d:?}",
                    p.lang
                ));
            }
        }
    }
    for (i, a) in parses.iter().enumerate() {
        for b in &parses[i + 1..] {
            if band(a.lang, recovery_features) == band(b.lang, recovery_features)
                && !(a.root.structurally_eq(&b.root)
                    && recovery_up_to_version(a) == recovery_up_to_version(b))
            {
                breaches.push(format!(
                    "{} and {} differ only in Diagnose features, but parse differently",
                    a.lang, b.lang
                ));
            }
        }
    }
    let verdict: String = graded.iter().map(|p| grade(p, preview)).collect();
    // Every range a guessed reading is held to runs from a numbered version
    // (the lower of the guess and the compiler's floor) to preview.
    for from in GRADED {
        let dependent = dependent_from(&verdict, from);
        if diagnostics_are_invariant_over(src, &symbols, file_kind, from..=LanguageVersion::MAX)
            == dependent
        {
            breaches.push(format!(
                "diagnostics_are_invariant_over {from} up says {}, but the verdict is {verdict}",
                !dependent
            ));
        }
    }
    Outcome::Graded { verdict, breaches }
}

/// Whether a verdict moves the tree or a `Recovery` error at `from` or any
/// later version. Preview, the baseline, is one, so a move at any graded
/// version before it is a difference within the range.
fn dependent_from(verdict: &str, from: LanguageVersion) -> bool {
    GRADED
        .iter()
        .zip(verdict.chars())
        .any(|(&lang, c)| lang >= from && matches!(c, 'S' | 'R'))
}

#[test]
#[ignore = "parses the corpus at every language version; run with --ignored under nix develop"]
fn census() {
    let root = corpus_root();
    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    assert!(!files.is_empty(), "no .fs/.fsi/.fsx files under {root:?}");
    sort_by_corpus_key(&root, &mut files);
    let recovery_features = recovery_features();

    let outcomes = par_map(files.len(), |i| {
        let path = &files[i];
        match read_corpus_source(path) {
            Ok(src) => census_file(path, &src, &recovery_features),
            Err(err) if err.is_non_utf8() => Outcome::NonUtf8,
            Err(err) => panic!("{err}"),
        }
    });

    let mut entries = vec![
        corpus_count_item(files.len()),
        (
            "(columns)".to_string(),
            GRADED
                .iter()
                .map(LanguageVersion::to_string)
                .collect::<Vec<_>>()
                .join(" "),
        ),
    ];
    let mut breaches = Vec::new();
    let (mut dependent, mut legality_only) = (0usize, 0usize);
    // How many files depend on the version from each graded version up.
    let mut dependent_from_each = [0usize; GRADED.len()];
    for (path, outcome) in files.iter().zip(outcomes) {
        let key = corpus_relative(&root, path);
        match outcome {
            Outcome::NonUtf8 => entries.push((key, "non-utf8".to_string())),
            Outcome::Graded {
                verdict,
                breaches: found,
            } => {
                breaches.extend(found.into_iter().map(|b| format!("{key}: {b}")));
                for (count, from) in dependent_from_each.iter_mut().zip(GRADED) {
                    *count += usize::from(dependent_from(&verdict, from));
                }
                if verdict.contains(['S', 'R']) {
                    dependent += 1;
                } else if verdict.contains('L') {
                    legality_only += 1;
                }
                if verdict.chars().any(|c| c != '.') {
                    entries.push((key, verdict));
                }
            }
        }
    }
    eprintln!(
        "{} files | {dependent} version-dependent | {legality_only} differing in legality \
         diagnostics only",
        files.len()
    );
    eprintln!(
        "version-dependent from each version up: {}",
        GRADED
            .iter()
            .zip(dependent_from_each)
            .map(|(from, count)| format!("{from}: {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(
        breaches.is_empty(),
        "{} breaches of the census's properties:\n{}",
        breaches.len(),
        breaches.join("\n")
    );
    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        "version_dependence_census",
        &manifest,
        &regenerate_ignored("version_dependence_census"),
    );
}
