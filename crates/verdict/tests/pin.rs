//! Check that a reviewer can see every change to the library.
//!
//! A new method could silently treat an incomplete search as proof that
//! a value is absent. Checking for particular method names would miss
//! other spellings, platform-specific code and methods defined by macros.
//! Instead, `tests/src.pin` records the path, SHA-1 and length of every
//! file under `src`. Adding, deleting or editing a file changes that list.
//!
//! The list includes `Cargo.toml` because a `[lib]` table could point Cargo
//! at source outside `src`. We check that Cargo uses the default crate root,
//! `src/lib.rs`. CI needs to run this test by name so that disabling test
//! discovery in the manifest can't silently skip the check (#1573).
//!
//! After reviewing the changes, regenerate the list with
//! `BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-verdict --test pin`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

const PIN: &str = include_str!("src.pin");

/// Appends every file under `dir` to `out`, including files in subdirectories.
/// Each entry pairs the path relative to `root` (using `/`) with the full path.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).expect("a readable source directory") {
        let path = entry.expect("a readable directory entry").path();
        if path.is_dir() {
            collect_files(root, &path, out);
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

/// Builds a sorted list of checksums for `Cargo.toml` and every file under `src`.
fn current_pin(crate_dir: &Path) -> String {
    let mut found = vec![("Cargo.toml".to_owned(), crate_dir.join("Cargo.toml"))];
    collect_files(crate_dir, &crate_dir.join("src"), &mut found);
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

/// Replaces CRLF with LF as rustc does. Leaves a lone CR intact.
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

/// Formats one entry with its path, SHA-1 and byte count after normalising
/// line endings.
fn pin_line(relative: &str, bytes: &[u8]) -> String {
    let compiled = as_compiled(bytes);
    let mut hex = String::new();
    for byte in Sha1::digest(&compiled) {
        write!(hex, "{byte:02x}").expect("writing to a String");
    }
    format!("{relative}\t{hex}\t{}\n", compiled.len())
}

/// Writes the current list of checksums to `pin_path`.
fn update_pin(crate_dir: &Path, pin_path: &Path) {
    std::fs::write(pin_path, current_pin(crate_dir)).expect("writing the pin");
}

/// Compares entries line by line so a checkout with CRLF also works.
fn agrees_with_pin(current: &str, pinned: &str) -> bool {
    current.lines().eq(pinned.lines())
}

#[test]
fn every_source_file_is_exactly_as_pinned() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("BORZOI_UPDATE_MANIFESTS").is_some_and(|v| v == "1") {
        update_pin(crate_dir, &crate_dir.join("tests/src.pin"));
        return;
    }
    let current = current_pin(crate_dir);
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
        agrees_with_pin(&current, PIN),
        "crates/verdict no longer matches tests/src.pin:\n{}\n\
         Check that callers can still distinguish an incomplete search from a missing \
         value. Test the laws of any new operations \
         in tests/laws.rs, then regenerate with\n  \
         BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-verdict --test pin",
        moved.join("\n")
    );
}

/// This crate includes nested directories, hidden files and files without a
/// Rust extension. Only `Cargo.toml` and the files under `src` belong in the list.
const FIXTURE: [(&str, &[u8]); 11] = [
    ("Cargo.toml", b"[package]\n"),
    ("src/lib.rs", b"mod a;\n"),
    ("src/a.rs", b"mod b;\n"),
    ("src/a/b.rs", b"// b\n"),
    ("src/a/c/d.rs", b"// d\r\n"),
    ("src/a/c/payload.txt", b"include_str! reads this\n"),
    ("src/.hidden", b"dot file\n"),
    ("src/NOEXT", b"no extension\n"),
    ("src/z.rs", b"// z\n"),
    ("tests/t.rs", b"// not compiled into the crate\n"),
    ("README.md", b"not compiled into the crate\n"),
];

/// Creates a fresh copy of [`FIXTURE`] with an empty directory under `src`.
fn fixture_crate(name: &str) -> PathBuf {
    // Concurrent runs can share a target directory. Include the process ID
    // and clear any fixture left by a previous process with the same ID.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clearing an earlier run's fixture");
    }
    for (relative, bytes) in FIXTURE {
        let path = dir.join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("creating the fixture");
        std::fs::write(&path, bytes).expect("writing the fixture");
    }
    std::fs::create_dir_all(dir.join("src/empty")).expect("creating the fixture");
    dir
}

#[test]
fn the_pin_includes_only_the_manifest_and_all_files_under_src() {
    let dir = fixture_crate("verdict-pin-walk");
    let pinned: Vec<String> = current_pin(&dir)
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    // Sorted by path, bytewise: `.` sorts before `/`, so `src/a.rs` before
    // `src/a/b.rs`, and capitals before lower case.
    let expected: Vec<String> = [
        ("Cargo.toml", &b"[package]\n"[..]),
        ("src/.hidden", b"dot file\n"),
        ("src/NOEXT", b"no extension\n"),
        ("src/a.rs", b"mod b;\n"),
        ("src/a/b.rs", b"// b\n"),
        ("src/a/c/d.rs", b"// d\r\n"),
        ("src/a/c/payload.txt", b"include_str! reads this\n"),
        ("src/lib.rs", b"mod a;\n"),
        ("src/z.rs", b"// z\n"),
    ]
    .iter()
    .map(|(relative, bytes)| pin_line(relative, bytes).trim_end().to_owned())
    .collect();
    assert_eq!(pinned, expected);
    std::fs::remove_dir_all(&dir).expect("removing the fixture");
}

