//! Try different ways to write a path ([`Kind::PathSpelling`]).
//!
//! For example, suppose a test creates `sub/Lib.fs` under a base directory.
//! A tool might treat `sub/x/../Lib.fs` as the same file. The file system
//! can only do so if `x` exists and is a directory.
//!
//! Call [`prepare`] to create the extra directories and links. For each
//! [`Spelling`] in [`alphabet`], [`Means`] describes the expected result
//! and [`resolve`] checks what the path actually names on this machine.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::fs::HostileFs;
use super::{Alphabet, Dimension, Entry, Kind};

/// One part of a path template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The directory the file is in, relative to the base.
    Dir,
    /// The directory name with each ASCII letter's case reversed.
    DirRecased,
    /// The file's name.
    Name,
    /// The file name with each ASCII letter's case reversed.
    NameRecased,
    /// Literal bytes.
    Lit(&'static [u8]),
    /// A byte sequence and the number of times to repeat it.
    Repeat(&'static [u8], usize),
}

/// Where the file system should resolve a path relative to the base directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Means {
    /// The file created by the test.
    TheFile,
    /// The test file on a case-insensitive file system, otherwise no file.
    TheFileIfCaseIsIgnored,
    /// The path is missing or invalid. A tool that normalises the path
    /// before opening it might still find the test file.
    Nothing,
    /// A different entry that exists, such as a directory or the root.
    SomethingElse,
    /// A path outside the fixture. Whether it exists depends on the machine.
    Outside,
}

/// A path template and the result to expect when resolving it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spelling {
    /// The parts of the path in order.
    pub parts: &'static [Part],
    /// Whether the path already has a root. For a rooted path,
    /// [`Self::relative`] and [`Self::absolute`] return the same spelling.
    pub rooted: bool,
    /// Where the path should resolve in the prepared fixture.
    pub means: Means,
}

/// Subdirectory to create for paths like `sub/x/../Lib.fs`.
pub const INNER_DIR: &str = "x";
/// Name of a symlink in the base directory pointing to the file's directory.
pub const LINK: &str = "ln";
/// Symlink from the file's directory to a directory outside the base.
/// Following `far/..` goes to the parent of the target. Simply removing
/// `far/..` from the path would leave us in the file's directory.
pub const FAR_LINK: &str = "far";

/// Creates the subdirectory [`INNER_DIR`] and symlinks [`LINK`] and
/// [`FAR_LINK`] used by the path templates. Pass a single path component
/// for `dir`, such as `"sub"` for `sub/Lib.fs`.
///
/// # Panics
///
/// Panics if the directories or links can't be created.
pub fn prepare(fs: &HostileFs, dir: &str) {
    // Through the fixture's own checked traversal: nothing here is made
    // through a link the tree already holds.
    fs.directory(&Path::new(dir).join(INNER_DIR));
    let parent = fs.directory(Path::new(dir));
    symlink(dir, fs.tree().join(LINK)).expect("link to the file's directory");
    let far = fs.target_dir(fs.aside()).join("a").join("b");
    std::fs::create_dir_all(&far).unwrap_or_else(|e| panic!("create {}: {e}", far.display()));
    symlink(&far, parent.join(FAR_LINK)).expect("link out of the tree");
}

