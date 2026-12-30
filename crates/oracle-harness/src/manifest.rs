//! Compare each result of a repeatable test run with its checked-in result.
//!
//! Suppose a run parses `A.fs` but fails on `B.fs`. Tomorrow it might parse
//! `B.fs` and fail on `A.fs`. The total would stay the same. A [`Manifest`]
//! records each result separately, so you can see both changes.
//!
//! ```
//! use borzoi_oracle_harness::manifest::Manifest;
//!
//! let expected = Manifest::parse("A.fs\tok\nB.fs\terror\n").unwrap();
//! let actual = Manifest::from_keyed([
//!     ("A.fs".into(), "error".into()),
//!     ("B.fs".into(), "ok".into()),
//! ]).unwrap();
//!
//! let changes = expected.diff(&actual);
//! assert_eq!(changes.removed, ["A.fs\tok", "B.fs\terror"]);
//! assert_eq!(changes.added, ["A.fs\terror", "B.fs\tok"]);
//! ```
//!
//! Use [`check`] in a test or [`compare`] in a command-line tool. Both report
//! any change, including an improvement. If you intended every change, run
//! the test again with `BORZOI_UPDATE_MANIFESTS=1` and commit the diff.
//!
//! Keep assertions about correctness separate. For example, if Borzoi must
//! always agree with the F# compiler, assert that even when updating the
//! manifest. A manifest records changes even when the results are wrong.
//!
//! # Choosing keys
//!
//! Put a stable identifier such as a file path before the first tab on each
//! line. That identifier is the [key](key_of). When you only need to record
//! whether an item was present, use the whole line as its key.
//!
//! Git can merge independent edits to lines with explicit keys. For example,
//! one branch can change the result for `A.fs` and another for `B.fs`. A line
//! containing the total number of failures could conflict even though the
//! branches changed different files. Leave totals out of the results when
//! you need to merge them independently.
//!
//! `.gitattributes` selects `tools/manifest-merge.sh` for manifests where
//! every entry has an explicit key. See [`merge_files`] for conflict handling.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Set `BORZOI_UPDATE_MANIFESTS` to `1` to rewrite every manifest the
/// run checks. Any nonempty value except `0` enables updates.
pub const UPDATE_ENV: &str = "BORZOI_UPDATE_MANIFESTS";

/// Maximum number of changed entries to show in a diff.
const DIFF_LIMIT: usize = 200;

/// The tab that separates a key from its values and the values from
/// each other. See [`Manifest::from_keyed`].
pub const KEY_SEPARATOR: char = '\t';

/// Return the text before the first tab, or the whole entry if it contains
/// no tab. For example, `key_of("A.fs\tok")` returns `"A.fs"`.
pub fn key_of(entry: &str) -> &str {
    entry
        .split_once(KEY_SEPARATOR)
        .map_or(entry, |(key, _)| key)
}

/// Why the manifest rejected an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryError {
    /// The empty string (blank lines are skipped on parse).
    Empty,
    /// A line break inside the entry.
    LineBreak(String),
    /// A leading `#` (comment lines are skipped on parse).
    CommentMarker(String),
    /// Leading or trailing whitespace, which an editor may silently strip.
    SurroundingWhitespace(String),
    /// An entry occurs more than once. Use [`Manifest::from_counted`] if
    /// you need to record how often each item occurred.
    Duplicate(String),
    /// The item already ends in a count. For example, `a x2` could mean
    /// one item called `a x2` or two occurrences of `a`.
    ReservedCountSuffix(String),
    /// Different entries have the same [key](key_of).
    DuplicateKey(String),
    /// A key or value passed to [`Manifest::from_keyed`] contains a tab.
    KeySeparator(String),
}

impl std::fmt::Display for EntryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EntryError::Empty => write!(f, "empty manifest entry"),
            EntryError::LineBreak(e) => write!(f, "manifest entry contains a line break: {e:?}"),
            EntryError::CommentMarker(e) => write!(f, "manifest entry starts with `#`: {e:?}"),
            EntryError::SurroundingWhitespace(e) => {
                write!(f, "manifest entry has surrounding whitespace: {e:?}")
            }
            EntryError::Duplicate(e) => write!(f, "duplicate manifest entry: {e:?}"),
            EntryError::ReservedCountSuffix(e) => {
                write!(f, "counted item ends in the reserved ` x<n>` suffix: {e:?}")
            }
            EntryError::DuplicateKey(k) => write!(f, "two manifest entries have the key {k:?}"),
            EntryError::KeySeparator(e) => {
                write!(f, "keyed manifest key or value contains a tab: {e:?}")
            }
        }
    }
}

/// Whether `item` ends in the ` x<digits>` suffix [`Manifest::from_counted`]
/// writes.
fn has_count_suffix(item: &str) -> bool {
    item.rsplit_once(" x")
        .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `item`, or `item x<n>` when it occurs `n > 1` times.
fn counted(item: String, n: usize) -> String {
    if n == 1 { item } else { format!("{item} x{n}") }
}

fn validate(entry: &str) -> Result<(), EntryError> {
    if entry.is_empty() {
        Err(EntryError::Empty)
    } else if entry.contains(['\n', '\r']) {
        Err(EntryError::LineBreak(entry.to_string()))
    } else if entry.starts_with('#') {
        Err(EntryError::CommentMarker(entry.to_string()))
    } else if entry.trim() != entry {
        Err(EntryError::SurroundingWhitespace(entry.to_string()))
    } else {
        Ok(())
    }
}

/// A sorted list of single-line entries with distinct [keys](key_of).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    entries: Vec<String>,
}

