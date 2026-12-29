//! Find the global packages folder NuGet would use for a project.
//!
//! Call [`global_packages_folder`] with the project directory and the
//! environment you would give to `dotnet restore`. Use this for projects
//! that leave `RestorePackagesPath` and `RestoreConfigFile` unset.
//!
//! # Which folder wins?
//!
//! 1. A nonempty `NUGET_PACKAGES` takes precedence. It must be an absolute path.
//! 2. Otherwise NuGet looks for `globalPackagesFolder` in the merged `config`
//!    section. A relative path starts in the directory of the file that
//!    specifies it. For example, `packages` in `/work/NuGet.Config` means
//!    `/work/packages`, even for a project in `/work/app`.
//! 3. If the setting is absent or empty, NuGet uses `.nuget/packages` under
//!    [its home directory](nuget_home).
//!
//! NuGet checks the project directory and its ancestors, the user's
//! `.nuget/NuGet/NuGet.Config`, additional files in `.nuget/NuGet/config`,
//! and machine-wide settings. Files closer to the project usually take
//! precedence. See [`merge_config`] for a case where capitalisation matters.
//!
//! # When the lookup can fail
//!
//! We need a Unix host, an absolute project directory, a known home directory
//! and an existing user config file. Even if `NUGET_PACKAGES` chooses the
//! folder, NuGet still loads the settings files. If we can't tell which files
//! it will load or how to read their `config` sections, we return a
//! [reason](GlobalPackagesFolderDecline) instead of guessing.
//!
//! A successful result tells you which directory NuGet would choose if it
//! loads the settings. Other sections can still cause NuGet to reject a
//! file. We don't check whether a package is installed in the directory.

use crate::dgspec::nuspec::{NuspecDecline, admitted_declaration};

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// The section of `NuGet.Config` that contains `globalPackagesFolder`.
pub const CONFIG_SECTION: &str = "config";

/// The key to look up in [`CONFIG_SECTION`] after merging the files.
pub const GLOBAL_PACKAGES_FOLDER_KEY: &str = "globalPackagesFolder";

/// The environment variable that overrides the configured package folder.
pub const NUGET_PACKAGES: &str = "NUGET_PACKAGES";

/// File names NuGet tries in each directory on a case-sensitive file
/// system, in order of preference.
pub const WALK_FILE_NAMES: [&str; 3] = ["nuget.config", "NuGet.config", "NuGet.Config"];

/// NuGet uses this name for the user config and for project settings
/// on case-insensitive file systems.
const DEFAULT_FILE_NAME: &str = "NuGet.Config";

/// Provide the file system for [`global_packages_folder_with`].
///
/// Use [`HostFs`] for ordinary reads. Implement this trait if you need
/// to track what could invalidate a cached result. For example, creating
/// a settings file in a directory that had none can change the answer,
/// so record failed lookups as well as successful ones.
pub trait SettingsFs {
    /// Describe the target of `path`, following symbolic links.
    fn metadata(&self, path: &Path) -> std::io::Result<Metadata>;
    /// Describe the directory entry itself. A broken symbolic link still
    /// has an entry, even though [`Self::metadata`] can't find its target.
    fn link_metadata(&self, path: &Path) -> std::io::Result<Metadata>;
    /// Return the device and inode after following symbolic links. Two
    /// spellings such as `nuget.config` and `NuGet.Config` may refer to
    /// the same file.
    fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)>;
    /// Read a regular file. Reject other file types before opening them.
    /// Opening a named pipe can block indefinitely.
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
    /// List all directory entries in any order. Report failure to open the
    /// directory separately from errors reading individual entries.
    fn read_dir(&self, path: &Path) -> std::io::Result<Vec<std::io::Result<DirEntry>>>;
}

/// File type reported by [`SettingsFs::metadata`] or [`SettingsFs::link_metadata`].
/// Both flags are false for a pipe or socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub is_file: bool,
    pub is_dir: bool,
}

/// One name returned by [`SettingsFs::read_dir`].
#[derive(Debug)]
pub struct DirEntry {
    pub name: OsString,
    /// Type of the entry itself, or the error encountered looking it up.
    pub kind: std::io::Result<EntryKind>,
}

/// What a directory entry represents, before following symbolic links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

/// Read the host file system using the current process's permissions.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostFs;

impl SettingsFs for HostFs {
    fn metadata(&self, path: &Path) -> std::io::Result<Metadata> {
        let metadata = std::fs::metadata(path)?;
        Ok(Metadata {
            is_file: metadata.is_file(),
            is_dir: metadata.is_dir(),
        })
    }

    fn link_metadata(&self, path: &Path) -> std::io::Result<Metadata> {
        let metadata = std::fs::symlink_metadata(path)?;
        Ok(Metadata {
            is_file: metadata.is_file(),
            is_dir: metadata.is_dir(),
        })
    }

    fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)> {
        let metadata = std::fs::metadata(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Ok((metadata.dev(), metadata.ino()))
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            Err(std::io::Error::other("no file identity on this host"))
        }
    }

    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        crate::regular_file::read(path)
    }

    fn read_dir(&self, path: &Path) -> std::io::Result<Vec<std::io::Result<DirEntry>>> {
        Ok(std::fs::read_dir(path)?
            .map(|entry| {
                let entry = entry?;
                let kind = entry.file_type().map(|file_type| {
                    if file_type.is_symlink() {
                        EntryKind::Symlink
                    } else if file_type.is_dir() {
                        EntryKind::Dir
                    } else if file_type.is_file() {
                        EntryKind::File
                    } else {
                        EntryKind::Other
                    }
                });
                Ok(DirEntry {
                    name: entry.file_name(),
                    kind,
                })
            })
            .collect())
    }
}

/// An instruction in the `config` section of a settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigItem {
    /// `<clear/>` discards earlier settings in this section.
    Clear,
    /// `<add key="…" value="…"/>` supplies a value for a key.
    Add { key: String, value: String },
}

/// The `config` section of one file after NuGet removes duplicate entries
/// and applies `<clear/>`. See [`merge_config`] to combine several files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SettingsFile {
    /// `None` when the file has no `config` section.
    pub config: Option<Vec<ConfigItem>>,
}

/// Why we couldn't read the settings in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsFileDecline {
    /// The file could not be read.
    Unreadable(String),
    /// The bytes are not UTF-8.
    Bytes(String),
    /// An unsupported XML declaration. The string contains the declaration.
    Declaration(String),
    /// The XML parser rejected the document.
    Xml(String),
    /// The file contains a setting or XML construct we can't interpret.
    Vocabulary(String),
}

impl fmt::Display for SettingsFileDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingsFileDecline::Unreadable(error) => write!(f, "unreadable: {error}"),
            SettingsFileDecline::Bytes(error) => write!(f, "not UTF-8: {error}"),
            SettingsFileDecline::Declaration(declaration) => {
                write!(f, "unsupported XML declaration: {declaration}")
            }
            SettingsFileDecline::Xml(error) => write!(f, "not well-formed XML: {error}"),
            SettingsFileDecline::Vocabulary(reason) => write!(f, "{reason}"),
        }
    }
}

