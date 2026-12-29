//! Give each file and position in a corpus the same name on every machine.
//!
//! For example, the F# corpus contains both `CompilerOptions/Fsc` and
//! `CompilerOptions/fsc`. On a case-insensitive file system, Nix may store
//! the second directory as `fsc~nix~case~hack~1`. [`corpus_relative`] recovers
//! the original spelling for use in a [manifest](crate::manifest).
//!
//! ```
//! use borzoi_oracle_harness::corpus_key::{Positions, corpus_relative};
//! use std::path::Path;
//!
//! let root = Path::new("/store/src");
//! let file = root.join("CompilerOptions/fsc~nix~case~hack~1/Test.fs");
//! assert_eq!(corpus_relative(root, &file), "CompilerOptions/fsc/Test.fs");
//!
//! let source = "let café = 1";
//! let equals = source.find('=').unwrap();
//! assert_eq!(Positions::new(source).at(equals), "1:10");
//! ```

use std::path::{Path, PathBuf};

/// Nix appends this marker and a number to distinguish names that
/// differ only in case.
const NIX_CASE_HACK: &str = "~nix~case~hack~";

/// Remove the last Nix suffix if it ends in one or more ASCII digits.
fn decode_component(name: &str) -> &str {
    match name.rfind(NIX_CASE_HACK) {
        Some(i)
            if {
                let n = &name[i + NIX_CASE_HACK.len()..];
                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
            } =>
        {
            &name[..i]
        }
        _ => name,
    }
}

/// Return the path relative to `root`, using `/` between components.
/// Strip Nix's case suffix from each component and replace invalid UTF-8
/// with the Unicode replacement character.
///
/// # Panics
///
/// Panics if `path` doesn't start with `root`.
pub fn corpus_relative(root: &Path, path: &Path) -> String {
    corpus_components(root, path).join("/")
}

/// The decoded components of `path` below `root`.
fn corpus_components(root: &Path, path: &Path) -> Vec<String> {
    let rel = path.strip_prefix(root).unwrap_or_else(|_| {
        panic!(
            "{} is not under the corpus root {}",
            path.display(),
            root.display()
        )
    });
    rel.components()
        .map(|c| decode_component(&c.as_os_str().to_string_lossy()).to_string())
        .collect()
}

/// Sort files by the original path components, keeping the paths themselves
/// intact. For example, `Dir/a.fs` comes before `Dir.fs`. Sort before taking
/// every tenth file to get the same sample on macOS and Linux.
///
/// # Panics
///
/// Panics if a path falls outside `root` or if two paths produce the same
/// manifest key.
pub fn sort_by_corpus_key(root: &Path, files: &mut [PathBuf]) {
    // Sorting raw paths would put fsc~nix~case~hack~1 after fsc-x.
    // Sorting joined strings would put Dir.fs before Dir/a.fs.
    files.sort_by_cached_key(|p| corpus_components(root, p));
    for w in files.windows(2) {
        assert_ne!(
            corpus_relative(root, &w[0]),
            corpus_relative(root, &w[1]),
            "two corpus files share a manifest key: {} and {}",
            w[0].display(),
            w[1].display()
        );
    }
}

/// Convert byte offsets in one source file to `line:column` strings.
/// Lines and columns start at 1. Columns count Unicode scalar values.
pub struct Positions<'a> {
    source: &'a str,
    /// Byte offset of the first character on each line.
    starts: Vec<usize>,
}

impl<'a> Positions<'a> {
    /// Index the line starts in `source` for repeated calls to [`Self::at`].
    pub fn new(source: &'a str) -> Self {
        // FCS ignores a leading byte-order mark when counting columns.
        let line_one = if source.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        let mut starts = vec![line_one];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Positions { source, starts }
    }