impl Manifest {
    /// Check and sort complete manifest lines. Each line must have a
    /// different [key](key_of). See [`EntryError`] for invalid entries.
    pub fn from_entries(entries: impl IntoIterator<Item = String>) -> Result<Self, EntryError> {
        let mut entries: Vec<String> = entries.into_iter().collect();
        for e in &entries {
            validate(e)?;
        }
        entries.sort();
        if let Some(w) = entries.windows(2).find(|w| w[0] == w[1]) {
            return Err(EntryError::Duplicate(w[0].clone()));
        }
        let mut keys = BTreeSet::new();
        if let Some(e) = entries.iter().find(|e| !keys.insert(key_of(e))) {
            return Err(EntryError::DuplicateKey(key_of(e).to_string()));
        }
        Ok(Manifest { entries })
    }

    /// Group `(key, value)` pairs by key and sort the values for each key.
    /// For example, FCS can report both an attribute and its constructor at
    /// the same source position. Use that position as the key and supply
    /// one pair for each result.
    ///
    /// The entry contains the key followed by each distinct value, separated
    /// by tabs. Repeated values get a count as in [`Self::from_counted`].
    /// Keys and values must be valid entries without tabs. Values cannot
    /// already end in a count.
    pub fn from_keyed(
        items: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, EntryError> {
        let mut by_key: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        for (key, value) in items {
            for part in [&key, &value] {
                validate(part)?;
                if part.contains(KEY_SEPARATOR) {
                    return Err(EntryError::KeySeparator(part.clone()));
                }
            }
            if has_count_suffix(&value) {
                return Err(EntryError::ReservedCountSuffix(value));
            }
            *by_key.entry(key).or_default().entry(value).or_default() += 1;
        }
        Manifest::from_entries(by_key.into_iter().map(|(key, values)| {
            let mut entry = key;
            for (value, n) in values {
                entry.push(KEY_SEPARATOR);
                entry.push_str(&counted(value, n));
            }
            entry
        }))
    }

    /// Record how often each item occurs. For example, two occurrences
    /// of `a` and one of `b` produce the entries `a x2` and `b`.
    ///
    /// Each item must be a valid entry. The suffix ` x` followed by ASCII
    /// digits is reserved for counts. The resulting entries must have
    /// distinct [keys](key_of).
    pub fn from_counted(items: impl IntoIterator<Item = String>) -> Result<Self, EntryError> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for item in items {
            validate(&item)?;
            if has_count_suffix(&item) {
                return Err(EntryError::ReservedCountSuffix(item));
            }
            *counts.entry(item).or_default() += 1;
        }
        Manifest::from_entries(counts.into_iter().map(|(item, n)| counted(item, n)))
    }

    /// Read one entry per line, skipping empty lines and lines beginning
    /// with `#`. An error includes the line number, starting at 1. A
    /// duplicate entry or key has line number 0 because it spans lines.
    pub fn parse(text: &str) -> Result<Self, (usize, EntryError)> {
        let mut entries = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            validate(line).map_err(|e| (i + 1, e))?;
            entries.push(line.to_string());
        }
        Manifest::from_entries(entries).map_err(|e| (0, e))
    }

    /// The file form: `header` as `#` comment lines, then one entry per line.
    pub fn render(&self, header: &str) -> String {
        let mut out = String::new();
        for line in header.lines() {
            if line.is_empty() {
                out.push_str("#\n");
            } else {
                out.push_str("# ");
                out.push_str(line);
                out.push('\n');
            }
        }
        for e in &self.entries {
            out.push_str(e);
            out.push('\n');
        }
        out
    }

    /// The entries, sorted and distinct.
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Compare these expected entries with the results of a run. A changed
    /// value counts as removing the old entry and adding the new one.
    pub fn diff(&self, actual: &Manifest) -> ManifestDiff {
        let (mut removed, mut added) = (Vec::new(), Vec::new());
        let (mut a, mut b) = (
            self.entries.iter().peekable(),
            actual.entries.iter().peekable(),
        );
        loop {
            match (a.peek(), b.peek()) {
                (Some(x), Some(y)) if x == y => {
                    a.next();
                    b.next();
                }
                (Some(x), Some(y)) if x < y => removed.push(a.next().expect("peeked").clone()),
                (Some(_), Some(_)) | (None, Some(_)) => {
                    added.push(b.next().expect("peeked").clone())
                }
                (Some(_), None) => removed.push(a.next().expect("peeked").clone()),
                (None, None) => break,
            }
        }
        ManifestDiff { removed, added }
    }
}

/// The differences between the expected and actual results, in sorted order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestDiff {
    /// In the expected manifest, absent from the run.
    pub removed: Vec<String>,
    /// In the run, absent from the expected manifest.
    pub added: Vec<String>,
}

impl ManifestDiff {
    /// Whether the two manifests were identical.
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.added.is_empty()
    }

    /// Show up to `limit` changed entries in sorted order. A minus sign
    /// marks a removal and a plus sign marks an addition. If any entries
    /// are omitted, the last line says how many.
    pub fn render(&self, limit: usize) -> String {
        let mut lines: Vec<(&str, char)> = self
            .removed
            .iter()
            .map(|e| (e.as_str(), '-'))
            .chain(self.added.iter().map(|e| (e.as_str(), '+')))
            .collect();
        lines.sort();
        let mut out = format!(
            "{} entries removed, {} added:\n",
            self.removed.len(),
            self.added.len()
        );
        for (e, sign) in lines.iter().take(limit) {
            out.push_str(&format!("{sign} {e}\n"));
        }
        if lines.len() > limit {
            out.push_str(&format!("… and {} more\n", lines.len() - limit));
        }
        out
    }
}

/// Returns `true` when [`UPDATE_ENV`] requests an update.
#[allow(
    clippy::disallowed_methods,
    reason = "the developer's request to rewrite manifests; not a build's environment"
)]
pub fn update_requested() -> bool {
    std::env::var_os(UPDATE_ENV).is_some_and(|v| !v.is_empty() && v != "0")
}

/// Check a run against the manifest at `path`. Supply the command that
/// regenerates the file as `regenerate`. It appears in the header and
/// in failure messages.
///
/// When [`update_requested`] returns `true`, write `actual` to `path`.
/// If a valid manifest already exists, print any changes to stderr.
///
/// # Panics
///
/// Panics if the comparison fails or the update can't be written.
#[track_caller]
pub fn check(path: &Path, actual: &Manifest, regenerate: &str) {
    if let Err(message) = compare(path, actual, regenerate) {
        panic!("{message}");
    }
}

