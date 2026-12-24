//! NuGet's settings, read as far as the global packages folder they choose.
//!
//! [`global_packages_folder`] answers what
//! `SettingsUtility.GetGlobalPackagesFolder(Settings.LoadDefaultSettings(root,
//! null, XPlatMachineWideSetting()))` returns, which is how the restore task
//! (`GetRestoreSettingsTask`) finds the packages folder of a project in `root`
//! that sets no `RestorePackagesPath` and no `RestoreConfigFile`, and how the
//! NuGet MSBuild SDK resolver finds the folder it resolves SDK packages from.
//! It answers exactly, or declines. `tests/all/settings_diff.rs` grades it
//! against the SDK's own NuGet over generated config hierarchies.
//!
//! # What NuGet does
//!
//! - `NUGET_PACKAGES`, set and non-empty, is the folder. It must be rooted
//!   (NuGet throws otherwise).
//! - Otherwise the first `add` whose `key` is `globalPackagesFolder`, ignoring
//!   case, in the merged `config` section. Its `value` has `%NAME%` expanded
//!   from the environment and, when relative, resolves against the folder of
//!   the file that declared it. An empty value is the default, not a
//!   fall-through to a less significant file.
//! - Otherwise `<home>/.nuget/packages`, where the home is `DOTNET_CLI_HOME`
//!   if set and otherwise `HOME`, if the process can read that folder
//!   ([`nuget_home`]).
//!
//! The files, most significant first: a config file in `root` and in each of
//! its ancestors, the user's `<home>/.nuget/NuGet/NuGet.Config`, each
//! `*.config` file in `<home>/.nuget/NuGet/config/` in name order, and the
//! machine-wide config files. They merge least significant first, section by
//! section, and the merge is not what one would guess, so it is modelled
//! literally ([`merge_config`]): the least significant file holding a `config`
//! section seeds it verbatim, keeping all of a key's duplicates in place; each
//! later file's `add` replaces the item with the same key, compared *exactly*,
//! and moves to the end; a `clear` empties it. The lookup then compares keys
//! ignoring case. So a `GlobalPackagesFolder` in a project's config does not
//! override a `globalPackagesFolder` in the user's: both stay, and the user's
//! comes first. Within one file, NuGet first drops each item equal, ignoring
//! case, to an earlier one in its element name followed by its attribute
//! values (so a second `clear` is dropped, and `key="ab" value="c"` is a
//! duplicate of `key="a" value="bc"`), then lets each `clear` truncate.
//!
//! # The domain
//!
//! Each layer NuGet reads has a positive domain, and anything outside it
//! declines ([`GlobalPackagesFolderDecline`]):
//!
//! - **Host.** Unix. On Windows NuGet finds the user folder through `APPDATA`.
//! - **Root.** An absolute, lexically normal path in UTF-8.
//! - **Environment.** The home variable that decides is an absolute,
//!   lexically normal path (and `HOME` a folder that can be read);
//!   `NUGET_PACKAGES`, if set non-empty, is absolute; on Linux
//!   `NUGET_COMMON_APPLICATION_DATA`, which moves the machine-wide folder, is
//!   absolute if set non-empty.
//! - **User config.** `<home>/.nuget/NuGet/NuGet.Config` is a regular file.
//!   Where there is none NuGet writes a default one, and throws where it
//!   cannot (a home that cannot be created or written), which is known only
//!   by writing.
//! - **Which files.** NuGet decides which spelling of `nuget.config` it loads
//!   from what it believes of the file system's case sensitivity, a belief it
//!   probes once per process. A folder holding a config file is admitted only
//!   where that belief cannot matter. On macOS every spelling must name one
//!   file (a case-insensitive volume): the file committed to is then the one
//!   NuGet loads, but its spelling (in [`GlobalPackagesFolder::config_files`]
//!   and [`FolderOrigin::Config`]) is `NuGet.Config` whatever NuGet believes,
//!   and is no claim. On Linux the spellings present must be distinct files,
//!   and either `NuGet.Config` is the only one, which NuGet loads under
//!   either belief, or NuGet's belief is proved 'sensitive': one of the
//!   all-lower-case and all-upper-case spellings of `<home>/.nuget` is not
//!   there, which alone makes NuGet's probe answer so. A spelling is present
//!   as NuGet's `File.Exists` says:
//!   anything that is not a directory, a link to nothing included, so a
//!   present spelling that is no regular file is loaded, and declines. In the
//!   two folders NuGet lists, every candidate (a
//!   regular file whose name ends in `.config` in any case) must end in
//!   `.config` or `.Config`, which both platforms' patterns match, must not be
//!   named `NuGet.Config` in any case, and must sort the same ignoring case as
//!   exactly; a symbolic link among them declines. The machine-wide folder
//!   holds at most one, since NuGet loads them in directory order.
//! - **Bytes.** UTF-8, with or without a byte order mark.
//! - **Declaration.** Absent, or `version="1.0"` with an `encoding` absent or
//!   `utf-8` and a `standalone` absent, `yes` or `no` (as for nuspecs:
//!   `System.Xml` throws on the rest).
//! - **Document.** What `roxmltree` parses with its default options (no DTD),
//!   with no namespace declaration anywhere.
//! - **Tree.** A root named `configuration` in any case, without attributes,
//!   whose sections' names and attribute values are ASCII. NuGet drops a
//!   section whose name and attribute values match an earlier one's ignoring
//!   case (so a `Config` section hides a later `config`), and throws on two
//!   left with one name; the first declines here.
//!   Sections other than `config` are not read: they cannot move the folder,
//!   only make NuGet fail to load the file, and then restore fails whatever
//!   folder it was handed. So what this module claims is conditional on
//!   NuGet's loading the settings at all.
//! - **The `config` section.** No attributes; children `add` (exactly a `key`
//!   and a `value`, spelt so, in either order) and `clear` (no attributes),
//!   each name in any case, holding no element and no text but whitespace. A
//!   key is printable ASCII and not all spaces (NuGet throws on a key that
//!   trims to nothing, and compares the rest untrimmed); a value is printable
//!   ASCII.
//! - **The value.** Every `%` pairs into a `%NAME%` that the environment sets
//!   (to non-empty UTF-8), and the expansion is empty or made of ASCII letters, digits,
//!   `-_./~+@,=` and inner spaces. That keeps clear of how .NET's `Uri`
//!   classifies a string as relative, which decides whether NuGet resolves it
//!   against its file at all.
//!
//! The folder is compared modulo a trailing separator: NuGet's default ends in
//! one and a configured value need not, and both name the same folder.
//!
//! # The file system
//!
//! Every query the loading makes goes through a [`SettingsFs`]:
//! [`global_packages_folder`] asks the host ([`HostFs`]), and
//! [`global_packages_folder_with`] asks the caller's, so that a caller that
//! records what an answer rests on (the LSP, which confirms it before reusing
//! the answer) sees every file, folder and absence the answer read.