/// Reverses the case of each ASCII letter.
///
/// # Panics
///
/// Panics if there is no ASCII letter to change.
fn swap_ascii_case(text: &str) -> String {
    assert!(
        text.bytes().any(|b| b.is_ascii_alphabetic()),
        "{text:?} has no ASCII letter to write in another case"
    );
    text.chars()
        .map(|c| {
            if c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

impl Spelling {
    fn render_parts(&self, dir: &str, name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for part in self.parts {
            match part {
                Part::Dir => out.extend(dir.as_bytes()),
                Part::DirRecased => out.extend(swap_ascii_case(dir).as_bytes()),
                Part::Name => out.extend(name.as_bytes()),
                Part::NameRecased => out.extend(swap_ascii_case(name).as_bytes()),
                Part::Lit(bytes) => out.extend(*bytes),
                Part::Repeat(bytes, n) => {
                    for _ in 0..*n {
                        out.extend(*bytes);
                    }
                }
            }
        }
        out
    }

    /// Renders the template without adding the base directory. Use this
    /// when the tool resolves paths against its own working directory.
    /// A rooted template still produces a rooted path.
    ///
    /// # Panics
    ///
    /// Panics if the template changes the case of a name or directory
    /// that has no ASCII letters.
    pub fn relative(&self, dir: &str, name: &str) -> OsString {
        OsString::from_vec(self.render_parts(dir, name))
    }

    /// Renders the path with `base` in front unless it already has a root.
    ///
    /// # Panics
    ///
    /// Panics if the template changes the case of a name or directory
    /// that has no ASCII letters.
    pub fn absolute(&self, base: &Path, dir: &str, name: &str) -> OsString {
        let tail = self.render_parts(dir, name);
        if self.rooted {
            return OsString::from_vec(tail);
        }
        let mut out = base.as_os_str().to_owned().into_encoded_bytes();
        out.push(b'/');
        out.extend(tail);
        OsString::from_vec(out)
    }
}

use Part::{Dir, DirRecased, Lit, Name, NameRecased, Repeat};

const fn relative(parts: &'static [Part], means: Means) -> Spelling {
    Spelling {
        parts,
        rooted: false,
        means,
    }
}

const fn rooted(parts: &'static [Part], means: Means) -> Spelling {
    Spelling {
        parts,
        rooted: true,
        means,
    }
}

/// The original path, written as `<dir>/<name>`.
pub const PLAIN: Spelling = relative(&[Dir, Lit(b"/"), Name], Means::TheFile);

const TABLE: &[(Dimension, Spelling, &str)] = &[
    (
        Dimension::Relative,
        PLAIN,
        "the plain relative spelling, where a reader expects an absolute path: it means the file only from one working directory",
    ),
    (
        Dimension::CurDir,
        relative(&[Lit(b"./"), Dir, Lit(b"/"), Name], Means::TheFile),
        "a leading `./`",
    ),
    (
        Dimension::CurDir,
        relative(&[Dir, Lit(b"/./"), Name], Means::TheFile),
        "a `.` segment inside the path: one file under two spellings to a cache keyed by text",
    ),
    (
        Dimension::DotDot,
        relative(&[Dir, Lit(b"/x/../"), Name], Means::TheFile),
        "a `..` through a real directory",
    ),
    (
        Dimension::DotDot,
        relative(&[Dir, Lit(b"/../"), Dir, Lit(b"/"), Name], Means::TheFile),
        "out of the directory and back in",
    ),
    (
        Dimension::DotDotThroughLink,
        relative(&[Dir, Lit(b"/far/../"), Name], Means::Nothing),
        "a `..` through a link: the file lexically, the link target's parent physically",
    ),
    (
        Dimension::DotDotThroughMissing,
        relative(&[Dir, Lit(b"/missing/../"), Name], Means::Nothing),
        "a `..` through a directory that does not exist",
    ),
    (
        Dimension::Doubled,
        relative(&[Dir, Lit(b"//"), Name], Means::TheFile),
        "a doubled separator",
    ),
    (
        Dimension::Doubled,
        relative(&[Lit(b".//"), Dir, Lit(b"/"), Name], Means::TheFile),
        "a doubled separator after a `.`",
    ),
    (
        Dimension::TrailingSeparator,
        relative(&[Dir, Lit(b"/"), Name, Lit(b"/")], Means::Nothing),
        "a trailing separator on a file: not a directory",
    ),
    (
        Dimension::TrailingSeparator,
        relative(&[Dir, Lit(b"/"), Name, Lit(b"/.")], Means::Nothing),
        "a trailing `/.` on a file",
    ),
    (
        Dimension::BackslashSeparator,
        relative(&[Dir, Lit(b"\\"), Name], Means::Nothing),
        "a backslash for the separator: one odd name on Unix, the file to MSBuild where it rewrites",
    ),
    (
        Dimension::BackslashSeparator,
        relative(&[Lit(b".\\"), Dir, Lit(b"\\"), Name], Means::Nothing),
        "backslashes throughout",
    ),
    (
        Dimension::BackslashSeparator,
        relative(&[Dir, Lit(b"/x\\..\\"), Name], Means::Nothing),
        "a `..` between backslashes, which a rewrite must collapse after it rewrites",
    ),
    (
        Dimension::EscapedSeparator,
        relative(&[Dir, Lit(b"%2F"), Name], Means::Nothing),
        "an escaped slash",
    ),
    (
        Dimension::EscapedSeparator,
        relative(&[Dir, Lit(b"%5C"), Name], Means::Nothing),
        "an escaped backslash, which MSBuild rewrites only if it decodes first",
    ),
    (
        Dimension::ParentEscape,
        relative(&[Lit(b"../"), Name], Means::Outside),
        "a file of the same name beside the base: a write there leaves the directory the caller owns",
    ),
    (
        Dimension::ParentEscape,
        relative(&[Dir, Lit(b"/../../"), Name], Means::Outside),
        "an escape from inside the directory",
    ),
    (
        Dimension::Rooted,
        rooted(&[Lit(b"/"), Name], Means::Outside),
        "the name with a leading slash: a file in the root directory",
    ),
    (
        Dimension::Rooted,
        rooted(&[Lit(b"/"), Dir, Lit(b"/"), Name], Means::Outside),
        "the relative path with a leading slash",
    ),
    (
        Dimension::Root,
        rooted(&[Lit(b"/")], Means::SomethingElse),
        "the root: no parent, no file name",
    ),
    (
        Dimension::WindowsRoot,
        rooted(&[Lit(b"C:\\"), Dir, Lit(b"\\"), Name], Means::Outside),
        "a drive-rooted Windows path: a relative name on Unix",
    ),
    (
        Dimension::WindowsRoot,
        rooted(&[Lit(b"C:/"), Dir, Lit(b"/"), Name], Means::Outside),
        "a drive letter before forward slashes: a directory named `C:` on Unix",
    ),
    (
        Dimension::WindowsRoot,
        rooted(&[Lit(b"\\\\server\\share\\"), Name], Means::Outside),
        "a UNC path",
    ),
    (
        Dimension::WindowsRoot,
        rooted(&[Lit(b"\\\\?\\C:\\"), Name], Means::Outside),
        "a verbatim path, which Windows does not normalise",
    ),
    (
        Dimension::CaseVariant,
        relative(
            &[DirRecased, Lit(b"/"), Name],
            Means::TheFileIfCaseIsIgnored,
        ),
        "the directory in another case",
    ),
    (
        Dimension::CaseVariant,
        relative(
            &[Dir, Lit(b"/"), NameRecased],
            Means::TheFileIfCaseIsIgnored,
        ),
        "the name in another case",
    ),
    (
        Dimension::ThroughLink,
        relative(&[Lit(b"ln/"), Name], Means::TheFile),
        "through a link to the directory: one file with two physical-looking paths",
    ),
    (
        Dimension::LongPath,
        relative(&[Dir, Lit(b"/"), Repeat(b"./", 2100), Name], Means::Nothing),
        "a path longer than one call takes, which names the file once normalised",
    ),
];

/// All the path templates to try.
pub fn alphabet() -> &'static Alphabet<Spelling> {
    static ALPHABET: OnceLock<Alphabet<Spelling>> = OnceLock::new();
    ALPHABET.get_or_init(|| {
        Alphabet::new(
            Kind::PathSpelling,
            TABLE
                .iter()
                .map(|(dimension, value, why)| Entry {
                    dimension: *dimension,
                    value: *value,
                    why,
                })
                .collect(),
        )
    })
}

/// Checks whether changing the case of a file name in `dir` still finds
/// the file. Creates a temporary file there.
///
/// # Panics
///
/// Panics if the probe file can't be created.
pub fn ignores_case(dir: &Path) -> bool {
    let probe = tempfile::Builder::new()
        .prefix("case-probe-x")
        .tempfile_in(dir)
        .expect("create a probe file");
    let name = probe
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .expect("the probe's name is text")
        .to_ascii_uppercase();
    dir.join(name).exists()
}

/// Checks whether `path` and `file` have the same canonical path.
/// A symlink to `file` counts as the same file, but a hard link with
/// another name counts as [`Resolved::SomethingElse`].
///
/// Returns [`Resolved::Nothing`] if either path can't be canonicalised
/// or the file system can't read the metadata for `path`.
pub fn resolve(path: &Path, file: &Path) -> Resolved {
    let (Ok(found), Ok(file)) = (path.canonicalize(), file.canonicalize()) else {
        return Resolved::Nothing;
    };
    // A trailing separator on a file is `ENOTDIR` to `open` and yet resolves
    // on some platforms' `realpath`; ask the question a reader asks.
    if std::fs::metadata(path).is_err() {
        return Resolved::Nothing;
    }
    if found == file {
        Resolved::TheFile
    } else {
        Resolved::SomethingElse(found)
    }
}

/// The actual result of resolving a path in the fixture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// The canonical path of the test file.
    TheFile,
    /// Another path that exists.
    SomethingElse(PathBuf),
    /// The lookup failed.
    Nothing,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hostile::fs::State;
    use crate::hostile::name;

    #[test]
    fn the_alphabet_covers_every_spelling_dimension() {
        assert_eq!(alphabet().kind(), Kind::PathSpelling);
    }

    /// Check each template's expected result against the real file system.
    #[test]
    fn path_templates_resolve_as_expected() {
        let fs = HostileFs::new();
        let plain = name::Name {
            parts: name::PLAIN,
            twin: None,
        }
        .render("Lib", ".fs");
        let file = fs.place("sub", &plain, State::Regular, b"x").unwrap().path;
        prepare(&fs, "sub");
        let folds = ignores_case(fs.tree());
        for entry in alphabet().entries() {
            let spelling = entry.value;
            let absolute = PathBuf::from(spelling.absolute(fs.tree(), "sub", "Lib.fs"));
            let got = resolve(&absolute, &file);
            let expected_file = match spelling.means {
                Means::TheFile => true,
                Means::TheFileIfCaseIsIgnored => folds,
                Means::Nothing | Means::SomethingElse | Means::Outside => false,
            };
            match spelling.means {
                _ if expected_file => assert_eq!(got, Resolved::TheFile, "{}", entry.why),
                Means::Outside => assert_ne!(got, Resolved::TheFile, "{}", entry.why),
                Means::SomethingElse => {
                    assert!(matches!(got, Resolved::SomethingElse(_)), "{}", entry.why)
                }
                _ => assert_eq!(got, Resolved::Nothing, "{}", entry.why),
            }
            if !spelling.rooted {
                assert!(
                    absolute.starts_with(fs.tree())
                        || entry.dimension == Dimension::ParentEscape
                        || entry.dimension == Dimension::DotDotThroughLink,
                    "{absolute:?}"
                );
                assert!(
                    Path::new(&spelling.relative("sub", "Lib.fs")).is_relative(),
                    "{}",
                    entry.why
                );
            }
        }
    }

    #[test]
    fn a_case_variant_differs_whatever_case_the_name_was_in() {
        for entry in alphabet().of(Dimension::CaseVariant) {
            for (dir, name) in [("sub", "Lib.fs"), ("SDK", "LIB.FS"), ("Sdk", "a1")] {
                assert_ne!(
                    entry.value.relative(dir, name),
                    PLAIN.relative(dir, name),
                    "{}",
                    entry.why
                );
            }
        }
    }

    #[test]
    fn the_plain_spelling_is_the_file() {
        assert_eq!(PLAIN.relative("sub", "Lib.fs"), "sub/Lib.fs");
        assert_eq!(
            PLAIN.absolute(Path::new("/b"), "sub", "Lib.fs"),
            "/b/sub/Lib.fs"
        );
    }
}