/// Like [`check`], but return any failure as an error message. A command-line
/// tool can print the message and exit with a nonzero status.
pub fn compare(path: &Path, actual: &Manifest, regenerate: &str) -> Result<(), String> {
    compare_with(path, actual, regenerate, update_requested())
}

/// Like [`compare`], with an explicit choice of operation. Pass `true` to
/// write the results or `false` to check them, regardless of [`UPDATE_ENV`].
pub fn compare_with(
    path: &Path,
    actual: &Manifest,
    regenerate: &str,
    update: bool,
) -> Result<(), String> {
    compare_described(path, actual, "", regenerate, update)
}

/// Like [`compare_with`], with an optional description at the top of the
/// generated file. Use an empty string to omit it. Comparisons ignore
/// the header, so the description can include the source commit and counts.
pub fn compare_described(
    path: &Path,
    actual: &Manifest,
    description: &str,
    regenerate: &str,
    update: bool,
) -> Result<(), String> {
    let mut header = String::new();
    if !description.is_empty() {
        header.push_str(description);
        header.push_str("\n\n");
    }
    header.push_str(&format!(
        "Generated; do not edit by hand. One line per graded item, sorted.\n\
         Regenerate with:\n  {regenerate}"
    ));
    let existing = std::fs::read_to_string(path).ok();
    if update {
        if let Some(Ok(old)) = existing.as_deref().map(Manifest::parse) {
            let d = old.diff(actual);
            if !d.is_empty() {
                eprintln!("manifest {}: {}", path.display(), d.render(DIFF_LIMIT));
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
        std::fs::write(path, actual.render(&header))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        eprintln!(
            "manifest {}: wrote {} entries ({UPDATE_ENV} is set)",
            path.display(),
            actual.entries().len()
        );
        return Ok(());
    }
    let Some(text) = existing else {
        return Err(format!(
            "no manifest at {}. Generate it with:\n  {regenerate}",
            path.display()
        ));
    };
    compare_text(&text, &path.display().to_string(), actual, regenerate)
}

/// Compare `actual` with a manifest you've already read. Supply its location
/// as `origin` for error messages. For example, if you read the manifest from
/// a Git commit, include the commit and path. This never writes a file.
pub fn compare_text(
    text: &str,
    origin: &str,
    actual: &Manifest,
    regenerate: &str,
) -> Result<(), String> {
    let expected = Manifest::parse(text).map_err(|(line, e)| {
        format!(
            "manifest {origin} is malformed at line {line}: {e}. Regenerate it with:\n  {regenerate}"
        )
    })?;
    let d = expected.diff(actual);
    if d.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the run does not match the checked-in manifest {origin}.\n{}\n\
         Check each addition and removal. Even if the total is unchanged, \
         a regression in one item can cancel out an improvement in another. \
         If every change is intended, regenerate the manifest and commit the diff:\n  {regenerate}",
        d.render(DIFF_LIMIT),
    ))
}

/// A key that the branches changed in different ways. Each field after `key`
/// contains the full entry or `None` if that version omitted the key. Deleting
/// an entry on one branch and editing it on the other also causes a conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConflict {
    pub key: String,
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
}

/// Merge one value. Only incompatible changes on both sides conflict.
fn merge_one<T: PartialEq>(base: T, ours: T, theirs: T) -> Result<T, ()> {
    if ours == theirs || theirs == base {
        Ok(ours)
    } else if ours == base {
        Ok(theirs)
    } else {
        Err(())
    }
}

/// Merge independent edits to `base`, one [key](key_of) at a time.
/// If one branch changed a key, keep its edit, including a deletion.
/// If both made the same change, keep it once. If the changes conflict,
/// return a list of every key that needs manual resolution.
///
/// Swapping `ours` and `theirs` leaves the merged manifest unchanged.
pub fn merge3(
    base: &Manifest,
    ours: &Manifest,
    theirs: &Manifest,
) -> Result<Manifest, Vec<MergeConflict>> {
    let by_key = |m: &Manifest| -> BTreeMap<String, String> {
        m.entries
            .iter()
            .map(|e| (key_of(e).to_string(), e.clone()))
            .collect()
    };
    let (base, ours, theirs) = (by_key(base), by_key(ours), by_key(theirs));
    let keys: BTreeSet<&String> = base
        .keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .collect();
    let (mut merged, mut conflicts) = (Vec::new(), Vec::new());
    for key in keys {
        let (b, o, t) = (base.get(key), ours.get(key), theirs.get(key));
        match merge_one(b, o, t) {
            Ok(entry) => merged.extend(entry.cloned()),
            Err(()) => conflicts.push(MergeConflict {
                key: key.clone(),
                base: b.cloned(),
                ours: o.cloned(),
                theirs: t.cloned(),
            }),
        }
    }
    if conflicts.is_empty() {
        Ok(Manifest::from_entries(merged)
            .expect("one entry per key, each taken from a valid manifest"))
    } else {
        Err(conflicts)
    }
}

/// The input to [`merge_files`] that contains the error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeSide {
    Base,
    Ours,
    Theirs,
}

/// Why [`merge_files`] couldn't produce a clean merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeFailure {
    /// An input failed to parse. See [`Manifest::parse`] for line numbering.
    Malformed {
        side: MergeSide,
        line: usize,
        error: EntryError,
    },
    /// An entry lacks a tab separating the key from the value. Two edits to
    /// such a line could look like two unrelated additions.
    Unkeyed { side: MergeSide, entry: String },
    /// Both branches changed a key or the header in different ways.
    /// `marked` contains the merged file with Git conflict markers around
    /// each conflicting entry or header.
    Conflicts {
        header: bool,
        keys: Vec<MergeConflict>,
        marked: String,
    },
}

