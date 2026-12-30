//! Choose the assemblies a project can compile against from one package.
//!
//! Use [`select_installed_compile_assets`] for a package on disk. If you
//! already have the package's file list and manifest, call
//! [`select_compile_assets`] instead. Both functions take a single target
//! framework. They don't try fallback frameworks or select runtime assets.
//!
//! NuGet first looks for the nearest compatible group under `ref/`. Only if
//! it finds no compatible group there does it look under `lib/`. A package's
//! `<references>` list can further restrict which files from `lib/` are used.
//!
//! For example, a project targeting .NET 8 can use the reference assembly
//! below. If the package author puts only a readme in `ref/net8.0/`, NuGet
//! still selects that directory. The project then gets no assemblies from
//! this package, even though `lib/net8.0/` contains a DLL.
//!
//! ```
//! use borzoi_nuget::{NuGetFramework, parse_nuspec, select_compile_assets};
//!
//! let project = NuGetFramework::parse("net8.0").unwrap();
//! let manifest = parse_nuspec("<package><metadata/></package>").unwrap();
//! let mut files = [
//!     "ref/net8.0/Api.dll".to_owned(),
//!     "lib/net8.0/Implementation.dll".to_owned(),
//! ];
//! let assets = select_compile_assets(&files, &manifest, &project).unwrap();
//! assert_eq!(assets.items, ["ref/net8.0/Api.dll"]);
//!
//! files[0] = "ref/net8.0/readme.txt".to_owned();
//! let assets = select_compile_assets(&files, &manifest, &project).unwrap();
//! assert!(assets.items.is_empty());
//! ```
//!
//! An empty selection is a definite answer. An [`AssetSelectionDecline`]
//! means we couldn't tell which files NuGet would choose.

use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::framework::FrameworkParseError;
use crate::{InstalledPackage, NuGetFramework, PackageNuspec};

/// NuGet's empty-folder placeholder: a deliberately-empty asset group.
const EMPTY_FOLDER: &str = "_._";

/// The file extensions `ManagedCodeConventions`' `assembly` property accepts.
const ASSEMBLY_EXTENSIONS: &[&str] = &[".dll", ".winmd", ".exe"];

/// One package's compile assets for a single target framework.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileAssets {
    /// The entries in the package's `compile` section of `project.assets.json`,
    /// sorted by path. Paths are relative to the package and use `/`.
    ///
    /// An entry such as `ref/net8.0/_._` marks an intentionally empty group.
    /// Use [`Self::assemblies`] to skip these placeholders.
    pub items: Vec<String>,
}

impl CompileAssets {
    /// Iterate over package-relative assembly paths, skipping `_._` placeholders.
    pub fn assemblies(&self) -> impl Iterator<Item = &str> {
        self.items
            .iter()
            .map(String::as_str)
            .filter(|path| !is_placeholder(path))
    }

    /// Join each assembly path to `package_dir`. Pass the directory for
    /// the specific version, for example `~/.nuget/packages/acme/1.0.0`
    /// with the home directory already expanded.
    pub fn assembly_paths(&self, package_dir: &Path) -> Vec<PathBuf> {
        self.assemblies()
            .map(|item| {
                let mut path = package_dir.to_path_buf();
                path.extend(item.split('/'));
                path
            })
            .collect()
    }
}

/// Why we couldn't choose compile assets for this project.
#[derive(Debug)]
pub enum AssetSelectionDecline {
    /// We don't support this [project framework](NuGetFramework::is_resolver_project_framework).
    UnsupportedProjectFramework { framework: Box<NuGetFramework> },
    /// NuGet's choice can depend on file order. For example, `lib/net/a.dll`
    /// and `lib/b.dll` can belong to two equally good groups.
    AmbiguousAssetGroup {
        left: Box<NuGetFramework>,
        right: Box<NuGetFramework>,
    },
    /// NuGet uses special rules for paths beginning with `lib/contract`.
    /// We don't support those rules.
    LibContract { path: String },
    /// We couldn't tell whether NuGet would match a non-ASCII file name
    /// against a `<reference>` in the manifest.
    UndecidableReferenceName { reference: String, asset: String },
    /// A file name in the package can't be read as UTF-8.
    NonUtf8PackageFile { path: PathBuf },
    /// A supplied path contains a NUL character, which file names can't contain.
    NulInPackageFile { path: String },
    /// Following a directory symlink would revisit an ancestor.
    SymlinkCycle { path: PathBuf },
    /// We couldn't read the package directory or one of its entries.
    Io { path: PathBuf, source: io::Error },
}

