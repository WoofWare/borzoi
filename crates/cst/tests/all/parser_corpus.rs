//! Run the recursive-descent parser over a real F# source tree and report.
//!
//! Walks the corpus rooted at `BORZOI_CORPUS` (the `fsharp-src` flake
//! input under `nix develop`) and runs [`parse`] / [`parse_sig`] on every
//! `.fs` / `.fsx` / `.fsi` file. Two tiers of check:
//!
//! * **Universal hard invariant — lossless round-trip.** Whatever the parser
//!   does (success, recovery, or errors), the green tree must reproduce the
//!   source byte-for-byte (`root.text() == src`). A failure here is a real
//!   byte-dropping bug, never a "feature not implemented yet" gap, so it is a
//!   hard assertion for every file the parser returns from.
//! * **The manifest — every file's outcome, exactly.** The parser is
//!   intentionally incomplete, so some real files still produce parse errors.
//!   The corpus is content-addressed (pinned in `flake.nix`) and the parser is
//!   deterministic, so which files those are is a fixed fact, and the sweep
//!   checks it exactly against `tests/manifests/parser_corpus.txt`: one keyed
//!   line per file that parses with errors or is skipped as non-UTF-8, and one
//!   counting the corpus files. The clean parses are the files not listed, so a
//!   file moving into or out of the clean set moves a listed line; no line
//!   counts the sweep's own verdicts, so two independent changes merge key by
//!   key.
//!
//!   The comparison is **two-sided**: improving the parser fails it just as a
//!   regression does. Parse one more file cleanly and it goes red until the
//!   manifest is regenerated and the diff committed, which is what keeps the
//!   record honest between measurements:
//!
//!   ```text
//!   BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all parser_corpus:: -- --ignored
//!   ```
//!
//!   The alternative — a one-sided floor with slack nobody re-measures — is what
//!   let the clean-parse count sit 2,401 files below the truth while the sweep
//!   ran nowhere. Regeneration cannot bless a panic or a round-trip failure:
//!   those assertions run first.
//!
//! Symbols are empty (plain [`parse`]), matching the lexer corpus test: every
//! `#if <ident>` is false, so the `#else` / post-`#endif` branch is active.
//! Per-file SCFLAGS-aware symbol sets are future work (same caveat as the
//! lexer sweep).
//!
//! `#[ignore]`d by default: parsing all ~6.4k files takes a couple of minutes,
//! too slow for every `cargo test` run. Like the LSP sweep
//! (`crates/lsp/tests/all/parser_corpus_sweep.rs`), run it on demand with
//! `cargo test -p borzoi-cst --test all parser_corpus:: -- --ignored`
//! (under `nix develop`, which sets `BORZOI_CORPUS`).

use std::path::{Path, PathBuf};

use borzoi_cst::parser::{Parse, parse, parse_sig};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::par_map::par_map;

use crate::common::corpus_manifest::{
    check_manifest, corpus_count_item, corpus_relative, regenerate_ignored, sort_by_corpus_key,
};
use crate::common::{
    catch_unwind_silent, collect_fsharp_corpus_files, corpus_root, read_corpus_source,
};

// Why a manifest and not a bound on the clean-parse count: a one-sided floor
// on it, measured as 3227 / 6367 in June 2026, was still 3227 on 2026-07-31
// when the truth was 5628 / 6344 — 2,401 files of slack, enough to un-parse a
// third of the corpus without failing, because nothing ran this sweep. Even an
// exact count cannot see one file gained while another is lost; the manifest
// pins the set of files, not only its size.
//
// The raw parser panicking on a corpus file used to be ratcheted (`MAX_PANICS`,
// 7 when it was last measured in June 2026). It reaches zero on the pinned
// corpus, so the ceiling became an invariant and is asserted as one below.
//
// The LSP wraps the parser in `catch_unwind` so a panic never kills the server
// (see `crates/lsp/tests/all/parser_corpus_sweep.rs`, which asserts exactly
// that); a panic here is still a latent bug worth failing on.

#[derive(Default)]
struct Tally {
    total: usize,
    panics: Vec<PathBuf>,
    roundtrip_failures: Vec<PathBuf>,
    files_with_errors: Vec<PathBuf>,
    clean: usize,
    non_utf8: Vec<PathBuf>,
}

/// What parsing one corpus file found, for the serial [`Tally`].
enum FileOutcome {
    NonUtf8,
    Panicked,
    Parsed { round_trips: bool, clean: bool },
}

fn run_parse(path: &Path, src: &str) -> Parse {
    let is_sig = path.extension().and_then(|s| s.to_str()) == Some("fsi");
    if is_sig { parse_sig(src) } else { parse(src) }
}

