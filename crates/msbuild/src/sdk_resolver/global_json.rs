//! Find and read `global.json`.
//!
//! The `sdk` object controls which .NET SDK runs the build. The separate
//! `msbuild-sdks` map can specify the versions of project SDKs restored
//! from NuGet. The workload resolver also reads settings from this file,
//! but uses different parsing rules.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::SdkVersion;
use super::version_spec::{RollForward, VersionSpec};
use crate::observed::{self, Observer};

/// The SDK settings read from a `global.json` file. See [`parse_global_json`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlobalJson {
    /// Which .NET SDK to use. A missing or null `sdk` gives `None`. An empty
    /// object gives `Some` with no explicit settings.
    pub sdk: Option<GlobalJsonSettings>,
    /// Exact NuGet package versions by project SDK name, in name order.
    /// Missing, null and empty maps all give an empty result.
    pub msbuild_sdks: BTreeMap<String, SdkVersion>,
    /// What the workload resolver can use from this file. Check this separately
    /// even when the other settings parsed successfully.
    pub workloads: GlobalJsonWorkloads,
}

/// One .NET installation to search for an SDK, in the order given by
/// `sdk.paths` in `global.json`. For example, `[".dotnet", "$host$"]`
/// searches a local installation before the one containing the .NET host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkPathEntry {
    /// The exact string `"$host$"`. Use the installation containing the host.
    Host,
    /// Any other string, including an absolute path. Resolve relative
    /// paths against the directory containing `global.json`. An empty
    /// string names that directory itself.
    Relative(String),
}

/// Settings from the `sdk` object in `global.json`. Missing and null fields
/// give `None`. Use [`Self::into_spec`] to apply host defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GlobalJsonSettings {
    /// The requested .NET SDK version.
    pub version: Option<SdkVersion>,
    /// How to choose among eligible installed versions.
    pub roll_forward: Option<RollForward>,
    /// Whether the file explicitly permits or excludes prerelease versions.
    pub allow_prerelease: Option<bool>,
    /// The installation directories to search. `None` means to use the host
    /// installation alone. An explicit empty list leaves nowhere to search.
    pub paths: Option<Vec<SdkPathEntry>>,
}

impl GlobalJsonSettings {
    /// Build a version requirement using the host's prerelease setting
    /// when `sdk.allowPrerelease` is absent. An explicit prerelease version
    /// always allows prereleases.
    ///
    /// With a version, the default policy is [`RollForward::Patch`]. Without
    /// one, this returns [`VersionSpec::any_version`]. Save [`Self::paths`]
    /// before calling this method if you also need the search directories.
    pub fn into_spec(self, host_default_allow_prerelease: bool) -> VersionSpec {
        let allow_prerelease = self
            .allow_prerelease
            .unwrap_or(host_default_allow_prerelease);
        match self.version {
            Some(v) => VersionSpec::with_version(
                v,
                self.roll_forward.unwrap_or(RollForward::Patch),
                allow_prerelease,
            ),
            None => VersionSpec::any_version(allow_prerelease),
        }
    }
}

/// Why [`parse_global_json`] couldn't interpret a file. Some errors describe
/// limits of this parser. The .NET host may accept the same input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalJsonError {
    /// The document couldn't be parsed. `position` is an approximate byte
    /// offset and may differ from the original offset after removing comments.
    Syntax { message: String, position: usize },
    /// The resolver can't safely select an SDK for this `sdk.version`.
    /// It supports `major.minor.patch` with an optional `-prerelease` suffix.
    /// The patch must be at least 100. All numbers must be unsigned ASCII
    /// decimal values at most `i32::MAX` without leading zeroes.
    ///
    /// Separate prerelease identifiers with dots. Each must contain at least
    /// one lowercase ASCII letter, digit or hyphen and no other characters.
    /// A digits-only identifier follows the same rules as the other numbers.
    /// [`SdkVersion::parse`] accepts a wider range of version strings.
    UnmodelledVersion(String),
    /// The value of `sdk.rollForward` didn't match any [`RollForward`]
    /// policy, even ignoring case.
    InvalidRollForward(String),
    /// The file sets `sdk.rollForward` without specifying `sdk.version`.
    /// Only `latestMajor` works without a version.
    RollForwardRequiresVersion(RollForward),
    /// A field had the wrong JSON type. For example, `sdk.allowPrerelease`
    /// must be a boolean when specified.
    InvalidType {
        field: &'static str,
        expected: &'static str,
    },
    /// The `msbuild-sdks` entry for `name` must be a version string.
    InvalidMsBuildSdksEntryType {
        name: String,
        expected: &'static str,
    },
    /// [`SdkVersion::parse`] couldn't read the package version for `name`.
    InvalidMsBuildSdkVersion { name: String, value: String },
}

impl std::fmt::Display for GlobalJsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GlobalJsonError::Syntax { message, position } => {
                write!(f, "{message} (byte position {position})")
            }
            GlobalJsonError::UnmodelledVersion(v) => write!(
                f,
                "sdk.version {v:?} is not a pin borzoi models: it reads \
                 major.minor.patch[-prerelease], each number ASCII digits without a sign or \
                 leading zero and at most 2147483647, with a patch of at least 100; a prerelease is \
                 dot-separated non-empty identifiers of lower case ASCII letters, digits and hyphens, \
                 and a prerelease identifier of digits alone is a number by the same rules"
            ),
            GlobalJsonError::InvalidRollForward(v) => {
                write!(f, "sdk.rollForward is not a known policy: {v:?}")
            }
            GlobalJsonError::RollForwardRequiresVersion(rf) => {
                write!(f, "sdk.rollForward {rf:?} requires sdk.version to be set")
            }
            GlobalJsonError::InvalidType { field, expected } => {
                write!(f, "{field} has the wrong type; expected {expected}")
            }
            GlobalJsonError::InvalidMsBuildSdksEntryType { name, expected } => {
                write!(
                    f,
                    "msbuild-sdks[{name:?}] has the wrong type; expected {expected}"
                )
            }
            GlobalJsonError::InvalidMsBuildSdkVersion { name, value } => {
                write!(
                    f,
                    "msbuild-sdks[{name:?}] is not a valid version: {value:?}"
                )
            }
        }
    }
}

