//! A random search for sources whose terminal stream, rebuilt from ours
//! ([`borzoi_cst::parser::fsyacc::terminals`]), differs from FCS's where the
//! grids would not look.
//!
//! The grids find only the layouts somebody thought to put in them. This
//! starts from real source, a window of a few lines of a corpus file or a
//! cell of the token-pair grid, changes it in small ways ([`Edit`]: delete,
//! repeat or swap a token, join two tokens or split one, dedent or indent a
//! line, break a line before a token, cut the source short), and grades the
//! result as the token-pair grid does
//! ([`crate::fsyacc_terminal_pairs_grid::grade`]): exact on names and spans,
//! and a difference must be explained by the lex filter's own stream parting
//! no later. An unexplained source is shrunk ([`shrink`]: drop lines, then
//! tokens, then characters, while the same two terminals still part
//! unexplained) and reported with the seed of its case.
//!
//! A source that holds a conditional-compilation directive (`#if`, `#else`,
//! `#elif`, `#endif`) is declined, and counted: its terminals are compared
//! under the symbols `ast-batch` reads a `.fs` file with, but the lex-filter
//! stream that explains a difference is FCS's under none (the parser-stream
//! request carries no symbols), so the explanation would grade another
//! program.
//!
//! [`seeded_search_finds_nothing_unexplained`] runs a fixed number of cases
//! from a fixed seed, in the `decl-sequence-streams` sweep step. A longer
//! search sets `BORZOI_TERMINAL_SEARCH_SECONDS` (and `BORZOI_TERMINAL_SEARCH_SEED`)
//! and runs the same test.

#![cfg(feature = "fsyacc-terminals")]

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::tokens::{RawKind, lex_full_trivia_at};

use crate::common::{
    collect_fsharp_corpus_files, corpus_root, fcs_parse_symbols, par_map, read_corpus_source,
};
use crate::fsyacc_terminal_pairs_grid::{every_cell, grade};

/// The seeded run's cases.
const SEEDED_CASES: usize = 100_000;
/// The seeded run's seed.
const SEEDED_SEED: u64 = 0x005e_ed2c;
/// The longest window of a corpus file, in lines.
const MAX_WINDOW_LINES: usize = 12;
/// Cases graded side by side between checks of the clock.
const BATCH: usize = 256;

/// xorshift64*: a small, seedable generator, so a case is reproduced from its
/// seed alone.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// One small change to a source.
#[derive(Debug, Clone, Copy)]
enum Edit {
    DeleteToken,
    RepeatToken,
    SwapTokens,
    JoinTokens,
    SplitToken,
    Dedent,
    Indent,
    BreakLineBefore,
    CutShort,
}

const EDITS: [Edit; 9] = [
    Edit::DeleteToken,
    Edit::RepeatToken,
    Edit::SwapTokens,
    Edit::JoinTokens,
    Edit::SplitToken,
    Edit::Dedent,
    Edit::Indent,
    Edit::BreakLineBefore,
    Edit::CutShort,
];

/// The spans of `source`'s tokens that reach the lex filter.
fn token_spans(source: &str) -> Vec<std::ops::Range<usize>> {
    let raw = lex_full_trivia_at(source, &HashSet::new(), LanguageVersion::DEFAULT).tokens;
    (0..raw.len())
        .filter(|&i| match raw.kind(i) {
            RawKind::Lexed(k) => !RawKind::Lexed(k).is_trivia(),
            RawKind::UnterminatedString | RawKind::UnterminatedComment | RawKind::UnknownToken => {
                true
            }
            _ => false,
        })
        .map(|i| raw.span(i))
        .collect()
}

/// The starts of `source`'s lines.
fn line_starts(source: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .filter(|&i| i < source.len())
        .collect()
}