use crate::dgspec::nuspec::{NuspecDecline, admitted_declaration};

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// The settings section holding the global packages folder.
pub const CONFIG_SECTION: &str = "config";

/// The key of the global packages folder in the [`CONFIG_SECTION`].
pub const GLOBAL_PACKAGES_FOLDER_KEY: &str = "globalPackagesFolder";

/// The environment variable that overrides every config file.
pub const NUGET_PACKAGES: &str = "NUGET_PACKAGES";

/// The spellings of a config file NuGet looks for in a folder of the walk on a
/// case-sensitive file system, in its order of preference.
pub const WALK_FILE_NAMES: [&str; 3] = ["nuget.config", "NuGet.config", "NuGet.Config"];

/// The name of the user config file, and of the walk's file on a
/// case-insensitive file system.
const DEFAULT_FILE_NAME: &str = "NuGet.Config";

/// The file-system queries loading NuGet's settings makes, answered by the
/// host ([`HostFs`]) or by a caller that records what it read.
pub trait SettingsFs {
    /// [`std::fs::metadata`]: what `path` names, following symlinks.
    fn metadata(&self, path: &Path) -> std::io::Result<Metadata>;
    /// [`std::fs::symlink_metadata`]: what `path` names, a symlink itself
    /// rather than what it points at: whether anything at all is at a path,
    /// a link that resolves to nothing included.
    fn link_metadata(&self, path: &Path) -> std::io::Result<Metadata>;
    /// The identity (device and inode) of the file `path` names, following
    /// symlinks, which tells two spellings of one file apart from two files.
    /// Asked only of spellings NuGet takes for config files (anything that is
    /// not a directory), and only where more than one is.
    fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)>;
    /// [`std::fs::read`], failing a path that names no regular file rather
    /// than opening it: a FIFO's open waits for a writer that may never come.
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
    /// [`std::fs::read_dir`], read to the end: each entry, or why it could
    /// not be read. The order is not significant.
    fn read_dir(&self, path: &Path) -> std::io::Result<Vec<std::io::Result<DirEntry>>>;
}