impl std::error::Error for GlobalJsonError {}

/// Read SDK selection, package versions and workload settings from
/// `global.json`. A file can specify any combination of these.
///
/// ```
/// use borzoi_msbuild::{parse_global_json, RollForward};
///
/// let file = parse_global_json(r#"{
///     "sdk": { "version": "9.0.100" },
///     "msbuild-sdks": { "Microsoft.Build.NoTargets": "1.0.80" }
/// }"#).unwrap();
/// let spec = file.sdk.unwrap().into_spec(true);
/// assert_eq!(spec.version().unwrap().to_string(), "9.0.100");
/// assert_eq!(spec.roll_forward(), RollForward::Patch);
/// assert_eq!(file.msbuild_sdks["Microsoft.Build.NoTargets"].to_string(), "1.0.80");
/// ```
///
/// The parser accepts a leading UTF-8 byte order mark and JSON with line
/// or block comments. Field names for host SDK selection are case-sensitive.
/// Unknown fields are ignored. The result can contain
/// [`GlobalJsonWorkloads::Unmodelled`] if the workload reader might
/// interpret the file differently.
///
/// This parser rejects form feeds and NULs even inside comments. It also
/// rejects numbers for which the integer digit count plus any positive
/// exponent exceeds 300. See [`GlobalJsonError`] for other restrictions.
pub fn parse_global_json(text: &str) -> Result<GlobalJson, GlobalJsonError> {
    if let Some(position) = text.find(['\u{c}', '\0']) {
        return Err(GlobalJsonError::Syntax {
            message: "a form feed or a NUL, outside the documents modelled".to_owned(),
            position,
        });
    }
    let stripped = strip_jsonc_comments(text)?;
    let mut parser = Parser::new(&stripped);
    parser.skip_ws()?;
    let value = parser.parse_value()?;
    parser.skip_ws()?;
    if parser.pos < parser.src.len() {
        return Err(GlobalJsonError::Syntax {
            message: format!(
                "unexpected trailing input after JSON value: byte {:#x}",
                parser.src[parser.pos]
            ),
            position: parser.pos,
        });
    }
    let JsonValue::Object(top) = value else {
        return Err(GlobalJsonError::InvalidType {
            field: "global.json",
            expected: "object",
        });
    };
    let sdk = parse_sdk_block(&top)?;
    let msbuild_sdks = parse_msbuild_sdks(&top)?;
    let workloads = read_workload_settings(text);
    Ok(GlobalJson {
        sdk,
        msbuild_sdks,
        workloads,
    })
}

/// Parse a JSON document whose top level is an object of string values —
/// the shape `System.Text.Json` deserialises into `IDictionary<string,
/// string>` — returning its entries in document order, or `None` for
/// anything else.
///
/// The document is read as [`parse_strict_json`] reads it. A trailing comma is
/// allowed, as the reference allows it: the workload set SDK 8.0.425 ships
/// ends in one. Comments, which the reference skips, are refused: no set an
/// SDK is known to ship holds one, and a `None` claims nothing.
pub(super) fn parse_json_string_map(text: &str) -> Option<Vec<(String, String)>> {
    let JsonValue::Object(entries) = parse_strict_json(text, Comments::Refused)? else {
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

/// What a [`parse_strict_json`] caller does with a comment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Comments {
    /// Skip it where the SDK's `Utf8JsonStreamReader` does: anywhere but
    /// between a property's name and its colon, where that reader throws
    /// ([`Parser::skip_comment`] says what a comment is). A comment in a
    /// document longer than [`STREAM_SEGMENT_BYTES`] is refused.
    Skipped,
    /// Refuse the document.
    Refused,
}

/// The bytes of a file the SDK's `Utf8JsonStreamReader` takes at a time. A
/// document that fits is one `Utf8JsonReader`'s, to its end. It reads a longer
/// one segment by segment, and never returns from one where a comment, or a
/// token with the blanks before it, does not fit a segment. So in a longer
/// document [`parse_strict_json`] refuses a comment, and a token that ends half
/// a segment or more after the last one did.
const STREAM_SEGMENT_BYTES: usize = 4096;

/// Parse a whole JSON document as `System.Text.Json` reads it with
/// `AllowTrailingCommas` (one comma may follow the last member of an object or
/// an array), or `None`.
///
/// A `None` claims nothing, so this may be stricter than the reference but
/// never more lenient: it refuses input after the value, a form feed anywhere,
/// which the parser would otherwise skip as whitespace while
/// `System.Text.Json` throws on it, and in a document longer than
/// [`STREAM_SEGMENT_BYTES`] what that names. A leading UTF-8 BOM is skipped, as
/// the readers that call this skip it.
pub(super) fn parse_strict_json(text: &str, comments: Comments) -> Option<JsonValue> {
    if text.contains('\u{c}') {
        return None;
    }
    let mut parser = Parser::new(text);
    parser.trailing_commas = true;
    if text.len() <= STREAM_SEGMENT_BYTES {
        parser.skip_comments = comments == Comments::Skipped;
    } else {
        // Half, since the blanks before a token may be measured apart from it.
        parser.reach = STREAM_SEGMENT_BYTES / 2;
    }
    parser.skip_ws().ok()?;
    let value = parser.parse_value().ok()?;
    parser.skip_ws().ok()?;
    if parser.pos < parser.src.len() {
        return None;
    }
    Some(value)
}

/// How MSBuild's workload resolver interprets `global.json`. It checks all
/// `sdk` objects in order and ignores ASCII case in property names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GlobalJsonWorkloads {
    /// The last `workloadVersion` string and the last recognised update
    /// mode. `use_workload_sets` is `Some(true)` for `workload-set`,
    /// `Some(false)` for `manifests` and `None` if neither appears.
    Reads {
        workload_version: Option<String>,
        use_workload_sets: Option<bool>,
    },
    /// No file applies, or the file has no workload settings.
    #[default]
    Silent,
    /// The workload reader could reject the file or interpret it differently.
    /// For example, a non-string `workloadVersion` prevents reliable selection.
    Unmodelled,
}

