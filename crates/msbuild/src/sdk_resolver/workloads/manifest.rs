//! Whether the workload resolver loads a set of resolved manifests without
//! throwing, and the packs it composes from them.
//!
//! The auto-import locator asks the workload resolver for installed SDK packs,
//! and that first reads every resolved `WorkloadManifest.json`
//! (`WorkloadManifestReader`, a hand-written reader that throws on any key or
//! value outside its grammar), with the localization catalog for the process's
//! UI culture, and then composes them (`WorkloadResolver.ComposeWorkloadManifests`,
//! which throws on a workload or pack two manifests define, and on a
//! `depends-on` it cannot meet). Any throw fails the resolution, so an
//! answer is exact only where none can happen.
//!
//! [`load_manifests`] certifies a strict subset of what loads, and
//! declines everything else: a document the strict JSON reader refuses
//! (trailing commas and comments, which real manifests carry, are read as the
//! reference reads them), an
//! integer `version`, an id outside plain ASCII path components, a version
//! outside the plain spellings, a kind outside the named ones. Within the
//! subset each rule is the reference's, transcribed from dotnet/sdk
//! (`WorkloadManifestReader.cs`, `WorkloadManifestReader.Localization.cs`,
//! `WorkloadResolver.cs`); `workload_locator_diff` holds it to the resolver.

use std::path::{Path, PathBuf};

use super::super::global_json::{JsonValue, parse_streamed_json, parse_strict_json};
use super::{is_plain_release_version, unsupported};
use crate::SdkResolveError;
use crate::dotnet_io;
use crate::observed::{self, Observer};

/// A resolved manifest: the id the provider names it by (its directory's
/// name, or the known-list id that found it) and its directory.
pub(super) struct Resolved<'a> {
    pub(super) id: &'a str,
    pub(super) directory: &'a Path,
}

/// What composition reads of one manifest.
struct Facts {
    version: String,
    /// The workloads it defines, each with whether it is concrete and of the
    /// `dev` kind (so needs a description), and its description.
    workloads: Vec<(String, Option<String>)>,
    /// The packs it defines, in document order.
    packs: Vec<Pack>,
    depends_on: Vec<(String, String)>,
}

/// `WorkloadPackKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PackKind {
    Sdk,
    Framework,
    Library,
    Template,
    Tool,
}

/// One pack a manifest defines (`ReadWorkloadPack`).
#[derive(Clone, Debug)]
pub(super) struct Pack {
    /// The id as the manifest spells it, which the pack path keeps.
    pub(super) id: String,
    pub(super) version: String,
    pub(super) kind: PackKind,
    /// `alias-to`: runtime identifier to the pack id it stands for there, in
    /// document order, keys distinct. Empty when absent, as an empty map is to
    /// `WorkloadPack.IsAlias`.
    pub(super) alias_to: Vec<(String, String)>,
}

impl Pack {
    /// `WorkloadResolver.ResolveId`: a pack that is no alias is its own id;
    /// an alias is the target of the first of `runtime_identifiers` its map
    /// names (an ordinal lookup), or nothing, when it names none.
    pub(super) fn resolved_id(&self, runtime_identifiers: &[String]) -> Option<&str> {
        if self.alias_to.is_empty() {
            return Some(&self.id);
        }
        runtime_identifiers.iter().find_map(|rid| {
            self.alias_to
                .iter()
                .find(|(key, _)| key == rid)
                .map(|(_, target)| target.as_str())
        })
    }
}