impl fmt::Display for AssetSelectionDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AssetSelectionDecline::UnsupportedProjectFramework { framework } => write!(
                f,
                "cannot select compile assets for target framework {:?}",
                framework.short_folder_name()
            ),
            AssetSelectionDecline::AmbiguousAssetGroup { left, right } => write!(
                f,
                "NuGet can choose between asset groups {:?} and {:?} based on file order",
                left.short_folder_name(),
                right.short_folder_name()
            ),
            AssetSelectionDecline::LibContract { path } => {
                write!(f, "unsupported legacy contract path in package: {path}")
            }
            AssetSelectionDecline::UndecidableReferenceName { reference, asset } => write!(
                f,
                "cannot tell whether NuGet would match reference {reference:?} to {asset:?} \
                 when ignoring case in a non-ASCII name"
            ),
            AssetSelectionDecline::NonUtf8PackageFile { path } => {
                write!(f, "package file name is not UTF-8: {}", path.display())
            }
            AssetSelectionDecline::NulInPackageFile { path } => {
                write!(f, "package file path contains a NUL: {path:?}")
            }
            AssetSelectionDecline::SymlinkCycle { path } => {
                write!(
                    f,
                    "directory symlink {} points back to an ancestor",
                    path.display()
                )
            }
            AssetSelectionDecline::Io { path, source } => {
                write!(f, "failed to read {}: {source}", path.display())
            }
        }
    }
}

impl Error for AssetSelectionDecline {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            AssetSelectionDecline::Io { source, .. } => Some(source),
            AssetSelectionDecline::UnsupportedProjectFramework { .. }
            | AssetSelectionDecline::AmbiguousAssetGroup { .. }
            | AssetSelectionDecline::LibContract { .. }
            | AssetSelectionDecline::UndecidableReferenceName { .. }
            | AssetSelectionDecline::NonUtf8PackageFile { .. }
            | AssetSelectionDecline::NulInPackageFile { .. }
            | AssetSelectionDecline::SymlinkCycle { .. } => None,
        }
    }
}

/// Read the files under `package`'s directory and choose the compile assets
/// for `project`. Use [`crate::read_installed_package`] to load the manifest first.
pub fn select_installed_compile_assets(
    package: &InstalledPackage,
    project: &NuGetFramework,
) -> Result<CompileAssets, AssetSelectionDecline> {
    let files = list_package_files(&package.paths.package_dir)?;
    select_compile_assets(&files, &package.nuspec, project)
}

/// List all files under `package_dir`, sorted by package-relative path.
/// Paths use `/`. The list includes files at the root, such as the `.nuspec`.
///
/// This follows directory symlinks. If a link leads back to an ancestor,
/// the call fails with [`AssetSelectionDecline::SymlinkCycle`].
pub fn list_package_files(package_dir: &Path) -> Result<Vec<String>, AssetSelectionDecline> {
    let canonical = |path: &Path| {
        std::fs::canonicalize(path).map_err(|source| AssetSelectionDecline::Io {
            path: path.to_path_buf(),
            source,
        })
    };
    let mut files = Vec::new();
    // Track the ancestors of each directory separately. A link to an
    // ancestor creates a cycle. Two links to a third directory are fine.
    let mut stack = vec![(
        package_dir.to_path_buf(),
        String::new(),
        vec![canonical(package_dir)?],
    )];

    while let Some((dir, prefix, ancestors)) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|source| AssetSelectionDecline::Io {
            path: dir.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| AssetSelectionDecline::Io {
                path: dir.clone(),
                source,
            })?;
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|source| AssetSelectionDecline::Io {
                    path: path.clone(),
                    source,
                })?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err(AssetSelectionDecline::NonUtf8PackageFile { path });
            };
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };

            let is_dir = if file_type.is_symlink() {
                std::fs::metadata(&path)
                    .map_err(|source| AssetSelectionDecline::Io {
                        path: path.clone(),
                        source,
                    })?
                    .is_dir()
            } else {
                file_type.is_dir()
            };
            if is_dir {
                let target = canonical(&path)?;
                if ancestors.contains(&target) {
                    return Err(AssetSelectionDecline::SymlinkCycle { path });
                }
                let mut inside = ancestors.clone();
                inside.push(target);
                stack.push((path, relative, inside));
            } else {
                files.push(relative);
            }
        }
    }

    files.sort();
    Ok(files)
}