/// [`GlobalJsonWorkloads`] of a document whose text is `text`.
///
/// The reader reads the whole document, whatever it holds, so one it throws
/// on fails the resolution even when it names no workload setting. So the
/// document must parse as that reader parses it, comments and trailing commas
/// included ([`parse_strict_json`]), or it is
/// [`GlobalJsonWorkloads::Unmodelled`]. The host-side parse is another
/// reader's: it ends a `//` comment at a line feed alone, say.
///
/// The reader matches property names ordinal-case-insensitively (so
/// `"SDK"` and `"WorkloadVersion"` count, unlike the host's case-sensitive
/// `sdk` block) and walks every top-level `sdk` occurrence in order, a later
/// value replacing an earlier one.
fn read_workload_settings(text: &str) -> GlobalJsonWorkloads {
    let Some(JsonValue::Object(top)) = parse_strict_json(text, Comments::Skipped) else {
        return GlobalJsonWorkloads::Unmodelled;
    };
    let mut workload_version = None;
    let mut use_workload_sets = None;
    let mut said = false;
    for (key, value) in &top {
        if !key.is_ascii() {
            return GlobalJsonWorkloads::Unmodelled;
        }
        if !key.eq_ignore_ascii_case("sdk") {
            continue;
        }
        let JsonValue::Object(fields) = value else {
            return GlobalJsonWorkloads::Unmodelled;
        };
        for (key, value) in fields {
            if !key.is_ascii() {
                return GlobalJsonWorkloads::Unmodelled;
            }
            if key.eq_ignore_ascii_case("workloadVersion") {
                let JsonValue::String(version) = value else {
                    return GlobalJsonWorkloads::Unmodelled;
                };
                workload_version = Some(version.clone());
                said = true;
            } else if key.eq_ignore_ascii_case("workloads-update-mode") {
                let JsonValue::String(mode) = value else {
                    return GlobalJsonWorkloads::Unmodelled;
                };
                if mode.eq_ignore_ascii_case("workload-set") {
                    use_workload_sets = Some(true);
                } else if mode.eq_ignore_ascii_case("manifests") {
                    use_workload_sets = Some(false);
                } else if !mode.is_ascii() {
                    return GlobalJsonWorkloads::Unmodelled;
                }
                said = true;
            }
        }
    }
    if said {
        GlobalJsonWorkloads::Reads {
            workload_version,
            use_workload_sets,
        }
    } else {
        GlobalJsonWorkloads::Silent
    }
}