/// Every pack of `manifests`, in the order the workload resolver composes
/// them (`ComposeWorkloadManifests` fills a dictionary manifest by manifest,
/// each manifest's packs in document order, and nothing is removed from it, so
/// its enumeration is that insertion order), or the decline unless the
/// workload resolver certainly loads `manifests`.
pub(super) fn load_manifests(
    manifests: &[Resolved<'_>],
    observer: &Observer,
) -> Result<Vec<Pack>, SdkResolveError> {
    let mut all: Vec<(&Resolved<'_>, Facts)> = Vec::new();
    for manifest in manifests {
        let path = manifest.directory.join("WorkloadManifest.json");
        let decline = |why: &str| {
            Err(unsupported(format!(
                "the workload resolver may fail to load {} ({why})",
                path.display()
            )))
        };
        let Ok(text) = observed::read_to_string(observer, &path) else {
            return decline("unreadable or not UTF-8");
        };
        let facts = match read_manifest(&text) {
            Ok(facts) => facts,
            Err(why) => return decline(why),
        };
        for catalog in localization_catalogs(manifest.directory, observer)? {
            // A catalog replaces each workload's description it names; a
            // concrete `dev` workload whose description ends up empty throws.
            for (workload, description) in &facts.workloads {
                let key = format!("workloads/{workload}/description");
                if description.is_some()
                    && catalog
                        .iter()
                        .any(|(name, value)| *name == key && value.is_empty())
                {
                    return decline("a localization catalog empties a description");
                }
            }
        }
        all.push((manifest, facts));
    }
    compose(&all)?;
    Ok(all.into_iter().flat_map(|(_, facts)| facts.packs).collect())
}

/// The entries of every localization catalog in `{directory}/localize` that a
/// UI culture could select (`WorkloadManifest.{culture}.json`), each read as
/// the reader reads it: the culture is the build process's, which we cannot
/// see, so every candidate must load.
fn localization_catalogs(
    directory: &Path,
    observer: &Observer,
) -> Result<Vec<Vec<(String, String)>>, SdkResolveError> {
    let localize = directory.join("localize");
    let entries = match observed::read_dir(observer, &localize) {
        Ok(entries) => entries,
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(err) => {
            return Err(unsupported(format!(
                "cannot enumerate {}: {err}",
                localize.display()
            )));
        }
    };
    let mut catalogs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            unsupported(format!("cannot enumerate {}: {err}", localize.display()))
        })?;
        let Some(name) = entry.name.to_str() else {
            return Err(unsupported(format!(
                "a localization entry with a non-UTF-8 name in {}",
                localize.display()
            )));
        };
        let lower = name.to_ascii_lowercase();
        if !(lower.starts_with("workloadmanifest.") && lower.ends_with(".json")) {
            continue;
        }
        let path: PathBuf = entry.path;
        // The catalog lookup asks CLR `File.Exists`, so a directory is passed
        // over; anything else it finds is opened.
        if !dotnet_io::file_exists(observer, &path) {
            continue;
        }
        let catalog = observed::is_file(observer, &path)
            .then(|| observed::read_to_string(observer, &path).ok())
            .flatten()
            .and_then(|text| read_catalog(&text))
            .filter(|entries| {
                // `ReadStringDictionary` throws on a key it has already read.
                entries
                    .iter()
                    .enumerate()
                    .all(|(i, (key, _))| entries[..i].iter().all(|(seen, _)| seen != key))
            });
        match catalog {
            Some(catalog) => catalogs.push(catalog),
            None => {
                return Err(unsupported(format!(
                    "the workload resolver may fail to load the localization catalog {}",
                    path.display()
                )));
            }
        }
    }
    Ok(catalogs)
}

/// `ReadLocalizationCatalog` over `text`: an object of strings, read with
/// trailing commas allowed, as the manifest is, and by the same reader
/// ([`parse_streamed_json`]); one holding a comment declines.
fn read_catalog(text: &str) -> Option<Vec<(String, String)>> {
    parse_streamed_json(text)?;
    let JsonValue::Object(entries) = parse_strict_json(text, true)? else {
        return None;
    };
    entries
        .into_iter()
        .map(|(key, value)| match value {
            JsonValue::String(value) => Some((key, value)),
            _ => None,
        })
        .collect()
}

