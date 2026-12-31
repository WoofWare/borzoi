//! Differential test (`parser::parse` vs FCS) of FS1208, the error for an
//! operator that F#'s grammar reads as a prefix operator but that is not a
//! valid one (`~-p`, `.!p`, `let (~++) x = x`), over random token strings.
//!
//! Our parser reports FS1208 only where it is sure F# does. This test checks
//! the properties that claim rests on, and nothing else (not the other
//! errors):
//!
//! * **We reject whatever F# rejects with FS1208 alone.** If every error F#'s
//!   parser reports is FS1208, our parser reports at least one error.
//! * **We never report FS1208 in a file F# accepts.**
//! * **Where each side's only error is FS1208, the ranges are F#'s**, but for
//!   the shapes [`RANGE_EXCEPTIONS`] lists.
//!
//! A source is `let x = <tokens>` or `let <tokens> = p`, where the tokens are
//! drawn from [`TOKENS`] (operators that F# reads as prefix operators, valid
//! and invalid, beside identifiers, literals, keywords and other operators),
//! with a space between two tokens or none, and brackets that are mostly
//! balanced. [`diff_invalid_prefix_random`] runs a fixed seed on every test
//! pass; [`deep_diff_invalid_prefix_random`] runs more, from any seed.
//!
//! [`KNOWN`] pins the sources of the fixed seed that fail for a bug older than
//! this test, with the bug's issue. Each must still fail.

use std::collections::{BTreeSet, HashSet};
use std::io::Write as _;
use std::ops::Range;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};

use crate::common::fcs_record::read_fcs_record;
use crate::common::{fcs_ast_batch_at, fcs_diagnostic_spans, par_map};

/// Our message for FS1208 at a prefix application.
const USE_MESSAGE: &str = "Invalid prefix operator";

/// Our message for FS1208 at a parenthesised operator name.
const DEFINITION_MESSAGE: &str = "Invalid operator definition. Prefix operator definitions must use a valid prefix operator name.";

/// The tokens a source is drawn from, by kind, but for the closing brackets,
/// which [`random_source`] places. [`random_source`] draws a kind by its weight,
/// then a token of it.
const TOKENS: &[(u64, &[&str])] = &[
    (
        8,
        &["p", "f", "a.b", "1", "1.0", "\"s\"", "()", "_", "true"],
    ),
    // Operators F#'s grammar reads before an operand: valid and invalid
    // `PREFIX_OP`s, and the other classes `minusExpr` and `argExpr` take.
    (
        6,
        &[
            "~-", "~~", "~++", "~", "!", "!!", ".!", "?!", ".~", "!=", "-", "+", "-.", "%", "&",
            "&&", "++", ".+", "@", "^^", "^", "?",
        ],
    ),
    (
        2,
        &["|>", "*", "<", ">", "=", ":", ".", ",", ";", "->", ".."],
    ),
    // Openers; each has its closer in [`CLOSERS`].
    (3, &["(", "[", "[|", "{", "begin"]),
    (1, &["if", "then", "else", "fun", "let", "in", "new"]),
];

/// One token of [`TOKENS`], drawn by the weights of its kinds.
fn random_token(rng: &mut SplitMix64) -> &'static str {
    let total: u64 = TOKENS.iter().map(|(weight, _)| weight).sum();
    let mut at = rng.next() % total;
    for (weight, tokens) in TOKENS {
        if at < *weight {
            return tokens[rng.below(tokens.len())];
        }
        at -= weight;
    }
    unreachable!("the draw is below the weights' total")
}

/// Each opener in [`TOKENS`], with its closer.
const CLOSERS: &[(&str, &str)] = &[
    ("(", ")"),
    ("[", "]"),
    ("[|", "|]"),
    ("{", "}"),
    ("begin", "end"),
];

/// Where a source's tokens go: an expression, and a pattern (which holds a
/// parenthesised operator name, as in `let (~++) x = x`).
const CONTEXTS: &[(&str, &str)] = &[("let x = ", "\n"), ("let ", " = p\n")];

/// The sources of [`diff_invalid_prefix_random`]'s seed that fail for an older
/// bug, with the bug's issue.
const KNOWN: &[(&str, u32)] = &[];