/// Read the `config` section of a UTF-8 NuGet settings file.
///
/// The file may start with a byte order mark or an XML 1.0 declaration.
/// Use a `configuration` root without attributes or namespaces. In `config`,
/// use `<clear/>` and `<add>` with printable ASCII `key` and `value` attributes.
/// The key must contain at least one character other than a space.
///
/// A file without a `config` section gives [`SettingsFile::config`] of `None`.
/// Other sections can still make NuGet reject the file. This function
/// doesn't validate their contents.
pub fn parse_settings_file(bytes: &[u8]) -> Result<SettingsFile, SettingsFileDecline> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes)
        .map_err(|error| SettingsFileDecline::Bytes(error.to_string()))?;
    admitted_declaration(text).map_err(|decline| match decline {
        NuspecDecline::Declaration(declaration) => SettingsFileDecline::Declaration(declaration),
        other => SettingsFileDecline::Declaration(format!("{other:?}")),
    })?;
    let vocabulary = |reason: &str| SettingsFileDecline::Vocabulary(reason.to_owned());
    // `System.Xml.Linq` lists a namespace declaration among an element's
    // attributes, where NuGet reads it; `roxmltree` does not.
    if text.contains("xmlns") {
        return Err(vocabulary("a namespace declaration"));
    }
    let document = roxmltree::Document::parse(text)
        .map_err(|error| SettingsFileDecline::Xml(error.to_string()))?;
    let root = document.root_element();
    if root.tag_name().namespace().is_some()
        || !root.tag_name().name().eq_ignore_ascii_case("configuration")
    {
        return Err(vocabulary("the root is not `configuration`"));
    }
    if root.attributes().len() != 0 {
        return Err(vocabulary("an attribute on the root"));
    }
    // NuGet first drops each section whose identity (its name, then its
    // attribute values) matches an earlier one's ignoring case, so a `Config`
    // hides a later `config`; then it keys the rest by name exactly, and
    // throws on a repeated one.
    let mut identities: Vec<String> = Vec::new();
    let mut names = BTreeSet::new();
    let mut config = None;
    for section in element_children(root)? {
        if section.tag_name().namespace().is_some() {
            return Err(vocabulary("a namespaced section"));
        }
        let name = section.tag_name().name();
        let identity: String = std::iter::once(name)
            .chain(section.attributes().map(|attribute| attribute.value()))
            .collect();
        if !identity.is_ascii() {
            return Err(vocabulary(
                "a section name or attribute value contains non-ASCII characters",
            ));
        }
        if identities
            .iter()
            .any(|seen| seen.eq_ignore_ascii_case(&identity))
        {
            continue;
        }
        identities.push(identity);
        if !names.insert(name) {
            return Err(vocabulary("a repeated section"));
        }
        if name == CONFIG_SECTION {
            config = Some(parse_config_section(section)?);
        }
    }
    Ok(SettingsFile { config })
}

/// Collect child elements. Reject text other than XML whitespace.
fn element_children<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
) -> Result<Vec<roxmltree::Node<'a, 'input>>, SettingsFileDecline> {
    let mut elements = Vec::new();
    for child in node.children() {
        if child.is_element() {
            elements.push(child);
        } else if child.is_text()
            && !child
                .text()
                .unwrap_or_default()
                .trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
                .is_empty()
        {
            return Err(SettingsFileDecline::Vocabulary(format!(
                "text in `{}`",
                node.tag_name().name()
            )));
        }
    }
    Ok(elements)
}

/// Can this text appear in a setting's key or value?
fn printable_ascii(text: &str) -> bool {
    text.bytes().all(|byte| (0x20..0x7f).contains(&byte))
}

/// Read the entries in a single `config` section and apply `<clear/>`.
fn parse_config_section(
    section: roxmltree::Node<'_, '_>,
) -> Result<Vec<ConfigItem>, SettingsFileDecline> {
    let vocabulary = |reason: &str| SettingsFileDecline::Vocabulary(reason.to_owned());
    if section.attributes().len() != 0 {
        return Err(vocabulary("an attribute on the `config` section"));
    }
    // NuGet's SettingFactory.ParseChildren removes duplicates before
    // applying `clear`. It joins the element name and attribute values
    // in document order with no separators, then ignores case. So
    // key="ab" value="c" and key="a" value="bc" count as duplicates.
    // A second `clear` in the same file is also a duplicate.
    let mut distinct: Vec<(String, ConfigItem)> = Vec::new();
    for child in element_children(section)? {
        if child.tag_name().namespace().is_some() {
            return Err(vocabulary("a namespaced item"));
        }
        if !element_children(child)?.is_empty() {
            return Err(vocabulary("an element inside a `config` item"));
        }
        let name = child.tag_name().name();
        let (identity, item) = if name.eq_ignore_ascii_case("add") {
            let mut key = None;
            let mut value = None;
            let mut identity = String::from("add");
            for attribute in child.attributes() {
                if attribute.namespace().is_some() {
                    return Err(vocabulary("a namespaced attribute"));
                }
                let slot = match attribute.name() {
                    "key" => &mut key,
                    "value" => &mut value,
                    _ => return Err(vocabulary("an attribute of `add` other than key and value")),
                };
                *slot = Some(attribute.value().to_owned());
                identity.push_str(attribute.value());
            }
            let (Some(key), Some(value)) = (key, value) else {
                return Err(vocabulary("an `add` without a key and a value"));
            };
            if key.trim_matches(' ').is_empty() || !printable_ascii(&key) {
                return Err(vocabulary(
                    "each key must use printable ASCII and contain a character other than a space",
                ));
            }
            if !printable_ascii(&value) {
                return Err(vocabulary("each value must use printable ASCII"));
            }
            (identity, ConfigItem::Add { key, value })
        } else if name.eq_ignore_ascii_case("clear") {
            if child.attributes().len() != 0 {
                return Err(vocabulary("an attribute on `clear`"));
            }
            ("clear".to_owned(), ConfigItem::Clear)
        } else {
            return Err(vocabulary("an item of `config` other than add and clear"));
        };
        if !distinct
            .iter()
            .any(|(seen, _)| seen.eq_ignore_ascii_case(&identity))
        {
            distinct.push((identity, item));
        }
    }
    let mut items = Vec::new();
    for (_, item) in distinct {
        if item == ConfigItem::Clear {
            items.clear();
        }
        items.push(item);
    }
    Ok(items)
}