/// `ComposeWorkloadManifests`: every `depends-on` met, and no workload or pack
/// defined twice.
fn compose(all: &[(&Resolved<'_>, Facts)]) -> Result<(), SdkResolveError> {
    let decline = |why: String| {
        Err(unsupported(format!(
            "workload manifests may not compose: {why}"
        )))
    };
    let mut workloads: Vec<String> = Vec::new();
    let mut packs: Vec<String> = Vec::new();
    for (manifest, facts) in all {
        for (dependency, version) in &facts.depends_on {
            let Some((_, found)) = all
                .iter()
                .find(|(other, _)| other.id.eq_ignore_ascii_case(dependency))
            else {
                return decline(format!("{} depends on missing {dependency}", manifest.id));
            };
            // Both spellings are plain (`read_manifest` admits no other).
            if fx_compare(version, &found.version) == std::cmp::Ordering::Greater {
                return decline(format!("{} needs {dependency} {version}", manifest.id));
            }
        }
        for (workload, _) in &facts.workloads {
            let key = workload.to_ascii_lowercase();
            if workloads.contains(&key) {
                return decline(format!("workload {workload} is defined twice"));
            }
            workloads.push(key);
        }
        for pack in &facts.packs {
            let key = pack.id.to_ascii_lowercase();
            if packs.contains(&key) {
                return decline(format!("pack {} is defined twice", pack.id));
            }
            packs.push(key);
        }
    }
    Ok(())
}

/// `FXVersion.Compare` of two plain version spellings
/// (`is_plain_release_version`), transcribed: the numeric core compared
/// part by part, a release above any prerelease, and two prereleases
/// compared from their first differing character, by the identifiers it
/// falls in (both `int.TryParse`-numeric: numerically; one numeric: it is
/// lower; neither: by that character).
fn fx_compare(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let split = |v: &str| -> (Vec<u64>, String) {
        let (core, pre) = match v.split_once('-') {
            Some((core, pre)) => (core, format!("-{pre}")),
            None => (v, String::new()),
        };
        let core = core.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        (core, pre)
    };
    let ((core_a, pre_a), (core_b, pre_b)) = (split(a), split(b));
    match core_a.cmp(&core_b) {
        Ordering::Equal => {}
        other => return other,
    }
    match (pre_a.is_empty(), pre_b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let (sa, sb) = (pre_a.as_bytes(), pre_b.as_bytes());
    let at = |s: &[u8], i: usize| s.get(i).copied().unwrap_or(0);
    // `GetId`: from `start` up to the next `.` or the end.
    let id = |s: &[u8], start: usize| -> String {
        let end = s[start..]
            .iter()
            .position(|&c| c == b'.')
            .map_or(s.len(), |p| start + p);
        String::from_utf8_lossy(&s[start..end]).into_owned()
    };
    // `int.TryParse` of an identifier, which has no whitespace: a sign, then
    // digits, within `int`.
    let number = |s: &str| -> Option<i64> {
        let digits = s.strip_prefix('-').unwrap_or(s);
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<i64>().ok().filter(|n| i32::try_from(*n).is_ok())
    };
    let mut start = 1;
    let mut i = 1;
    loop {
        let (ca, cb) = (at(sa, i), at(sb, i));
        if ca != cb {
            if ca == 0 && cb == b'.' {
                return Ordering::Less;
            }
            if cb == 0 && ca == b'.' {
                return Ordering::Greater;
            }
            let (ia, ib) = (id(sa, start), id(sb, start));
            return match (number(&ia), number(&ib)) {
                (Some(x), Some(y)) => {
                    if x > y {
                        Ordering::Greater
                    } else {
                        Ordering::Less
                    }
                }
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => {
                    if ca > cb {
                        Ordering::Greater
                    } else {
                        Ordering::Less
                    }
                }
            };
        }
        if ca == 0 {
            return Ordering::Equal;
        }
        if ca == b'.' {
            start = i + 1;
        }
        i += 1;
    }
}

/// A workload or pack id `PathComponentUtilities.IsValidPathComponent`
/// certainly accepts: plain ASCII, no separators, not `.` or `..`.
fn is_id(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

/// Which of `names` (ASCII, matched as `OrdinalIgnoreCase` matches them) `key`
/// is, or `None` for a key the reader throws on.
fn which<'n>(key: &str, names: &[&'n str]) -> Option<&'n str> {
    names
        .iter()
        .copied()
        .find(|name| key.eq_ignore_ascii_case(name))
}

/// The entries of `value` if it is an object whose keys `which` all names,
/// none twice: the reader throws on an unknown key and on a known one read
/// again.
fn fields<'v>(
    value: &'v JsonValue,
    names: &[&'static str],
) -> Result<Vec<(&'static str, &'v JsonValue)>, &'static str> {
    let JsonValue::Object(entries) = value else {
        return Err("expected an object");
    };
    let mut out: Vec<(&'static str, &'v JsonValue)> = Vec::new();
    for (key, value) in entries {
        let Some(name) = which(key, names) else {
            return Err("an unknown key");
        };
        if out.iter().any(|(seen, _)| *seen == name) {
            return Err("a key read twice");
        }
        out.push((name, value));
    }
    Ok(out)
}

