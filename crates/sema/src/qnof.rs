//! Compute the file names F# uses when matching signatures to implementations.
//! A wrong pairing can hide a declaration a later file needs, or expose
//! something a signature hides.

use std::path::{Component, Path, PathBuf};

use crate::hash::HashMap;
use crate::resolve::SourceFile;

/// The name F# assigns to a file in this project. Use [`Self::text`] to compare
/// files for signature pairing. A file without a module header also has an
/// implicit module name, which can differ from the pairing name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QualifiedNameOfFile {
    deduped: String,
    raw: String,
}

impl QualifiedNameOfFile {
    /// Name used by [`crate::signature_partners`] to match files.
    pub fn text(&self) -> &str {
        &self.deduped
    }

    /// A placeholder for an impl-only fold, where no signature ever opens a
    /// pairing and the name is never consulted.
    pub(crate) fn placeholder() -> Self {
        QualifiedNameOfFile {
            deduped: String::new(),
            raw: String::new(),
        }
    }

    /// The raw pre-deduplication name — the implicit anonymous-module name
    /// of a headerless file.
    pub(crate) fn undeduplicated_text(&self) -> &str {
        &self.raw
    }

    /// The segments of the implicit module a headerless file's contents
    /// live under (FCS's `ComputeAnonModuleName`: the raw name split at its
    /// dots), when every segment is a non-empty run of ASCII letters, digits
    /// and `_`. That is the ASCII part of the names FCS accepts without its
    /// FS0221 warning (`IsValidAnonModuleName`); any other name, and the
    /// placeholder's empty one, is `None`.
    pub(crate) fn anonymous_module_segments(&self) -> Option<Vec<String>> {
        let segments: Vec<String> = self.raw.split('.').map(str::to_string).collect();
        segments
            .iter()
            .all(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .then_some(segments)
    }
}

/// Compute file names for the whole project in compilation order. Pass the
/// actual absolute path of each file in `paths` at the corresponding index.
///
/// A file with a single named module takes the module's dotted name. Other
/// files use their filename without the extension, with the first character
/// capitalised. Files with the same name in different directories get distinct
/// pairing names. For example, `a/Pair.fsi` and `a/Pair.fs` can share `Pair`
/// while `b/Pair.fs` gets `Pair___2`.
///
/// # Panics
///
/// Panics if `files` and `paths` have different lengths.
pub fn qualified_names(files: &[SourceFile], paths: &[PathBuf]) -> Vec<QualifiedNameOfFile> {
    assert_eq!(
        files.len(),
        paths.len(),
        "qualified_names: files and paths must be parallel"
    );
    // FCS's `ModuleNamesDict`: raw name → the directories seen so far, each
    // with its deduped name, in first-seen order (`paths.Count` drives the
    // `___<count>` suffix).
    let mut dict: HashMap<String, Vec<(String, String)>> = HashMap::default();
    files
        .iter()
        .zip(paths)
        .map(|(file, path)| {
            let raw = module_or_file_name(file, path);
            let dir = directory_key(path);
            let seen = dict.entry(raw.clone()).or_default();
            if let Some((_, deduped)) = seen.iter().find(|(d, _)| *d == dir) {
                return QualifiedNameOfFile {
                    deduped: deduped.clone(),
                    raw,
                };
            }
            let count = seen.len() + 1;
            let deduped = if count == 1 {
                raw.clone()
            } else {
                format!("{raw}___{count}")
            };
            seen.push((dir, deduped.clone()));
            QualifiedNameOfFile { deduped, raw }
        })
        .collect()
}

/// Use the dotted name of an explicit module, falling back to the file name for
/// an anonymous module or namespace. Compilation inputs here are `.fs` or
/// `.fsi` files, so F#'s `$fsx` script suffix doesn't apply.
fn module_or_file_name(file: &SourceFile, path: &Path) -> String {
    match file.module_header_path() {
        Some(segments) => segments.join("."),
        None => canonicalize_filename(path),
    }
}

/// FCS `CanonicalizeFilename`: the path's last component, extension chopped
/// (with .NET `Path` semantics — everything from the *last* dot; a lone
/// trailing dot also counts as an extension; no dot leaves the name whole),
/// first character upper-cased.
fn canonicalize_filename(path: &Path) -> String {
    let basic = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    capitalize_first_invariant(&strip_last_extension(&basic))
}

/// Remove the last extension as F#'s `FileSystemUtils.chopExtension` does. For
/// example, `a.b.fs` becomes `a.b`, `foo.` becomes `foo` and `.gitignore`
/// becomes the empty string. Rust's `Path::file_stem` would keep `.gitignore`.
fn strip_last_extension(basic: &str) -> String {
    if basic == "." {
        return String::new();
    }
    let trailing_dot = basic.ends_with('.') && basic != "..";
    let inner_dot = basic
        .rfind('.')
        .is_some_and(|i| i + '.'.len_utf8() < basic.len());
    if !(trailing_dot || inner_dot) {
        return basic.to_string();
    }
    let cut = basic.rfind('.').expect("an extension implies a dot");
    basic[..cut].to_string()
}

/// FCS `String.capitalize`: upper-case the first character with the
/// invariant **simple** (1:1) mapping — .NET's `ToUpperInvariant` maps
/// char-for-char. Rust's `char::to_uppercase` is the *full* mapping, which
/// agrees with the simple one whenever it yields a single character; where
/// it expands, [`simple_uppercase`] supplies the cases that still have a
/// 1:1 mapping.
fn capitalize_first_invariant(s: &str) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    // FCS slices the first UTF-16 **code unit** (`s[0..0]` in F#): a
    // supplementary-plane initial contributes its lone high surrogate, which
    // `ToUpperInvariant` maps to itself — so such a name is left
    // uncapitalised (codex round 3).
    if first as u32 > 0xFFFF {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    out.push(simple_uppercase(first));
    out.push_str(chars.as_str());
    out
}

/// Unicode `Simple_Uppercase_Mapping` for one character, as .NET's
/// `ToUpperInvariant` applies it. Where the *full* mapping is a single
/// character the two agree; where it expands, `UnicodeData.txt` still lists
/// a simple mapping for exactly the Greek iota-subscript block (the
/// lower-case ypogegrammeni forms map to their prosgegrammeni titlecase
/// forms — `ᾳ` U+1FB3 → `ᾼ` U+1FBC), while every other expanding character
/// (`ß`, the ligatures, `ŉ`, …) has none and stays as it is.
fn simple_uppercase(c: char) -> char {
    match c {
        '\u{1F80}'..='\u{1F87}' | '\u{1F90}'..='\u{1F97}' | '\u{1FA0}'..='\u{1FA7}' => {
            char::from_u32(c as u32 + 8).expect("iota-subscript titlecase forms are valid chars")
        }
        '\u{1FB3}' => '\u{1FBC}',
        '\u{1FC3}' => '\u{1FCC}',
        '\u{1FF3}' => '\u{1FFC}',
        _ => {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        }
    }
}

/// The deduplication key for a file: its directory, lexically normalised when
/// rooted (FCS calls `GetFullPathShim` on a rooted directory — `.`/`..`
/// collapse, no symlink resolution; a relative directory is used as-is).
fn directory_key(path: &Path) -> String {
    let dir = path.parent().unwrap_or_else(|| Path::new(""));
    if !dir.is_absolute() {
        return dir.to_string_lossy().into_owned();
    }
    let mut normalised = PathBuf::new();
    for component in dir.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalised.pop();
            }
            other => normalised.push(other),
        }
    }
    normalised.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalize_matches_dotnet_semantics() {
        assert_eq!(canonicalize_filename(Path::new("/a/foo.fs")), "Foo");
        assert_eq!(canonicalize_filename(Path::new("/a/a.b.fsi")), "A.b");
        assert_eq!(canonicalize_filename(Path::new("/a/foo")), "Foo");
        assert_eq!(canonicalize_filename(Path::new("/a/foo.")), "Foo");
        assert_eq!(canonicalize_filename(Path::new("/a/.gitignore")), "");
        assert_eq!(canonicalize_filename(Path::new("/a/ß.fs")), "ß");
        // The Greek iota-subscript block has a 1:1 simple mapping even
        // though the full mapping expands (.NET: `ᾳ` → `ᾼ`, codex round 2).
        assert_eq!(canonicalize_filename(Path::new("/a/ᾳ.fs")), "ᾼ");
        assert_eq!(canonicalize_filename(Path::new("/a/ᾀx.fs")), "ᾈx");
        // A supplementary-plane initial stays uncapitalised: FCS upper-cases
        // only the first UTF-16 code unit — a lone high surrogate — which
        // maps to itself (codex round 3; Deseret 𐐨 would otherwise become 𐐀).
        assert_eq!(canonicalize_filename(Path::new("/a/𐐨.fs")), "𐐨");
    }

    #[test]
    fn directory_key_normalises_rooted_paths() {
        assert_eq!(directory_key(Path::new("/a/b/../c/f.fs")), "/a/c");
        assert_eq!(directory_key(Path::new("/a/./b/f.fs")), "/a/b");
        assert_eq!(directory_key(Path::new("rel/dir/f.fs")), "rel/dir");
    }

    /// The raw (pre-deduplication) name rides alongside the deduped text —
    /// a file genuinely named `Foo___2.fs` keeps `Foo___2` as its implicit
    /// module, while a second-directory `M.fs`'s deduped `M___2` still
    /// reports the raw `M` (codex round 4: reversing the deduped text
    /// cannot tell these apart).
    #[test]
    fn raw_name_survives_deduplication() {
        use borzoi_cst::parser::parse;
        use borzoi_cst::syntax::{AstNode, ImplFile};

        let anon = |src: &str| {
            crate::resolve::SourceFile::Impl(ImplFile::cast(parse(src).root).expect("impl"))
        };
        let files = vec![
            anon("let a = 1\n"),
            anon("let b = 2\n"),
            anon("let c = 3\n"),
        ];
        let paths = vec![
            PathBuf::from("/d1/Foo___2.fs"),
            PathBuf::from("/d1/M.fs"),
            PathBuf::from("/d2/M.fs"),
        ];
        let names = qualified_names(&files, &paths);
        assert_eq!(names[0].text(), "Foo___2");
        assert_eq!(names[0].undeduplicated_text(), "Foo___2");
        assert_eq!(names[1].text(), "M");
        assert_eq!(names[2].text(), "M___2");
        assert_eq!(names[2].undeduplicated_text(), "M");
    }
}