/// What [`SettingsFs::metadata`] answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub is_file: bool,
    pub is_dir: bool,
}

/// One entry of a directory [`SettingsFs::read_dir`] listed.
#[derive(Debug)]
pub struct DirEntry {
    pub name: OsString,
    /// The entry's own type, not following a symlink.
    pub kind: std::io::Result<EntryKind>,
}

/// A directory entry's own type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

/// The host's file system.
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

/// One item of a settings file's `config` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigItem {
    /// `<clear/>`.
    Clear,
    /// `<add key="…" value="…"/>`.
    Add { key: String, value: String },
}

/// What this module reads of one settings file: its `config` section, as
/// NuGet holds it once the file is parsed (duplicates dropped, `clear`s
/// applied).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SettingsFile {
    /// `None` when the file has no `config` section.
    pub config: Option<Vec<ConfigItem>>,
}

/// Why a settings file is outside the domain, by layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsFileDecline {
    /// The file could not be read.
    Unreadable(String),
    /// The bytes are not UTF-8.
    Bytes(String),
    /// The XML declaration is outside the domain; carries the declaration.
    Declaration(String),
    /// `roxmltree` rejected the document.
    Xml(String),
    /// A node outside the vocabulary.
    Vocabulary(String),
}

impl fmt::Display for SettingsFileDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingsFileDecline::Unreadable(error) => write!(f, "unreadable: {error}"),
            SettingsFileDecline::Bytes(error) => write!(f, "not UTF-8: {error}"),
            SettingsFileDecline::Declaration(declaration) => {
                write!(f, "XML declaration outside the domain: {declaration}")
            }
            SettingsFileDecline::Xml(error) => write!(f, "not well-formed XML: {error}"),
            SettingsFileDecline::Vocabulary(reason) => write!(f, "{reason}"),
        }
    }
}

/// Parse a settings file's bytes, or decline.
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
            return Err(vocabulary("a section outside ASCII"));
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

/// The element children of `node`, which holds no text but whitespace.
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

/// Printable ASCII: what a key or value may hold.
fn printable_ascii(text: &str) -> bool {
    text.bytes().all(|byte| (0x20..0x7f).contains(&byte))
}

/// The `config` section's items as NuGet's `SettingFactory.ParseChildren`
/// leaves them.
fn parse_config_section(
    section: roxmltree::Node<'_, '_>,
) -> Result<Vec<ConfigItem>, SettingsFileDecline> {
    let vocabulary = |reason: &str| SettingsFileDecline::Vocabulary(reason.to_owned());
    if section.attributes().len() != 0 {
        return Err(vocabulary("an attribute on the `config` section"));
    }
    // Each item with its identity for NuGet's duplicate check: the element
    // name NuGet gives it, then its attribute values in document order.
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
                return Err(vocabulary("a key outside the domain"));
            }
            if !printable_ascii(&value) {
                return Err(vocabulary("a value outside the domain"));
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

/// The merged `config` section of `files`, given most significant first, as
/// `Settings` computes it; `None` if no file has one.
pub fn merge_config<'a>(
    files: impl DoubleEndedIterator<Item = &'a SettingsFile>,
) -> Option<Vec<ConfigItem>> {
    let files: Vec<&SettingsFile> = files.collect();
    merge_tagged(&files).map(|section| section.into_iter().map(|(_, item)| item).collect())
}

