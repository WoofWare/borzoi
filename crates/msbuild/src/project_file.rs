//! Pair a project's XML with the path used to resolve relative imports and items.
//!
//! For example, on Unix the project path `/src/link/../App.fsproj` means
//! `/src/App.fsproj` to MSBuild, even if `link` points outside `/src`.
//! Opening the original path directly could read the wrong project.
//!
//! Use [`ProjectFile::read`] to load the file from disk. If you already have
//! the text, use [`ProjectFile::buffer`] with the project's full path.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::observed;

/// The project text and its full path. Use [`Self::read`] for a file on disk
/// and [`Self::buffer`] for text supplied by an editor or a test.
#[derive(Debug, Clone)]
pub struct ProjectFile {
    path: PathBuf,
    text: String,
}

/// Why the evaluator couldn't use the supplied project path or read the file.
#[derive(Debug, Clone)]
pub enum ProjectFileError {
    /// The path needs a filesystem root. On Windows a rooted path such as
    /// `/src/App.fsproj` is accepted even without a drive letter.
    Relative(PathBuf),
    /// A Unix path contains a backslash. MSBuild treats it as a separator,
    /// so the build could load a different project.
    Backslash(PathBuf),
    /// The path contains a NUL, or on Unix it ends in a separator or
    /// reduces to the filesystem root, as `/work/..` does.
    NamesNoFile(PathBuf),
    /// The path cannot be represented as UTF-8. On Unix, .NET replaces
    /// invalid byte sequences with U+FFFD, which may name another file.
    /// We also reject unpaired surrogates on Windows.
    NotUtf8(PathBuf),
    /// [`ProjectFile::buffer`] needs the normalised path `full`. Text read
    /// via the supplied path `spelt` could come from a different file.
    NotFullPath { spelt: PathBuf, full: PathBuf },
    /// [`ProjectFile::read`] could not read the file at the full path.
    Unreadable {
        path: PathBuf,
        failure: observed::Failure,
    },
}

impl fmt::Display for ProjectFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectFileError::Relative(p) => write!(
                f,
                "project path must be rooted (have a filesystem root), got {}",
                p.display()
            ),
            ProjectFileError::Backslash(p) => write!(
                f,
                "project path {} holds a backslash, which MSBuild reads as a separator on \
                 this host, so it would load another file, or none (MSB4025)",
                p.display()
            ),
            ProjectFileError::NotUtf8(p) => write!(
                f,
                "project path {} is not UTF-8: MSBuild decodes it with U+FFFD in place of \
                 each invalid sequence, so it would load the file of that spelling, or none",
                p.display()
            ),
            ProjectFileError::NamesNoFile(p) => write!(
                f,
                "project path {} names no file: its full path is the root, it ends in a \
                 separator, or it holds a NUL",
                p.display()
            ),
            ProjectFileError::NotFullPath { spelt, full } => write!(
                f,
                "project path {} is not spelt as its full path {}, so text read through it \
                 may be another file's",
                spelt.display(),
                full.display()
            ),
            ProjectFileError::Unreadable { path, failure } => {
                write!(f, "cannot read project {}: {failure}", path.display())
            }
        }
    }
}

impl std::error::Error for ProjectFileError {}

impl ProjectFile {
    /// Resolve `path` with [`full_path`] and read the file there. The
    /// `observer` records the read. A single leading byte order mark is
    /// removed. A second one gives [`ProjectFileError::Unreadable`].
    pub fn read(path: &Path, observer: &observed::Observer) -> Result<Self, ProjectFileError> {
        let full = full_path(path)?;
        let text = observed::read_to_string(observer, &full).map_err(|failure| {
            ProjectFileError::Unreadable {
                path: full.clone(),
                failure,
            }
        })?;
        let text = match text.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_string(),
            None => text,
        };
        // MSBuild takes one byte-order mark and refuses a second (MSB4025),
        // which the XML parser would otherwise take as the first.
        if text.starts_with('\u{feff}') {
            return Err(ProjectFileError::Unreadable {
                path: full,
                failure: observed::Failure::of(&std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "a second byte-order mark, which MSBuild refuses (MSB4025)",
                )),
            });
        }
        Ok(Self { path: full, text })
    }

    /// Use `text` as the project body without reading from disk.
    ///
    /// Supply the exact path returned by [`full_path`]. For example, on Unix
    /// use `/src/App.fsproj` even if the editor opened `/src/./App.fsproj`.
    pub fn buffer(path: &Path, text: impl Into<String>) -> Result<Self, ProjectFileError> {
        let full = full_path(path)?;
        if full.as_os_str() != path.as_os_str() {
            return Err(ProjectFileError::NotFullPath {
                spelt: path.to_path_buf(),
                full,
            });
        }
        Ok(Self {
            path: full,
            text: text.into(),
        })
    }

    /// The project's full path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The project's text.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Check that the project path is rooted and can name a file.