/// Collect the comments in order and check that every entry has an explicit key.
fn split_file(text: &str, side: MergeSide) -> Result<(Vec<&str>, Manifest), MergeFailure> {
    let header = text.lines().filter(|l| l.starts_with('#')).collect();
    let manifest = Manifest::parse(text).map_err(|(line, error)| MergeFailure::Malformed {
        side,
        line,
        error,
    })?;
    if let Some(e) = manifest.entries.iter().find(|e| key_of(e) == e.as_str()) {
        return Err(MergeFailure::Unkeyed {
            side,
            entry: e.clone(),
        });
    }
    Ok((header, manifest))
}

/// Merge three manifest files using [`merge3`]. Every entry in all three
/// files must have an explicit key followed by a tab.
///
/// The comment lines form one header. If both branches edit that header
/// differently, it conflicts. On success, the result contains the header
/// followed by sorted entries. On a conflict, [`MergeFailure::Conflicts`]
/// includes a copy with Git conflict markers.
pub fn merge_files(base: &str, ours: &str, theirs: &str) -> Result<String, MergeFailure> {
    let (base_header, base) = split_file(base, MergeSide::Base)?;
    let (ours_header, ours) = split_file(ours, MergeSide::Ours)?;
    let (theirs_header, theirs) = split_file(theirs, MergeSide::Theirs)?;
    let header = merge_one(&base_header, &ours_header, &theirs_header);
    let entries = merge3(&base, &ours, &theirs);
    let mut out = String::new();
    let line = |out: &mut String, l: &str| {
        out.push_str(l);
        out.push('\n');
    };
    let marked = |out: &mut String, [b, o, t]: [&[&str]; 3]| {
        for (marker, lines) in [("<<<<<<< ours", o), ("||||||| base", b), ("=======", t)] {
            line(out, marker);
            for l in lines {
                line(out, l);
            }
        }
        line(out, ">>>>>>> theirs");
    };
    match header {
        Ok(h) => h.iter().for_each(|l| line(&mut out, l)),
        Err(()) => marked(&mut out, [&base_header, &ours_header, &theirs_header]),
    }
    match (header, entries) {
        (Ok(_), Ok(merged)) => {
            merged.entries.iter().for_each(|e| line(&mut out, e));
            Ok(out)
        }
        (header, entries) => {
            let keys = entries.as_ref().err().cloned().unwrap_or_default();
            // Merge again without the conflicting keys, then insert each
            // conflict block where its key would sort.
            let conflicted: BTreeSet<&str> = keys.iter().map(|c| c.key.as_str()).collect();
            let clean = merge3(
                &base,
                &without_keys(&ours, &conflicted),
                &without_keys(&theirs, &conflicted),
            )
            .expect("no key left that both sides changed");
            let mut blocks: Vec<(&str, Option<&MergeConflict>)> = clean
                .entries
                .iter()
                .map(|e| (e.as_str(), None))
                .chain(keys.iter().map(|c| (c.key.as_str(), Some(c))))
                .collect();
            blocks.sort_by(|a, b| a.0.cmp(b.0));
            for (text, conflict) in blocks {
                match conflict {
                    None => line(&mut out, text),
                    Some(c) => {
                        let [b, o, t] = [&c.base, &c.ours, &c.theirs]
                            .map(|e| e.iter().map(String::as_str).collect::<Vec<_>>());
                        marked(&mut out, [&b, &o, &t]);
                    }
                }
            }
            Err(MergeFailure::Conflicts {
                header: header.is_err(),
                keys,
                marked: out,
            })
        }
    }
}