/// Choose compile assets from a list of package-relative paths without
/// reading the file system. Use `/` as the separator and supply the complete
/// list, including files other than assemblies. Even a readme can change
/// which directory NuGet chooses. See the [module example](crate::assets).
pub fn select_compile_assets(
    files: &[String],
    nuspec: &PackageNuspec,
    project: &NuGetFramework,
) -> Result<CompileAssets, AssetSelectionDecline> {
    if !project.is_resolver_project_framework() {
        return Err(AssetSelectionDecline::UnsupportedProjectFramework {
            framework: Box::new(project.clone()),
        });
    }

    // `ContentItemCollection.Load` discards root-level files, and diverts
    // `lib/contract` packages down a compat path we decline on.
    let mut assets = Vec::new();
    for file in files {
        if file.contains('\0') {
            return Err(AssetSelectionDecline::NulInPackageFile { path: file.clone() });
        }
        if !is_allowed_library_file(file) {
            continue;
        }
        // NuGet's own trigger is this bare ordinal prefix — `lib/contracts/`
        // and `lib/contract/` alike set `HasContract` and get the synthetic
        // `ref/any…` assets — so the decline tracks it exactly.
        if file.starts_with("lib/contract") {
            return Err(AssetSelectionDecline::LibContract { path: file.clone() });
        }
        if is_valid_asset(file) {
            assets.push(file.as_str());
        }
    }

    // ManagedCodeConventions tries the ref patterns before the lib patterns.
    // Commit to the group before filtering its contents, even if that leaves
    // us with no assembly files.
    let mut items = match find_best_group(&assets, &COMPILE_REF_ASSEMBLIES, project)? {
        Some(group) => group_items(&assets, &group, &COMPILE_REF_ASSEMBLIES),
        None => match find_best_group(&assets, &COMPILE_LIB_ASSEMBLIES, project)? {
            Some(group) => group_items(&assets, &group, &COMPILE_LIB_ASSEMBLIES),
            None => Vec::new(),
        },
    };

    apply_reference_filter(&mut items, nuspec, project)?;

    items.sort_unstable();
    Ok(CompileAssets {
        items: items.into_iter().map(str::to_owned).collect(),
    })
}

/// Apply the manifest's `<references>` list to assemblies under `lib/`.
fn apply_reference_filter(
    items: &mut Vec<&str>,
    nuspec: &PackageNuspec,
    project: &NuGetFramework,
) -> Result<(), AssetSelectionDecline> {
    if nuspec.reference_groups.is_empty() {
        return Ok(());
    }
    let candidates = nuspec
        .reference_groups
        .iter()
        .map(|group| group.target_framework.clone())
        .collect::<Vec<_>>();
    let Some(index) = NuGetFramework::get_nearest_reducer(project, &candidates) else {
        return Ok(());
    };
    let allowed = &nuspec.reference_groups[index].files;

    let mut kept = Vec::with_capacity(items.len());
    for item in items.iter() {
        // LockFileUtils.ApplyReferenceFilter compares this prefix exactly.
        // It leaves both `ref/` and the uppercase spelling `LIB/` alone.
        if !item.starts_with("lib/") {
            kept.push(*item);
            continue;
        }
        let name = file_name(item);

        let mut undecidable: Option<&String> = None;
        let mut referenced = false;
        for file in allowed {
            match reference_matches(file, name) {
                Some(true) => {
                    referenced = true;
                    break;
                }
                Some(false) => {}
                None => undecidable = undecidable.or(Some(file)),
            }
        }

        if referenced {
            kept.push(*item);
        } else if let Some(reference) = undecidable {
            // No definite match. If a name could still match, dropping the
            // file might remove an assembly NuGet would keep.
            return Err(AssetSelectionDecline::UndecidableReferenceName {
                reference: reference.clone(),
                asset: (*item).to_owned(),
            });
        }
    }

    *items = kept;
    Ok(())
}