/// Pull the `sdk` block out of the top-level object. `None` covers
/// both "key absent" and `"sdk": null` (matching .NET's tolerance for
/// serialiser-emitted nulls); `Some(GlobalJsonSettings::default())`
/// covers an explicit empty `"sdk": {}` block. Errors propagate up.
fn parse_sdk_block(
    top: &[(String, JsonValue)],
) -> Result<Option<GlobalJsonSettings>, GlobalJsonError> {
    let sdk = match find_field(top, "sdk") {
        None | Some(JsonValue::Null) => return Ok(None),
        Some(JsonValue::Object(items)) => items,
        Some(_) => {
            return Err(GlobalJsonError::InvalidType {
                field: "sdk",
                expected: "object",
            });
        }
    };

    // .NET's `global.json` consumer treats an explicit JSON `null` for
    // any of the three SDK fields the same as the field being absent.
    // Serializers that emit nullable optional fields shouldn't poison
    // the rest of the file, so we mirror that.
    let mut out = GlobalJsonSettings::default();
    match find_field(sdk, "version") {
        None | Some(JsonValue::Null) => {}
        Some(JsonValue::String(s)) => {
            // .NET's `global.json` consumer accepts only the strict
            // three-component `major.minor.featureBand[-prerelease]`
            // shape — not the looser `SdkVersion::parse` directory-name
            // form that tolerates 1+ components. Without this check,
            // `8.0.100.0` would normalise to `8.0.100` and silently
            // resolve a different SDK from what the user wrote.
            let unmodelled = || GlobalJsonError::UnmodelledVersion(s.clone());
            let (numeric_part, prerelease) = match s.split_once('-') {
                Some((head, tail)) => (head, Some(tail)),
                None => (s.as_str(), None),
            };
            // A numeric prerelease identifier is held to the same rule as the
            // three numbers: the host wraps one past 2³² to its value modulo
            // 2³², so that `rc.4294967297` rolls forward to `rc.10`.
            if numeric_part.split('.').count() != 3
                || !numeric_part.split('.').all(super::modelled_version_number)
                || !prerelease.is_none_or(super::prerelease_numbers_modelled)
            {
                return Err(unmodelled());
            }
            let parsed = SdkVersion::parse(s).ok_or_else(unmodelled)?;
            // The host matches a prerelease against the SDK directories
            // case-insensitively where the volume is (macOS), so a pin whose
            // prerelease is not lower case is not one modelled.
            if super::uppercase_prerelease(s) {
                return Err(unmodelled());
            }
            // The first SDK feature band starts at x.y.100. The host can
            // roll a request for x.y.99 forward, but that case falls outside
            // the range of pins this resolver supports.
            if parsed.feature_band() == 0 {
                return Err(unmodelled());
            }
            out.version = Some(parsed);
        }
        Some(_) => {
            return Err(GlobalJsonError::InvalidType {
                field: "sdk.version",
                expected: "string",
            });
        }
    }
    match find_field(sdk, "rollForward") {
        None | Some(JsonValue::Null) => {}
        Some(JsonValue::String(s)) => {
            out.roll_forward = Some(
                parse_roll_forward(s)
                    .ok_or_else(|| GlobalJsonError::InvalidRollForward(s.clone()))?,
            );
        }
        Some(_) => {
            return Err(GlobalJsonError::InvalidType {
                field: "sdk.rollForward",
                expected: "string",
            });
        }
    }
    match find_field(sdk, "allowPrerelease") {
        None | Some(JsonValue::Null) => {}
        Some(JsonValue::Bool(b)) => {
            out.allow_prerelease = Some(*b);
        }
        Some(_) => {
            return Err(GlobalJsonError::InvalidType {
                field: "sdk.allowPrerelease",
                expected: "boolean",
            });
        }
    }
    out.paths = parse_sdk_paths(sdk)?;
    // `errorMessage` decides nothing we model, but the host validates it: a
    // value that is neither a string nor `null` makes it discard the whole
    // file and run its default SDK (probed against the .NET 10 host; its
    // other `sdk` fields it reads by their exact case, ignoring every other
    // name). Honouring the pin then would select an SDK the host does not
    // run, so the file is refused here, which declines (#1241).
    match find_field(sdk, "errorMessage") {
        None | Some(JsonValue::Null | JsonValue::String(_)) => {}
        Some(_) => {
            return Err(GlobalJsonError::InvalidType {
                field: "sdk.errorMessage",
                expected: "string",
            });
        }
    }
    // Cross-field validation: every roll-forward policy other than
    // `latestMajor` is meaningless without a `version` to anchor the
    // comparison. .NET treats this shape as invalid `global.json`;
    // catch it here rather than silently swallowing the policy at
    // `into_spec` time.
    if let (None, Some(rf)) = (&out.version, out.roll_forward)
        && rf != RollForward::LatestMajor
    {
        return Err(GlobalJsonError::RollForwardRequiresVersion(rf));
    }
    Ok(Some(out))
}

/// Pull the `sdk.paths` array out of the `sdk` block.
///
/// Returns `None` for absent / `null` (matches .NET's "use the host
/// install" default). Returns `Some(vec)` when the field is present
/// as an array — including the empty array, which is .NET's
/// documented opt-out shape (the host treats it as "no usable SDK
/// roots"). Non-array values are rejected via the existing
/// [`GlobalJsonError::InvalidType`] shape.
///
/// String entries are classified per-entry: the exact-case token
/// `"$host$"` becomes [`SdkPathEntry::Host`]; any other string —
/// *including the empty string* — becomes [`SdkPathEntry::Relative`].
/// The .NET host treats `$host$` case-sensitively (no `$Host$`
/// alias), so we match.
///
/// Leniency on individual entries mirrors the .NET host
/// (`fxr/sdk_info.cpp`): non-string entries are *silently skipped*
/// rather than failing the whole file, because the host emits a
/// trace warning and continues. Rejecting the file outright here
/// would lose the user's `sdk.version` and `allowPrerelease` pins
/// for workspaces the host would still resolve, which is worse than
/// dropping a malformed entry. Empty-string entries are kept as
/// `Relative("")`: the host pushes them as-is, and joining against
/// the `global.json` directory then yields that directory — odd,
/// but the host's behaviour, so we match it bit-for-bit.
fn parse_sdk_paths(
    sdk: &[(String, JsonValue)],
) -> Result<Option<Vec<SdkPathEntry>>, GlobalJsonError> {
    let entries = match find_field(sdk, "paths") {
        None | Some(JsonValue::Null) => return Ok(None),
        Some(JsonValue::Array(items)) => items,
        Some(_) => {
            return Err(GlobalJsonError::InvalidType {
                field: "sdk.paths",
                expected: "array",
            });
        }
    };
    let mut out = Vec::with_capacity(entries.len());
    for value in entries.iter() {
        let JsonValue::String(s) = value else {
            // Match the .NET host: skip non-string entries rather
            // than rejecting the whole file.
            continue;
        };
        out.push(if s == "$host$" {
            SdkPathEntry::Host
        } else {
            SdkPathEntry::Relative(s.clone())
        });
    }
    Ok(Some(out))
}