fn string(value: &JsonValue) -> Result<&str, &'static str> {
    match value {
        JsonValue::String(s) => Ok(s),
        _ => Err("expected a string"),
    }
}

fn id_array(value: &JsonValue) -> Result<(), &'static str> {
    let JsonValue::Array(items) = value else {
        return Err("expected an array");
    };
    for item in items {
        if !is_id(string(item)?) {
            return Err("an id we do not certify");
        }
    }
    Ok(())
}

/// An object of distinct keys whose values are strings `check` accepts:
/// `ReadDependsOn`, `ReadStringDictionary`.
fn string_map(
    value: &JsonValue,
    case_insensitive_keys: bool,
    check: impl Fn(&str) -> bool,
) -> Result<Vec<(&str, &str)>, &'static str> {
    let JsonValue::Object(entries) = value else {
        return Err("expected an object");
    };
    let mut out: Vec<(&str, &str)> = Vec::new();
    for (key, value) in entries {
        let value = string(value)?;
        if !check(value) {
            return Err("a value we do not certify");
        }
        let repeated = out.iter().any(|(seen, _)| {
            if case_insensitive_keys {
                seen.eq_ignore_ascii_case(key)
            } else {
                seen == key
            }
        });
        if repeated || (case_insensitive_keys && !key.is_ascii()) {
            return Err("a key read twice, or one we cannot fold");
        }
        out.push((key, value));
    }
    Ok(out)
}

/// `WorkloadManifestReader.ReadWorkloadManifest` over `text`, within the
/// certified subset.
fn read_manifest(text: &str) -> Result<Facts, &'static str> {
    let document = parse_streamed_json(text).ok_or("not JSON the strict reader accepts")?;
    let top = fields(
        &document,
        &[
            "version",
            "description",
            "depends-on",
            "workloads",
            "packs",
            "data",
        ],
    )?;
    let mut facts = Facts {
        version: String::new(),
        workloads: Vec::new(),
        packs: Vec::new(),
        depends_on: Vec::new(),
    };
    let mut has_version = false;
    for (name, value) in top {
        match name {
            "version" => {
                // An integer is read too, but not certified.
                let version = string(value)?;
                if !is_plain_release_version(version) {
                    return Err("a manifest version we do not certify");
                }
                facts.version = version.to_owned();
                has_version = true;
            }
            "description" => {
                string(value)?;
            }
            "depends-on" => {
                facts.depends_on = string_map(value, true, is_plain_release_version)?
                    .into_iter()
                    .map(|(id, version)| (id.to_owned(), version.to_owned()))
                    .collect();
            }
            "workloads" => {
                let JsonValue::Object(entries) = value else {
                    return Err("expected an object");
                };
                for (id, definition) in entries {
                    if !is_id(id) {
                        return Err("a workload id we do not certify");
                    }
                    if facts
                        .workloads
                        .iter()
                        .any(|(seen, _)| seen.eq_ignore_ascii_case(id))
                    {
                        return Err("a workload defined twice");
                    }
                    let needs_description = read_workload(definition)?;
                    facts.workloads.push((id.clone(), needs_description));
                }
            }
            "packs" => {
                let JsonValue::Object(entries) = value else {
                    return Err("expected an object");
                };
                for (id, pack) in entries {
                    if !is_id(id) {
                        return Err("a pack id we do not certify");
                    }
                    if facts
                        .packs
                        .iter()
                        .any(|seen| seen.id.eq_ignore_ascii_case(id))
                    {
                        return Err("a pack defined twice");
                    }
                    facts.packs.push(read_pack(id, pack)?);
                }
            }
            // Skipped whatever it holds.
            "data" => {}
            _ => unreachable!("`fields` admits only the names it is given"),
        }
    }
    if !has_version {
        return Err("no version");
    }
    Ok(facts)
}