/// Would NuGet match this `<reference file="…">` against `asset_file_name`?
/// Returns `None` when the answer depends on .NET's handling of non-ASCII case.
fn reference_matches(reference: &str, asset_file_name: &str) -> Option<bool> {
    // NuGet uses OrdinalIgnoreCase. ASCII comparison alone would miss Ä
    // and ä. Lowercasing would miss σ and ς, which both uppercase to Σ.
    if reference == asset_file_name {
        return Some(true);
    }
    if reference.is_ascii() && asset_file_name.is_ascii() {
        return Some(reference.eq_ignore_ascii_case(asset_file_name));
    }
    // Equal names under .NET's simple uppercase mapping also compare equal
    // under Rust's full uppercase mapping. The converse can fail because
    // Rust can expand one character into several, e.g. ß into SS. We can
    // therefore rule out a match here, but can't confirm one.
    if reference.to_uppercase() != asset_file_name.to_uppercase() {
        return Some(false);
    }
    None
}

fn file_name(path: &str) -> &str {
    match path.rfind('/') {
        Some(at) => &path[at + 1..],
        None => path,
    }
}

fn is_placeholder(path: &str) -> bool {
    file_name(path) == EMPTY_FOLDER
}

/// Can the path identify an asset below the package root?
fn is_valid_asset(path: &str) -> bool {
    path.bytes().skip(1).any(|byte| byte == b'/')
}

/// Exclude directories and the package's own bookkeeping files.
fn is_allowed_library_file(path: &str) -> bool {
    // Match LocalPackageFileCache.IsAllowedLibraryFile before building any
    // groups. Otherwise a .psmdcp file in ref/net8.0/ could hide all of lib/.
    !matches!(path, "_rels/.rels" | "[Content_Types].xml")
        && !path.ends_with('/')
        && !path.ends_with(".psmdcp")
}

// ============================================================================
// The content model
// ============================================================================

/// A variable part of a NuGet path pattern.
#[derive(Debug, Clone, Copy)]
enum Token {
    /// A target framework folder, such as `net8.0`. Even an unknown name
    /// can identify a folder.
    Tfm,
    /// A `.dll`, `.exe` or `.winmd` file, or the `_._` placeholder.
    Assembly,
    /// Any non-empty text, including slashes.
    Any,
}