/// Pull the `msbuild-sdks` map out of the top-level object. Returns
/// an empty map when the key is absent or `null` (matching .NET's
/// tolerance for serialiser-emitted nulls). Non-object values are
/// rejected; non-string entry values are rejected; unparseable
/// version strings are rejected. Duplicate keys keep the first
/// occurrence (consistent with [`find_field`]).
///
/// Strictness on entry values is deliberate. The resolver consumes
/// these as exact-version pins (`RollForward::Disable`), so a
/// malformed entry would silently fail to match anything restored —
/// hard to debug. Surfacing the parse error here surfaces a typo at
/// the same point as `sdk.version` mistakes.
fn parse_msbuild_sdks(
    top: &[(String, JsonValue)],
) -> Result<BTreeMap<String, SdkVersion>, GlobalJsonError> {
    let entries = match find_field(top, "msbuild-sdks") {
        None | Some(JsonValue::Null) => return Ok(BTreeMap::new()),
        Some(JsonValue::Object(items)) => items,
        Some(_) => {
            return Err(GlobalJsonError::InvalidType {
                field: "msbuild-sdks",
                expected: "object",
            });
        }
    };
    let mut out: BTreeMap<String, SdkVersion> = BTreeMap::new();
    for (name, value) in entries {
        // Duplicate keys: keep the first occurrence so behaviour
        // matches a single point-lookup via `find_field`. JSON
        // duplicate-key semantics are technically undefined; .NET's
        // `System.Text.Json` keeps the last, but the difference only
        // shows up on malformed input. Document the choice and move on.
        if out.contains_key(name) {
            continue;
        }
        let version_str = match value {
            JsonValue::String(s) => s,
            JsonValue::Null => continue,
            _ => {
                return Err(GlobalJsonError::InvalidMsBuildSdksEntryType {
                    name: name.clone(),
                    expected: "string",
                });
            }
        };
        let parsed = SdkVersion::parse(version_str).ok_or_else(|| {
            GlobalJsonError::InvalidMsBuildSdkVersion {
                name: name.clone(),
                value: version_str.clone(),
            }
        })?;
        out.insert(name.clone(), parsed);
    }
    Ok(out)
}

/// The resolver couldn't tell which `global.json` the build would use.
/// For example, a symbolic link can lead to a directory with different
/// ancestors and therefore a different `global.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndecidedGlobalJson {
    /// The entry found using the path as supplied, or the entry found
    /// after following links if the first search found nothing.
    pub path: PathBuf,
    /// Why the search couldn't give a definite answer.
    pub reason: Undecided,
}

/// Why [`find_global_json`] couldn't identify a configuration file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undecided {
    /// An entry named `global.json` exists but isn't a regular file or a
    /// link to one. The .NET host and SDK can disagree on how to treat it.
    NotRegular,
    /// The searches from the supplied and resolved directories found
    /// different entries. `None` means that search found nothing.
    /// Even two links to one file can disagree if they're in different
    /// directories because relative `sdk.paths` entries use that directory.
    WalksDisagree {
        written: Option<PathBuf>,
        physical: Option<PathBuf>,
    },
}

impl std::fmt::Display for UndecidedGlobalJson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.reason {
            Undecided::NotRegular => write!(
                f,
                "{} is no regular file, and the .NET host and SDK read such a global.json \
                 differently",
                self.path.display()
            ),
            Undecided::WalksDisagree { written, physical } => {
                let found = |p: &Option<PathBuf>| {
                    p.as_ref()
                        .map_or_else(|| "no global.json".to_owned(), |p| p.display().to_string())
                };
                write!(
                    f,
                    "the project's directory is reached through a symbolic link, and the walk \
                     up from it as written finds {} where the .NET host, walking up from the \
                     directory it resolves to, finds {}",
                    found(written),
                    found(physical)
                )
            }
        }
    }
}

impl std::error::Error for UndecidedGlobalJson {}

/// Look for `global.json` in `start_dir` and then each parent directory.
/// Pass a rooted directory. The project directory itself is a good starting
/// point when that's where the build runs.
///
/// Returns the nearest regular file or link to one, using the path as
/// supplied. Returns `Ok(None)` when no entry was found. An entry of another
/// kind, or a different result after resolving links in `start_dir`, gives
/// [`UndecidedGlobalJson`]. The search records its queries in `observer`.
pub fn find_global_json(
    start_dir: &Path,
    observer: &Observer,
) -> Result<Option<PathBuf>, UndecidedGlobalJson> {
    find_global_json_from(start_dir, start_dir, observer)
}

/// Use [`find_global_json`] with separate paths for the two searches.
/// Pass a rooted, lexically normalised path as `start_dir` and the original
/// build directory as `physical_from`. This function resolves symbolic links
/// in the original path. If that fails, only the first search is used.
///
/// For example, suppose `/view/link` points to `/real/app`. Simplifying
/// `/view/link/../b` on paper gives `/view/b`. Following the link first
/// gives `/real/b`. Pass `/view/b` and `/view/link/../b` so this function
/// can detect a disagreement about which `global.json` governs the build.
pub fn find_global_json_from(
    start_dir: &Path,
    physical_from: &Path,
    observer: &Observer,
) -> Result<Option<PathBuf>, UndecidedGlobalJson> {
    let written = walk_for_global_json(start_dir, observer)?;
    // The host walks from its working directory as the kernel reports it,
    // every symlink resolved. Where that is another spelling, its walk must
    // reach the same file (or none) as the written one, or no file can be
    // named. A directory that does not resolve is one no build starts in.
    let Ok(physical_start) = observed::canonicalize(observer, physical_from) else {
        return Ok(written);
    };
    if physical_start == start_dir {
        return Ok(written);
    }
    let physical = walk_for_global_json(&physical_start, observer)?;
    // The same entry is the same name in the same directory: `sdk.paths`
    // resolve against that directory, so two links to one file from two
    // directories do not agree.
    let same_entry = |a: &Path, b: &Path| match (a.parent(), b.parent()) {
        (Some(a), Some(b)) => matches!(
            (observed::canonicalize(observer, a), observed::canonicalize(observer, b)),
            (Ok(a), Ok(b)) if a == b
        ),
        _ => false,
    };
    let agree = match (&written, &physical) {
        (None, None) => true,
        (Some(a), Some(b)) => same_entry(a, b),
        _ => false,
    };
    if agree {
        return Ok(written);
    }
    Err(UndecidedGlobalJson {
        path: written
            .clone()
            .or_else(|| physical.clone())
            .unwrap_or_default(),
        reason: Undecided::WalksDisagree { written, physical },
    })
}