/// This function doesn't check whether the file exists.
///
/// On Unix this collapses repeated separators and removes `.` and `..`
/// before following any symlinks. On Windows it keeps the supplied spelling.
pub fn full_path(path: &Path) -> Result<PathBuf, ProjectFileError> {
    if !path.has_root() {
        return Err(ProjectFileError::Relative(path.to_path_buf()));
    }
    let spelt = path.as_os_str().as_encoded_bytes();
    if spelt.contains(&0) {
        return Err(ProjectFileError::NamesNoFile(path.to_path_buf()));
    }
    // .NET decodes a path that is not UTF-8 with replacement characters, so it
    // names another file than the bytes do. The decoding moves no separator
    // and no `..`, so it is checked after whatever names no file either way.
    let not_utf8 = || ProjectFileError::NotUtf8(path.to_path_buf());
    // Checked on the path as spelt: `dotnet msbuild` rewrites each `\` before
    // it resolves a `..`, the in-process API after, so a `..` that takes a
    // backslash-bearing segment away still leaves the file host-dependent.
    // MSBuild reads the backslash as a separator whatever the encoding, so a
    // path holding one is refused as such before the encoding is looked at.
    if cfg!(unix) && spelt.contains(&b'\\') {
        return Err(ProjectFileError::Backslash(path.to_path_buf()));
    }
    if !cfg!(unix) {
        return path
            .to_str()
            .map(|_| path.to_path_buf())
            .ok_or_else(not_utf8);
    }
    // After the backslash, which may make a spelling that collapses to the
    // root name a file to `dotnet msbuild`.
    let full = crate::imports::normalise(path);
    if full.file_name().is_none() || spelt.last() == Some(&b'/') {
        return Err(ProjectFileError::NamesNoFile(path.to_path_buf()));
    }
    path.to_str().map(|_| full).ok_or_else(not_utf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One byte-order mark is no part of the text; MSBuild refuses a second
    /// (MSB4025, pinned in `fsproj_property_table_diff`), so the read does.
    #[test]
    fn a_read_takes_one_byte_order_mark() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = observed::host_fs::canonicalize(tmp.path()).unwrap();
        let one = dir.join("One.fsproj");
        let two = dir.join("Two.fsproj");
        std::fs::write(&one, "\u{feff}<Project />").unwrap();
        std::fs::write(&two, "\u{feff}\u{feff}<Project />").unwrap();
        let observer = observed::Observer::new();
        assert_eq!(
            ProjectFile::read(&one, &observer).unwrap().text(),
            "<Project />"
        );
        let refused = ProjectFile::read(&two, &observer);
        assert!(
            matches!(refused, Err(ProjectFileError::Unreadable { .. })),
            "{refused:?}"
        );
    }

    /// .NET decodes a path that is not UTF-8 with replacement characters, so
    /// it names another file than the bytes do. A NUL is refused first,
    /// whatever else the path holds, and a backslash before the encoding,
    /// since MSBuild reads it as a separator whatever the path's encoding
    /// (and so a trailing separator after one does not name no file). The
    /// decoding moves no separator, so a path that is not UTF-8 and whose
    /// full path is the root, or that ends in a separator, names no file.
    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_is_refused_as_such() {
        use std::os::unix::ffi::OsStrExt;
        let refused = |bytes: &[u8]| {
            ProjectFile::buffer(Path::new(std::ffi::OsStr::from_bytes(bytes)), "<Project />")
        };
        let got = refused(b"/w/\xff.fsproj");
        assert!(matches!(got, Err(ProjectFileError::NotUtf8(_))), "{got:?}");
        for bytes in [&b"/w/a\\\xff.fsproj"[..], b"/w/a\\\xff/"] {
            let got = refused(bytes);
            assert!(
                matches!(got, Err(ProjectFileError::Backslash(_))),
                "{bytes:?}: {got:?}"
            );
        }
        for bytes in [
            &b"/w/\xff\0.fsproj"[..],
            b"/w/a\\\0.fsproj",
            b"/w/\xff/",
            b"/\xff/..",
        ] {
            let got = refused(bytes);
            assert!(
                matches!(got, Err(ProjectFileError::NamesNoFile(_))),
                "{bytes:?}: {got:?}"
            );
        }
    }
}