#[test]
#[ignore = "full-corpus parse (~2 min); run with --ignored under nix develop"]
fn parse_fsharp_corpus() {
    let root = corpus_root();

    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    assert!(!files.is_empty(), "no .fs/.fsi/.fsx files under {root:?}");
    // Host-independent order, and a loud failure if two files share a key.
    sort_by_corpus_key(&root, &mut files);

    eprintln!("parsing {} files under {}", files.len(), root.display());

    let outcomes = par_map(files.len(), |i| {
        let path = &files[i];
        let src = match read_corpus_source(path) {
            Ok(src) => src,
            Err(err) if err.is_non_utf8() => return FileOutcome::NonUtf8,
            Err(err) => panic!("{err}"),
        };
        match catch_unwind_silent(|| run_parse(path, &src)) {
            Ok(parsed) => FileOutcome::Parsed {
                round_trips: parsed.root.text() == src.as_str(),
                clean: parsed.errors.is_empty(),
            },
            Err(_) => FileOutcome::Panicked,
        }
    });

    let mut tally = Tally::default();
    for (path, outcome) in files.iter().zip(outcomes) {
        match outcome {
            FileOutcome::NonUtf8 => tally.non_utf8.push(path.clone()),
            FileOutcome::Panicked => {
                tally.total += 1;
                tally.panics.push(path.clone());
            }
            FileOutcome::Parsed { round_trips, clean } => {
                tally.total += 1;
                if !round_trips {
                    tally.roundtrip_failures.push(path.clone());
                }
                if clean {
                    tally.clean += 1;
                } else {
                    tally.files_with_errors.push(path.clone());
                }
            }
        }
    }

    eprintln!(
        "parsed {} files | {} clean ({:.1}%) | {} with errors | {} panics | \
         {} non-UTF-8 skipped | {} round-trip failures",
        tally.total,
        tally.clean,
        100.0 * tally.clean as f64 / tally.total.max(1) as f64,
        tally.files_with_errors.len(),
        tally.panics.len(),
        tally.non_utf8.len(),
        tally.roundtrip_failures.len(),
    );

    // List the panicking files so they are auditable in `--nocapture` output
    // alongside the counts.
    if !tally.panics.is_empty() {
        eprintln!("raw-parser panics ({}):", tally.panics.len());
        for p in &tally.panics {
            eprintln!("  {}", p.display());
        }
    }
    if !tally.non_utf8.is_empty() {
        eprintln!("non-UTF-8 corpus sources ({}):", tally.non_utf8.len());
        for p in &tally.non_utf8 {
            eprintln!("  {}", p.display());
        }
    }

    // --- Universal hard invariant: losslessness ---------------------------
    if !tally.roundtrip_failures.is_empty() {
        eprintln!(
            "\n{} files did not round-trip (lossless invariant violated):",
            tally.roundtrip_failures.len()
        );
        for p in &tally.roundtrip_failures {
            eprintln!("  {}", p.display());
        }
        panic!(
            "{} files failed the lossless round-trip; the parser dropped or \
             rewrote source bytes",
            tally.roundtrip_failures.len()
        );
    }

    // --- Hard invariant: no panics -----------------------------------------
    assert!(
        tally.panics.is_empty(),
        "raw parser panicked on {} files. The corpus panics none of it today, so \
         this is a construct that regressed in — investigate rather than \
         restoring a ceiling.\n{}",
        tally.panics.len(),
        tally
            .panics
            .iter()
            .map(|p| format!("  {}", p.display()))
            .collect::<Vec<_>>()
            .join("\n"),
    );

    // --- Every file's outcome, exactly ----------------------------------------
    // The clean files are the unlisted ones, so every file must be clean or
    // listed for the count to say how many are clean.
    assert_eq!(
        tally.clean + tally.files_with_errors.len() + tally.non_utf8.len(),
        files.len(),
        "every corpus file is clean, listed with errors, or listed as non-UTF-8"
    );
    let entries = std::iter::once(corpus_count_item(files.len()))
        .chain(
            tally
                .files_with_errors
                .iter()
                .map(|p| (corpus_relative(&root, p), "errors".to_string())),
        )
        .chain(
            tally
                .non_utf8
                .iter()
                .map(|p| (corpus_relative(&root, p), "non-utf8".to_string())),
        );
    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        "parser_corpus",
        &manifest,
        &regenerate_ignored("parser_corpus"),
    );
}