/// Merge the `config` sections in order of precedence. Supply the most
/// specific file first, such as the project's settings before the user's.
/// Returns `None` if no file contains the section.
///
/// An entry can replace an earlier one only if the key matches exactly.
/// [`configured_value`] then looks up the key ignoring case. For example,
/// a project can set `GlobalPackagesFolder` and still get the user's
/// `globalPackagesFolder` because both entries survive the merge.
///
/// ```
/// use borzoi_nuget::settings::{configured_value, merge_config, parse_settings_file};
///
/// let project = parse_settings_file(br#"<configuration><config>
///     <add key="GlobalPackagesFolder" value="local" />
/// </config></configuration>"#).unwrap();
/// let user = parse_settings_file(br#"<configuration><config>
///     <add key="globalPackagesFolder" value="shared" />
/// </config></configuration>"#).unwrap();
///
/// let section = merge_config([&project, &user].into_iter()).unwrap();
/// assert_eq!(configured_value(&section), Some((0, "shared")));
/// ```
pub fn merge_config<'a>(
    files: impl DoubleEndedIterator<Item = &'a SettingsFile>,
) -> Option<Vec<ConfigItem>> {
    let files: Vec<&SettingsFile> = files.collect();
    merge_with_file_indices(&files)
        .map(|section| section.into_iter().map(|(_, item)| item).collect())
}

/// Keep the source file's index with each entry so we can resolve
/// relative paths against the directory that contains that file.
fn merge_with_file_indices(files: &[&SettingsFile]) -> Option<Vec<(usize, ConfigItem)>> {
    let mut merged: Option<Vec<(usize, ConfigItem)>> = None;
    for (file, settings) in files.iter().enumerate().rev() {
        let Some(items) = &settings.config else {
            continue;
        };
        let tag = |item: &ConfigItem| (file, item.clone());
        let Some(section) = &mut merged else {
            // Keep the least specific section intact, even when it has
            // several entries with the same key. In later files an `add`
            // removes the first exact match and goes to the end.
            merged = Some(items.iter().map(tag).collect());
            continue;
        };
        for item in items {
            match item {
                ConfigItem::Clear => section.clear(),
                ConfigItem::Add { key, .. } => {
                    if let Some(position) = section.iter().position(
                        |(_, existing)| matches!(existing, ConfigItem::Add { key: k, .. } if k == key),
                    ) {
                        section.remove(position);
                    }
                }
            }
            section.push(tag(item));
        }
    }
    merged
}

/// Find the first `globalPackagesFolder` entry, ignoring case. Return
/// its index in `section` and its value before expanding variables. An
/// empty value selects the default folder. A missing key gives `None`.
pub fn configured_value(section: &[ConfigItem]) -> Option<(usize, &str)> {
    section
        .iter()
        .enumerate()
        .find_map(|(index, item)| match item {
            ConfigItem::Add { key, value }
                if key.eq_ignore_ascii_case(GLOBAL_PACKAGES_FOLDER_KEY) =>
            {
                Some((index, value.as_str()))
            }
            _ => None,
        })
}

/// Expand `%NAME%` references using the supplied environment. An unset
/// variable keeps its original spelling. A variable set to an empty or
/// non-UTF-8 value gives `None`, as does an empty name or a name that
/// contains `=` or a NUL character.
///
/// ```
/// use borzoi_nuget::settings::expand_environment;
/// use std::collections::BTreeMap;
///
/// let env = BTreeMap::from([("CACHE".into(), "/work/cache".into())]);
/// let path = expand_environment("%CACHE%/packages", &env).unwrap();
/// assert_eq!(path, "/work/cache/packages");
/// assert_eq!(expand_environment("%OTHER%", &env).unwrap(), "%OTHER%");
/// ```
pub fn expand_environment(
    value: &str,
    environment: &BTreeMap<OsString, OsString>,
) -> Option<String> {
    let bytes = value.as_bytes();
    let mut result = String::new();
    let mut last = 0;
    while last < value.len() {
        let Some(offset) = bytes[last + 1..].iter().position(|&byte| byte == b'%') else {
            break;
        };
        let position = last + 1 + offset;
        if bytes[last] == b'%' {
            let name = &value[last + 1..position];
            if name.is_empty() || name.contains(['=', '\0']) {
                return None;
            }
            if let Some(found) = environment.get(OsStr::new(name)) {
                // The .NET test helper removes a variable when asked to
                // set it to the empty string. We can't check this case.
                if found.is_empty() {
                    return None;
                }
                result.push_str(found.to_str()?);
                last = position + 1;
                continue;
            }
        }
        result.push_str(&value[last..position]);
        last = position;
    }
    result.push_str(&value[last..]);
    Some(result)
}

/// Can we interpret this expanded value as a local path?
fn is_supported_folder_value(value: &str) -> bool {
    // Outside this set, .NET's Uri classification can change whether
    // NuGet resolves a value relative to the config file.
    value.trim_matches(' ') == value
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./~+@,= ".contains(&byte))
}

/// Collapse separators, `.` and `..` in an absolute Unix path without
/// following symbolic links.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// The package directory NuGet would use and the settings that led to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalPackagesFolder {
    /// The absolute path with `.` and `..` resolved and redundant separators
    /// removed. Symbolic links are left intact.
    pub folder: PathBuf,
    /// Which setting selected [`Self::folder`].
    pub origin: FolderOrigin,
    /// The files NuGet loads, starting with the most specific. Includes
    /// the user's config even when `NUGET_PACKAGES` chooses the directory.
    /// On macOS we report `NuGet.Config` for a project config even when
    /// NuGet might open the same file with different capitalisation.
    pub config_files: Vec<PathBuf>,
}

/// How NuGet chose the global packages folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderOrigin {
    /// `NUGET_PACKAGES`.
    Environment,
    /// A `globalPackagesFolder` in this config file.
    Config { file: PathBuf },
    /// The setting was absent or empty. NuGet uses `.nuget/packages`
    /// under the home directory.
    Default,
}

/// Why [`global_packages_folder`] couldn't determine which directory NuGet
/// would use. NuGet itself may still be able to restore the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalPackagesFolderDecline {
    /// The lookup doesn't support Windows, where NuGet uses `APPDATA`.
    WindowsHost,
    /// The project directory must be an absolute UTF-8 path without `..`.
    Root { root: PathBuf },
    /// We couldn't get an absolute home path without `..` from
    /// `DOTNET_CLI_HOME` or a readable `HOME`. See [`nuget_home`].
    HomeUnknown,
    /// The named variable doesn't contain a supported absolute path.
    Environment { name: &'static str },
    /// The user config is missing. NuGet would try to create one, which
    /// can fail. This lookup never writes files.
    UserConfigAbsent { file: PathBuf },
    /// We couldn't list the folder or determine which files NuGet would
    /// load and in what order. This can depend on case sensitivity.
    Folder { folder: PathBuf },
    /// A settings file was unreadable or contained unsupported settings.
    ConfigFile {
        file: PathBuf,
        decline: SettingsFileDecline,
    },
    /// The selected `globalPackagesFolder` value couldn't be expanded or
    /// interpreted as a supported path.
    Value { file: PathBuf, value: String },
}

