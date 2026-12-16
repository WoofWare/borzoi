//! The exact text of every file the crate is compiled from, pinned.
//!
//! The crate exists to have no reading of an incomplete answer as a complete
//! one, and such a reading can be added under any name, on any platform, in a
//! signature, a nested item or a macro's arguments. No listing of the surface
//! read off the source can be shown to see every one of those. So nothing is
//! read off it: each file under `src` is pinned whole, by its SHA-1 and length,
//! in `tests/src.pin`, together with the set of file names. Any edit, and any
//! new or removed file, fails here until the pin is regenerated, and the
//! regenerated pin is in the diff the reviewer reads.
//!
//! The crate's `Cargo.toml` is pinned with them, since it could name a crate
//! root outside `src` (`[lib] path`), and it is held to naming no library
//! target at all, so that the root is Cargo's default, `src/lib.rs`.
//!
//! The bytes hashed are the ones rustc compiles: it reads a CRLF line end as
//! LF, so a checkout under `core.autocrlf` compiles the same crate, and pins
//! the same. A lone CR is kept.
//!
//! Regenerate with
//! `BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-verdict --test pin`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

const PIN: &str = include_str!("src.pin");

/// Every file under `dir`, recursively, by its path relative to `root`,
/// `/`-separated.
fn files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).expect("a readable source directory") {
        let path = entry.expect("a readable directory entry").path();
        if path.is_dir() {
            files(root, &path, out);
        } else {
            let relative = path
                .strip_prefix(root)
                .expect("under the crate")
                .components()
                .map(|c| c.as_os_str().to_str().expect("a UTF-8 file name"))
                .collect::<Vec<_>>()
                .join("/");
            out.push((relative, path));
        }
    }
}

/// The pin of the crate at `crate_dir` as it is on disk: its `Cargo.toml` and
/// every file under its `src`, sorted by path.
fn current_pin(crate_dir: &Path) -> String {
    let mut found = vec![("Cargo.toml".to_owned(), crate_dir.join("Cargo.toml"))];
    files(crate_dir, &crate_dir.join("src"), &mut found);
    found.sort();
    let mut pin = String::from(
        "# Every file crates/verdict is compiled from (Cargo.toml and each file under src):\n\
         # path, SHA-1 of its bytes, length. Regenerate with BORZOI_UPDATE_MANIFESTS=1 (see tests/pin.rs).\n",
    );
    for (relative, path) in found {
        let bytes = std::fs::read(&path).expect("a readable source file");
        pin.push_str(&pin_line(&relative, &bytes));
    }
    pin
}

/// The bytes as rustc reads them: each CRLF as LF, a lone CR kept.
fn as_compiled(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// One file's line of the pin: its path, and the SHA-1 and length of its
/// bytes as compiled.
fn pin_line(relative: &str, bytes: &[u8]) -> String {
    let compiled = as_compiled(bytes);
    let mut hex = String::new();
    for byte in Sha1::digest(&compiled) {
        write!(hex, "{byte:02x}").expect("writing to a String");
    }
    format!("{relative}\t{hex}\t{}\n", compiled.len())
}

#[test]
fn every_source_file_is_exactly_as_pinned() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let current = current_pin(crate_dir);
    if std::env::var_os("BORZOI_UPDATE_MANIFESTS").is_some_and(|v| v == "1") {
        std::fs::write(crate_dir.join("tests/src.pin"), &current).expect("writing the pin");
        return;
    }
    // By line, so a pin checked out with CRLF line ends reads the same.
    let pinned: Vec<&str> = PIN.lines().collect();
    let moved: Vec<String> = current
        .lines()
        .filter(|line| !PIN.lines().any(|pinned| pinned == *line))
        .map(|line| format!("+ {line}"))
        .chain(
            PIN.lines()
                .filter(|pinned| !current.lines().any(|line| line == *pinned))
                .map(|line| format!("- {line}")),
        )
        .collect();
    assert!(
        current.lines().collect::<Vec<_>>() == pinned,
        "crates/verdict no longer matches tests/src.pin:\n{}\n\
         Every change to this primitive is reviewed: check that it adds no reading of an \
         incomplete answer as a complete one (crate docs), give any new operation its laws \
         in tests/laws.rs, then regenerate with\n  \
         BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-verdict --test pin",
        moved.join("\n")
    );
}

#[test]
fn the_walk_pins_the_manifest_and_every_file_under_src_and_nothing_else() {
    // A crate laid out with what the walk must find (a file beside a directory
    // of the same stem, files nested two deep, an empty directory) and what it
    // must not (files outside `src` other than the manifest).
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("verdict-pin-walk");
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clearing the last run's fixture");
    }
    let files: [(&str, &[u8]); 8] = [
        ("Cargo.toml", b"[package]\n"),
        ("src/lib.rs", b"mod a;\n"),
        ("src/a.rs", b"mod b;\n"),
        ("src/a/b.rs", b"// b\n"),
        ("src/a/c/d.rs", b"// d\r\n"),
        ("src/z.rs", b"// z\n"),
        ("tests/t.rs", b"// not compiled into the crate\n"),
        ("README.md", b"not compiled into the crate\n"),
    ];
    for (relative, bytes) in files {
        let path = dir.join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("creating the fixture");
        std::fs::write(&path, bytes).expect("writing the fixture");
    }
    std::fs::create_dir_all(dir.join("src/empty")).expect("creating the fixture");
    let pinned: Vec<String> = current_pin(&dir)
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    // Sorted by path: `.` sorts before `/`, so `src/a.rs` before `src/a/b.rs`.
    let expected: Vec<String> = [
        ("Cargo.toml", &b"[package]\n"[..]),
        ("src/a.rs", b"mod b;\n"),
        ("src/a/b.rs", b"// b\n"),
        ("src/a/c/d.rs", b"// d\r\n"),
        ("src/lib.rs", b"mod a;\n"),
        ("src/z.rs", b"// z\n"),
    ]
    .iter()
    .map(|(relative, bytes)| pin_line(relative, bytes).trim_end().to_owned())
    .collect();
    assert_eq!(pinned, expected);
}