/// The lex filter accounts for every significant raw token of every corpus
/// file, by its filtered stream or by its swallowed list and never both
/// ([`crate::common::swallowed::swallowed_partition`]), at each version whose
/// filtered stream can differ in shape.
#[test]
#[ignore = "full-corpus lex filter (~1 min); run with --ignored under nix develop"]
fn swallowed_tokens_partition_the_corpus() {
    use borzoi_cst::language_version::LanguageVersion;

    use crate::common::swallowed::swallowed_partition;

    let root = corpus_root();
    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    assert!(!files.is_empty(), "no .fs/.fsi/.fsx files under {root:?}");
    sort_by_corpus_key(&root, &mut files);
    let failures = par_map(files.len(), |i| {
        let path = &files[i];
        let src = match read_corpus_source(path) {
            Ok(src) => src,
            Err(err) if err.is_non_utf8() => return None,
            Err(err) => panic!("{err}"),
        };
        LanguageVersion::SHAPE_REPRESENTATIVES
            .iter()
            .find_map(|&lang| swallowed_partition(&src, lang).err())
            .map(|failure| format!("{}:\n{failure}", corpus_relative(&root, path)))
    });
    let failures: Vec<String> = failures.into_iter().flatten().collect();
    assert!(
        failures.is_empty(),
        "{} corpus files break the swallowed-token partition:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Each token the lex filter drops sits where FCS's parser reads its
/// `*_IS_HERE`, over the corpus at the default language version: our filtered
/// stream with the dropped tokens put back
/// ([`crate::common::swallowed::with_swallowed`]) against FCS's parser stream
/// ([`crate::common::parse_fcs_parser_stream`]), kind, place and span, in
/// order. A file whose streams part is pinned in
/// `tests/manifests/swallowed_tokens_corpus.txt` with where
/// ([`crate::common::swallowed::parting`], counting filtered tokens): `dropped`
/// when only the place of a dropped token differs there, and `filter` when the
/// filtered streams themselves part, which leaves the dropped tokens after
/// that point unchecked. FCS's side is one
/// `tokens-lexfilter-internal-batch` request per file (about 20 ms of CPU).
#[test]
#[ignore = "full-corpus lex filter against FCS's parser stream; run with --ignored under nix develop"]
fn swallowed_tokens_sit_where_fcs_reads_them_over_the_corpus() {
    use std::collections::HashSet;

    use borzoi_cst::language_version::LanguageVersion;
    use borzoi_cst::lexfilter::filter_collect_swallowed;
    use borzoi_cst::tokens::lex_full_trivia_at;

    use crate::common::swallowed::{Parting, parting, with_swallowed};
    use crate::common::{
        NormalisedToken, fcs_tokens_parser_stream_batch, filtered_kind_name,
        parse_fcs_parser_stream,
    };

    /// Whether a response is a refusal, read without its tokens: one corpus
    /// file has nearly three million, too many for a `serde_json::Value`.
    #[derive(serde::Deserialize)]
    struct Envelope {
        #[serde(rename = "Error")]
        error: Option<serde::de::IgnoredAny>,
    }

    let root = corpus_root();
    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    assert!(!files.is_empty(), "no .fs/.fsi/.fsx files under {root:?}");
    sort_by_corpus_key(&root, &mut files);
    let lang = LanguageVersion::DEFAULT;
    let outcomes = par_map(files.len(), |i| {
        let path = &files[i];
        let key = corpus_relative(&root, path);
        let src = match read_corpus_source(path) {
            Ok(src) => src,
            Err(err) if err.is_non_utf8() => return Some((key, "non-utf8".to_string())),
            Err(err) => panic!("{err}"),
        };
        let json = fcs_tokens_parser_stream_batch(path);
        let envelope: Envelope = serde_json::from_str(&json)
            .unwrap_or_else(|e| panic!("malformed fcs-dump record for {key}: {e}"));
        if envelope.error.is_some() {
            return Some((key, "fcs-error".to_string()));
        }
        let fcs = parse_fcs_parser_stream(&json, &src);
        let raw = lex_full_trivia_at(&src, &HashSet::new(), lang).tokens;
        let (run, swallowed) = filter_collect_swallowed(&raw, lang);
        let ours: Vec<NormalisedToken> = run
            .tokens
            .into_items()
            .map(|(tok, span)| NormalisedToken {
                kind: match tok {
                    Ok(tok) => filtered_kind_name(&tok),
                    Err(e) => format!("LexError({e:?})"),
                },
                start: span.start,
                end: span.end,
            })
            .collect();
        let ours = with_swallowed(ours, &raw, &swallowed);
        let describe = |t: Option<&NormalisedToken>| {
            t.map_or("<end>".to_string(), |t| {
                format!("{}@{}..{}", t.kind, t.start, t.end)
            })
        };
        let filtered = |s: &[NormalisedToken], i: usize| {
            s.iter()
                .filter(|t| !t.kind.ends_with("_IS_HERE"))
                .nth(i)
                .cloned()
        };
        let line = match parting(&ours, &fcs)? {
            Parting::Dropped { filtered, at } => format!(
                "dropped@{filtered} ours {} fcs {}",
                describe(ours.get(at)),
                describe(fcs.get(at))
            ),
            Parting::Filtered(at) => format!(
                "filter@{at} ours {} fcs {}",
                describe(filtered(&ours, at).as_ref()),
                describe(filtered(&fcs, at).as_ref())
            ),
        };
        Some((key, line))
    });
    let entries =
        std::iter::once(corpus_count_item(files.len())).chain(outcomes.into_iter().flatten());
    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        "swallowed_tokens_corpus",
        &manifest,
        &regenerate_ignored("parser_corpus"),
    );
}