impl fmt::Display for GlobalPackagesFolderDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GlobalPackagesFolderDecline::WindowsHost => {
                write!(
                    f,
                    "looking up the NuGet packages folder on Windows is unsupported"
                )
            }
            GlobalPackagesFolderDecline::Root { root } => {
                write!(
                    f,
                    "expected an absolute UTF-8 project directory without `..`, got {}",
                    root.display()
                )
            }
            GlobalPackagesFolderDecline::HomeUnknown => {
                write!(
                    f,
                    "could not determine the NuGet home directory from DOTNET_CLI_HOME or HOME"
                )
            }
            GlobalPackagesFolderDecline::Environment { name } => {
                write!(f, "expected an absolute UTF-8 path in {name}")
            }
            GlobalPackagesFolderDecline::UserConfigAbsent { file } => write!(
                f,
                "the user config {} is missing. NuGet would try to create it",
                file.display()
            ),
            GlobalPackagesFolderDecline::Folder { folder } => write!(
                f,
                "could not determine which config files NuGet would load from {} or in what order",
                folder.display()
            ),
            GlobalPackagesFolderDecline::ConfigFile { file, decline } => {
                write!(f, "the config file {}: {decline}", file.display())
            }
            GlobalPackagesFolderDecline::Value { file, value } => write!(
                f,
                "could not expand or interpret globalPackagesFolder={value:?} in {}",
                file.display()
            ),
        }
    }
}

/// Find the home directory NuGet uses for settings.
///
/// If `DOTNET_CLI_HOME` is set, use that alone. Otherwise use `HOME` if
/// we can read the directory. Return `None` if the chosen value is missing,
/// empty, relative or invalid UTF-8.
///
/// For example, an empty `DOTNET_CLI_HOME` gives `None` even when `HOME`
/// names a readable directory. NuGet can use the current directory in this
/// case, which the caller hasn't supplied.
pub fn nuget_home(environment: &BTreeMap<OsString, OsString>) -> Option<PathBuf> {
    nuget_home_with(environment, &HostFs)
}

/// Like [`nuget_home`], using `fs` to check whether `HOME` is readable.
pub fn nuget_home_with(
    environment: &BTreeMap<OsString, OsString>,
    fs: &dyn SettingsFs,
) -> Option<PathBuf> {
    let absolute = |value: &OsString| {
        value
            .to_str()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(cli_home) = environment.get(OsStr::new("DOTNET_CLI_HOME")) {
        return absolute(cli_home);
    }
    let home = absolute(environment.get(OsStr::new("HOME"))?)?;
    fs.read_dir(&home).ok()?;
    Some(home)
}

/// A settings file and the directory to use for its relative paths.
struct ConfigFileRef {
    path: PathBuf,
    folder: PathBuf,
}

/// Find the global packages folder for a project that sets neither
/// `RestorePackagesPath` nor `RestoreConfigFile`.
///
/// Pass the absolute project directory as `root` and the exact environment
/// you would give to `dotnet restore`. Use UTF-8 paths without `..` for the
/// project and home directories. The user's `.nuget/NuGet/NuGet.Config`
/// must already exist.
///
/// For a configured path, we support `%NAME%` references to nonempty
/// environment variables. After expansion we accept ASCII letters, digits,
/// `-_./~+@,=` and spaces between other characters. For unsupported inputs
/// we return [`GlobalPackagesFolderDecline`].
pub fn global_packages_folder(
    root: &Path,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<GlobalPackagesFolder, GlobalPackagesFolderDecline> {
    global_packages_folder_with(root, environment, &HostFs)
}

/// Like [`global_packages_folder`], but send every file system query
/// through `fs`. Use this when you need to track which files and directories
/// can affect the result.
pub fn global_packages_folder_with(
    root: &Path,
    environment: &BTreeMap<OsString, OsString>,
    fs: &dyn SettingsFs,
) -> Result<GlobalPackagesFolder, GlobalPackagesFolderDecline> {
    if cfg!(windows) {
        return Err(GlobalPackagesFolderDecline::WindowsHost);
    }
    if root.to_str().is_none() || normalise(root) != root {
        return Err(GlobalPackagesFolderDecline::Root {
            root: root.to_owned(),
        });
    }
    let home = nuget_home_with(environment, fs).ok_or(GlobalPackagesFolderDecline::HomeUnknown)?;
    // NuGet takes the full path of each file under the home by its text,
    // where the kernel resolves a `..` through whatever the segment before it
    // names: the two agree only for a lexically normal home.
    if normalise(&home) != home {
        return Err(GlobalPackagesFolderDecline::HomeUnknown);
    }
    let files = config_files(root, &home, environment, fs)?;
    let mut parsed = Vec::with_capacity(files.len());
    for file in &files {
        parsed.push(read_config_file(&file.path, fs)?);
    }
    let config_files: Vec<PathBuf> = files.iter().map(|file| file.path.clone()).collect();

    if let Some(value) = environment.get(OsStr::new(NUGET_PACKAGES)) {
        let value = value
            .to_str()
            .ok_or(GlobalPackagesFolderDecline::Environment {
                name: NUGET_PACKAGES,
            })?;
        if !value.is_empty() {
            if !value.starts_with('/') || value.contains('\0') {
                return Err(GlobalPackagesFolderDecline::Environment {
                    name: NUGET_PACKAGES,
                });
            }
            return Ok(GlobalPackagesFolder {
                folder: normalise(Path::new(value)),
                origin: FolderOrigin::Environment,
                config_files,
            });
        }
    }

    let default = || GlobalPackagesFolder {
        folder: normalise(&home.join(".nuget").join("packages")),
        origin: FolderOrigin::Default,
        config_files: config_files.clone(),
    };
    let parsed: Vec<&SettingsFile> = parsed.iter().collect();
    let Some(section) = merge_with_file_indices(&parsed) else {
        return Ok(default());
    };
    let items: Vec<ConfigItem> = section.iter().map(|(_, item)| item.clone()).collect();
    let Some((index, value)) = configured_value(&items) else {
        return Ok(default());
    };
    let file = &files[section[index].0];
    let decline = || GlobalPackagesFolderDecline::Value {
        file: file.path.clone(),
        value: value.to_owned(),
    };
    let expanded = expand_environment(value, environment).ok_or_else(decline)?;
    if expanded.is_empty() {
        return Ok(default());
    }
    if !is_supported_folder_value(&expanded) {
        return Err(decline());
    }
    let joined = if expanded.starts_with('/') {
        PathBuf::from(&expanded)
    } else {
        file.folder.join(&expanded)
    };
    Ok(GlobalPackagesFolder {
        folder: normalise(&joined),
        origin: FolderOrigin::Config {
            file: file.path.clone(),
        },
        config_files,
    })
}

fn read_config_file(
    path: &Path,
    fs: &dyn SettingsFs,
) -> Result<SettingsFile, GlobalPackagesFolderDecline> {
    let bytes = fs
        .read(path)
        .map_err(|error| GlobalPackagesFolderDecline::ConfigFile {
            file: path.to_owned(),
            decline: SettingsFileDecline::Unreadable(error.to_string()),
        })?;
    parse_settings_file(&bytes).map_err(|decline| GlobalPackagesFolderDecline::ConfigFile {
        file: path.to_owned(),
        decline,
    })
}

/// The config files NuGet loads for `root`, most significant first.
fn config_files(
    root: &Path,
    home: &Path,
    environment: &BTreeMap<OsString, OsString>,
    fs: &dyn SettingsFs,
) -> Result<Vec<ConfigFileRef>, GlobalPackagesFolderDecline> {
    let mut files = Vec::new();
    let sensitive = std::cell::OnceCell::new();
    let proved_sensitive =
        || *sensitive.get_or_init(|| home_proves_case_sensitive_lookup(home, fs));
    for folder in root.ancestors() {
        if let Some(path) =
            config_file_in_directory(folder, fs, Platform::host(), &proved_sensitive)?
        {
            files.push(ConfigFileRef {
                path,
                folder: folder.to_owned(),
            });
        }
    }

    let user_folder = home.join(".nuget").join("NuGet");
    let user_file = user_folder.join(DEFAULT_FILE_NAME);
    // NuGet writes a default config where there is none, and throws where
    // it cannot. Whether it can is known only by writing, which a reader
    // does not do, so a user config that is not there declines.
    match fs.metadata(&user_file) {
        Ok(metadata) if metadata.is_file => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(GlobalPackagesFolderDecline::UserConfigAbsent { file: user_file });
        }
        _ => {
            return Err(GlobalPackagesFolderDecline::Folder {
                folder: user_folder,
            });
        }
    }
    files.push(ConfigFileRef {
        path: user_file,
        folder: user_folder.clone(),
    });

    let additional = user_folder.join("config");
    for name in listed_config_files(&additional, fs)? {
        files.push(ConfigFileRef {
            path: additional.join(name),
            folder: additional.clone(),
        });
    }

    let machine_wide = machine_wide_folder(environment)?;
    let names = listed_config_files(&machine_wide, fs)?;
    // NuGet reads machine-wide settings in directory order. With more
    // than one file we can't guarantee which setting would win.
    if names.len() > 1 {
        return Err(GlobalPackagesFolderDecline::Folder {
            folder: machine_wide,
        });
    }
    for name in names {
        files.push(ConfigFileRef {
            path: machine_wide.join(name),
            folder: machine_wide.clone(),
        });
    }
    Ok(files)
}

/// Would .NET's `File.Exists` treat this path as a possible config file?
fn file_exists(path: &Path, fs: &dyn SettingsFs) -> bool {
    // NuGet treats a broken link or pipe as a candidate and tries to
    // open it. Rejecting the subsequent read is different from skipping
    // this file and choosing another one. A link to a directory is the
    // exception, so follow links to check for that case.
    match fs.link_metadata(path) {
        Err(_) => false,
        Ok(entry) if entry.is_file => true,
        Ok(entry) if entry.is_dir => false,
        Ok(_) => !fs.metadata(path).is_ok_and(|target| target.is_dir),
    }
}

/// Which rules to use when choosing between file names that differ in case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    MacOs,
    /// Linux, and any other Unix NuGet treats as Linux.
    Linux,
}