    /// Return the position of a UTF-8 character boundary in the source.
    /// An offset in a leading byte-order mark also gives `1:1`.
    pub fn at(&self, offset: usize) -> String {
        let line = self.starts.partition_point(|&s| s <= offset).max(1);
        let start = self.starts[line - 1];
        let col = match self.source.get(start..offset) {
            Some(s) => s.chars().count(),
            None => offset.saturating_sub(start),
        };
        format!("{line}:{}", col + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panic_silence::{catch_unwind_silent, take_silenced_panic};

    /// Generate names from one to three pieces. Include counters, characters
    /// on either side of the ASCII digits, and non-ASCII lookalikes.
    fn names() -> Vec<String> {
        const PIECES: &[&str] = &[
            NIX_CASE_HACK,
            "0",
            "1",
            "9",
            "12",
            ":",
            "\u{661}",
            "b",
            "~",
            "x",
            "\u{e9}",
        ];
        let mut names: Vec<String> = PIECES.iter().map(|p| (*p).to_owned()).collect();
        let mut last = names.clone();
        for _ in 1..3 {
            last = last
                .iter()
                .flat_map(|n| PIECES.iter().map(move |p| format!("{n}{p}")))
                .collect();
            names.extend(last.iter().cloned());
        }
        names
    }

    /// Decode a name independently by looking for trailing digits first
    /// and checking for the marker immediately before them.
    fn reference_decode(name: &str) -> &str {
        let without_digits = name.trim_end_matches(|c: char| c.is_ascii_digit());
        match without_digits.strip_suffix(NIX_CASE_HACK) {
            Some(stem) if without_digits.len() < name.len() => stem,
            _ => name,
        }
    }

    #[test]
    fn path_components_match_the_reference_decoder() {
        let root = Path::new("/store/src");
        let names = names();
        assert_eq!(names.len(), 11 + 121 + 1331);
        for name in &names {
            let decoded = reference_decode(name);
            assert_eq!(decode_component(name), decoded, "{name:?}");
            // And through the path, as a directory and as the file, each
            // beside a plain component.
            let path = root.join(name).join("a.fs");
            assert_eq!(corpus_relative(root, &path), format!("{decoded}/a.fs"));
            let path = root.join("d").join(name);
            assert_eq!(corpus_relative(root, &path), format!("d/{decoded}"));
        }
        // The model's answers, pinned where it could share a mistake.
        for (name, decoded) in [
            ("fsc~nix~case~hack~1", "fsc"),
            ("fsc~nix~case~hack~12", "fsc"),
            ("fsc~nix~case~hack~90", "fsc"),
            ("fsc~nix~case~hack~\u{661}", "fsc~nix~case~hack~\u{661}"),
            (
                "x~nix~case~hack~name~nix~case~hack~1",
                "x~nix~case~hack~name",
            ),
            ("x~nix~case~hack~", "x~nix~case~hack~"),
            ("x~nix~case~hack~1b", "x~nix~case~hack~1b"),
            ("x~nix~case~hack~b1", "x~nix~case~hack~b1"),
            ("fsc1", "fsc1"),
            // The bytes either side of the ASCII digits.
            ("x~nix~case~hack~/", "x~nix~case~hack~/"),
            ("x~nix~case~hack~:", "x~nix~case~hack~:"),
        ] {
            assert_eq!(decode_component(name), decoded, "{name:?}");
        }
    }

    /// Replace invalid UTF-8 and still recognise the Nix suffix.
    #[cfg(unix)]
    #[test]
    fn a_component_that_is_not_utf8_is_read_lossily() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let root = Path::new("/store/src");
        let path = root
            .join(OsStr::from_bytes(b"x\xff~nix~case~hack~1"))
            .join("a.fs");
        assert_eq!(corpus_relative(root, &path), "x\u{fffd}/a.fs");
    }

    #[test]
    #[should_panic(expected = "is not under the corpus root")]
    fn a_path_outside_the_root_is_refused() {
        corpus_relative(Path::new("/store/src"), Path::new("/store/src-other/a.fs"));
    }

    /// Include names that differ only in case and names that share a prefix
    /// with a file or directory.
    const LINUX: &[&str] = &[
        "Fsc/a.fs",
        "fsc/a.fs",
        "fsc/b.fs",
        "fsc-x/a.fs",
        "fsc.fs",
        "Dir.fs",
        "Dir/a.fs",
        "Dir/fsc/a.fs",
        "Dir/Fsc/a.fs",
    ];

    /// Append the Nix suffix with counter `n` to every path component.
    fn suffix_every_component(path: &str, n: usize) -> String {
        path.split('/')
            .map(|c| format!("{c}{NIX_CASE_HACK}{n}"))
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Give each component a one-digit suffix, a two-digit suffix or no
    /// suffix. All files in a directory must use the same directory name.
    fn vary_nix_suffixes(path: &str, spelling: usize) -> String {
        let parts: Vec<&str> = path.split('/').collect();
        (0..parts.len())
            .map(|i| {
                let prefix = parts[..=i].join("/");
                let choice = prefix.bytes().map(usize::from).sum::<usize>() + spelling;
                match choice % 3 {
                    0 => parts[i].to_owned(),
                    1 => format!("{}{NIX_CASE_HACK}1", parts[i]),
                    _ => format!("{}{NIX_CASE_HACK}12", parts[i]),
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Sorting must preserve each path's spelling and restore the original
    /// source order. Try every prefix of each rotation in both directions.
    #[test]
    fn corpus_keys_sort_as_the_source_tree_does() {
        let root = Path::new("/store/src");
        let mut mixed = 0;
        for spelling in 0..3 {
            let pairs: Vec<(PathBuf, PathBuf)> = LINUX
                .iter()
                .map(|p| (root.join(p), root.join(vary_nix_suffixes(p, spelling))))
                .collect();
            mixed += pairs
                .iter()
                .filter(|(_, s)| {
                    let suffixed = s
                        .strip_prefix(root)
                        .unwrap()
                        .components()
                        .filter(|c| c.as_os_str().to_string_lossy().contains(NIX_CASE_HACK))
                        .count();
                    suffixed > 0 && suffixed < s.strip_prefix(root).unwrap().components().count()
                })
                .count();
            for rotation in 0..pairs.len() {
                for reversed in [false, true] {
                    let mut all = pairs.clone();
                    all.rotate_left(rotation);
                    if reversed {
                        all.reverse();
                    }
                    for len in 0..=all.len() {
                        let mut want = all[..len].to_vec();
                        want.sort_by(|a, b| a.0.cmp(&b.0));
                        let want: Vec<PathBuf> = want.into_iter().map(|(_, s)| s).collect();
                        let mut files: Vec<PathBuf> =
                            all[..len].iter().map(|(_, s)| s.clone()).collect();
                        sort_by_corpus_key(root, &mut files);
                        assert_eq!(files, want, "spelling {spelling}, rotation {rotation}");
                    }
                }
            }
        }
        assert!(mixed > 0, "no path mixes plain and suffixed components");
        // The files of one directory share its spelling.
        for spelling in 0..3 {
            let parent = |p: &str| {
                Path::new(&vary_nix_suffixes(p, spelling))
                    .parent()
                    .unwrap()
                    .to_owned()
            };
            assert_eq!(parent("fsc/a.fs"), parent("fsc/b.fs"));
        }
    }

    /// Duplicate keys must fail regardless of where they sort.
    #[test]
    fn duplicate_keys_fail_at_any_position() {
        let root = Path::new("/store/src");
        for twin in LINUX {
            let mac = suffix_every_component(twin, 1);
            assert_ne!(&mac, twin, "{twin} has no second spelling");
            let mut files: Vec<PathBuf> = LINUX.iter().map(|p| root.join(p)).collect();
            files.push(root.join(&mac));
            assert!(
                catch_unwind_silent(|| sort_by_corpus_key(root, &mut files)).is_err(),
                "{twin} and {mac} were both kept"
            );
            let panic = take_silenced_panic().expect("the refusal's message");
            assert!(
                panic.message.contains("share a manifest key"),
                "{}",
                panic.message
            );
        }
    }

    /// Compute a position by scanning from the start of the file. Skip
    /// a leading byte-order mark, including when the offset falls inside it.
    fn position_model(source: &str, offset: usize) -> String {
        let bom = if source.starts_with('\u{feff}') { 3 } else { 0 };
        let (mut line, mut col) = (1, 1);
        for (i, c) in source.char_indices() {
            if i >= offset {
                break;
            }
            if i < bom {
                continue;
            }
            if c == '\n' {
                (line, col) = (line + 1, 1);
            } else {
                col += 1;
            }
        }
        format!("{line}:{col}")
    }

    /// Try every string of up to three characters from this alphabet.
    /// Check each character boundary and each byte of a leading byte-order
    /// mark. Token boundaries never fall inside any other character.
    #[test]
    fn positions_match_a_character_by_character_scan() {
        const CHARS: &[char] = &['a', '\n', '\r', '\u{e9}', '\u{1f600}', '\u{feff}'];
        let mut sources = vec![String::new()];
        let mut last = sources.clone();
        for _ in 0..3 {
            last = last
                .iter()
                .flat_map(|s| CHARS.iter().map(move |c| format!("{s}{c}")))
                .collect();
            sources.extend(last.iter().cloned());
        }
        assert_eq!(sources.len(), 1 + 6 + 36 + 216);
        for source in &sources {
            let p = Positions::new(source);
            let offsets = (0..=source.len()).filter(|&o| {
                source.is_char_boundary(o) || (source.starts_with('\u{feff}') && o < 3)
            });
            for offset in offsets {
                assert_eq!(
                    p.at(offset),
                    position_model(source, offset),
                    "{source:?} at {offset}"
                );
            }
        }
    }

    #[test]
    fn corpus_keys_decode_the_nix_case_hack() {
        let root = Path::new("/store/src");
        let key = |p: &str| corpus_relative(root, &root.join(p));
        assert_eq!(key("tests/fsc~nix~case~hack~1/a.fs"), "tests/fsc/a.fs");
        assert_eq!(key("tests/Fsc/a.fs"), "tests/Fsc/a.fs");
        // Only a well-formed suffix is decoded.
        assert_eq!(key("x~nix~case~hack~/a.fs"), "x~nix~case~hack~/a.fs");
        assert_eq!(key("x~nix~case~hack~1b/a.fs"), "x~nix~case~hack~1b/a.fs");

        // The macOS spelling sorts like the Linux one, which is `PathBuf` order.
        let linux = ["Fsc/a.fs", "fsc/a.fs", "fsc-x/a.fs", "fsc.fs"];
        let mut want: Vec<PathBuf> = linux.iter().map(|p| root.join(p)).collect();
        want.sort();
        let mut mac: Vec<PathBuf> = [
            "fsc~nix~case~hack~1/a.fs",
            "fsc-x/a.fs",
            "Fsc/a.fs",
            "fsc.fs",
        ]
        .iter()
        .map(|p| root.join(p))
        .collect();
        sort_by_corpus_key(root, &mut mac);
        let keys: Vec<String> = mac.iter().map(|p| corpus_relative(root, p)).collect();
        let want: Vec<String> = want.iter().map(|p| corpus_relative(root, p)).collect();
        assert_eq!(keys, want);
    }

    #[test]
    #[should_panic(expected = "share a manifest key")]
    fn distinct_paths_must_have_distinct_keys() {
        let root = Path::new("/store/src");
        let mut files = vec![root.join("fsc~nix~case~hack~1/a.fs"), root.join("fsc/a.fs")];
        sort_by_corpus_key(root, &mut files);
    }

    #[test]
    fn positions_are_one_based_and_count_characters() {
        let p = Positions::new("ab\n\u{e9}x\n");
        assert_eq!(p.at(0), "1:1");
        assert_eq!(p.at(1), "1:2");
        assert_eq!(p.at(3), "2:1");
        // `é` is two bytes and one character.
        assert_eq!(p.at(5), "2:2");
        assert_eq!(p.at(7), "3:1");
    }

    /// A leading byte-order mark occupies no column.
    #[test]
    fn line_one_columns_count_from_after_a_byte_order_mark() {
        let p = Positions::new("\u{feff}ab\ncd");
        assert_eq!(p.at(0), "1:1");
        assert_eq!(p.at(3), "1:1");
        assert_eq!(p.at(4), "1:2");
        assert_eq!(p.at(6), "2:1");
    }
}