#[derive(Debug, Clone, Copy)]
enum Segment {
    /// Matched case-insensitively, as NuGet's `LiteralSegment` does.
    Literal(&'static str),
    /// A token, terminated by `delimiter` (`\0` = "to the end of the path").
    Token { token: Token, delimiter: u8 },
}

/// Two paths belong to the same group when these properties match.
#[derive(Debug, Clone)]
struct Properties {
    tfm: NuGetFramework,
    /// Distinguishes `lib/a.dll` from `lib/net/b.dll` even though both
    /// target .NET Framework 0.0.
    tfm_raw: Option<&'static str>,
}

impl PartialEq for Properties {
    fn eq(&self, other: &Self) -> bool {
        self.tfm == other.tfm && self.tfm_raw == other.tfm_raw
    }
}

/// `ManagedCodeConventions.NetTFMTable`: the defaults a pre-TFM `lib/foo.dll`
/// pattern applies — `.NETFramework,Version=v0.0`, plus the `tfm_raw` marker.
fn net_tfm_defaults() -> Properties {
    Properties {
        tfm: NuGetFramework::parse_folder("net").expect("`net` is .NETFramework v0.0"),
        tfm_raw: Some("net0"),
    }
}

#[derive(Debug, Clone, Copy)]
struct Pattern {
    segments: &'static [Segment],
    /// Whether the pattern applies `NetTFMTable`'s defaults on a match.
    net_tfm_defaults: bool,
}

/// Group patterns choose a directory. Path patterns decide which files
/// to include from it. A readme can establish a group without contributing
/// a compile asset.
struct PatternSet {
    group_patterns: &'static [Pattern],
    path_patterns: &'static [Pattern],
}

const REF_TFM_GROUP: &[Segment] = &[
    Segment::Literal("ref/"),
    Segment::Token {
        token: Token::Tfm,
        delimiter: b'/',
    },
    Segment::Literal("/"),
    Segment::Token {
        token: Token::Any,
        delimiter: 0,
    },
];
const REF_TFM_PATH: &[Segment] = &[
    Segment::Literal("ref/"),
    Segment::Token {
        token: Token::Tfm,
        delimiter: b'/',
    },
    Segment::Literal("/"),
    Segment::Token {
        token: Token::Assembly,
        delimiter: 0,
    },
];
const LIB_TFM_GROUP: &[Segment] = &[
    Segment::Literal("lib/"),
    Segment::Token {
        token: Token::Tfm,
        delimiter: b'/',
    },
    Segment::Literal("/"),
    Segment::Token {
        token: Token::Any,
        delimiter: 0,
    },
];
const LIB_TFM_PATH: &[Segment] = &[
    Segment::Literal("lib/"),
    Segment::Token {
        token: Token::Tfm,
        delimiter: b'/',
    },
    Segment::Literal("/"),
    Segment::Token {
        token: Token::Assembly,
        delimiter: 0,
    },
];
const LIB_FLAT_GROUP: &[Segment] = &[
    Segment::Literal("lib/"),
    Segment::Token {
        token: Token::Assembly,
        delimiter: 0,
    },
];
const LIB_FLAT_PATH: &[Segment] = &[
    Segment::Literal("lib/"),
    Segment::Token {
        token: Token::Assembly,
        delimiter: 0,
    },
];

/// `ManagedCodePatterns.CompileRefAssemblies`.
const COMPILE_REF_ASSEMBLIES: PatternSet = PatternSet {
    group_patterns: &[Pattern {
        segments: REF_TFM_GROUP,
        net_tfm_defaults: false,
    }],
    path_patterns: &[Pattern {
        segments: REF_TFM_PATH,
        net_tfm_defaults: false,
    }],
};

/// `ManagedCodePatterns.CompileLibAssemblies`.
const COMPILE_LIB_ASSEMBLIES: PatternSet = PatternSet {
    group_patterns: &[
        Pattern {
            segments: LIB_TFM_GROUP,
            net_tfm_defaults: false,
        },
        Pattern {
            segments: LIB_FLAT_GROUP,
            net_tfm_defaults: true,
        },
    ],
    path_patterns: &[
        Pattern {
            segments: LIB_TFM_PATH,
            net_tfm_defaults: false,
        },
        Pattern {
            segments: LIB_FLAT_PATH,
            net_tfm_defaults: true,
        },
    ],
};

/// Match a package path against a pattern and extract the group's properties.
fn match_pattern(path: &str, pattern: &Pattern) -> Option<Properties> {
    let bytes = path.as_bytes();
    let mut tfm: Option<NuGetFramework> = None;
    let mut start = 0usize;

    for segment in pattern.segments {
        match segment {
            Segment::Literal(literal) => {
                let end = start + literal.len();
                if end > bytes.len() || !bytes[start..end].eq_ignore_ascii_case(literal.as_bytes())
                {
                    return None;
                }
                start = end;
            }
            Segment::Token { token, delimiter } => {
                let mut scan = start;
                let mut matched = None;
                while scan != bytes.len() {
                    let delimiter_index = if *delimiter == 0 {
                        bytes.len()
                    } else {
                        match bytes[scan + 1..]
                            .iter()
                            .position(|byte| byte == delimiter)
                            .map(|at| scan + 1 + at)
                        {
                            Some(at) => at,
                            // No delimiter left: the token cannot be terminated.
                            None => break,
                        }
                    };
                    let candidate = &path[start..delimiter_index];
                    if let Some(value) = parse_token(*token, candidate) {
                        if let TokenValue::Framework(framework) = value {
                            tfm = Some(framework);
                        }
                        matched = Some(delimiter_index);
                        break;
                    }
                    scan = delimiter_index;
                }
                start = matched?;
            }
        }
    }

    if start != bytes.len() {
        return None;
    }

    if pattern.net_tfm_defaults {
        let defaults = net_tfm_defaults();
        return Some(Properties {
            tfm: tfm.unwrap_or(defaults.tfm),
            tfm_raw: defaults.tfm_raw,
        });
    }
    Some(Properties {
        tfm: tfm?,
        tfm_raw: None,
    })
}

enum TokenValue {
    Framework(NuGetFramework),
    Matched,
}

/// Parse a single variable part of the path.
fn parse_token(token: Token, text: &str) -> Option<TokenValue> {
    if text.is_empty() {
        return None;
    }
    match token {
        Token::Tfm => Some(TokenValue::Framework(folder_framework(text))),
        Token::Assembly => is_assembly(text).then_some(TokenValue::Matched),
        Token::Any => Some(TokenValue::Matched),
    }
}

/// The `assembly` property: a recognised extension, or the `_._` placeholder.
/// The extension test only applies to a single path segment (`FileExtensions`
/// with `FileExtensionAllowSubFolders` unset), and `_._` is matched ordinally.
fn is_assembly(text: &str) -> bool {
    if text == EMPTY_FOLDER {
        return true;
    }
    if text.contains('/') || text.contains('\\') {
        return false;
    }
    ASSEMBLY_EXTENSIONS.iter().any(|extension| {
        text.len() >= extension.len()
            && text.as_bytes()[text.len() - extension.len()..]
                .eq_ignore_ascii_case(extension.as_bytes())
    })
}

/// Read a framework folder name. Treat unrecognised names as frameworks
/// that no project accepts.
fn folder_framework(name: &str) -> NuGetFramework {
    // The restore path checks malformed folders before selecting any
    // assets. Standalone selection treats them like unknown names.
    match content_model_framework(name) {
        Ok(Some(framework)) => framework,
        Ok(None) | Err(_) => NuGetFramework::unknown_identifier(name),
    }
}

/// Parse a framework folder as NuGet does when it chooses assets.
/// `Ok(None)` means NuGet would use the folder name as an unknown framework.
/// `Err` means NuGet would throw an exception.
pub(crate) fn content_model_framework(
    name: &str,
) -> Result<Option<NuGetFramework>, FrameworkParseError> {
    // `DotnetAnyTable` rewrites the folder `any` to
    // `FrameworkConstants.CommonFrameworks.DotNet` — `.NETPlatform` at the
    // *empty* version. Note that this is not what the string `dotnet` would
    // *parse* to (that is .NETPlatform 5.0): the table holds the constant. The
    // difference is invisible in a package with only one of them, since both
    // are compatible with exactly the same projects, and decisive in one with
    // both — `lib/any/` and `lib/dotnet5.0/` are then two groups, and the
    // nearer wins.
    //
    // The table is keyed *ordinally*, so only the lowercase spelling is
    // rewritten: `Any` misses it entirely and parses to NuGet's Any framework,
    // which is compatible with every project.
    if name == "any" {
        return Ok(Some(NuGetFramework::dot_net_platform_empty_version()));
    }
    let framework = NuGetFramework::parse_folder(name)?;
    if !framework.is_unsupported() {
        return Ok(Some(framework));
    }
    // NuGet falls back to `ParseFrameworkName` — the long `FrameworkName`
    // form, with no comma check — before giving up. So this arm is reached by
    // every folder the short form reads as unsupported, and takes
    // `.NETFramework,Version=v4.8`, ` .NETFramework` and `NETFramework`
    // alike; `Parse`, which only takes the long form on a comma, would read
    // the last two in the short form again.
    let framework = NuGetFramework::parse_framework_name(name)?;
    if !framework.is_unsupported() {
        return Ok(Some(framework));
    }
    Ok(None)
}

/// An asset group: the framework it targets, and the assets that fell into it.
struct Group {
    properties: Properties,
    assets: Vec<usize>,
}

/// `ContentItemCollection.PopulateItemGroups`, in NuGet's insertion order
/// (asset-major, then group pattern).
fn populate_groups(assets: &[&str], patterns: &PatternSet) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for (index, asset) in assets.iter().enumerate() {
        for pattern in patterns.group_patterns {
            let Some(properties) = match_pattern(asset, pattern) else {
                continue;
            };
            match groups
                .iter_mut()
                .find(|group| group.properties == properties)
            {
                Some(group) => group.assets.push(index),
                None => groups.push(Group {
                    properties,
                    assets: vec![index],
                }),
            }
        }
    }
    groups
}