/// [`merge_config`], each item tagged with the index in `files` of the file it
/// came from.
fn merge_tagged(files: &[&SettingsFile]) -> Option<Vec<(usize, ConfigItem)>> {
    let mut merged: Option<Vec<(usize, ConfigItem)>> = None;
    for (file, settings) in files.iter().enumerate().rev() {
        let Some(items) = &settings.config else {
            continue;
        };
        let tag = |item: &ConfigItem| (file, item.clone());
        let Some(section) = &mut merged else {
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

/// The `globalPackagesFolder` value of a merged `config` section, and the
/// index of the item holding it: the first `add` whose key matches ignoring
/// case.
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

/// `value` with each `%NAME%` replaced from `environment`, as .NET's
/// `Environment.ExpandEnvironmentVariables` scans it, or `None` when a name is
/// one this module does not look up (empty, or holding `=` or NUL) or names a
/// value that is empty or not UTF-8. An unset name is left in place, `%`s and
/// all. An empty value declines because the oracle cannot grade it: .NET's
/// `Environment.SetEnvironmentVariable` removes a variable set to empty.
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

/// Whether an expanded value is in the domain.
fn value_admitted(value: &str) -> bool {
    value.trim_matches(' ') == value
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./~+@,= ".contains(&byte))
}

/// `path` with `.` and `..` resolved and separators collapsed, as
/// `Path.GetFullPath` treats an absolute path on Unix (lexically).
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

/// The global packages folder, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalPackagesFolder {
    /// The folder, absolute and lexically normal, without a trailing
    /// separator.
    pub folder: PathBuf,
    /// Where it came from.
    pub origin: FolderOrigin,
    /// The config files NuGet loads, most significant first, as
    /// `ISettings.GetConfigFilePaths` lists them. The user config file is
    /// always among them: the model commits only where it exists.
    pub config_files: Vec<PathBuf>,
}

/// Where a [`GlobalPackagesFolder`] came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderOrigin {
    /// `NUGET_PACKAGES`.
    Environment,
    /// A `globalPackagesFolder` in this config file.
    Config { file: PathBuf },
    /// NuGet's default under the home folder (no `globalPackagesFolder`, or an
    /// empty one).
    Default,
}

/// Why [`global_packages_folder`] declined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalPackagesFolderDecline {
    /// NuGet locates the user folder on Windows through `APPDATA`, which is
    /// not modelled.
    WindowsHost,
    /// The root is not an absolute, lexically normal UTF-8 path.
    Root { root: PathBuf },
    /// The home variable that decides is empty or not an absolute, lexically
    /// normal path, or `HOME` names a folder that cannot be read, or neither
    /// is set.
    HomeUnknown,
    /// An environment variable NuGet reads holds a value outside the domain.
    Environment { name: &'static str },
    /// There is no user config, which NuGet then writes, and throws where it
    /// cannot: whether it can is known only by writing.
    UserConfigAbsent { file: PathBuf },
    /// Which config files NuGet loads from this folder depends on what it
    /// believes of the file system, or the folder could not be listed.
    Folder { folder: PathBuf },
    /// A config file NuGet loads is outside the domain, or unreadable.
    ConfigFile {
        file: PathBuf,
        decline: SettingsFileDecline,
    },
    /// The `globalPackagesFolder` value that decides is outside the domain.
    Value { file: PathBuf, value: String },
}

impl fmt::Display for GlobalPackagesFolderDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GlobalPackagesFolderDecline::WindowsHost => {
                write!(f, "the NuGet settings of a Windows host are not modelled")
            }
            GlobalPackagesFolderDecline::Root { root } => {
                write!(f, "{} is not an absolute, normal path", root.display())
            }
            GlobalPackagesFolderDecline::HomeUnknown => {
                write!(
                    f,
                    "the environment does not locate the home folder at an absolute, normal path"
                )
            }
            GlobalPackagesFolderDecline::Environment { name } => {
                write!(f, "{name} holds a value outside the modelled domain")
            }
            GlobalPackagesFolderDecline::UserConfigAbsent { file } => write!(
                f,
                "there is no user config {}, which NuGet would write",
                file.display()
            ),
            GlobalPackagesFolderDecline::Folder { folder } => write!(
                f,
                "which config files NuGet loads from {} cannot be predicted",
                folder.display()
            ),
            GlobalPackagesFolderDecline::ConfigFile { file, decline } => {
                write!(f, "the config file {}: {decline}", file.display())
            }
            GlobalPackagesFolderDecline::Value { file, value } => write!(
                f,
                "the globalPackagesFolder value {value:?} in {} is outside the modelled domain",
                file.display()
            ),
        }
    }
}