/// Where each side's only error is FS1208 but a range of ours is not F#'s:
/// why, and whether a pair of ranges (ours, F#'s) in `source` is that case.
type RangeException = (&'static str, fn(&str, &Range<usize>, &Range<usize>) -> bool);

/// Each known way our FS1208 range differs from F#'s.
const RANGE_EXCEPTIONS: &[RangeException] = &[(
    "an operand `?a`: F#'s range leaves out the `?` (`~- ?a`)",
    |source, ours, fcs| {
        ours.end == fcs.end
            && source[ours.start..].starts_with('?')
            && source[ours.start + 1..fcs.start].trim().is_empty()
    },
)];

/// Whether `ours` and `fcs`, which differ, differ only as [`RANGE_EXCEPTIONS`]
/// allow: range by range, each pair equal or a known exception.
fn known_range_difference(source: &str, ours: &[Range<usize>], fcs: &[Range<usize>]) -> bool {
    ours.len() == fcs.len()
        && ours.iter().zip(fcs).all(|(o, f)| {
            o == f
                || RANGE_EXCEPTIONS
                    .iter()
                    .any(|(_, is_case)| is_case(source, o, f))
        })
}

/// SplitMix64: a small deterministic generator, so a failing seed reproduces.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `true` with probability `numerator / denominator`.
    fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        self.next() % denominator < numerator
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One random source: up to eight tokens in one of [`CONTEXTS`].
fn random_source(rng: &mut SplitMix64) -> String {
    let (before, after) = CONTEXTS[rng.below(CONTEXTS.len())];
    let length = 1 + rng.below(8);
    let mut open: Vec<&str> = Vec::new();
    let mut tokens: Vec<&str> = Vec::new();
    for _ in 0..length {
        if let Some(&closer) = open.last()
            && rng.chance(1, 5)
        {
            tokens.push(closer);
            open.pop();
            continue;
        }
        if rng.chance(1, 40) {
            // An unbalanced closer.
            tokens.push(CLOSERS[rng.below(CLOSERS.len())].1);
            continue;
        }
        let token = random_token(rng);
        if let Some(&(_, closer)) = CLOSERS.iter().find(|(opener, _)| *opener == token) {
            open.push(closer);
        }
        tokens.push(token);
    }
    while let Some(closer) = open.pop() {
        if rng.chance(9, 10) {
            tokens.push(closer);
        }
    }
    let mut source = before.to_owned();
    for (i, token) in tokens.iter().enumerate() {
        if i > 0 && rng.chance(2, 3) {
            source.push(' ');
        }
        source.push_str(token);
    }
    source.push_str(after);
    source
}

fn random_sources(seed: u64, cases: usize) -> Vec<String> {
    let mut rng = SplitMix64(seed);
    let mut seen = HashSet::new();
    (0..cases)
        .map(|_| random_source(&mut rng))
        .filter(|source| seen.insert(source.clone()))
        .collect()
}

/// How a source fails the two properties, if it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    /// F#'s only errors are FS1208, and we report none.
    WeAccept,
    /// F# accepts, and we report FS1208.
    WeReportFs1208,
    /// Each side's only error is FS1208, and the ranges differ.
    OtherRanges,
}

/// Our FS1208 ranges and F#'s, each sorted.
type BothRanges = (Vec<Range<usize>>, Vec<Range<usize>>);

/// What F#'s parser and ours say about `source`.
struct Graded {
    /// Whether F# reports an error other than FS1208.
    fcs_other_error: bool,
    /// Whether F# reports FS1208.
    fcs_fs1208: bool,
    failure: Option<Failure>,
    /// Each side's FS1208 ranges, sorted, where they differ.
    ranges: Option<BothRanges>,
}