impl Platform {
    fn host() -> Self {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }
}

/// Can we tell from the home directory that NuGet treats file names as
/// case-sensitive? A false result leaves the answer open.
fn home_proves_case_sensitive_lookup(home: &Path, fs: &dyn SettingsFs) -> bool {
    // NuGet tries upper- and lowercase spellings of the nearest existing
    // ancestors of its home, temporary and working directories. Any missing
    // spelling makes it treat names as case-sensitive. A successful lookup
    // here requires a user config under `.nuget`, so that directory exists.
    // Restrict the probe to ASCII because .NET and Rust case mappings differ.
    let nuget = home.join(".nuget");
    let Some(nuget) = nuget.to_str().filter(|path| path.is_ascii()) else {
        return false;
    };
    [nuget.to_ascii_lowercase(), nuget.to_ascii_uppercase()]
        .iter()
        .any(|spelling| {
            fs.metadata(Path::new(spelling))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        })
}

/// Choose the config file in one directory on the path from the project
/// to the file system root. Return `Ok(None)` if there is no candidate.
fn config_file_in_directory(
    folder: &Path,
    fs: &dyn SettingsFs,
    platform: Platform,
    proved_sensitive: &dyn Fn() -> bool,
) -> Result<Option<PathBuf>, GlobalPackagesFolderDecline> {
    let present: Vec<usize> = WALK_FILE_NAMES
        .iter()
        .enumerate()
        .filter(|(_, name)| file_exists(&folder.join(name), fs))
        .map(|(index, _)| index)
        .collect();
    if present.is_empty() {
        return Ok(None);
    }
    // Compare identities before assuming that two paths name the same file.
    let identities = || {
        present
            .iter()
            .map(|index| fs.identity(&folder.join(WALK_FILE_NAMES[*index])).ok())
            .collect::<Option<Vec<_>>>()
    };
    match choose_config_file_name(platform, &present, identities, proved_sensitive) {
        Some(name) => Ok(Some(folder.join(name))),
        None => Err(GlobalPackagesFolderDecline::Folder {
            folder: folder.to_owned(),
        }),
    }
}

/// Choose a name from [`WALK_FILE_NAMES`] or return `None` if we can't
/// predict which file NuGet would open. `present` lists the indices of the
/// candidates. Ask for their identities and the case sensitivity of the
/// file system only when needed.
fn choose_config_file_name(
    platform: Platform,
    present: &[usize],
    identities: impl FnOnce() -> Option<Vec<(u64, u64)>>,
    proved_sensitive: impl FnOnce() -> bool,
) -> Option<&'static str> {
    if platform == Platform::MacOs {
        // On macOS all three spellings must lead to the same file. Then
        // the result is independent of NuGet's case sensitivity probe.
        if present.len() != WALK_FILE_NAMES.len() {
            return None;
        }
        let identities = identities()?;
        identities
            .windows(2)
            .all(|pair| pair[0] == pair[1])
            .then_some(DEFAULT_FILE_NAME)
    } else {
        // With case-sensitive lookup NuGet takes the first name it finds.
        // Otherwise it looks only for `NuGet.Config`. If that's the only
        // name present, we don't need to predict the result of the probe.
        let lone_default = present.len() == 1 && WALK_FILE_NAMES[present[0]] == DEFAULT_FILE_NAME;
        if !lone_default && !proved_sensitive() {
            return None;
        }
        // On a case-insensitive volume every spelling is present and names
        // one file. Two spellings of one file are outside the domain however
        // many are present: a third that is another file does not say which
        // of the two a NuGet of another belief opens.
        if present.len() > 1 {
            let identities = identities()?;
            let repeated = identities
                .iter()
                .enumerate()
                .any(|(at, identity)| identities[at + 1..].contains(identity));
            if repeated {
                return None;
            }
        }
        Some(WALK_FILE_NAMES[*present.first()?])
    }
}

