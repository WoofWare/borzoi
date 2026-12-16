//! Host-independent keys for items in a pinned corpus: the spelling a manifest
//! entry (see [`crate::manifest`]) gives a corpus file and a position in it.
//!
//! A manifest is only exact if every host computes the same one. The corpus is
//! a Nix store path, and the store spells some names differently by host: on a
//! case-insensitive file system (macOS) a name that collides case-insensitively
//! with a sibling's gets a `~nix~case~hack~<n>` suffix. [`corpus_relative`]
//! decodes it, and [`sort_by_corpus_key`] gives the file order every host
//! agrees on, so a strided sample picks the same files everywhere.
//!
//! Lines are 1-based; columns are 1-based and count characters from the start
//! of the line as an editor or FCS shows it ([`Positions`]).

use std::path::{Path, PathBuf};

/// The suffix Nix appends to a store entry whose name collides
/// case-insensitively with a sibling's, on a case-insensitive file system
/// (macOS): the corpus has both `CompilerOptions/Fsc` and `CompilerOptions/fsc`,
/// and on macOS the second is stored as `fsc~nix~case~hack~1`.
const NIX_CASE_HACK: &str = "~nix~case~hack~";

/// One path component as the source tree spells it: [`NIX_CASE_HACK`] and its
/// counter stripped. Distinct entries of the original tree have distinct names,
/// so decoding cannot merge two files; [`sort_by_corpus_key`] asserts it anyway.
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

/// `path` relative to the corpus `root`, `/`-separated and with Nix's case-hack
/// suffixes decoded, so an entry names the same file wherever and on whatever
/// file system the corpus is checked out.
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

/// Sort corpus files component-wise by their decoded [`corpus_relative`]
/// components — the order a `PathBuf` sort gives on a case-sensitive host, and
/// the one every host agrees on, so a strided sample picks the same files
/// everywhere (sorting the raw paths would not: `fsc/` sorts before `fsc-x/`
/// but `fsc~nix~case~hack~1/` after it). Component-wise, not by the joined
/// string, which would put `Dir.fs` before `Dir/a.fs`. Panics if two files
/// share a key, which would let one hide the other in a manifest.
pub fn sort_by_corpus_key(root: &Path, files: &mut [PathBuf]) {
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

/// Byte offsets to `line:col` positions in one source text.
pub struct Positions<'a> {
    source: &'a str,
    /// Byte offset of the start of each line (`starts[0]` is line 1). Line 1
    /// starts after a leading byte-order mark, which neither an editor nor FCS
    /// counts as a column, so an entry on line 1 reads the same with or
    /// without one.
    starts: Vec<usize>,
}

impl<'a> Positions<'a> {
    pub fn new(source: &'a str) -> Self {
        let line_one = if source.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        let mut starts = vec![line_one];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Positions { source, starts }
    }

    /// `line:col` of byte `offset` (1-based; the column counts characters).
    /// An offset inside a leading byte-order mark is line 1, column 1.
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

    /// Every sequence of one to three of these pieces: the suffix; counters
    /// of each end of the ASCII digits and of two digits; the byte after `9`;
    /// a digit that is not ASCII; a letter; a tilde; and text.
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

    /// [`decode_component`], spelt another way: the digits at the end
    /// taken off, and the suffix before them, if there were digits and it
    /// is there.
    fn decode_model(name: &str) -> &str {
        let undigited = name.trim_end_matches(|c: char| c.is_ascii_digit());
        match undigited.strip_suffix(NIX_CASE_HACK) {
            Some(stem) if undigited.len() < name.len() => stem,
            _ => name,
        }
    }

    #[test]
    fn every_component_decodes_as_the_model_does() {
        let root = Path::new("/store/src");
        let names = names();
        assert_eq!(names.len(), 11 + 121 + 1331);
        for name in &names {
            let decoded = decode_model(name);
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

    /// A component that is not UTF-8 is read lossily, and its suffix still
    /// decoded.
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

    /// Distinct source-tree paths, the files a corpus holds: names that
    /// differ by case, a name and its extension, and a name beside a
    /// directory it prefixes.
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

    /// `path` with every component suffixed with counter `n`, as a macOS
    /// store spells a name that collides with a sibling's by case.
    fn as_mac(path: &str, n: usize) -> String {
        path.split('/')
            .map(|c| format!("{c}{NIX_CASE_HACK}{n}"))
            .collect::<Vec<_>>()
            .join("/")
    }

    /// `path` as a store spells it under `spelling`: each component plain,
    /// suffixed, or suffixed with a two-digit counter, chosen by the path to
    /// it, so the files of one directory share its spelling and one path
    /// may mix them.
    fn spelt(path: &str, spelling: usize) -> String {
        let parts: Vec<&str> = path.split('/').collect();
        (0..parts.len())
            .map(|i| {
                let to_it = parts[..=i].join("/");
                let choice = to_it.bytes().map(usize::from).sum::<usize>() + spelling;
                match choice % 3 {
                    0 => parts[i].to_owned(),
                    1 => format!("{}{NIX_CASE_HACK}1", parts[i]),
                    _ => format!("{}{NIX_CASE_HACK}12", parts[i]),
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Sorting the corpus under each spelling, every prefix of every rotation
    /// of it, forward and reversed, gives back the spelt paths themselves in
    /// the source tree's `PathBuf` order.
    #[test]
    fn corpus_keys_sort_as_the_source_tree_does() {
        let root = Path::new("/store/src");
        let mut mixed = 0;
        for spelling in 0..3 {
            let pairs: Vec<(PathBuf, PathBuf)> = LINUX
                .iter()
                .map(|p| (root.join(p), root.join(spelt(p, spelling))))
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
            let parent = |p: &str| Path::new(&spelt(p, spelling)).parent().unwrap().to_owned();
            assert_eq!(parent("fsc/a.fs"), parent("fsc/b.fs"));
        }
    }

    /// A second spelling of any file of the corpus is refused, wherever it
    /// sorts among the others.
    #[test]
    fn two_files_on_one_key_are_refused_wherever_they_sort() {
        let root = Path::new("/store/src");
        for twin in LINUX {
            let mac = as_mac(twin, 1);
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

    /// [`Positions::at`], spelt another way: a walk of the characters before
    /// `offset`, a leading byte order mark skipped, and an offset inside it
    /// at its start.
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

    /// Every source of up to three of a letter, a line feed, a carriage
    /// return, a two-byte, a four-byte character and a byte order mark, at
    /// every character boundary from the start to the end and inside a
    /// leading byte order mark. An offset inside another character or past
    /// the end is outside the domain: callers take the bounds of tokens.
    #[test]
    fn every_position_is_the_model_s() {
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
    fn two_files_on_one_key_are_refused() {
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

    /// A byte-order mark is no column: FCS strips it before counting, and an
    /// editor does not show it.
    #[test]
    fn line_one_columns_count_from_after_a_byte_order_mark() {
        let p = Positions::new("\u{feff}ab\ncd");
        assert_eq!(p.at(0), "1:1");
        assert_eq!(p.at(3), "1:1");
        assert_eq!(p.at(4), "1:2");
        assert_eq!(p.at(6), "2:1");
    }
}
