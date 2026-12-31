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
use borzoi_oracle_harness::manifest::{EntryError, Manifest, UPDATE_ENV, check, update_requested};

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
/// parser on `main` when `tools/cst-grid-base.sh` last ran, less those that have
/// gone since.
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
/// grid's base file. Unlike with [`check_manifest`], an update run puts none
/// there. Only `tools/cst-grid-base.sh` does, from `main`'s parser, so a cell
/// this branch makes worse stays red until the parser is fixed or the cell is
/// accepted.
///
/// Every key in the base must still be divergent too. One that is not would excuse
/// a later change for diverging there again. [`UPDATE_ENV`] takes such keys out, so
/// a change that fixes cells shrinks the base with the manifest.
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
                 The grid's divergences under the parser on `main`, one key per line, less\n\
                 those that have gone since.{header}"
            )),
        )
        .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        return;
    }
    let path = base_path(name);
    let judged = judge(&read_base(name), &actual, accepted, update_requested())
        .unwrap_or_else(|(line, e)| panic!("{} is malformed at line {line}: {e}", path.display()));
    if let Some(text) = &judged.rewritten {
        std::fs::write(&path, text).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        eprintln!(
            "took the keys that no longer diverge out of {}",
            path.display()
        );
    }
    assert!(
        judged.problems.is_empty(),
        "`{name}` against {}:\n{}",
        path.display(),
        judged.problems.join("\n\n")
    );
}

/// What a run says of a grid's base file.
struct Judged {
    /// The base file without the keys that no longer diverge, if it had some and may
    /// be updated.
    rewritten: Option<String>,
    /// Why the grid fails, or nothing.
    problems: Vec<String>,
}

/// Hold the divergences of this run, `actual`, to the base file `text` and to the keys
/// in `accepted`. `update` says whether the base file may lose keys.
fn judge(
    text: &str,
    actual: &Manifest,
    accepted: &[&str],
    update: bool,
) -> Result<Judged, (usize, EntryError)> {
    let base = Manifest::parse(text)?;
    let base: std::collections::BTreeSet<&str> =
        base.entries().iter().map(String::as_str).collect();
    let now: std::collections::BTreeSet<&str> =
        actual.entries().iter().map(String::as_str).collect();
    let (without, gone) = without_gone(text, actual)?;
    let mut problems = Vec::new();
    let mut problem = |keys: &[&str], what: &str| {
        if !keys.is_empty() {
            problems.push(format!("{} keys {what}:\n{}", keys.len(), keys.join("\n")));
        }
    };
    let worse: Vec<&str> = now
        .iter()
        .copied()
        .filter(|k| !base.contains(k) && !accepted.contains(k))
        .collect();
    problem(
        &worse,
        "diverge from FCS and are not in the base file, so `main`'s parser agrees with FCS \
         there. If this branch took a fix back, restore the base file from `main`",
    );
    let stale: Vec<&str> = accepted
        .iter()
        .copied()
        .filter(|k| !now.contains(k))
        .collect();
    problem(
        &stale,
        "are accepted as worse and no longer diverge. Delete them where they are accepted",
    );
    let rewritten = (update && !gone.is_empty()).then_some(without);
    if rewritten.is_none() {
        let gone: Vec<&str> = gone.iter().map(String::as_str).collect();
        problem(
            &gone,
            &format!(
                "of the base file no longer diverge. Left there, each would let a later change \
                 diverge again. The command that regenerates the grid's manifest \
                 ({UPDATE_ENV}=1) takes them out"
            ),
        );
    }
    Ok(Judged {
        rewritten,
        problems,
    })
}

/// The base file `text` without the keys that are not in `actual`, and those keys.
/// Everything else stays as it is.
fn without_gone(
    text: &str,
    actual: &Manifest,
) -> Result<(String, Vec<String>), (usize, EntryError)> {
    let base = Manifest::parse(text)?;
    let actual: std::collections::BTreeSet<&String> = actual.entries().iter().collect();
    let gone: Vec<String> = base
        .entries()
        .iter()
        .filter(|key| !actual.contains(key))
        .cloned()
        .collect();
    let kept: String = text
        .split_inclusive('\n')
        .filter(|line| {
            // A line without its end, as `Manifest::parse` reads it.
            let key = line.lines().next().unwrap_or_default();
            gone.binary_search_by(|g| g.as_str().cmp(key)).is_err()
        })
        .collect();
    Ok((kept, gone))
}

/// A key that no longer diverges fails the grid, or leaves the base file if that may be
/// updated. A new one fails in both cases, and never comes into the file.
#[test]
fn a_base_only_loses_keys() {
    const BASE: &str = "# Base revision: abc\n# A header.\na\nb\nc | d\n";
    let run = |now: &[&str], accepted: &[&str], update: bool| {
        let actual =
            Manifest::from_entries(now.iter().map(|k| k.to_string())).expect("distinct keys");
        let judged = judge(BASE, &actual, accepted, update).expect("a base file");
        // The keys that each problem lists.
        let problems: Vec<Vec<String>> = judged
            .problems
            .iter()
            .map(|p| p.lines().skip(1).map(str::to_string).collect())
            .collect();
        (judged.rewritten, problems)
    };
    let without_b = Some("# Base revision: abc\n# A header.\na\nc | d\n".to_string());
    for update in [false, true] {
        assert_eq!(run(&["a", "b", "c | d"], &[], update), (None, vec![]));
        assert_eq!(
            run(&["a", "b", "c | d", "new"], &["new"], update),
            (None, vec![])
        );
        assert_eq!(
            run(&["a", "b", "c | d", "new"], &["old"], update),
            (None, vec![vec!["new".to_string()], vec!["old".to_string()]])
        );
    }
    assert_eq!(
        run(&["a", "c | d"], &[], false),
        (None, vec![vec!["b".to_string()]])
    );
    assert_eq!(run(&["a", "c | d"], &[], true), (without_b.clone(), vec![]));
    assert_eq!(
        run(&["a", "c | d", "new"], &[], false),
        (None, vec![vec!["new".to_string()], vec!["b".to_string()]])
    );
    assert_eq!(
        run(&["a", "c | d", "new"], &[], true),
        (without_b.clone(), vec![vec!["new".to_string()]])
    );
    // A key goes with its line end, whichever kind that is.
    let windows = |text: &str| text.replace('\n', "\r\n");
    let now = Manifest::from_entries(["a", "c | d"].map(str::to_string)).expect("distinct keys");
    let judged = judge(&windows(BASE), &now, &[], true).expect("a base file");
    assert_eq!(judged.rewritten, without_b.as_deref().map(windows));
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