/// The walk of [`find_global_json`] from `start_dir`, by its spelling.
fn walk_for_global_json(
    start_dir: &Path,
    observer: &Observer,
) -> Result<Option<PathBuf>, UndecidedGlobalJson> {
    let mut cursor = Some(start_dir);
    while let Some(dir) = cursor {
        let candidate = dir.join("global.json");
        if observed::link_kind(observer, &candidate).is_ok() {
            if observed::is_file(observer, &candidate) {
                return Ok(Some(candidate));
            }
            return Err(UndecidedGlobalJson {
                path: candidate,
                reason: Undecided::NotRegular,
            });
        }
        cursor = dir.parent();
    }
    Ok(None)
}

/// Map the documented `rollForward` values to [`RollForward`].
/// `global.json` schema treats these case-insensitively in the .NET
/// host, so we lowercase before matching. Anything else returns
/// `None` so the caller can surface
/// [`GlobalJsonError::InvalidRollForward`].
fn parse_roll_forward(value: &str) -> Option<RollForward> {
    match value.to_ascii_lowercase().as_str() {
        "disable" => Some(RollForward::Disable),
        "patch" => Some(RollForward::Patch),
        "feature" => Some(RollForward::Feature),
        "minor" => Some(RollForward::Minor),
        "major" => Some(RollForward::Major),
        "latestpatch" => Some(RollForward::LatestPatch),
        "latestfeature" => Some(RollForward::LatestFeature),
        "latestminor" => Some(RollForward::LatestMinor),
        "latestmajor" => Some(RollForward::LatestMajor),
        _ => None,
    }
}

// ===================================================================
// Minimal JSONC parser
// ===================================================================
//
// `global.json` is officially JSONC (JSON + // and /* */ comments) and
// we only need to find a string, bool, or sub-object under
// well-known keys. A purpose-built parser keeps the msbuild crate's
// runtime dependencies at just `roxmltree` — per the crate's
// "self-contained" charter — and lets us tailor error variants to the
// schema (`UnmodelledVersion`, `InvalidRollForward`) without a generic
// `serde` layer between user input and the schema.

/// Tag-only AST: arrays and numbers carry no payload because the
/// schema never reaches into them. If we ever need to read numbers
/// out of `global.json` we'd thread the value through here, but today
/// every typed field is a string, bool, or nested object.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum JsonValue {
    String(String),
    Bool(bool),
    Object(Vec<(String, JsonValue)>),
    Array(Vec<JsonValue>),
    Number,
    Null,
}

fn find_field<'a>(obj: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    obj.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// How many arrays and objects may nest, the top-level object included,
/// before the document is refused.
///
/// This is the reference's own limit, not a margin of ours: the `dotnet` CLI
/// reads `global.json` with `System.Text.Json` at its default `MaxDepth` of 64
/// before it does anything else, so a document nested 65 deep fails every
/// `dotnet` command, `dotnet msbuild` included ("The maximum configured depth
/// of 64 has been exceeded"), while one nested 64 deep evaluates (probed
/// against SDK 10.0.401). Refusing the 65th level therefore declines exactly
/// where the real build fails, and it bounds this parser's recursion:
/// unbounded, a `[[[…` of a few hundred levels overflows a debug build's
/// 2 MiB thread, which aborts the process.
pub const GLOBAL_JSON_MAX_DEPTH: usize = 64;

struct Parser<'s> {
    src: &'s [u8],
    pos: usize,
    /// Arrays and objects enclosing the value being parsed.
    depth: usize,
    /// Whether one comma may follow the last member of an object or array,
    /// as `System.Text.Json`'s `AllowTrailingCommas` lets it.
    trailing_commas: bool,
    /// Whether [`Self::skip_ws`] skips comments too.
    skip_comments: bool,
    /// Where [`Self::skip_ws`] was last called: the end of a token, or of the
    /// blanks after one.
    last_end: usize,
    /// How far on from [`Self::last_end`] its next call may not come.
    reach: usize,
}

impl<'s> Parser<'s> {
    fn new(src: &'s str) -> Self {
        // Strip a UTF-8 BOM if present so it doesn't trip the first
        // `parse_value`. `global.json` files written by Windows
        // tooling sometimes carry one.
        let bytes = src.as_bytes();
        let pos = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            3
        } else {
            0
        };
        Self {
            src: bytes,
            pos,
            depth: 0,
            trailing_commas: false,
            skip_comments: false,
            last_end: pos,
            reach: usize::MAX,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn syntax<T>(&self, message: impl Into<String>) -> Result<T, GlobalJsonError> {
        Err(GlobalJsonError::Syntax {
            message: message.into(),
            position: self.pos,
        })
    }

    /// Skip whitespace, and the comments among it where this parser skips
    /// comments. Every value, name and opening bracket is followed by a call,
    /// which refuses one that ran past [`Self::reach`].
    fn skip_ws(&mut self) -> Result<(), GlobalJsonError> {
        if self.pos - self.last_end >= self.reach {
            return self.syntax("a token longer than we certify");
        }
        self.last_end = self.pos;
        self.skip_blank();
        while self.skip_comments && self.peek() == Some(b'/') {
            self.skip_comment()?;
            self.skip_blank();
        }
        Ok(())
    }

    /// Skip whitespace alone.
    fn skip_blank(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_whitespace()) {
            self.pos += 1;
        }
    }