/// List additional user or machine-wide config files in the order NuGet
/// would load them. Decline if case sensitivity could change that order.
fn listed_config_files(
    folder: &Path,
    fs: &dyn SettingsFs,
) -> Result<Vec<String>, GlobalPackagesFolderDecline> {
    let unpredictable = || GlobalPackagesFolderDecline::Folder {
        folder: folder.to_owned(),
    };
    let entries = match fs.read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => {
            return if fs.metadata(folder).is_ok() {
                Err(unpredictable())
            } else {
                Ok(Vec::new())
            };
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| unpredictable())?;
        let name = entry.name;
        let candidate = name
            .as_encoded_bytes()
            .to_ascii_lowercase()
            .ends_with(b".config");
        if !candidate {
            continue;
        }
        let kind = entry.kind.map_err(|_| unpredictable())?;
        if kind == EntryKind::Dir {
            continue;
        }
        let Some(name) = name.to_str().filter(|name| name.is_ascii()) else {
            return Err(unpredictable());
        };
        if kind != EntryKind::File
            || !(name.ends_with(".config") || name.ends_with(".Config"))
            || name.eq_ignore_ascii_case(DEFAULT_FILE_NAME)
        {
            return Err(unpredictable());
        }
        names.push(name.to_owned());
    }
    names.sort();
    let ignoring_case = |name: &String| name.to_ascii_uppercase();
    if names
        .windows(2)
        .any(|pair| ignoring_case(&pair[0]) >= ignoring_case(&pair[1]))
    {
        return Err(unpredictable());
    }
    Ok(names)
}