/// `ReadWorkloadDefinition`: `Some(description)` for a concrete workload whose
/// `kind` is `dev`, which must have a non-empty one, and `None` for any other.
/// A workload with no `kind` is a `dev` one, but the reader asks for a
/// description only where the key names it.
fn read_workload(value: &JsonValue) -> Result<Option<String>, &'static str> {
    let entries = fields(
        value,
        &[
            "description",
            "kind",
            "abstract",
            "packs",
            "extends",
            "platforms",
            "replace-with",
        ],
    )?;
    let mut description = None;
    let mut is_abstract = false;
    let mut dev = false;
    for (name, value) in entries {
        match name {
            "description" => description = Some(string(value)?.to_owned()),
            "kind" => match which(string(value)?, &["dev", "build"]) {
                Some("dev") => dev = true,
                Some(_) => dev = false,
                None => return Err("a workload kind we do not certify"),
            },
            "abstract" => match value {
                JsonValue::Bool(b) => is_abstract = *b,
                _ => return Err("expected a bool"),
            },
            "packs" | "extends" => id_array(value)?,
            "platforms" => {
                let JsonValue::Array(items) = value else {
                    return Err("expected an array");
                };
                for item in items {
                    string(item)?;
                }
            }
            // A redirect throws `NotImplementedException`.
            "replace-with" => return Err("a workload redirect"),
            _ => unreachable!("`fields` admits only the names it is given"),
        }
    }
    if !is_abstract && dev {
        match description {
            Some(d) if !d.is_empty() => Ok(Some(d)),
            _ => Err("a concrete dev workload without a description"),
        }
    } else {
        Ok(None)
    }
}