#[test]
fn regenerating_writes_the_pin_the_check_then_accepts() {
    let dir = fixture_crate("verdict-pin-update");
    let pin_path = dir.join("tests/src.pin");
    std::fs::write(&pin_path, "# stale\nsrc/lib.rs\tstale\t0\n").expect("writing a stale pin");
    update_pin(&dir, &pin_path);
    let written = std::fs::read_to_string(&pin_path).expect("reading the pin back");
    assert_eq!(written, current_pin(&dir));
    assert!(agrees_with_pin(&current_pin(&dir), &written));
    // A pin checked out with CRLF line ends agrees; any moved line does not.
    assert!(agrees_with_pin(
        &current_pin(&dir),
        &written.replace('\n', "\r\n")
    ));
    std::fs::write(dir.join("src/a/b.rs"), b"// b, edited\n").expect("editing the fixture");
    assert!(!agrees_with_pin(&current_pin(&dir), &written));
    assert!(!agrees_with_pin(
        &written,
        "# stale\nsrc/lib.rs\tstale\t0\n"
    ));
    std::fs::remove_dir_all(&dir).expect("removing the fixture");
}

/// Normalises line endings by replacing each CRLF pair from left to right.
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
fn the_pin_normalises_line_endings_like_rustc() {
    // Every string of up to six symbols over CR, LF, one ASCII byte and one
    // two-byte character, the empty and single-symbol ones included: each
    // place a CR can stand (first, last, before an LF, before a CR, before
    // another byte, alone), and lengths in bytes that are not lengths in
    // characters.
    let alphabet: [&[u8]; 4] = [b"\r", b"\n", b"a", "\u{e9}".as_bytes()];
    let mut all: Vec<Vec<u8>> = vec![vec![]];
    let mut frontier: Vec<Vec<u8>> = vec![vec![]];
    for _ in 0..6 {
        frontier = frontier
            .iter()
            .flat_map(|prefix| {
                alphabet.iter().map(move |symbol| {
                    let mut longer = prefix.clone();
                    longer.extend_from_slice(symbol);
                    longer
                })
            })
            .collect();
        all.extend(frontier.iter().cloned());
    }
    assert_eq!(all.len(), 1 + 4 + 16 + 64 + 256 + 1024 + 4096);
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
    // The length recorded is that of the compiled bytes.
    let mut compiled_by_line: BTreeMap<String, BTreeSet<Vec<u8>>> = BTreeMap::new();
    for bytes in &all {
        let line = pin_line("src/x.rs", bytes);
        let compiled = reference_as_compiled(bytes);
        assert_eq!(
            line.trim_end().rsplit('\t').next(),
            Some(compiled.len().to_string().as_str()),
            "{bytes:?}"
        );
        compiled_by_line.entry(line).or_default().insert(compiled);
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
    // target of its own. With none, a crate compiled from a file outside
    // `src` needs an edit here as well as to the pin.
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("a readable manifest");
    assert!(
        uses_default_library_root(&manifest),
        "Cargo.toml may name a library target, so its root may not be src/lib.rs:\n{manifest}"
    );
}

/// Checks that the manifest uses only the two tables this crate needs.
/// Rejects unfamiliar headers even if they're harmless, for example a line
/// starting with `[` inside a multiline string.
fn uses_default_library_root(manifest: &str) -> bool {
    let mut lines = manifest
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    // Starting with [package] rules out top-level keys such as lib.path.
    // Under either allowed table, a key named lib belongs to that table.
    lines.next() == Some("[package]")
        && lines.all(|line| {
            !line.starts_with('[') || line == "[package]" || line == "[dev-dependencies]"
        })
}

#[test]
fn a_manifest_naming_a_library_target_is_refused() {
    let shape = "[package]\nname = \"x\"\n\n[dev-dependencies]\nsha1.workspace = true\n";
    assert!(uses_default_library_root(shape));
    assert!(uses_default_library_root(&format!("# a comment\n{shape}")));
    for lib in [
        "[lib]\npath = \"a.rs\"\n",
        "  [lib]\npath = \"a.rs\"\n",
        "\t[ lib ]\npath = \"a.rs\"\n",
        "[\"lib\"]\npath = \"a.rs\"\n",
        "[\"l\\u0069b\"]\npath = \"a.rs\"\n",
        "['lib']\npath = \"a.rs\"\n",
        "[[bin]]\npath = \"a.rs\"\n",
        "[package] # trailing comment\n",
    ] {
        assert!(
            !uses_default_library_root(&format!("{shape}{lib}")),
            "{lib:?}"
        );
    }
    for top in ["lib.path = \"a.rs\"\n", "lib = { path = \"a.rs\" }\n"] {
        assert!(
            !uses_default_library_root(&format!("{top}{shape}")),
            "{top:?}"
        );
    }
    assert!(!uses_default_library_root(""));
}