    /// Skip the comment the `/` at the cursor opens, as `System.Text.Json`
    /// does: `//` up to a line feed, a carriage return or the end of the
    /// input, or `/*` up to the first `*/` after it. It throws on a `/` that
    /// opens neither, on a `/*` nothing closes, and on a U+2028 or U+2029 in a
    /// `//` comment, which other readers would end the line at.
    fn skip_comment(&mut self) -> Result<(), GlobalJsonError> {
        let rest = &self.src[self.pos..];
        let length = match rest.get(1) {
            Some(b'/') => {
                let length = rest
                    .iter()
                    .position(|b| matches!(b, b'\n' | b'\r'))
                    .unwrap_or(rest.len());
                if rest[..length]
                    .windows(3)
                    .any(|w| matches!(w, [0xE2, 0x80, 0xA8 | 0xA9]))
                {
                    return self.syntax("a line separator in a comment");
                }
                length
            }
            Some(b'*') => match rest[2..].windows(2).position(|w| w == b"*/") {
                Some(end) => 2 + end + 2,
                None => return self.syntax("unterminated block comment"),
            },
            _ => return self.syntax("a '/' that opens no comment"),
        };
        self.pos += length;
        Ok(())
    }

    fn expect(&mut self, b: u8) -> Result<(), GlobalJsonError> {
        match self.peek() {
            Some(c) if c == b => {
                self.pos += 1;
                Ok(())
            }
            Some(c) => self.syntax(format!("expected {:?} but saw {:?}", b as char, c as char)),
            None => self.syntax(format!("expected {:?} but reached end of input", b as char)),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, GlobalJsonError> {
        self.skip_ws()?;
        match self.peek() {
            Some(b'{') => self.nested(Self::parse_object).map(JsonValue::Object),
            Some(b'[') => self.nested(Self::parse_array).map(JsonValue::Array),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') | Some(b'f') => self.parse_bool().map(JsonValue::Bool),
            Some(b'n') => self.parse_null().map(|_| JsonValue::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => {
                self.parse_number()?;
                Ok(JsonValue::Number)
            }
            Some(c) => self.syntax(format!(
                "unexpected character {:?} in JSON value",
                c as char
            )),
            None => self.syntax("unexpected end of input while reading a JSON value"),
        }
    }

    /// Parse one array or object, refusing it past [`GLOBAL_JSON_MAX_DEPTH`].
    fn nested<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, GlobalJsonError>,
    ) -> Result<T, GlobalJsonError> {
        if self.depth >= GLOBAL_JSON_MAX_DEPTH {
            return self.syntax(format!(
                "the maximum configured depth of {GLOBAL_JSON_MAX_DEPTH} has been exceeded"
            ));
        }
        self.depth += 1;
        let parsed = parse(self);
        self.depth -= 1;
        parsed
    }

    fn parse_object(&mut self) -> Result<Vec<(String, JsonValue)>, GlobalJsonError> {
        self.expect(b'{')?;
        let mut out = Vec::new();
        self.skip_ws()?;
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(out);
        }
        loop {
            self.skip_ws()?;
            if !out.is_empty() && self.trailing_commas && self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(out);
            }
            let key = self.parse_string()?;
            // `System.Text.Json` throws on a comment here, wherever else it
            // skips them.
            self.skip_blank();
            self.expect(b':')?;
            let value = self.parse_value()?;
            out.push((key, value));
            self.skip_ws()?;
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(c) => {
                    return self.syntax(format!(
                        "expected ',' or '}}' in object, saw {:?}",
                        c as char
                    ));
                }
                None => return self.syntax("unterminated object"),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Vec<JsonValue>, GlobalJsonError> {
        self.expect(b'[')?;
        let mut out = Vec::new();
        self.skip_ws()?;
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(out);
        }
        loop {
            if !out.is_empty() && self.trailing_commas {
                self.skip_ws()?;
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(out);
                }
            }
            let value = self.parse_value()?;
            out.push(value);
            self.skip_ws()?;
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(c) => {
                    return self
                        .syntax(format!("expected ',' or ']' in array, saw {:?}", c as char));
                }
                None => return self.syntax("unterminated array"),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, GlobalJsonError> {
        self.expect(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.bump() {
                None => return self.syntax("unterminated string literal"),
                Some(b'"') => {
                    return String::from_utf8(out).map_err(|_| GlobalJsonError::Syntax {
                        message: "string literal is not valid UTF-8".to_string(),
                        position: self.pos,
                    });
                }
                Some(b'\\') => match self.bump() {
                    None => return self.syntax("escape at end of input"),
                    Some(b'"') => out.push(b'"'),
                    Some(b'\\') => out.push(b'\\'),
                    Some(b'/') => out.push(b'/'),
                    Some(b'b') => out.push(0x08),
                    Some(b'f') => out.push(0x0C),
                    Some(b'n') => out.push(b'\n'),
                    Some(b'r') => out.push(b'\r'),
                    Some(b't') => out.push(b'\t'),
                    Some(b'u') => {
                        let cp = self.read_unicode_escape()?;
                        // Surrogate handling: a high surrogate must be
                        // followed by a `\uXXXX` low surrogate. Anything
                        // else is malformed input.
                        let scalar = if (0xD800..=0xDBFF).contains(&cp) {
                            self.expect(b'\\')?;
                            self.expect(b'u')?;
                            let low = self.read_unicode_escape()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return self.syntax("expected low surrogate after high surrogate");
                            }
                            0x10000 + (((cp - 0xD800) << 10) | (low - 0xDC00))
                        } else if (0xDC00..=0xDFFF).contains(&cp) {
                            return self.syntax("unexpected low surrogate without preceding high");
                        } else {
                            cp
                        };
                        let ch = char::from_u32(scalar).ok_or_else(|| GlobalJsonError::Syntax {
                            message: format!("invalid Unicode scalar value {scalar:#x}"),
                            position: self.pos,
                        })?;
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    }
                    Some(c) => return self.syntax(format!("unknown escape \\{:?}", c as char)),
                },
                Some(b) if b < 0x20 => {
                    // Unescaped control bytes are illegal in JSON strings.
                    return self.syntax(format!("unescaped control byte {b:#x} in string"));
                }
                Some(b) => out.push(b),
            }
        }
    }

    fn read_unicode_escape(&mut self) -> Result<u32, GlobalJsonError> {
        let mut acc: u32 = 0;
        for _ in 0..4 {
            let b = self.bump().ok_or_else(|| GlobalJsonError::Syntax {
                message: "unterminated \\u escape".to_string(),
                position: self.pos,
            })?;
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'a'..=b'f' => 10 + (b - b'a') as u32,
                b'A'..=b'F' => 10 + (b - b'A') as u32,
                _ => {
                    return self.syntax(format!("non-hex digit {:?} in \\u escape", b as char));
                }
            };
            acc = (acc << 4) | digit;
        }
        Ok(acc)
    }

