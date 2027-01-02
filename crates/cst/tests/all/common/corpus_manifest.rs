//! The cst corpus gates' manifest vocabulary: where each sweep's checked-in
//! [`Manifest`] lives and the one command that regenerates it.
//!
//! A corpus sweep's entries are keyed ([`Manifest::from_keyed`]): each per-file
//! entry's key is the corpus-relative, `/`-separated path ([`corpus_relative`])
//! and its value the file's bucket, so a [`Manifest`] diff — which is sorted —
//! puts a file's old and new lines next to each other, and two independent
//! changes merge key by key (`tools/manifest-merge.sh`). A sweep that leaves
//! its dominant bucket unlisted counts its *input* instead, in one entry
//! ([`corpus_count_item`]): the bucket is the count less the listed files, and
//! the count moves only with the corpus, so it never conflicts.

use std::path::{Path, PathBuf};

pub use borzoi_oracle_harness::corpus_key::{corpus_relative, sort_by_corpus_key};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

/// Set by `tools/cst-grid-base.sh` to the directory a recovery grid writes its
/// base file into ([`check_no_worse_than_base`]).
const GRID_BASE_OUT_ENV: &str = "BORZOI_GRID_BASE_OUT";

/// The checked-in manifest for the sweep `name`.
pub fn manifest_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/manifests")
        .join(format!("{name}.txt"))
}

/// The command that regenerates the manifest of the `#[ignore]`d sweep in case
/// group `group`.
pub fn regenerate_ignored(group: &str) -> String {
    format!(
        "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all {group}:: -- --ignored"
    )
}

/// The command that regenerates the manifest of the ordinary (not ignored)
/// test selected by `filter`.
pub fn regenerate(filter: &str) -> String {
    format!("{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all {filter}")
}

/// Compare `actual` against the checked-in manifest of sweep `name`.
#[track_caller]
pub fn check_manifest(name: &str, actual: &Manifest, regenerate: &str) {
    check(&manifest_path(name), actual, regenerate);
}

/// The entry counting a sweep's input, `(corpus)` → `files=<files>`: every file
/// it was given, listed or not. Spelled with a leading `(` so it sorts ahead of
/// every path. The caller asserts that every file is listed or in the one
/// unlisted bucket, so the bucket's size is `files` less the listed entries.
pub fn corpus_count_item(files: usize) -> (String, String) {
    ("(corpus)".to_string(), format!("files={files}"))
}

/// The base file of recovery grid `name`: the grid's divergences under the
/// parser on `main` when `tools/cst-grid-base.sh` last ran.
fn base_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/manifests")
        .join(format!("{name}.base.txt"))
}

/// The accepted file of recovery grid `name`
/// (`tests/manifests/<name>.accepted.txt`): the keys the branch is knowingly
/// worse on than the base, pinned line by line under the rule in
/// `docs/parser-recovery-oracle.md` ("What recovery must match"), with the
/// issue that accounts for them in its header. Written by hand: no
/// environment variable rewrites it. Pass it to
/// [`check_no_worse_than_base`] as it is, so a line that no longer diverges
/// fails as stale and a loss not in it fails as worse.
pub fn read_accepted(name: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/manifests")
        .join(format!("{name}.accepted.txt"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("no accepted file at {} ({e})", path.display()));
    Manifest::parse(&text)
        .unwrap_or_else(|(line, e)| panic!("{} is malformed at line {line}: {e}", path.display()))
        .entries()
        .to_vec()
}

/// A recovery grid must not diverge from FCS on any cell where the base
/// parser agrees with it: every key in `divergent` (a cell, or a cell and the
/// declaration it grades, spelled the same under any parser) must be in the
/// grid's base file. Unlike [`check_manifest`], no environment variable
/// rewrites the base from this branch's parser; `tools/cst-grid-base.sh`
/// regenerates it from `main`'s, so a cell this branch makes worse stays red
/// until the parser is fixed or the cell is accepted.
///
/// `accepted` names the keys this branch is knowingly worse on, each listed
/// at the call site with its reason and its issue, under the rule in
/// `docs/parser-recovery-oracle.md` ("What recovery must match"). Every one must still be divergent, so
/// the list cannot outlive the cells it excuses.
///
/// With [`GRID_BASE_OUT_ENV`] set (by that script, running these tests over
/// `main`'s parser), writes `divergent` to that directory instead.
#[track_caller]
pub fn check_no_worse_than_base(name: &str, divergent: &[String], accepted: &[&str]) {
    check_against_base(name, "", divergent, accepted);
}

/// [`check_no_worse_than_base`] for a grid of generated `(name, source)` pairs, whose
/// keys have a source's name and not its text. The base file's header has the digest
/// of them all, for [`check_base_is_of`].
#[track_caller]
pub fn check_sources_no_worse_than_base(
    name: &str,
    sources: &[(String, String)],
    divergent: &[String],
    accepted: &[&str],
) {
    let header = format!("\n{}", digest_line(sources));
    check_against_base(name, &header, divergent, accepted);
}

/// The base file of `name` has these `divergent` keys, and no others, for the sources
/// called `names`.
#[track_caller]
pub fn check_same_as_base(
    name: &str,
    names: &std::collections::HashSet<&str>,
    divergent: &[String],
) {
    if std::env::var_os(GRID_BASE_OUT_ENV).is_some() {
        return;
    }
    let of_source = |key: &&str| key.split(" | ").next().is_some_and(|n| names.contains(n));
    let text = read_base(name);
    let base = Manifest::parse(&text).expect("a base file is a manifest");
    let base: std::collections::BTreeSet<&str> = base
        .entries()
        .iter()
        .map(String::as_str)
        .filter(of_source)
        .collect();
    let actual = divergent.iter().map(String::as_str).collect();
    let moved: Vec<_> = base.symmetric_difference(&actual).collect();
    assert!(
        moved.is_empty(),
        "{} keys of `{name}` are in the base file or in this run, and not in both:\n{moved:#?}",
        moved.len(),
    );
}

/// The base file of `name` must be of these `sources`. If a generator or its seed
/// changes, a name can stand for another source, and what the old one diverged on
/// would excuse the new one.
#[track_caller]
pub fn check_base_is_of(name: &str, sources: &[(String, String)]) {
    if std::env::var_os(GRID_BASE_OUT_ENV).is_some() {
        return;
    }
    let text = read_base(name);
    assert!(
        is_base_of(&text, sources),
        "{} is not of the sources that `{name}` has now. Regenerate it with: bash \
         tools/cst-grid-base.sh",
        base_path(name).display()
    );
}

fn is_base_of(base: &str, sources: &[(String, String)]) -> bool {
    let line = format!("# {}", digest_line(sources));
    base.lines().any(|l| l == line)
}

/// The header line with the 64-bit FNV-1a hash of every name and source in turn, each
/// after its length in bytes.
fn digest_line(sources: &[(String, String)]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for text in sources.iter().flat_map(|(name, source)| [name, source]) {
        let length = (text.len() as u64).to_le_bytes();
        for byte in length.iter().chain(text.as_bytes()) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("Sources: {}, fnv1a64:{hash:016x}", sources.len())
}

fn read_base(name: &str) -> String {
    let path = base_path(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "no base file at {} ({e}). Generate it with: bash tools/cst-grid-base.sh",
            path.display()
        )
    })
}