/// Choose a compatible group only if the result is independent of the order
/// in which NuGet reads the files.
fn find_best_group(
    assets: &[&str],
    patterns: &PatternSet,
    project: &NuGetFramework,
) -> Result<Option<Group>, AssetSelectionDecline> {
    // ContentItemCollection.FindBestItemGroup also accepts a runtime
    // identifier. No compile pattern captures one.
    let groups = populate_groups(assets, patterns);
    let valid = groups
        .into_iter()
        .filter(|group| can_use_assets_for(project, &group.properties.tfm))
        .collect::<Vec<_>>();

    let Some(best) = valid.iter().fold(None::<&Group>, |best, group| match best {
        None => Some(group),
        Some(best) => {
            if compare_frameworks(project, &best.properties.tfm, &group.properties.tfm) > 0 {
                Some(group)
            } else {
                Some(best)
            }
        }
    }) else {
        return Ok(None);
    };

    // NuGet keeps the first group in a tie. The comparison needn't be
    // transitive, so check the winner against every other compatible group.
    for group in &valid {
        if std::ptr::eq(group, best) {
            continue;
        }
        if compare_frameworks(project, &best.properties.tfm, &group.properties.tfm) >= 0 {
            return Err(AssetSelectionDecline::AmbiguousAssetGroup {
                left: Box::new(best.properties.tfm.clone()),
                right: Box::new(group.properties.tfm.clone()),
            });
        }
    }

    let best = Group {
        properties: best.properties.clone(),
        assets: best.assets.clone(),
    };
    Ok(Some(best))
}