/// Each CRLF as LF, by the definition: the two-byte sequence cannot overlap
/// itself, so replacing its occurrences left to right is unambiguous.
fn reference_as_compiled(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some(at) = rest.windows(2).position(|w| w == b"\r\n") {
        out.extend_from_slice(&rest[..at]);
        out.push(b'\n');
        rest = &rest[at + 2..];
    }
    out.extend_from_slice(rest);
    out
}

#[test]
fn line_ends_pin_as_rustc_compiles_them() {
    // Every string over CR, LF and one other byte up to six long, the empty
    // and single-byte ones included: each place a CR can stand (first, last,
    // before an LF, before a CR, before another byte, alone).
    let alphabet = [b'\r', b'\n', b'a'];
    let mut all: Vec<Vec<u8>> = vec![vec![]];
    let mut frontier: Vec<Vec<u8>> = vec![vec![]];
    for _ in 0..6 {
        frontier = frontier
            .iter()
            .flat_map(|prefix| {
                alphabet.iter().map(move |&b| {
                    let mut longer = prefix.clone();
                    longer.push(b);
                    longer
                })
            })
            .collect();
        all.extend(frontier.iter().cloned());
    }
    assert_eq!(all.len(), 1 + 3 + 9 + 27 + 81 + 243 + 729);
    for bytes in &all {
        assert_eq!(
            as_compiled(bytes),
            reference_as_compiled(bytes),
            "{bytes:?}"
        );
    }
    assert_eq!(reference_as_compiled(b"\r\r\n\n\r"), b"\r\n\n\r");

    // Two files pin alike exactly when rustc compiles the same bytes from
    // them: a pin line determines the compiled bytes, and is determined by
    // them.
    let mut compiled_by_line: BTreeMap<String, BTreeSet<Vec<u8>>> = BTreeMap::new();
    for bytes in &all {
        compiled_by_line
            .entry(pin_line("src/x.rs", bytes))
            .or_default()
            .insert(reference_as_compiled(bytes));
    }
    let compiled: BTreeSet<Vec<u8>> = all.iter().map(|b| reference_as_compiled(b)).collect();
    for (line, sources) in &compiled_by_line {
        assert_eq!(sources.len(), 1, "{line:?} pins {sources:?}");
    }
    assert_eq!(compiled_by_line.len(), compiled.len());
    // And the hash is SHA-1 of those bytes (FIPS 180 test vectors).
    assert_eq!(
        pin_line("src/x.rs", b""),
        "src/x.rs\tda39a3ee5e6b4b0d3255bfef95601890afd80709\t0\n"
    );
    assert_eq!(
        pin_line("src/y.rs", b"abc"),
        "src/y.rs\ta9993e364706816aba3e25717850c26c9cd0d89d\t3\n"
    );

    let lf = b"//! a\nfn f() {}\n";
    let crlf = b"//! a\r\nfn f() {}\r\n";
    assert_eq!(pin_line("src/x.rs", lf), pin_line("src/x.rs", crlf));
    // A lone CR is part of what rustc reads, and so is pinned.
    let lone = b"//! a\rfn f() {}\n";
    assert_ne!(pin_line("src/x.rs", lf), pin_line("src/x.rs", lone));
    // Any other edit moves the pin.
    assert_ne!(
        pin_line("src/x.rs", lf),
        pin_line("src/x.rs", b"//! b\nfn f() {}\n")
    );
}

#[test]
fn the_pin_covers_at_least_the_manifest_and_the_crate_root() {
    // Anti-vacuity: the pin names the manifest and the file that holds the
    // crate, so an empty or misdirected walk cannot agree with it. Each record
    // is a path, a SHA-1 and a length; the path is everything before the last
    // two tabs, compared whole.
    let paths: BTreeSet<&str> = PIN
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.rsplitn(3, '\t');
            let length = fields.next().expect("a length");
            let hash = fields.next().unwrap_or_else(|| panic!("a hash: {line:?}"));
            let path = fields.next().unwrap_or_else(|| panic!("a path: {line:?}"));
            assert!(length.parse::<usize>().is_ok(), "{line:?}");
            assert!(
                hash.len() == 40
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{line:?}"
            );
            path
        })
        .collect();
    assert!(paths.contains("Cargo.toml"), "{PIN}");
    assert!(paths.contains("src/lib.rs"), "{PIN}");
    // `src/lib.rs` is the crate root only while the manifest names no library
    // target of its own (`[lib]`, `lib.path`, `lib = { .. }`), and every
    // spelling of one holds the text `lib`. With none, a crate compiled from
    // a file outside `src` needs an edit here as well as to the pin.
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("a readable manifest");
    assert!(
        !manifest.contains("lib"),
        "Cargo.toml names a library target, so its root may not be src/lib.rs:\n{manifest}"
    );
}