/// The home folder NuGet uses under `environment`, or `None` where it is not
/// an absolute path this function can name.
///
/// NuGet takes `DOTNET_CLI_HOME` verbatim if it is set (so a set but empty one
/// is the working folder, not unset), and otherwise asks .NET for the user
/// profile folder, which is `HOME` (or, when `HOME` is unset or empty, the
/// password database, which is not modelled) *if the process can read it*:
/// .NET answers the empty string for a folder it cannot, and NuGet then works
/// under the working folder.
pub fn nuget_home(environment: &BTreeMap<OsString, OsString>) -> Option<PathBuf> {
    nuget_home_with(environment, &HostFs)
}

/// [`nuget_home`], asking `fs`.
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

/// A config file NuGet loads, and the folder its relative values resolve
/// against.
struct ConfigFileRef {
    path: PathBuf,
    folder: PathBuf,
}

/// The global packages folder restore uses for a project in `root` that sets
/// no `RestorePackagesPath` and no `RestoreConfigFile`, under `environment`
/// (the environment restore runs in, exactly), or why it cannot be said. See
/// the module documentation for the domain.
pub fn global_packages_folder(
    root: &Path,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<GlobalPackagesFolder, GlobalPackagesFolderDecline> {
    global_packages_folder_with(root, environment, &HostFs)
}

/// [`global_packages_folder`], asking `fs` every query it makes.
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
    let Some(section) = merge_tagged(&parsed) else {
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
    if !value_admitted(&expanded) {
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
    let proved_sensitive = || *sensitive.get_or_init(|| proves_case_sensitive(home, fs));
    for folder in root.ancestors() {
        if let Some(path) = walk_config_file(folder, fs, Platform::host(), &proved_sensitive)? {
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

/// Whether .NET's `File.Exists` holds of `path`, which is how NuGet decides
/// that a spelling of the walk's config file is there: something is at the
/// path, following symlinks or, where that fails, the symlink itself, and it
/// is not a directory. So a FIFO, a socket, a device, a link to nothing and a
/// loop of links are each a config file to NuGet, which then opens it.
///
/// The entry's own type first, so that the common answers (nothing, a regular
/// file, a directory) take one query; only something else (a link, a FIFO) is
/// followed, since a link to a directory is not a file.
fn file_exists(path: &Path, fs: &dyn SettingsFs) -> bool {
    match fs.link_metadata(path) {
        Err(_) => false,
        Ok(entry) if entry.is_file => true,
        Ok(entry) if entry.is_dir => false,
        Ok(_) => !fs.metadata(path).is_ok_and(|target| target.is_dir),
    }
}

/// The platform whose NuGet loads the settings, as far as the walk's spelling
/// depends on it.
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

/// Whether NuGet's probe of the file system's case sensitivity is proved to
/// answer 'sensitive' for the NuGet home `home`.
///
/// NuGet believes the file system case-insensitive only where, for each of
/// three folders (the NuGet home `<home>/.nuget`, the temporary folder and
/// the working folder), `Directory.Exists` holds of both the
/// `ToLowerInvariant` and the `ToUpperInvariant` spelling of its full path.
/// So one spelling of `<home>/.nuget` that is not there decides the belief,
/// whatever the other two folders say. NuGet probes the nearest existing
/// ancestor of each folder; the model declines without a user config inside
/// `<home>/.nuget`, and for a home that is not lexically normal, so wherever
/// the belief matters that folder exists and is the one probed.
///
/// Only a not-found answer proves a spelling absent. A home that is not ASCII
/// is never proved: .NET's invariant casing differs from Rust's for some
/// letters.
fn proves_case_sensitive(home: &Path, fs: &dyn SettingsFs) -> bool {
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

/// The config file NuGet loads from `folder` in its walk up from the root,
/// on `platform`, where `proved_sensitive` says whether NuGet's belief about
/// the file system's case is proved 'sensitive' ([`proves_case_sensitive`]).
/// A spelling NuGet takes for one and that is no regular file is still the
/// one it loads: reading it then declines.
fn walk_config_file(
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
    // A spelling whose identity cannot be had cannot be said to be the same
    // file as the others, nor another one.
    let identities = || {
        present
            .iter()
            .map(|index| fs.identity(&folder.join(WALK_FILE_NAMES[*index])).ok())
            .collect::<Option<Vec<_>>>()
    };
    match walk_spelling(platform, &present, identities, proved_sensitive) {
        Some(name) => Ok(Some(folder.join(name))),
        None => Err(GlobalPackagesFolderDecline::Folder {
            folder: folder.to_owned(),
        }),
    }
}

/// The spelling NuGet loads from a folder of the walk, whatever it believes
/// of the file system's case sensitivity, or `None` where that belief
/// decides. `present` holds the indices into [`WALK_FILE_NAMES`] of the
/// spellings NuGet takes for a config file there, at least one,
/// `identities` answers with the identity of each in that order, or `None`
/// where one cannot be had, and `proved_sensitive` whether NuGet's belief is
/// proved 'sensitive'. Each is asked only where the answer needs it.
fn walk_spelling(
    platform: Platform,
    present: &[usize],
    identities: impl FnOnce() -> Option<Vec<(u64, u64)>>,
    proved_sensitive: impl FnOnce() -> bool,
) -> Option<&'static str> {
    if platform == Platform::MacOs {
        // NuGet believes a macOS volume case-insensitive and looks for
        // `NuGet.Config` alone; that agrees with every belief only where all
        // three spellings name one file.
        if present.len() != WALK_FILE_NAMES.len() {
            return None;
        }
        let identities = identities()?;
        identities
            .windows(2)
            .all(|pair| pair[0] == pair[1])
            .then_some(DEFAULT_FILE_NAME)
    } else {
        // A NuGet that believes the volume case-sensitive takes the first
        // spelling present; one that believes it case-insensitive looks for
        // `NuGet.Config` alone. They agree where that is the only spelling
        // present, and otherwise the belief must be proved 'sensitive'.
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

/// The names of the config files NuGet loads from a folder it lists (the
/// user's `config` folder, the machine-wide folder), in its order, or a
/// decline where that order or set depends on the platform's case rules.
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

/// The machine-wide config folder: `NuGet/Config` under the common application
/// data folder, which on Linux `NUGET_COMMON_APPLICATION_DATA` moves.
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
        assert_eq!(merge_tagged(&[&project, &user]).unwrap()[0].0, 1);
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

    /// What NuGet believes of the file system's case.
    #[derive(Clone, Copy, Debug)]
    enum Belief {
        Sensitive,
        Insensitive,
    }

    /// The spelling a NuGet of `belief` loads from a folder whose spellings
    /// are `files` (absent, 0, or one of three files), as its source reads:
    /// under 'insensitive' `NuGet.Config` if it is there, and otherwise the
    /// first spelling present.
    fn nuget_loads(belief: Belief, files: [usize; 3]) -> Option<&'static str> {
        match belief {
            Belief::Insensitive => (files[2] != 0).then_some(DEFAULT_FILE_NAME),
            Belief::Sensitive => (0..3)
                .find(|index| files[*index] != 0)
                .map(|index| WALK_FILE_NAMES[index]),
        }
    }

    /// Every folder of the walk, as the spellings present in it and which of
    /// them name one file, on both platforms, with NuGet's belief proved
    /// 'sensitive' or not. A commit must be what NuGet loads under every
    /// belief the facts leave open. Beyond that, the model commits only
    /// inside its stated domain: on macOS all three spellings name one file,
    /// and it is `NuGet.Config` (whose spelling is no claim); on Linux no two
    /// spellings present name one file, and either `NuGet.Config` is the only
    /// one or the belief is proved.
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
                    let got = walk_spelling(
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
                    let blind = walk_spelling(platform, &present, || None, || proved);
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

/// The walk under NuGet's belief about case, through a fake file system,
/// so that the home's spellings can be what no test host's are. Linux only:
/// the machine-wide folder and the walk's platform are the host's.
#[cfg(all(test, target_os = "linux"))]
mod case_belief_tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A file system of directories and files at exact paths; everything
    /// else is not found. Every query is logged.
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

    /// A home, every spelling of `<home>/.nuget` in `nuget_spellings` as a
    /// directory, the user config, an empty machine-wide folder, and the
    /// project folder `/cs/project` holding `walk` (name, contents).
    fn world(home: &str, nuget_spellings: &[&str], walk: &[(&str, Vec<u8>)]) -> FakeFs {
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

    /// Every case-spelling of `/ci/home/.nuget` answers as a directory, so a
    /// NuGet whose temporary and working folders are on that volume too
    /// believes it case-insensitive and loads `NuGet.Config` alone, while
    /// one that believes it sensitive loads `nuget.config`: the folder
    /// declines.
    #[test]
    fn distinct_spellings_under_an_unproved_belief_decline() {
        let fs = world(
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

    /// The ordinary Linux host: `/HOME/U/.NUGET` is not there, so NuGet
    /// believes the volume sensitive and loads the first spelling present.
    /// The probe asked is the one that proved it, and it is asked once
    /// however many folders of the walk need it.
    #[test]
    fn a_lone_lower_case_spelling_commits_where_the_belief_is_proved() {
        let mut fs = world(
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

    /// A home that is not lexically normal declines. Under `/s/X/../home`,
    /// with `/s/X` a link to `/t/deep`, the kernel finds the user config
    /// through the link, at `/t/home`, while NuGet takes the full path of the
    /// home by its text, `/s/home`: the user config it opens is another
    /// file, and where `/s/home/.nuget` is not there it probes the case of
    /// `/s` instead, which may answer 'insensitive'. The fake file system
    /// answers for the unnormalised spellings as the kernel would through
    /// the link, and nothing under `/s/home`.
    #[test]
    fn a_home_that_is_not_lexically_normal_declines() {
        let home = "/s/X/../home";
        let fs = world(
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

    /// Where both spellings of the home's `.nuget` answer, a lone
    /// `nuget.config` still declines: a NuGet that believes the volume
    /// insensitive loads no file from the folder.
    #[test]
    fn a_lone_lower_case_spelling_under_an_unproved_belief_declines() {
        let fs = world(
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

    /// A lone `NuGet.Config` is what NuGet loads under either belief, so it
    /// commits without the probe.
    #[test]
    fn a_lone_default_spelling_commits_without_the_probe() {
        let fs = world(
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

    /// A home that is not ASCII is never proved sensitive, even where one
    /// spelling is plainly missing: .NET's casing of it is not Rust's.
    #[test]
    fn a_home_that_is_not_ascii_is_not_proved() {
        let fs = world(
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

    /// Where there is no user config NuGet writes one, and throws where it
    /// cannot: the model, which does not write, declines rather than commit
    /// to the folder of a default it cannot know NuGet wrote. The home is a
    /// folder of the test's own that is not there, so that nothing of the
    /// host's decides what the model finds at it.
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

    /// The host's read of a settings file that is a FIFO, or a link to one,
    /// fails without opening it, which would wait for a writer. Run under a
    /// deadline, so that an open fails the test rather than hangs it.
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

    /// NuGet asks `File.Exists` of each spelling of the walk's config file,
    /// which holds of anything at the path that is not a directory, a link
    /// that resolves to nothing included, and then loads the file: it waits
    /// on a FIFO for a writer, and throws on a loop of links. So a folder
    /// whose config file is such a thing is not a folder with no config
    /// file: the walk declines the folder, or names the file, whose read
    /// then declines. Asked of the walk alone, so that no config file of the
    /// host's, above the temporary directory or machine-wide, has a say.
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
                let loaded = walk_config_file(&folder, &HostFs, Platform::host(), &|| false)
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