/// Remove all entries with the given keys.
fn without_keys(m: &Manifest, keys: &BTreeSet<&str>) -> Manifest {
    Manifest::from_entries(
        m.entries
            .iter()
            .filter(|e| !keys.contains(key_of(e)))
            .cloned(),
    )
    .expect("a subset of a valid manifest")
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeSet;

    /// Entries from a small alphabet, so generated manifests overlap.
    fn entry() -> impl Strategy<Value = String> {
        "[a-c][a-c :x0-9]{0,3}[a-c0-9]"
    }

    fn manifest() -> impl Strategy<Value = Manifest> {
        prop::collection::btree_set(entry(), 0..12)
            .prop_map(|s| Manifest::from_entries(s).expect("valid entries"))
    }

    proptest! {
        #[test]
        fn render_then_parse_is_identity(m in manifest(), header in "[ -~\n]{0,40}") {
            prop_assert_eq!(Manifest::parse(&m.render(&header)), Ok(m));
        }

        #[test]
        fn diff_is_exactly_the_symmetric_difference(a in manifest(), b in manifest()) {
            let d = a.diff(&b);
            let sa: BTreeSet<&String> = a.entries().iter().collect();
            let sb: BTreeSet<&String> = b.entries().iter().collect();
            let removed: Vec<&String> = sa.difference(&sb).copied().collect();
            let added: Vec<&String> = sb.difference(&sa).copied().collect();
            prop_assert_eq!(d.removed.iter().collect::<Vec<_>>(), removed);
            prop_assert_eq!(d.added.iter().collect::<Vec<_>>(), added);
            prop_assert_eq!(d.is_empty(), a == b);
        }

        #[test]
        fn from_counted_keeps_each_items_multiplicity(
            items in prop::collection::vec("[a-c]{1,2}", 0..20)
        ) {
            let m = Manifest::from_counted(items.clone()).expect("valid items");
            let mut counts: BTreeMap<&String, usize> = BTreeMap::new();
            for i in &items {
                *counts.entry(i).or_default() += 1;
            }
            prop_assert_eq!(m.entries().len(), counts.len());
            for (item, n) in counts {
                let want = if n == 1 { item.clone() } else { format!("{item} x{n}") };
                prop_assert!(m.entries().contains(&want), "missing {want:?} in {m:?}");
            }
        }

        /// Decoding a counted manifest must recover the original items and
        /// their exact counts.
        #[test]
        fn from_counted_decodes_to_its_multiset(
            items in prop::collection::vec(
                prop::sample::select(vec!["a", "a x2", "a x3", "a x", "b x1", "b"]),
                0..6,
            ),
        ) {
            let Ok(m) = Manifest::from_counted(items.iter().map(|s| s.to_string())) else {
                return Ok(());
            };
            let mut want: BTreeMap<String, usize> = BTreeMap::new();
            for i in &items {
                *want.entry(i.to_string()).or_default() += 1;
            }
            let mut got: BTreeMap<String, usize> = BTreeMap::new();
            for e in m.entries() {
                let (item, n) = match e.rsplit_once(" x") {
                    Some((item, n)) if n.parse::<usize>().is_ok_and(|n| n > 1) => {
                        (item.to_string(), n.parse::<usize>().expect("checked"))
                    }
                    _ => (e.clone(), 1),
                };
                *got.entry(item).or_default() += n;
            }
            prop_assert_eq!(got, want);
        }

        #[test]
        fn rendered_diff_lists_every_moved_entry_below_the_limit(a in manifest(), b in manifest()) {
            let d = a.diff(&b);
            let text = d.render(usize::MAX);
            for e in &d.removed {
                let want = format!("- {e}");
                prop_assert!(text.lines().any(|l| l == want));
            }
            for e in &d.added {
                let want = format!("+ {e}");
                prop_assert!(text.lines().any(|l| l == want));
            }
        }
    }

    /// Use a small alphabet so independently generated manifests share keys.
    /// A key can be absent, appear alone (`a`) or have a value (`a<TAB>x`).
    fn keyed() -> impl Strategy<Value = BTreeMap<String, Option<String>>> {
        prop::collection::btree_map("[a-d]{1,2}", prop::option::of("[xyz]"), 0..8)
    }

    /// Give every bare key a value so the merge driver can read the result.
    fn valued(map: BTreeMap<String, Option<String>>) -> BTreeMap<String, Option<String>> {
        map.into_iter()
            .map(|(k, v)| (k, Some(v.unwrap_or_else(|| "w".to_string()))))
            .collect()
    }

    fn manifest_of(map: &BTreeMap<String, Option<String>>) -> Manifest {
        Manifest::from_entries(map.iter().map(|(k, v)| match v {
            Some(v) => format!("{k}{KEY_SEPARATOR}{v}"),
            None => k.clone(),
        }))
        .expect("one entry per key")
    }

    /// Apply the edits to `base`. An outer `None` deletes the key. An inner
    /// `None` keeps the key without a value.
    type Edits = BTreeMap<String, Option<Option<String>>>;

    fn edits() -> impl Strategy<Value = Edits> {
        prop::collection::btree_map(
            "[a-d]{1,2}",
            prop::option::of(prop::option::of("[xyz]")),
            0..5,
        )
    }

    fn apply(
        base: &BTreeMap<String, Option<String>>,
        edits: &Edits,
    ) -> BTreeMap<String, Option<String>> {
        let mut out = base.clone();
        for (k, edit) in edits {
            match edit {
                Some(v) => out.insert(k.clone(), v.clone()),
                None => out.remove(k),
            };
        }
        out
    }

    /// Merge each key independently to get the expected entries or conflicts.
    fn reference_merge(b: &Manifest, o: &Manifest, t: &Manifest) -> Result<Manifest, Vec<String>> {
        let map = |m: &Manifest| -> BTreeMap<String, String> {
            m.entries()
                .iter()
                .map(|e| (key_of(e).to_string(), e.clone()))
                .collect()
        };
        let (b, o, t) = (map(b), map(o), map(t));
        let keys: BTreeSet<&String> = b.keys().chain(o.keys()).chain(t.keys()).collect();
        let (mut out, mut conflicts) = (Vec::new(), Vec::new());
        for k in keys {
            let (bk, ok, tk) = (b.get(k), o.get(k), t.get(k));
            if ok != bk && tk != bk && ok != tk {
                conflicts.push(k.clone());
            } else if ok != bk {
                out.extend(ok.cloned());
            } else {
                out.extend(tk.cloned());
            }
        }
        if conflicts.is_empty() {
            Ok(Manifest::from_entries(out).expect("one per key"))
        } else {
            Err(conflicts)
        }
    }

    fn conflict_keys(r: Result<Manifest, Vec<MergeConflict>>) -> Result<Manifest, Vec<String>> {
        r.map_err(|cs| cs.into_iter().map(|c| c.key).collect())
    }

    proptest! {
        #[test]
        fn merge_agrees_with_the_per_key_reference(
            b in keyed(), eo in edits(), et in edits()
        ) {
            let (base, ours, theirs) =
                (manifest_of(&b), manifest_of(&apply(&b, &eo)), manifest_of(&apply(&b, &et)));
            prop_assert_eq!(
                conflict_keys(merge3(&base, &ours, &theirs)),
                reference_merge(&base, &ours, &theirs)
            );
        }

        #[test]
        fn merge_is_symmetric(b in keyed(), o in keyed(), t in keyed()) {
            let (b, o, t) = (manifest_of(&b), manifest_of(&o), manifest_of(&t));
            prop_assert_eq!(merge3(&b, &o, &t), merge3(&b, &t, &o).map_err(|cs| {
                cs.into_iter()
                    .map(|c| MergeConflict { ours: c.theirs, theirs: c.ours, ..c })
                    .collect::<Vec<_>>()
            }));
        }

        #[test]
        fn merging_with_an_unchanged_branch_preserves_all_edits(b in keyed(), m in keyed()) {
            let (b, m) = (manifest_of(&b), manifest_of(&m));
            prop_assert_eq!(merge3(&b, &m, &m), Ok(m.clone()));
            prop_assert_eq!(merge3(&b, &b, &m), Ok(m.clone()));
            prop_assert_eq!(merge3(&b, &m, &b), Ok(m.clone()));
        }

        /// Merging the same branch twice must give the same result.
        #[test]
        fn merging_the_same_branch_twice_preserves_the_result(b in keyed(), eo in edits(), et in edits()) {
            let (base, ours, theirs) =
                (manifest_of(&b), manifest_of(&apply(&b, &eo)), manifest_of(&apply(&b, &et)));
            if let Ok(merged) = merge3(&base, &ours, &theirs) {
                prop_assert_eq!(merge3(&base, &merged, &theirs), Ok(merged.clone()));
                prop_assert_eq!(merge3(&base, &ours, &merged), Ok(merged));
            }
        }

        /// A merge should preserve both edits when they affect different keys.
        #[test]
        fn merge_preserves_edits_to_disjoint_keys(b in keyed(), eo in edits(), et in edits()) {
            let et: Edits = et.into_iter().filter(|(k, _)| !eo.contains_key(k)).collect();
            let both: Edits = eo.iter().chain(&et).map(|(k, v)| (k.clone(), v.clone())).collect();
            prop_assert_eq!(
                merge3(&manifest_of(&b), &manifest_of(&apply(&b, &eo)), &manifest_of(&apply(&b, &et))),
                Ok(manifest_of(&apply(&b, &both)))
            );
        }

        /// If both branches edit a single key differently, only that key
        /// should conflict. Other edits affect distinct keys.
        #[test]
        fn one_key_changed_two_ways_always_conflicts(
            b in keyed(),
            eo in edits(),
            et in edits(),
            key in "[a-d]{1,2}",
            i in 0usize..4,
            j in 0usize..3,
        ) {
            // Every state the key can end in: absent, bare, or valued. The two
            // sides pick distinct states, neither of them `current`, by index
            // into what remains, so every such pair is reachable unrejected.
            let current = b.get(&key).cloned();
            let mut states: Vec<Option<Option<String>>> = [None, Some(None)]
                .into_iter()
                .chain(["x", "y", "z"].map(|v| Some(Some(v.to_string()))))
                .filter(|s| *s != current)
                .collect();
            assert_eq!(states.len(), 4, "`current` is one of the five states");
            let v1 = states.remove(i);
            let v2 = states.remove(j);
            let (mut eo, mut et) = (eo, et);
            et.retain(|k, _| !eo.contains_key(k));
            let set = |edits: &mut Edits, v: Option<Option<String>>| match v {
                Some(v) => edits.insert(key.clone(), Some(v)),
                None => edits.insert(key.clone(), None),
            };
            set(&mut eo, v1);
            set(&mut et, v2);
            let r = merge3(&manifest_of(&b), &manifest_of(&apply(&b, &eo)), &manifest_of(&apply(&b, &et)));
            prop_assert_eq!(conflict_keys(r), Err(vec![key.clone()]));
        }

        /// Check the merged entries and header. Every conflicting key must
        /// appear inside conflict markers.
        #[test]
        fn merge_files_renders_merge3(
            b in keyed(), eo in edits(), et in edits(),
            headers in prop::array::uniform3(prop::sample::select(vec!["h1", "h2"])),
        ) {
            let (base, ours, theirs) = (
                manifest_of(&valued(b.clone())),
                manifest_of(&valued(apply(&b, &eo))),
                manifest_of(&valued(apply(&b, &et))),
            );
            let [hb, ho, ht] = headers;
            let merged = merge_files(&base.render(hb), &ours.render(ho), &theirs.render(ht));
            let header = merge_one(hb, ho, ht);
            match (merge3(&base, &ours, &theirs), header) {
                (Ok(m), Ok(h)) => prop_assert_eq!(merged, Ok(m.render(h))),
                (entries, header) => {
                    let Err(MergeFailure::Conflicts { header: h, keys, marked }) = merged else {
                        return Err(TestCaseError::fail(format!("expected conflicts, got {merged:?}")));
                    };
                    prop_assert_eq!(h, header.is_err());
                    prop_assert_eq!(keys.clone(), entries.err().unwrap_or_default());
                    for c in &keys {
                        for e in [&c.base, &c.ours, &c.theirs].into_iter().flatten() {
                            prop_assert!(marked.lines().any(|l| l == e), "{e:?} not in {marked}");
                        }
                    }
                    prop_assert_eq!(marked.matches("<<<<<<< ours").count(), keys.len() + usize::from(h));
                }
            }
        }

        /// Each key gets one entry that preserves all values and their counts.
        #[test]
        fn from_keyed_keeps_each_keys_value_multiset(
            items in prop::collection::vec(("[a-c]", "[xy]{1,2}"), 0..12)
        ) {
            let m = Manifest::from_keyed(items.iter().map(|(k, v)| (k.to_string(), v.to_string())))
                .expect("valid items");
            let mut want: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
            for (k, v) in &items {
                *want.entry(k.clone()).or_default().entry(v.clone()).or_default() += 1;
            }
            let mut got: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
            for e in m.entries() {
                let mut fields = e.split(KEY_SEPARATOR);
                let key = fields.next().expect("a key").to_string();
                prop_assert_eq!(key_of(e), key.as_str());
                for f in fields {
                    let (v, n) = match f.rsplit_once(" x") {
                        Some((v, n)) if n.parse::<usize>().is_ok() => (v, n.parse().expect("checked")),
                        _ => (f, 1),
                    };
                    *got.entry(key.clone()).or_default().entry(v.to_string()).or_default() += n;
                }
            }
            prop_assert_eq!(got, want);
        }
    }

    #[test]
    fn keys_are_distinct() {
        assert_eq!(
            Manifest::from_entries(["a\tx".to_string(), "a\ty".to_string()]),
            Err(EntryError::DuplicateKey("a".to_string()))
        );
        assert_eq!(
            Manifest::from_entries(["a".to_string(), "a\ty".to_string()]),
            Err(EntryError::DuplicateKey("a".to_string()))
        );
        assert!(Manifest::from_entries(["a b\tx".to_string(), "a\ty".to_string()]).is_ok());
        assert!(matches!(
            Manifest::from_keyed([("a\tb".to_string(), "x".to_string())]),
            Err(EntryError::KeySeparator(_))
        ));
        assert!(matches!(
            Manifest::from_keyed([("a".to_string(), "x\ty".to_string())]),
            Err(EntryError::KeySeparator(_))
        ));
        assert!(matches!(
            Manifest::from_keyed([("a".to_string(), "x x2".to_string())]),
            Err(EntryError::ReservedCountSuffix(_))
        ));
    }

    proptest! {
        /// The driver must identify any input with a missing tab. Otherwise two
        /// different rewrites of an unkeyed line could both survive the merge.
        #[test]
        fn an_unkeyed_entry_on_any_side_fails_the_merge(
            b in keyed(), o in keyed(), t in keyed(), side in 0..3usize, bare in "[a-d]{1,2}"
        ) {
            let mut files = [b, o, t].map(|m| manifest_of(&valued(m)).render("h"));
            files[side].push_str(&format!("zz{bare}\n"));
            let want = [MergeSide::Base, MergeSide::Ours, MergeSide::Theirs][side];
            match merge_files(&files[0], &files[1], &files[2]) {
                Err(MergeFailure::Unkeyed { side, entry }) => {
                    prop_assert_eq!(side, want);
                    prop_assert_eq!(entry, format!("zz{bare}"));
                }
                other => prop_assert!(false, "expected Unkeyed, got {other:?}"),
            }
        }
    }

    #[test]
    fn parse_errors_identify_the_invalid_merge_input() {
        assert!(matches!(
            merge_files("a\tx\n", "a\tx\n", "a\tx\na\ty\n"),
            Err(MergeFailure::Malformed {
                side: MergeSide::Theirs,
                ..
            })
        ));
    }

    /// Each checked-in manifest must parse and have distinct keys.
    #[test]
    fn every_checked_in_manifest_parses() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut dirs: Vec<std::path::PathBuf> = vec![root.join("crates/corpus-diff/manifests")];
        for krate in std::fs::read_dir(root.join("crates")).expect("crates/") {
            dirs.push(krate.expect("entry").path().join("tests/manifests"));
        }
        let mut seen = 0;
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    let text = std::fs::read_to_string(&path).expect("utf-8 manifest");
                    if let Err((line, e)) = Manifest::parse(&text) {
                        panic!("{}:{line}: {e}", path.display());
                    }
                    seen += 1;
                }
            }
        }
        assert!(
            seen > 20,
            "found only {seen} manifests; did the layout move?"
        );
    }

    /// Every entry in a file handled by the merge driver needs a tab
    /// between the key and its value.
    #[test]
    fn every_merge_driver_manifest_is_keyed() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let attributes =
            std::fs::read_to_string(root.join(".gitattributes")).expect(".gitattributes");
        let mut named = 0;
        for line in attributes.lines() {
            let Some(path) = line.strip_suffix(" merge=borzoi-manifest") else {
                continue;
            };
            let text = std::fs::read_to_string(root.join(path))
                .unwrap_or_else(|e| panic!("{path}, named in .gitattributes: {e}"));
            let manifest =
                Manifest::parse(&text).unwrap_or_else(|(l, e)| panic!("{path}:{l}: {e}"));
            if let Some(e) = manifest.entries().iter().find(|e| key_of(e) == e.as_str()) {
                panic!("{path} has an unkeyed entry: {e:?}");
            }
            named += 1;
        }
        assert!(named >= 2, "the driver names only {named} manifests");
    }

    #[test]
    fn invalid_entries_are_rejected() {
        let bad = |e: &str| Manifest::from_entries([e.to_string()]).unwrap_err();
        assert_eq!(bad(""), EntryError::Empty);
        assert!(matches!(bad("a\nb"), EntryError::LineBreak(_)));
        assert!(matches!(bad("# a"), EntryError::CommentMarker(_)));
        assert!(matches!(bad("a "), EntryError::SurroundingWhitespace(_)));
        assert!(matches!(
            Manifest::from_entries(["a".to_string(), "a".to_string()]),
            Err(EntryError::Duplicate(_))
        ));
    }

    #[test]
    fn comparison_reports_changed_entries_and_the_regeneration_command() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("m.txt");
        let m = |es: &[&str]| Manifest::from_entries(es.iter().map(|s| s.to_string())).unwrap();
        std::fs::write(&path, m(&["a 1", "b 2"]).render("hdr")).unwrap();
        assert_eq!(
            compare_with(&path, &m(&["a 1", "b 2"]), "regen", false),
            Ok(())
        );
        let msg = compare_with(&path, &m(&["a 1", "b 3"]), "regen-cmd", false)
            .expect_err("a moved entry must fail");
        assert!(msg.contains("- b 2\n+ b 3\n"), "{msg}");
        assert!(msg.contains("regen-cmd"), "{msg}");
        let missing = dir.path().join("absent.txt");
        let msg = compare_with(&missing, &m(&["a 1"]), "regen-cmd", false)
            .expect_err("a missing manifest must fail");
        assert!(msg.contains("regen-cmd"), "{msg}");

        assert_eq!(compare_with(&path, &m(&["c"]), "regen", true), Ok(()));
        assert_eq!(
            Manifest::parse(&std::fs::read_to_string(&path).unwrap()),
            Ok(m(&["c"]))
        );
    }

    const CHILD_VAR: &str = "BORZOI_MANIFEST_CHILD";

    /// Compare the expected `a 1` with the actual `a 2` in a child process
    /// so the test can set [`UPDATE_ENV`] without affecting other tests.
    #[test]
    #[ignore = "child-process entry for the gate's environment tests"]
    fn child() {
        let Some(dir) = crate::stack_probe::requested_case(CHILD_VAR) else {
            return;
        };
        let path = Path::new(&dir).join("m.txt");
        let run = Manifest::from_entries(["a 2".to_string()]).unwrap();
        eprintln!("update_requested {}", update_requested());
        match compare(&path, &run, "regen") {
            Ok(()) => eprintln!("compare passed"),
            Err(e) => eprintln!("compare failed: {e}"),
        }
        check(&path, &run, "regen");
        eprintln!("check passed");
    }

    /// Run the comparison in a child process with [`UPDATE_ENV`] set to
    /// `update` or unset for `None`. Return the child's success flag, stderr
    /// and the final contents of the manifest.
    fn gate_in_a_child(update: Option<&str>) -> (bool, String, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("m.txt");
        let expected = Manifest::from_entries(["a 1".to_string()]).unwrap();
        std::fs::write(&path, expected.render("hdr")).unwrap();
        let mut cmd =
            std::process::Command::new(std::env::current_exe().expect("this test binary"));
        cmd.args([
            "--exact",
            "manifest::tests::child",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_VAR, dir.path());
        match update {
            Some(value) => cmd.env(UPDATE_ENV, value),
            None => cmd.env_remove(UPDATE_ENV),
        };
        let out = borzoi_spawn::BoundedCommand::new(cmd)
            .timeout(std::time::Duration::from_secs(300))
            .run()
            .expect("the manifest child runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            std::fs::read_to_string(&path).unwrap(),
        )
    }

    /// With updates disabled, both functions should report the diff and
    /// leave the manifest unchanged.
    #[test]
    fn unexpected_changes_fail_the_check_and_preserve_the_manifest() {
        for update in [None, Some(""), Some("0")] {
            let (passed, stderr, text) = gate_in_a_child(update);
            assert!(!passed, "{update:?}: the child passed\n{stderr}");
            assert!(
                stderr.contains("update_requested false"),
                "{update:?}\n{stderr}"
            );
            let compared = stderr
                .lines()
                .skip_while(|l| !l.starts_with("compare failed"))
                .take_while(|l| !l.contains("panicked"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                compared.contains("- a 1") && compared.contains("+ a 2"),
                "{update:?}: compare did not name the moved lines\n{stderr}"
            );
            let panicked = stderr.split_once("panicked").map_or("", |(_, rest)| rest);
            assert!(
                panicked.contains("- a 1") && panicked.contains("+ a 2"),
                "{update:?}: check did not panic naming the moved lines\n{stderr}"
            );
            assert!(!stderr.contains("check passed"), "{update:?}\n{stderr}");
            assert!(text.contains("\na 1\n") && !text.contains("a 2"), "{text}");
        }
    }

    /// With updates enabled, both functions should succeed. Check the
    /// updated file and the diff on stderr.
    #[test]
    fn updating_replaces_the_manifest_and_prints_the_diff() {
        for update in ["1", "true"] {
            let (passed, stderr, text) = gate_in_a_child(Some(update));
            assert!(passed, "{update}: the child failed\n{stderr}");
            assert!(
                stderr.contains("update_requested true"),
                "{update}\n{stderr}"
            );
            assert!(stderr.contains("compare passed"), "{update}\n{stderr}");
            assert!(stderr.contains("check passed"), "{update}\n{stderr}");
            assert!(
                stderr.contains("1 entries removed, 1 added:\n- a 1\n+ a 2\n"),
                "{update}: the rewrite did not print what moved\n{stderr}"
            );
            assert_eq!(
                Manifest::parse(&text),
                Ok(Manifest::from_entries(["a 2".to_string()]).unwrap())
            );
        }
    }

    /// Separate the description from the standard header with a blank
    /// comment line. Omit both when no description is given.
    #[test]
    fn regenerated_files_start_with_the_optional_description() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("m.txt");
        let m = Manifest::from_entries(["a".to_string()]).unwrap();
        compare_described(&path, &m, "run of abc", "regen", true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# run of abc\n#\n# Generated;"), "{text}");
        compare_described(&path, &m, "", "regen", true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Generated;"), "{text}");
    }

    /// A count suffix needs at least one digit.
    #[test]
    fn only_digits_make_a_count_suffix() {
        assert!(Manifest::from_counted(["a x".to_string()]).is_ok());
        assert!(Manifest::from_counted(["a xy".to_string()]).is_ok());
        assert_eq!(
            Manifest::from_counted(["a x2".to_string()]),
            Err(EntryError::ReservedCountSuffix("a x2".into()))
        );
    }

    /// A malformed line is reported by its 1-based number, comments and
    /// blank lines counted.
    #[test]
    fn a_malformed_line_is_named_by_its_number() {
        assert_eq!(
            Manifest::parse("a\n# c\n\n b\n"),
            Err((4, EntryError::SurroundingWhitespace(" b".into())))
        );
        assert_eq!(
            Manifest::parse(" a\n"),
            Err((1, EntryError::SurroundingWhitespace(" a".into())))
        );
    }

    /// A rendered diff lists `limit` lines and counts the rest, and says
    /// nothing more when nothing is left out.
    #[test]
    fn truncated_diffs_count_omitted_entries() {
        let m = |es: &[&str]| Manifest::from_entries(es.iter().map(|s| s.to_string())).unwrap();
        let d = m(&["a", "b"]).diff(&m(&["c", "d"]));
        let exact = d.render(4);
        assert_eq!(exact, "2 entries removed, 2 added:\n- a\n- b\n+ c\n+ d\n");
        assert_eq!(
            d.render(3),
            "2 entries removed, 2 added:\n- a\n- b\n+ c\n… and 1 more\n"
        );
        assert!(d.render(1).ends_with("- a\n… and 3 more\n"));
    }

    /// Each error identifies both the problem and the offending entry.
    #[test]
    fn an_entry_error_names_its_entry() {
        for (error, text) in [
            (EntryError::Empty, "empty manifest entry".to_string()),
            (
                EntryError::Duplicate("a".into()),
                "duplicate manifest entry: \"a\"".to_string(),
            ),
            (
                EntryError::ReservedCountSuffix("a x2".into()),
                "counted item ends in the reserved ` x<n>` suffix: \"a x2\"".to_string(),
            ),
        ] {
            assert_eq!(error.to_string(), text);
        }
    }
}