/// [`check_no_worse_than_base`], with `header` after the rest of the base file's.
#[track_caller]
fn check_against_base(name: &str, header: &str, divergent: &[String], accepted: &[&str]) {
    let actual = Manifest::from_entries(divergent.iter().cloned()).expect("one key per line");
    if let Some(dir) = std::env::var_os(GRID_BASE_OUT_ENV) {
        let path = Path::new(&dir).join(format!("{name}.base.txt"));
        std::fs::write(
            &path,
            actual.render(&format!(
                "Generated by tools/cst-grid-base.sh; do not edit by hand.\n\
                 The grid's divergences under the parser on `main`, one key per line.{header}"
            )),
        )
        .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        return;
    }
    let base = Manifest::parse(&read_base(name)).unwrap_or_else(|(line, e)| {
        panic!(
            "{} is malformed at line {line}: {e}",
            base_path(name).display()
        )
    });
    let base: std::collections::BTreeSet<&str> =
        base.entries().iter().map(String::as_str).collect();
    let stale: Vec<&str> = accepted
        .iter()
        .copied()
        .filter(|k| !actual.entries().iter().any(|e| e == k))
        .collect();
    assert!(
        stale.is_empty(),
        "accepted regressions of `{name}` that no longer diverge; delete them:\n{}",
        stale.join("\n")
    );
    let worse: Vec<&str> = actual
        .entries()
        .iter()
        .map(String::as_str)
        .filter(|k| !base.contains(k) && !accepted.contains(k))
        .collect();
    assert!(
        worse.is_empty(),
        "{} cells of `{name}` diverge from FCS where `main`'s parser agrees with it:\n{}",
        worse.len(),
        worse.join("\n")
    );
}

/// A base file is of the sources it was made from, and of no others: not with one
/// changed, renamed, moved or gone, nor with a letter moved from a name to its source.
#[test]
fn a_base_is_of_its_own_sources_alone() {
    let pair = |name: &str, source: &str| (name.to_string(), source.to_string());
    let sources = vec![pair("1", "let x = 1\n"), pair("2", "let y = 2\n")];
    let base = Manifest::from_entries(["2 | misread".to_string()])
        .expect("one key")
        .render(&digest_line(&sources));
    assert!(is_base_of(&base, &sources), "{base}");
    let others = [
        vec![pair("1", "let x = 2\n"), pair("2", "let y = 2\n")],
        vec![pair("1", "let x = 1\n"), pair("3", "let y = 2\n")],
        vec![pair("2", "let y = 2\n"), pair("1", "let x = 1\n")],
        vec![pair("1", "let x = 1\n")],
        vec![pair("1l", "et x = 1\n"), pair("2", "let y = 2\n")],
    ];
    for other in others {
        assert!(!is_base_of(&base, &other), "{other:?}");
    }
    assert!(!is_base_of(
        "# A base with no digest.\n2 | misread\n",
        &sources
    ));
}