fn grade(source: &str) -> Graded {
    let lang = LanguageVersion::DEFAULT;
    let mut tmp = tempfile::Builder::new()
        .prefix("Cell")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch_at(tmp.path(), &lang.to_string());
    let record = read_fcs_record(&json);
    let fcs_errors: BTreeSet<i64> = record["Diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics for {source:?}: {json}"))
        .iter()
        .filter(|d| d["Severity"] == "Error")
        .map(|d| d["ErrorNumber"].as_i64().expect("an error number"))
        .collect();
    let parse = parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    let we_reject = !parse.errors.is_empty();
    let we_report_fs1208 = parse
        .errors
        .iter()
        .any(|e| e.message == USE_MESSAGE || e.message == DEFINITION_MESSAGE);
    let fcs_fs1208 = fcs_errors.contains(&1208);
    let fcs_other_error = fcs_errors.iter().any(|&n| n != 1208);
    let we_report_only_fs1208 = we_reject
        && parse
            .errors
            .iter()
            .all(|e| e.message == USE_MESSAGE || e.message == DEFINITION_MESSAGE);
    let ranges = (fcs_fs1208 && !fcs_other_error && we_report_only_fs1208)
        .then(|| {
            let mut fcs = fcs_diagnostic_spans(&json, source, 1208);
            fcs.sort_by_key(|r| (r.start, r.end));
            fcs.dedup();
            let mut ours: Vec<_> = parse.errors.iter().map(|e| e.span.clone()).collect();
            ours.sort_by_key(|r| (r.start, r.end));
            (ours, fcs)
        })
        .filter(|(ours, fcs)| ours != fcs);
    let failure = if fcs_fs1208 && !fcs_other_error && !we_reject {
        Some(Failure::WeAccept)
    } else if fcs_errors.is_empty() && we_report_fs1208 {
        Some(Failure::WeReportFs1208)
    } else if ranges
        .as_ref()
        .is_some_and(|(ours, fcs)| !known_range_difference(source, ours, fcs))
    {
        Some(Failure::OtherRanges)
    } else {
        None
    };
    Graded {
        fcs_other_error,
        fcs_fs1208,
        failure,
        ranges,
    }
}

/// Grade every source, and fail on a source that fails a property but is not
/// in `known`, or one in `known` that no longer fails.
fn sweep(what: &str, sources: &[String], known: &[(&str, u32)]) {
    let graded = par_map(sources.len(), |i| grade(&sources[i]));
    let mut failures = Vec::new();
    let mut fixed = Vec::new();
    for (source, graded) in sources.iter().zip(&graded) {
        let is_known = known.iter().any(|(k, _)| k == source);
        match (graded.failure, is_known) {
            (Some(failure), false) => failures.push(match &graded.ranges {
                Some((ours, fcs)) if failure == Failure::OtherRanges => {
                    format!("{failure:?}: {source:?} ours {ours:?} F# {fcs:?}")
                }
                _ => format!("{failure:?}: {source:?}"),
            }),
            (None, true) => fixed.push(source.clone()),
            _ => {}
        }
    }
    let only_fs1208 = graded
        .iter()
        .filter(|g| g.fcs_fs1208 && !g.fcs_other_error)
        .count();
    let accepted = graded
        .iter()
        .filter(|g| !g.fcs_fs1208 && !g.fcs_other_error)
        .count();
    eprintln!(
        "{what}: {} sources, F# accepts {accepted}, F#'s only error is FS1208 in {only_fs1208}",
        sources.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {} {what} sources fail:\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n")
    );
    assert!(
        fixed.is_empty(),
        "these {what} sources are pinned as failing for an older bug but now pass; \
         remove them from KNOWN:\n{fixed:#?}"
    );
    // A sample in which neither property can fail tests nothing.
    assert!(
        accepted > 0 && only_fs1208 > 0,
        "the {what} sample should hold sources F# accepts and sources whose only error is FS1208"
    );
}

/// A fixed seed, run on every test pass.
#[test]
fn diff_invalid_prefix_random() {
    let sources = random_sources(0x1639_F512_08AB_CDEF, 4_000);
    sweep("random", &sources, KNOWN);
}

/// More sources, from any seed: `BORZOI_INVALID_PREFIX_SEED` picks the seed
/// (the clock by default, printed so a failure reproduces) and
/// `BORZOI_INVALID_PREFIX_CASES` the count. Sources that fail for an older bug
/// are not pinned here, so read its failures against [`KNOWN`]'s issues.
#[test]
#[ignore = "deep random sweep; run explicitly when touching FS1208"]
fn deep_diff_invalid_prefix_random() {
    let seed = std::env::var("BORZOI_INVALID_PREFIX_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or_else(|| {
            use std::time::{SystemTime, UNIX_EPOCH};
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock after the epoch")
                .as_nanos() as u64
        });
    let cases: usize = std::env::var("BORZOI_INVALID_PREFIX_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60_000);
    eprintln!("invalid-prefix random sweep seed: {seed} (cases={cases})");
    sweep("deep random", &random_sources(seed, cases), &[]);
}