    fn parse_bool(&mut self) -> Result<bool, GlobalJsonError> {
        if self.src[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.src[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            self.syntax("expected `true` or `false`")
        }
    }

    fn parse_null(&mut self) -> Result<(), GlobalJsonError> {
        if self.src[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(())
        } else {
            self.syntax("expected `null`")
        }
    }

    /// Validate (but don't decode) a JSON number. The schema doesn't
    /// reach into numbers; we only need to skip past one. A number whose
    /// integer digits and positive exponent add up to more than
    /// [`MAX_NUMBER_MAGNITUDE`] is a syntax error.
    fn parse_number(&mut self) -> Result<(), GlobalJsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let integer_start = self.pos;
        // Integer part: 0 alone, or [1-9][0-9]*.
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
            }
            Some(c) if c.is_ascii_digit() => {
                while let Some(c) = self.peek() {
                    if !c.is_ascii_digit() {
                        break;
                    }
                    self.pos += 1;
                }
            }
            _ => return self.syntax("expected digit in number"),
        }
        let integer_digits = self.pos - integer_start;
        // Optional fraction.
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let start = self.pos;
            while let Some(c) = self.peek() {
                if !c.is_ascii_digit() {
                    break;
                }
                self.pos += 1;
            }
            if self.pos == start {
                return self.syntax("expected digit after '.' in number");
            }
        }
        // Optional exponent.
        let mut positive_exponent = 0usize;
        if let Some(b'e' | b'E') = self.peek() {
            self.pos += 1;
            let negative = self.peek() == Some(b'-');
            if let Some(b'+' | b'-') = self.peek() {
                self.pos += 1;
            }
            let digits_start = self.pos;
            let mut exponent = 0usize;
            while let Some(c) = self.peek() {
                if !c.is_ascii_digit() {
                    break;
                }
                exponent = exponent
                    .saturating_mul(10)
                    .saturating_add(usize::from(c - b'0'));
                self.pos += 1;
            }
            if self.pos == digits_start {
                return self.syntax("expected digit in number exponent");
            }
            if !negative {
                positive_exponent = exponent;
            }
        }
        if integer_digits.saturating_add(positive_exponent) > MAX_NUMBER_MAGNITUDE {
            return Err(GlobalJsonError::Syntax {
                message: format!(
                    "a number whose integer digits and exponent add up to more than \
                     {MAX_NUMBER_MAGNITUDE}, outside the documents modelled"
                ),
                position: start,
            });
        }
        Ok(())
    }
}

/// The most a number's integer digits and its positive exponent may add up
/// to. rapidjson, which the host reads `global.json` with, refuses a number
/// whose value or exponent passes about 10³⁰⁸ (`kParseErrorNumberTooBig`),
/// before it computes the value: so it refuses `0e400`. A number within this
/// bound is below 10³⁰⁰, which no reading of rapidjson's checks refuses.
/// `System.Text.Json`, the reference of [`parse_strict_json`], takes any
/// number, so the bound only declines more there.
const MAX_NUMBER_MAGNITUDE: usize = 300;

/// Strip C-style line (`// …`) and block (`/* … */`) comments from
/// `input`. Comments inside string literals are preserved. The output
/// is the same length-or-shorter and remains valid UTF-8 (we only
/// elide ASCII byte ranges).
///
/// An unterminated `/*` is a syntax error — without this, a trailing
/// `/* …` after an otherwise complete JSON value would be silently
/// swallowed and the broken file would be accepted as valid, hiding
/// an obvious config typo. .NET's JSONC consumer rejects this too.
fn strip_jsonc_comments(input: &str) -> Result<String, GlobalJsonError> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            // Copy string literal verbatim. Track backslash escapes so
            // a `\"` doesn't end the string early.
            out.push(b'"');
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                out.push(c);
                i += 1;
                if c == b'\\' {
                    if i < bytes.len() {
                        out.push(bytes[i]);
                        i += 1;
                    }
                } else if c == b'"' {
                    break;
                }
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            // Line comment: skip to (but keep) the newline. Preserving
            // line breaks keeps the position-hint useful.
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            // Block comment: skip to `*/` and consume it. Substitute a
            // single space so `tr/*x*/ue` doesn't collapse into `true`
            // and a malformed file silently parse as valid — the
            // comment must still act as a token delimiter.
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < bytes.len() {
                i += 2;
            } else {
                return Err(GlobalJsonError::Syntax {
                    message: "unterminated block comment".to_string(),
                    position: start,
                });
            }
            out.push(b' ');
        } else {
            out.push(b);
            i += 1;
        }
    }
    // Safe: we only ever copy whole input bytes or omit ASCII ranges.
    Ok(String::from_utf8(out).expect("strip preserves UTF-8 validity"))
}

#[cfg(test)]
mod tests;