/// Find the machine-wide `NuGet/Config` directory. On Linux,
/// `NUGET_COMMON_APPLICATION_DATA` can override its parent.
fn machine_wide_folder(
    environment: &BTreeMap<OsString, OsString>,
) -> Result<PathBuf, GlobalPackagesFolderDecline> {
    let base = if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support")
    } else {
        const OVERRIDE: &str = "NUGET_COMMON_APPLICATION_DATA";
        match environment.get(OsStr::new(OVERRIDE)) {
            Some(value) if !value.is_empty() => {
                let path = value
                    .to_str()
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .ok_or(GlobalPackagesFolderDecline::Environment { name: OVERRIDE })?;
                normalise(&path)
            }
            _ => PathBuf::from("/etc/opt"),
        }
    };
    Ok(base.join("NuGet").join("Config"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> SettingsFile {
        parse_settings_file(text.as_bytes()).expect("admitted")
    }

    fn add(key: &str, value: &str) -> ConfigItem {
        ConfigItem::Add {
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn a_second_clear_in_one_file_is_a_duplicate_and_does_nothing() {
        let parsed = file(
            "<configuration><config>\
             <add key=\"a\" value=\"1\"/><clear/><add key=\"b\" value=\"2\"/>\
             <clear/><add key=\"c\" value=\"3\"/>\
             </config></configuration>",
        );
        assert_eq!(
            parsed.config,
            Some(vec![ConfigItem::Clear, add("b", "2"), add("c", "3")])
        );
    }

    #[test]
    fn items_are_duplicates_by_their_concatenated_attribute_values() {
        let parsed = file(
            "<configuration><config>\
             <add key=\"ab\" value=\"c\"/><ADD key=\"A\" value=\"BC\"/>\
             </config></configuration>",
        );
        assert_eq!(parsed.config, Some(vec![add("ab", "c")]));
    }

    #[test]
    fn the_least_significant_file_keeps_its_first_duplicate_and_later_files_their_last() {
        let only = file(
            "<configuration><config>\
             <add key=\"globalPackagesFolder\" value=\"first\"/>\
             <add key=\"globalPackagesFolder\" value=\"second\"/>\
             </config></configuration>",
        );
        let section = merge_config([&only].into_iter()).unwrap();
        assert_eq!(configured_value(&section), Some((0, "first")));

        let empty = file("<configuration><config/></configuration>");
        let section = merge_config([&only, &empty].into_iter()).unwrap();
        assert_eq!(configured_value(&section), Some((0, "second")));
    }

    #[test]
    fn a_section_matching_an_earlier_one_ignoring_case_is_dropped() {
        let hidden = file(
            "<configuration><Config/><config><add key=\"globalPackagesFolder\" value=\"p\"/></config></configuration>",
        );
        assert_eq!(hidden.config, None);
        let repeated = parse_settings_file(
            b"<configuration><config a=\"1\"/><config><add key=\"k\" value=\"v\"/></config></configuration>",
        );
        assert!(matches!(repeated, Err(SettingsFileDecline::Vocabulary(_))));
    }

    #[test]
    fn a_key_in_another_case_does_not_replace_a_less_significant_one() {
        let user = file(
            "<configuration><config><add key=\"globalPackagesFolder\" value=\"user\"/></config></configuration>",
        );
        let project = file(
            "<configuration><config><add key=\"GlobalPackagesFolder\" value=\"project\"/></config></configuration>",
        );
        let section = merge_config([&project, &user].into_iter()).unwrap();
        assert_eq!(configured_value(&section), Some((0, "user")));
        assert_eq!(merge_with_file_indices(&[&project, &user]).unwrap()[0].0, 1);
    }

    #[test]
    fn expansion_follows_the_dotnet_scan() {
        let environment: BTreeMap<OsString, OsString> = [("A", "x"), ("B", "y")]
            .into_iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .collect();
        let expand = |value| expand_environment(value, &environment);
        assert_eq!(expand("%A%%B%").as_deref(), Some("xy"));
        assert_eq!(expand("%U%A%").as_deref(), Some("%Ux"));
        assert_eq!(expand("a%A").as_deref(), Some("a%A"));
        assert_eq!(expand("%A%/%U%").as_deref(), Some("x/%U%"));
        assert_eq!(expand("%%"), None);
    }
}

#[cfg(test)]
mod walk_spelling_tests {
    use super::*;

    /// Whether NuGet treats case as significant on this file system.
    #[derive(Clone, Copy, Debug)]
    enum Belief {
        Sensitive,
        Insensitive,
    }

    /// Choose the spelling NuGet would open. Each position in `files`
    /// corresponds to a name in `WALK_FILE_NAMES`. Zero means the name is
    /// absent. Equal nonzero values refer to the same file.
    fn nuget_loads(belief: Belief, files: [usize; 3]) -> Option<&'static str> {
        match belief {
            Belief::Insensitive => (files[2] != 0).then_some(DEFAULT_FILE_NAME),
            Belief::Sensitive => (0..3)
                .find(|index| files[*index] != 0)
                .map(|index| WALK_FILE_NAMES[index]),
        }
    }

    /// Try every combination of missing files, distinct files and aliases.
    /// If we return a path, NuGet must open the same file under every case
    /// sensitivity setting still possible.
    #[test]
    fn the_walk_commits_to_a_spelling_only_in_its_domain() {
        // Each spelling is absent (0) or one of three files.
        for code in 0..4usize.pow(3) {
            let files = [code % 4, code / 4 % 4, code / 16];
            let present: Vec<usize> = (0..3).filter(|index| files[*index] != 0).collect();
            if present.is_empty() {
                continue;
            }
            let identities: Vec<(u64, u64)> = present
                .iter()
                .map(|index| (0, files[*index] as u64))
                .collect();
            let distinct = present.iter().enumerate().all(|(at, index)| {
                present[at + 1..]
                    .iter()
                    .all(|other| files[*other] != files[*index])
            });
            let one_file =
                present.len() == 3 && present.iter().all(|index| files[*index] == files[0]);
            for platform in [Platform::Linux, Platform::MacOs] {
                for proved in [false, true] {
                    let beliefs: &[Belief] = if proved {
                        &[Belief::Sensitive]
                    } else {
                        &[Belief::Sensitive, Belief::Insensitive]
                    };
                    let answers: Vec<Option<&str>> = beliefs
                        .iter()
                        .map(|belief| nuget_loads(*belief, files))
                        .collect();
                    let agreed = answers
                        .windows(2)
                        .all(|pair| pair[0] == pair[1])
                        .then_some(answers[0])
                        .flatten();
                    let expected = match platform {
                        Platform::MacOs => one_file.then_some(DEFAULT_FILE_NAME),
                        Platform::Linux => agreed.filter(|_| distinct),
                    };
                    let asked = std::cell::Cell::new(false);
                    let got = choose_config_file_name(
                        platform,
                        &present,
                        || Some(identities.clone()),
                        || {
                            asked.set(true);
                            proved
                        },
                    );
                    let case = format!("{platform:?}, proved {proved}, spellings {files:?}");
                    assert_eq!(got, expected, "{case}");
                    if platform == Platform::Linux {
                        assert_eq!(got, agreed.filter(|_| got.is_some()), "{case}");
                    } else if let Some(got) = got {
                        // The one file is the one every belief loads.
                        assert!(
                            answers.iter().all(|answer| answer.is_some()),
                            "{case}: {got}"
                        );
                    }
                    // The probe is made only where a spelling other than a
                    // lone `NuGet.Config` is present, and never on macOS.
                    let lone_default = present == [2];
                    assert_eq!(
                        asked.get(),
                        platform == Platform::Linux && !lone_default,
                        "{case}: probe asked"
                    );
                    // With no identity to be had, a commit is one that needed
                    // none.
                    let blind = choose_config_file_name(platform, &present, || None, || proved);
                    assert!(
                        blind.is_none()
                            || (blind == expected
                                && platform == Platform::Linux
                                && present.len() == 1),
                        "{case}: {blind:?} with no identity"
                    );
                }
            }
        }
    }
}

/// Simulate file systems with different rules for matching upper- and
/// lowercase names. These tests use the Linux machine-wide settings path.
#[cfg(all(test, target_os = "linux"))]
mod case_belief_tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Record every lookup and only recognise paths listed exactly as given.
    struct FakeFs {
        dirs: BTreeSet<PathBuf>,
        files: BTreeMap<PathBuf, (u64, Vec<u8>)>,
        asked: std::cell::RefCell<Vec<PathBuf>>,
    }

    impl FakeFs {
        fn kind(&self, path: &Path) -> std::io::Result<Metadata> {
            self.asked.borrow_mut().push(path.to_owned());
            if self.dirs.contains(path) {
                Ok(Metadata {
                    is_file: false,
                    is_dir: true,
                })
            } else if self.files.contains_key(path) {
                Ok(Metadata {
                    is_file: true,
                    is_dir: false,
                })
            } else {
                Err(std::io::ErrorKind::NotFound.into())
            }
        }
    }

    impl SettingsFs for FakeFs {
        fn metadata(&self, path: &Path) -> std::io::Result<Metadata> {
            self.kind(path)
        }
        fn link_metadata(&self, path: &Path) -> std::io::Result<Metadata> {
            self.kind(path)
        }
        fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)> {
            self.asked.borrow_mut().push(path.to_owned());
            self.files
                .get(path)
                .map(|(id, _)| (0, *id))
                .ok_or_else(|| std::io::ErrorKind::NotFound.into())
        }
        fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
            self.asked.borrow_mut().push(path.to_owned());
            self.files
                .get(path)
                .map(|(_, bytes)| bytes.clone())
                .ok_or_else(|| std::io::ErrorKind::NotFound.into())
        }
        fn read_dir(&self, path: &Path) -> std::io::Result<Vec<std::io::Result<DirEntry>>> {
            self.asked.borrow_mut().push(path.to_owned());
            if !self.dirs.contains(path) {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            let children = self
                .dirs
                .iter()
                .map(|dir| (dir, EntryKind::Dir))
                .chain(self.files.keys().map(|file| (file, EntryKind::File)))
                .filter(|(child, _)| child.parent() == Some(path))
                .map(|(child, kind)| {
                    Ok(DirEntry {
                        name: child.file_name().unwrap().to_owned(),
                        kind: Ok(kind),
                    })
                })
                .collect();
            Ok(children)
        }
    }

    fn config(folder: &str) -> Vec<u8> {
        format!(
            r#"<configuration><config><add key="globalPackagesFolder" value="{folder}" /></config></configuration>"#
        )
        .into_bytes()
    }

    /// Build a home directory with the given aliases for `.nuget`, a user
    /// config and an empty machine-wide directory. Put the files in `walk`
    /// under `/cs/project`.
    fn settings_fixture(home: &str, nuget_spellings: &[&str], walk: &[(&str, Vec<u8>)]) -> FakeFs {
        let mut dirs: BTreeSet<PathBuf> = ["/", "/cs", "/cs/project", home]
            .iter()
            .map(PathBuf::from)
            .collect();
        for spelling in nuget_spellings {
            dirs.insert(PathBuf::from(spelling));
        }
        let user = Path::new(home).join(".nuget").join("NuGet");
        dirs.insert(user.clone());
        dirs.insert(PathBuf::from("/etc/opt/NuGet/Config"));
        let mut files = BTreeMap::new();
        files.insert(
            user.join(DEFAULT_FILE_NAME),
            (1, b"<configuration />".to_vec()),
        );
        for (at, (name, bytes)) in walk.iter().enumerate() {
            files.insert(
                Path::new("/cs/project").join(name),
                (10 + at as u64, bytes.clone()),
            );
        }
        FakeFs {
            dirs,
            files,
            asked: Default::default(),
        }
    }

    fn environment(home: &str) -> BTreeMap<OsString, OsString> {
        [(OsString::from("HOME"), OsString::from(home))]
            .into_iter()
            .collect()
    }

    /// If both names for the home directory exist, NuGet might choose
    /// either `NuGet.Config` or `nuget.config`. We can't choose between them.
    #[test]
    fn distinct_spellings_under_an_unproved_belief_decline() {
        let fs = settings_fixture(
            "/ci/home",
            &["/ci/home/.nuget", "/ci/home/.NUGET", "/CI/HOME/.NUGET"],
            &[
                ("nuget.config", config("/lower")),
                ("NuGet.Config", config("/upper")),
            ],
        );
        assert_eq!(
            global_packages_folder_with(Path::new("/cs/project"), &environment("/ci/home"), &fs),
            Err(GlobalPackagesFolderDecline::Folder {
                folder: PathBuf::from("/cs/project")
            })
        );
    }

    /// A missing `/HOME/U/.NUGET` tells us NuGet will try the lowercase
    /// name. Check that we look up this directory only once even when
    /// several project directories need the result.
    #[test]
    fn a_lone_lower_case_spelling_commits_where_the_belief_is_proved() {
        let mut fs = settings_fixture(
            "/home/u",
            &["/home/u/.nuget"],
            &[("nuget.config", config("/lower"))],
        );
        fs.files
            .insert(PathBuf::from("/cs/nuget.config"), (2, config("/parent")));
        let answer =
            global_packages_folder_with(Path::new("/cs/project"), &environment("/home/u"), &fs)
                .unwrap();
        assert_eq!(answer.folder, PathBuf::from("/lower"));
        assert_eq!(
            answer.config_files[..2],
            [
                PathBuf::from("/cs/project/nuget.config"),
                PathBuf::from("/cs/nuget.config")
            ]
        );
        let asked = fs.asked.borrow();
        let probes = asked
            .iter()
            .filter(|path| *path == Path::new("/HOME/U/.NUGET"))
            .count();
        assert_eq!(probes, 1, "{asked:?}");
    }

    /// An intervening link can make `..` ambiguous. For example, suppose
    /// `/s/X` points to `/t/deep`. The kernel resolves `/s/X/../home`
    /// to `/t/home`, while NuGet simplifies the text to `/s/home`.
    #[test]
    fn a_home_that_is_not_lexically_normal_declines() {
        let home = "/s/X/../home";
        let fs = settings_fixture(
            home,
            &["/s/X/../home/.nuget"],
            &[
                ("nuget.config", config("/lower")),
                ("NuGet.Config", config("/upper")),
            ],
        );
        let environment: BTreeMap<OsString, OsString> =
            [(OsString::from("DOTNET_CLI_HOME"), OsString::from(home))]
                .into_iter()
                .collect();
        assert_eq!(
            global_packages_folder_with(Path::new("/cs/project"), &environment, &fs),
            Err(GlobalPackagesFolderDecline::HomeUnknown)
        );
    }

    /// NuGet can overlook `nuget.config` if it treats case as insignificant.
    /// Without knowing which rule it uses, we must decline.
    #[test]
    fn a_lone_lower_case_spelling_under_an_unproved_belief_declines() {
        let fs = settings_fixture(
            "/ci/home",
            &["/ci/home/.nuget", "/CI/HOME/.NUGET"],
            &[("nuget.config", config("/lower"))],
        );
        assert_eq!(
            global_packages_folder_with(Path::new("/cs/project"), &environment("/ci/home"), &fs),
            Err(GlobalPackagesFolderDecline::Folder {
                folder: PathBuf::from("/cs/project")
            })
        );
    }

    /// When only `NuGet.Config` exists, both lookup rules find it.
    #[test]
    fn a_lone_default_spelling_commits_without_the_probe() {
        let fs = settings_fixture(
            "/ci/home",
            &["/ci/home/.nuget", "/CI/HOME/.NUGET"],
            &[("NuGet.Config", config("/upper"))],
        );
        let answer =
            global_packages_folder_with(Path::new("/cs/project"), &environment("/ci/home"), &fs)
                .unwrap();
        assert_eq!(answer.folder, PathBuf::from("/upper"));
        let asked = fs.asked.borrow();
        assert!(
            !asked.contains(&PathBuf::from("/CI/HOME/.NUGET"))
                && !asked.contains(&PathBuf::from("/ci/home/.nuget")),
            "{asked:?}"
        );
    }

    /// Don't infer case sensitivity from a non-ASCII path. Rust and .NET
    /// can capitalise the same name differently.
    #[test]
    fn a_home_that_is_not_ascii_is_not_proved() {
        let fs = settings_fixture(
            "/home/\u{e9}",
            &["/home/\u{e9}/.nuget"],
            &[("nuget.config", config("/lower"))],
        );
        assert_eq!(
            global_packages_folder_with(
                Path::new("/cs/project"),
                &environment("/home/\u{e9}"),
                &fs
            ),
            Err(GlobalPackagesFolderDecline::Folder {
                folder: PathBuf::from("/cs/project")
            })
        );
    }
}