/// `ReadWorkloadPack` of the pack `id`. The kind is `Enum.TryParse`'s,
/// ignoring case, of a name alone (it also takes numbers and lists of names,
/// which are not certified).
fn read_pack(id: &str, value: &JsonValue) -> Result<Pack, &'static str> {
    let entries = fields(value, &["version", "kind", "alias-to"])?;
    let (mut version, mut kind, mut alias_to) = (None, None, Vec::new());
    for (name, value) in entries {
        match name {
            "version" => version = Some(string(value)?.to_owned()),
            "kind" => {
                kind = Some(
                    match which(
                        string(value)?,
                        &["sdk", "framework", "library", "template", "tool"],
                    ) {
                        Some("sdk") => PackKind::Sdk,
                        Some("framework") => PackKind::Framework,
                        Some("library") => PackKind::Library,
                        Some("template") => PackKind::Template,
                        Some(_) => PackKind::Tool,
                        None => return Err("a pack kind we do not certify"),
                    },
                );
            }
            "alias-to" => {
                alias_to = string_map(value, false, is_id)?
                    .into_iter()
                    .map(|(key, target)| (key.to_owned(), target.to_owned()))
                    .collect();
            }
            _ => unreachable!("`fields` admits only the names it is given"),
        }
    }
    match (version, kind) {
        (Some(version), Some(kind)) => Ok(Pack {
            id: id.to_owned(),
            version,
            kind,
            alias_to,
        }),
        _ => Err("a pack without a version or a kind"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn fx_versions_compare_from_the_first_differing_character() {
        // `workload_locator_diff` grades these against the resolver; here the
        // orders a whole-identifier comparison would get wrong are pinned.
        assert_eq!(fx_compare("1.0.0", "1.0.0-rc.1"), Ordering::Greater);
        assert_eq!(fx_compare("1.0.0-rc.2", "1.0.0-rc.10"), Ordering::Less);
        assert_eq!(fx_compare("1.0.0-rc.1", "1.0.0-rc.a"), Ordering::Less);
        assert_eq!(fx_compare("1.0.0-rc", "1.0.0-rc.1"), Ordering::Less);
        // `-` sorts before `.`, though `a-b` is the longer identifier.
        assert_eq!(fx_compare("1.0.0-a-b", "1.0.0-a.b"), Ordering::Less);
        // `int.TryParse` reads `-1` as a number.
        assert_eq!(fx_compare("1.0.0-x.-1", "1.0.0-x.a"), Ordering::Less);
        assert_eq!(fx_compare("1.0.0-x.-10", "1.0.0-x.-1"), Ordering::Less);
        assert_eq!(fx_compare("2.0.0-rc.1", "2.0.0-rc.1"), Ordering::Equal);
    }

    #[test]
    fn a_manifest_is_certified_only_within_the_reader_s_grammar() {
        let loads = |text: &str| read_manifest(text).is_ok();
        assert!(loads(r#"{"version": "1.0.0"}"#));
        assert!(loads(r#"{"Version": "1.0.0", "data": [1, {"x": null}],}"#));
        assert!(loads(
            r#"{"version": "1.0.0", "workloads": {"w": {"packs": []}}, "packs": {"p": {"version": "1", "kind": "SDK"}}}"#
        ));
        assert!(!loads(
            r#"{"version": "1.0.0", "workloads": {"w": {"kind": "dev"}}}"#
        ));
        assert!(!loads(r#"{"version": "1.0.0", "other": 1}"#));
        assert!(!loads(r#"{"version": "1.0.0", "VERSION": "1.0.0"}"#));
        assert!(!loads(r#"{"version": 1}"#));
        assert!(loads(r#"{"version": "1.0.0" /* c */}"#));
        assert!(!loads(r#"{"version" /* c */: "1.0.0"}"#));
        assert!(!loads("{\"version\" // c\n /**/ \n: \"1.0.0\"}"));
        // At most 1024 bytes from the end of one token to the end of the next,
        // whatever fills them: `,` and `"data"` are 7 of these.
        let filled = |filler: String| format!("{{\"version\": \"1.0.0\",{filler}\"data\": 1}}");
        let spaces = |n: usize| " ".repeat(n);
        let block = |n: usize| format!("/*{}*/", "c".repeat(n - 4));
        let line = |n: usize| format!("//{}\n", "c".repeat(n - 3));
        for filler in [
            &spaces as &dyn Fn(usize) -> String,
            &block,
            &line,
            &|n: usize| block(500) + &block(n - 500),
            &|n: usize| block(300) + &spaces(200) + &line(n - 500),
        ] {
            assert!(loads(&filled(filler(1017))));
            assert!(!loads(&filled(filler(1018))));
        }
        let valued = |value: String| format!("{{\"version\": \"1.0.0\",\"data\":{value}}}");
        for value in [
            &(|n: usize| format!("\"{}\"", "d".repeat(n - 2))) as &dyn Fn(usize) -> String,
            &|n: usize| "1".repeat(n),
        ] {
            assert!(loads(&valued(value(1023))));
            assert!(!loads(&valued(value(1024))));
        }
        assert!(!loads(
            r#"{"version": "1.0.0", "packs": {"p": {"version": "1"}}}"#
        ));
        assert!(!loads(
            r#"{"version": "1.0.0", "workloads": {"w": {"replace-with": "v"}}}"#
        ));
        assert!(!loads(
            r#"{"version": "1.0.0", "workloads": {"w": {}, "W": {}}}"#
        ));
    }
}