/// Keep assemblies and `_._` placeholders from the selected group.
fn group_items<'a>(assets: &[&'a str], group: &Group, patterns: &PatternSet) -> Vec<&'a str> {
    group
        .assets
        .iter()
        .filter(|&&index| {
            patterns
                .path_patterns
                .iter()
                .any(|pattern| match_pattern(assets[index], pattern).is_some())
        })
        .map(|&index| assets[index])
        .collect()
}

/// Can a project targeting `criteria` use assets targeting `available`?
fn can_use_assets_for(criteria: &NuGetFramework, available: &NuGetFramework) -> bool {
    // A convention with no framework in the path uses Any, which is compatible
    // with every project — checked before the criteria's own Any-ness, so an
    // Any *criteria* still accepts an Any candidate.
    if available.is_any() {
        return true;
    }
    if criteria.is_any() {
        return false;
    }
    NuGetFramework::is_compatible(criteria, available)
}

/// Compare two groups for `project`. A negative result favours `left`, a
/// positive one favours `right`, and zero means they tie.
fn compare_frameworks(
    project: &NuGetFramework,
    left: &NuGetFramework,
    right: &NuGetFramework,
) -> i32 {
    // ContentPropertyDefinition.Compare first checks if one candidate can
    // use the other's assets. FrameworkReducer.GetNearest breaks ties.
    let left_covers_right = can_use_assets_for(left, right);
    let right_covers_left = can_use_assets_for(right, left);
    if left_covers_right && !right_covers_left {
        return -1;
    }
    if right_covers_left && !left_covers_right {
        return 1;
    }
    if left == right {
        return 0;
    }
    match NuGetFramework::get_nearest_reducer(project, &[left.clone(), right.clone()]) {
        Some(0) => -1,
        Some(1) => 1,
        _ => 0,
    }
}