#[cfg(all(test, unix))]
mod user_config_tests {
    use super::*;

    /// If the user config is missing, we can't tell whether NuGet would
    /// succeed in creating one. Leave that decision to NuGet.
    #[test]
    fn a_user_config_nuget_would_have_to_write_declines() {
        let tmp = tempfile::TempDir::new().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let project = base.join("project");
        std::fs::create_dir(&project).unwrap();
        let home = base.join("home");
        let environment: BTreeMap<OsString, OsString> = [(
            OsString::from("DOTNET_CLI_HOME"),
            home.clone().into_os_string(),
        )]
        .into_iter()
        .collect();
        assert_eq!(
            global_packages_folder(&project, &environment),
            Err(GlobalPackagesFolderDecline::UserConfigAbsent {
                file: home.join(".nuget").join("NuGet").join(DEFAULT_FILE_NAME)
            })
        );
    }
}

#[cfg(all(test, unix))]
mod fifo_tests {
    use super::*;
    use crate::regular_file::tests::{make_fifo, within_deadline};

    /// Reject both a named pipe and a link to one without waiting for a writer.
    #[test]
    fn the_host_never_opens_a_fifo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().to_path_buf();
        make_fifo(&dir.join("NuGet.Config"));
        std::os::unix::fs::symlink(dir.join("NuGet.Config"), dir.join("linked.config")).unwrap();
        within_deadline("reading a FIFO", move || {
            for name in ["NuGet.Config", "linked.config"] {
                let error = HostFs.read(&dir.join(name)).unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{name}");
            }
        });
    }

    /// NuGet tries to open even a broken link or a named pipe in place of
    /// a settings file. We must decline in these cases. Treating the file
    /// as absent could make us choose a different folder.
    #[test]
    fn a_walk_config_file_that_exists_and_is_no_regular_file_declines() {
        let tmp = tempfile::TempDir::new().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let mut folders = Vec::new();
        for kind in ["fifo", "linked-fifo", "dangling", "loop"] {
            let folder = base.join(kind).join("project");
            std::fs::create_dir_all(&folder).unwrap();
            let file = folder.join(DEFAULT_FILE_NAME);
            match kind {
                "fifo" => make_fifo(&file),
                "linked-fifo" => {
                    make_fifo(&base.join(kind).join("pipe"));
                    std::os::unix::fs::symlink(base.join(kind).join("pipe"), &file).unwrap();
                }
                "dangling" => {
                    std::os::unix::fs::symlink(base.join(kind).join("nowhere"), &file).unwrap()
                }
                _ => std::os::unix::fs::symlink(DEFAULT_FILE_NAME, &file).unwrap(),
            }
            folders.push((kind, folder));
        }
        within_deadline("loading settings beside a FIFO", move || {
            for (kind, folder) in folders {
                let loaded =
                    config_file_in_directory(&folder, &HostFs, Platform::host(), &|| false)
                        .and_then(|file| {
                            file.map(|file| read_config_file(&file, &HostFs))
                                .transpose()
                        });
                match loaded {
                    Err(GlobalPackagesFolderDecline::Folder { folder: declined })
                        if declined == folder => {}
                    Err(GlobalPackagesFolderDecline::ConfigFile { file, .. })
                        if file.parent() == Some(folder.as_path()) => {}
                    other => panic!("{kind}: {other:?}"),
                }
            }
        });
    }
}