/// `source` with `edit` applied at a place `rng` picks, or `None` where the
/// source has no such place.
fn apply(source: &str, edit: Edit, rng: &mut Rng) -> Option<String> {
    let tokens = token_spans(source);
    let pick = |rng: &mut Rng| tokens.get(rng.below(tokens.len())).cloned();
    let splice = |at: std::ops::Range<usize>, with: &str| {
        format!("{}{with}{}", &source[..at.start], &source[at.end..])
    };
    match edit {
        Edit::DeleteToken => pick(rng).map(|t| splice(t, "")),
        Edit::RepeatToken => pick(rng).map(|t| splice(t.end..t.end, &source[t])),
        Edit::SwapTokens => {
            if tokens.len() < 2 {
                return None;
            }
            let i = rng.below(tokens.len() - 1);
            let (a, b) = (tokens[i].clone(), tokens[i + 1].clone());
            Some(format!(
                "{}{}{}{}{}",
                &source[..a.start],
                &source[b.clone()],
                &source[a.end..b.start],
                &source[a],
                &source[b.end..]
            ))
        }
        Edit::JoinTokens => {
            if tokens.len() < 2 {
                return None;
            }
            let i = rng.below(tokens.len() - 1);
            Some(splice(tokens[i].end..tokens[i + 1].start, ""))
        }
        Edit::SplitToken => {
            let t = pick(rng)?;
            let inner: Vec<usize> = source[t.clone()]
                .char_indices()
                .map(|(i, _)| t.start + i)
                .filter(|&i| i > t.start)
                .collect();
            let at = *inner.get(rng.below(inner.len()))?;
            Some(splice(at..at, " "))
        }
        Edit::Dedent | Edit::Indent => {
            let lines = line_starts(source);
            let at = *lines.get(rng.below(lines.len()))?;
            let by = 1 + rng.below(4);
            if matches!(edit, Edit::Indent) {
                return Some(splice(at..at, &" ".repeat(by)));
            }
            let spaces = source[at..].bytes().take_while(|&b| b == b' ').count();
            (spaces > 0).then(|| splice(at..at + by.min(spaces), ""))
        }
        Edit::BreakLineBefore => {
            let t = pick(rng)?;
            let indent = [0, 1, 4][rng.below(3)];
            Some(splice(
                t.start..t.start,
                &format!("\n{}", " ".repeat(indent)),
            ))
        }
        Edit::CutShort => pick(rng).map(|t| source[..t.start].to_string()),
    }
}

/// The real sources the search starts from: every corpus file that is UTF-8,
/// to take windows of, and the token-pair grid's cells.
struct Seeds {
    files: Vec<String>,
    cells: Vec<String>,
}

fn seeds() -> Seeds {
    let root = corpus_root();
    let paths = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    let files = paths
        .iter()
        .filter_map(|p| read_corpus_source(p).ok())
        .collect();
    Seeds {
        files,
        cells: every_cell(),
    }
}

/// Whether `source` holds a conditional-compilation directive.
fn has_conditional_directive(source: &str) -> bool {
    let raw = lex_full_trivia_at(source, &HashSet::new(), LanguageVersion::DEFAULT).tokens;
    (0..raw.len()).any(|i| {
        matches!(
            raw.kind(i),
            RawKind::HashIf | RawKind::HashElse | RawKind::HashElif | RawKind::HashEndif
        )
    })
}

/// The source of case `seed`: a seed source with one to three edits.
fn case(seeds: &Seeds, seed: u64) -> String {
    let mut rng = Rng::new(seed);
    let mut source = if rng.below(2) == 0 {
        let file = &seeds.files[rng.below(seeds.files.len())];
        let lines = line_starts(file);
        let first = rng.below(lines.len());
        let last = (first + 1 + rng.below(MAX_WINDOW_LINES)).min(lines.len());
        let end = lines.get(last).copied().unwrap_or(file.len());
        file[lines.get(first).copied().unwrap_or(0)..end].to_string()
    } else {
        seeds.cells[rng.below(seeds.cells.len())].clone()
    };
    for _ in 0..1 + rng.below(3) {
        let edit = EDITS[rng.below(EDITS.len())];
        if let Some(next) = apply(&source, edit, &mut rng) {
            source = next;
        }
    }
    source
}

/// The two terminals a pin parts at, without positions: what a shrink must
/// keep.
fn signature(how: &str) -> String {
    how.split_whitespace()
        .filter(|w| !w.starts_with("terminal@") && !w.contains(".."))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `source` parts from FCS unexplained, at the terminals `sig`.
fn still_fails(source: &str, symbols: &HashSet<String>, sig: &str) -> bool {
    matches!(grade(source, symbols), Some((how, Some(_))) if signature(&how) == sig)
}

/// `source` made as small as it can be while it still parts from FCS
/// unexplained at the same terminals: whole lines dropped, then tokens, then
/// characters, until none can be.
pub fn shrink(source: &str, symbols: &HashSet<String>, sig: &str) -> String {
    let mut best = source.to_string();
    loop {
        let before = best.len();
        // Lines.
        let mut i = 0;
        loop {
            let lines: Vec<&str> = best.split_inclusive('\n').collect();
            if i >= lines.len() {
                break;
            }
            let candidate: String = lines
                .iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .map(|(_, l)| *l)
                .collect();
            if still_fails(&candidate, symbols, sig) {
                best = candidate;
            } else {
                i += 1;
            }
        }
        // Tokens.
        let mut i = 0;
        loop {
            let tokens = token_spans(&best);
            let Some(t) = tokens.get(i).cloned() else {
                break;
            };
            let candidate = format!("{}{}", &best[..t.start], &best[t.end..]);
            if still_fails(&candidate, symbols, sig) {
                best = candidate;
            } else {
                i += 1;
            }
        }
        // Characters.
        let mut i = 0;
        while i < best.len() {
            if !best.is_char_boundary(i) {
                i += 1;
                continue;
            }
            let next = best[i..].chars().next().map_or(1, char::len_utf8);
            let candidate = format!("{}{}", &best[..i], &best[i + next..]);
            if still_fails(&candidate, symbols, sig) {
                best = candidate;
            } else {
                i += next;
            }
        }
        if best.len() == before {
            return best;
        }
    }
}

/// Runs cases from `seed` until `cases` are done or `until` passes, and
/// returns each class of unexplained difference (by the two terminals) with
/// its smallest shrunk source and the seed of the case it came from.
fn search(
    seed: u64,
    cases: usize,
    until: Option<Instant>,
) -> (usize, usize, BTreeMap<String, (String, u64)>) {
    let seeds = seeds();
    let symbols = fcs_parse_symbols(Path::new("a.fs"));
    let mut found: BTreeMap<String, (String, u64)> = BTreeMap::new();
    let mut done = 0;
    let mut declined = 0;
    while done < cases && until.is_none_or(|t| Instant::now() < t) {
        let batch = BATCH.min(cases - done);
        let results = par_map(batch, |k| {
            let case_seed = seed.wrapping_add((done + k) as u64);
            let source = case(&seeds, case_seed);
            if has_conditional_directive(&source) {
                return Err(());
            }
            Ok(match grade(&source, &symbols) {
                Some((how, Some(_))) => {
                    let sig = signature(&how);
                    Some((sig.clone(), shrink(&source, &symbols, &sig), case_seed))
                }
                _ => None,
            })
        });
        declined += results.iter().filter(|r| r.is_err()).count();
        for (sig, shrunk, case_seed) in results.into_iter().flatten().flatten() {
            let keep = found
                .get(&sig)
                .is_none_or(|(known, _)| shrunk.len() < known.len());
            if keep {
                found.insert(sig, (shrunk, case_seed));
            }
        }
        done += batch;
    }
    (done, declined, found)
}

#[test]
#[ignore = "a random search against FCS (the `decl-sequence-streams` sweep step); BORZOI_TERMINAL_SEARCH_SECONDS runs it longer"]
fn seeded_search_finds_nothing_unexplained() {
    let seed = std::env::var("BORZOI_TERMINAL_SEARCH_SEED")
        .ok()
        .map_or(SEEDED_SEED, |s| s.parse().expect("a u64 seed"));
    let (cases, until) = match std::env::var("BORZOI_TERMINAL_SEARCH_SECONDS") {
        Ok(s) => (
            usize::MAX,
            Some(Instant::now() + Duration::from_secs(s.parse().expect("seconds"))),
        ),
        Err(_) => (SEEDED_CASES, None),
    };
    let (done, declined, found) = search(seed, cases, until);
    eprintln!(
        "terminal search: {done} cases from seed {seed}, {declined} declined (a conditional \
         directive), {} classes unexplained",
        found.len()
    );
    let report: Vec<String> = found
        .iter()
        .map(|(sig, (source, case_seed))| format!("{sig}: {source:?} (case seed {case_seed})"))
        .collect();
    assert!(
        found.is_empty(),
        "{} classes of source part from FCS's terminals unexplained:\n{}",
        found.len(),
        report.join("\n")
    );
}
