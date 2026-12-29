//! Read a package version requirement and check its bounds.
//!
//! A bare version gives the minimum NuGet can install. Put square brackets
//! around it to require exactly that version.
//!
//! ```
//! use borzoi_nuget::{NuGetVersion, VersionRange};
//!
//! let later = NuGetVersion::parse("1.3").unwrap();
//! assert!(VersionRange::parse("1.2").unwrap().satisfies(&later));
//! assert!(!VersionRange::parse("[1.2]").unwrap().satisfies(&later));
//! ```
//!
//! For an interval, a square bracket includes the endpoint and a
//! parenthesis excludes it. For example, `[1.2, 2.0)` accepts versions
//! from `1.2` up to but excluding `2.0`. Leave a bound blank to omit it,
//! as in `(, 2.0]`.
//!
//! A floating requirement such as `1.2.*` asks NuGet to choose a version.
//! You can inspect its [pattern](VersionRange::float_behavior) and
//! [minimum](VersionRange::min_version) here. The offline resolver
//! declines floating requirements because the available versions on a
//! feed can change the result.

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use crate::version::{NuGetVersion, VersionParseError};

/// A NuGet version requirement, such as `[1.0, 2.0)` or `1.*`.
///
/// `==` compares the bounds using [`NuGetVersion`] equality, whether each
/// bound is inclusive, and any floating pattern. For example, `1.*` and
/// `1.0.0` have the same bounds but different requirements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRange {
    /// The lower bound, including the minimum implied by a floating pattern.
    min: Option<NuGetVersion>,
    max: Option<NuGetVersion>,
    min_inclusive: bool,
    max_inclusive: bool,
    float: Option<FloatSpec>,
}

/// Which part of a version may vary and how NuGet prints the pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatSpec {
    behavior: FloatBehavior,
    /// The normalised pattern. For example, `01.*-BETA*` becomes `1.*-BETA*`.
    pattern: String,
}

/// Which parts of the version can vary in a floating requirement.
///
/// `Display` uses the names from NuGet's `NuGetVersionFloatBehavior` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatBehavior {
    /// Only the prerelease labels can vary, as in `1.0.0-*` or `1.0.0-beta*`.
    Prerelease,
    /// The revision can vary, as in `1.2.3.*`.
    Revision,
    /// The patch version can vary, as in `1.2.*`.
    Patch,
    /// The minor version can vary, as in `1.*`.
    Minor,
    /// The pattern `*` allows any stable version.
    Major,
    /// The pattern `*-*` also allows prereleases.
    AbsoluteLatest,
    /// Both the revision and prerelease labels can vary, as in `1.2.3.*-*`.
    PrereleaseRevision,
    /// Both the patch and prerelease labels can vary, as in `1.2.*-beta*`.
    PrereleasePatch,
    /// Both the minor version and prerelease labels can vary, as in `1.*-*`.
    PrereleaseMinor,
    /// The major version can vary with a prerelease pattern, as in `*-beta*`.
    PrereleaseMajor,
}

impl fmt::Display for FloatBehavior {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            FloatBehavior::Prerelease => "Prerelease",
            FloatBehavior::Revision => "Revision",
            FloatBehavior::Patch => "Patch",
            FloatBehavior::Minor => "Minor",
            FloatBehavior::Major => "Major",
            FloatBehavior::AbsoluteLatest => "AbsoluteLatest",
            FloatBehavior::PrereleaseRevision => "PrereleaseRevision",
            FloatBehavior::PrereleasePatch => "PrereleasePatch",
            FloatBehavior::PrereleaseMinor => "PrereleaseMinor",
            FloatBehavior::PrereleaseMajor => "PrereleaseMajor",
        };
        f.write_str(name)
    }
}

/// Why [`VersionRange::parse`] rejected a requirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeParseError {
    /// The input was empty or contained only whitespace.
    Empty,
    /// The interval has invalid syntax or inconsistent bounds. For example,
    /// `[2, 1]` puts the lower bound above the upper one.
    Malformed,
    /// One of the bounds isn't a valid NuGet version.
    BadVersion(VersionParseError),
    /// The wildcard pattern is invalid.
    BadFloat,
}

impl fmt::Display for RangeParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RangeParseError::Empty => f.write_str("empty range string"),
            RangeParseError::Malformed => f.write_str("malformed range syntax"),
            RangeParseError::BadVersion(e) => write!(f, "bad version bound: {e}"),
            RangeParseError::BadFloat => f.write_str("unsupported floating-version pattern"),
        }
    }
}

impl std::error::Error for RangeParseError {}

/// Parse the lower bound of an interval or a bare requirement.
fn parse_lower_bound(text: &str) -> Result<(NuGetVersion, Option<FloatSpec>), RangeParseError> {
    // The caller trims a bare requirement but leaves an interval's lower
    // bound untouched. NuGet accepts "[ 1.*, 2)" but rejects "[1.* , 2)"
    // because the last character before the comma must be the '*'.
    if text.ends_with('*') {
        parse_float(text)
    } else {
        let v = NuGetVersion::parse(text).map_err(RangeParseError::BadVersion)?;
        Ok((v, None))
    }
}

/// Find the minimum version and, if the requirement floats, its pattern.
fn parse_float(text: &str) -> Result<(NuGetVersion, Option<FloatSpec>), RangeParseError> {
    fn spec(behavior: FloatBehavior, pattern: String) -> Option<FloatSpec> {
        Some(FloatSpec { behavior, pattern })
    }

    // Match these literally. With a leading space, " *-*" takes the
    // general path below and becomes PrereleaseMajor.
    if text == "*" {
        let min = NuGetVersion::parse("0.0.0").expect("static");
        return Ok((min, spec(FloatBehavior::Major, "*".to_owned())));
    }
    if text == "*-*" {
        let min = NuGetVersion::parse("0.0.0-0").expect("static");
        return Ok((min, spec(FloatBehavior::AbsoluteLatest, "*-*".to_owned())));
    }

    // '+' anywhere rejects — even "1.+2.*", where the lenient version parse
    // of the base would have accepted '+' as a component sign. (Metadata
    // has no meaning in a float pattern.)
    if text.contains('+') {
        return Err(RangeParseError::BadFloat);
    }

    // Split off the release at the first '-', mirroring version sectioning.
    let (version_part, release_part) = match text.find('-') {
        Some(i) => (&text[..i], Some(&text[i + 1..])),
        None => (text, None),
    };

    match release_part {
        None => {
            // Replace the '*' with '0' before parsing, then count dots
            // to decide which part floats. For example, "1.9*" has one
            // dot, so its minor version floats and its minimum is 1.90.0.
            let base = format!("{}0", &text[..text.len() - 1]);
            let min = NuGetVersion::parse(&base).map_err(RangeParseError::BadVersion)?;
            let behavior = match text.matches('.').count() {
                // "1*" is the version "10" (star substituted), not a float
                // — in bare and bracketed positions alike.
                0 => return Ok((min, None)),
                1 => FloatBehavior::Minor,
                2 => FloatBehavior::Patch,
                3 => FloatBehavior::Revision,
                _ => return Err(RangeParseError::BadFloat),
            };
            let pattern = normalized_float_pattern(behavior, &min, None);
            Ok((min, spec(behavior, pattern)))
        }
        Some(release) => {
            // `text` ends with '*', so `release` does too (a '*' confined
            // to the version part with a fixed release, like "1.*-beta",
            // means `text` doesn't end with '*' and never reaches here).
            let prefix = &release[..release.len() - 1];
            // "-*" starts at "-0", "-beta.*" at "-beta.0", and
            // "-beta*" at "-beta".
            let release_min = if prefix.is_empty() {
                "0".to_owned()
            } else if prefix.ends_with('.') {
                format!("{prefix}0")
            } else {
                prefix.to_owned()
            };
            let (base_version, behavior) = if version_part.contains('*') {
                if !version_part.ends_with('*') {
                    return Err(RangeParseError::BadFloat);
                }
                let base = format!("{}0", &version_part[..version_part.len() - 1]);
                let behavior = match version_part.matches('.').count() {
                    0 => FloatBehavior::PrereleaseMajor,
                    1 => FloatBehavior::PrereleaseMinor,
                    2 => FloatBehavior::PrereleasePatch,
                    3 => FloatBehavior::PrereleaseRevision,
                    _ => return Err(RangeParseError::BadFloat),
                };
                (base, behavior)
            } else {
                (version_part.to_owned(), FloatBehavior::Prerelease)
            };
            // The version parser rejects any remaining '*'.
            let min = NuGetVersion::parse(&format!("{base_version}-{release_min}"))
                .map_err(RangeParseError::BadVersion)?;
            let pattern = normalized_float_pattern(behavior, &min, Some(prefix));
            Ok((min, spec(behavior, pattern)))
        }
    }
}

/// Write the normalised pattern using the numeric parts of its minimum.
fn normalized_float_pattern(
    behavior: FloatBehavior,
    min: &NuGetVersion,
    release_prefix: Option<&str>,
) -> String {
    let numeric = match behavior {
        FloatBehavior::Major | FloatBehavior::PrereleaseMajor => "*".to_owned(),
        FloatBehavior::AbsoluteLatest => return "*-*".to_owned(),
        FloatBehavior::Minor | FloatBehavior::PrereleaseMinor => format!("{}.*", min.major()),
        FloatBehavior::Patch | FloatBehavior::PrereleasePatch => {
            format!("{}.{}.*", min.major(), min.minor())
        }
        FloatBehavior::Revision | FloatBehavior::PrereleaseRevision => {
            format!("{}.{}.{}.*", min.major(), min.minor(), min.patch())
        }
        FloatBehavior::Prerelease => {
            let mut s = format!("{}.{}.{}", min.major(), min.minor(), min.patch());
            if min.revision() != 0 {
                s.push('.');
                s.push_str(&min.revision().to_string());
            }
            s
        }
    };
    match release_prefix {
        None => numeric,
        Some(prefix) => format!("{numeric}-{prefix}*"),
    }
}

impl VersionRange {
    /// Read a minimum version, an interval, an exact version in square
    /// brackets, or a floating pattern. A wildcard can appear in a bare
    /// requirement or in the lower bound of a two-part interval.
    pub fn parse(input: &str) -> Result<VersionRange, RangeParseError> {
        let t = input.trim();
        if t.is_empty() {
            return Err(RangeParseError::Empty);
        }

        let starts_bracket = t.starts_with('[') || t.starts_with('(');
        let ends_bracket = t.ends_with(']') || t.ends_with(')');
        if !starts_bracket {
            if ends_bracket {
                return Err(RangeParseError::Malformed);
            }
            // Bare form: an inclusive minimum, floating or fixed.
            let (min, float) = parse_lower_bound(t)?;
            return Ok(VersionRange {
                min: Some(min),
                max: None,
                min_inclusive: true,
                max_inclusive: false,
                float,
            });
        }
        if !ends_bracket {
            return Err(RangeParseError::Malformed);
        }

        let min_inclusive = t.starts_with('[');
        let max_inclusive = t.ends_with(']');
        let inner = &t[1..t.len() - 1]; // brackets are ASCII, so byte-safe
        let parts: Vec<&str> = inner.split(',').collect();

        // All parts being the *empty string* rejects ("[]", "[,]", "(,)");
        // whitespace-only parts instead mean "this bound is absent" ("[ ]"
        // and "[, ]" are the unbounded range "(, )") — oracle-pinned.
        if parts.iter().all(|p| p.is_empty()) {
            return Err(RangeParseError::Malformed);
        }

        let (min, float, max) = match parts.len() {
            1 => {
                // Single-element interval: requires [..] exactly, even in
                // the degenerate whitespace form ("( )" is rejected while
                // "[ ]" parses as unbounded).
                if !min_inclusive || !max_inclusive {
                    return Err(RangeParseError::Malformed);
                }
                if parts[0].trim().is_empty() {
                    (None, None, None)
                } else {
                    // The single-element form never enters the float
                    // grammar: any '*' fails version-charset validation, so
                    // "[*]", "[1.0.*]", "[1*]", and even "[0*]" all reject
                    // (unlike the two-part min slot) — oracle-pinned.
                    let v = NuGetVersion::parse(parts[0]).map_err(RangeParseError::BadVersion)?;
                    (Some(v.clone()), None, Some(v))
                }
            }
            2 => {
                // Preserve spaces next to a wildcard for `parse_lower_bound`.
                let min = if parts[0].trim().is_empty() {
                    None
                } else {
                    Some(parse_lower_bound(parts[0])?)
                };
                let max = if parts[1].trim().is_empty() {
                    None
                } else {
                    // '*' is not a valid version character, so a float in
                    // the max slot fails version parse naturally.
                    Some(
                        NuGetVersion::parse(parts[1].trim())
                            .map_err(RangeParseError::BadVersion)?,
                    )
                };
                let (min, float) = match min {
                    Some((v, f)) => (Some(v), f),
                    None => (None, None),
                };
                (min, float, max)
            }
            _ => return Err(RangeParseError::Malformed),
        };

        // Bound ordering: min above max rejects; equal bounds reject only
        // on *mixed* inclusivity ("[1.0,1.0)" invalid, "(1.0,1.0)" is a
        // legal empty range) — oracle-pinned.
        if let (Some(min_v), Some(max_v)) = (&min, &max) {
            match min_v.cmp(max_v) {
                Ordering::Greater => return Err(RangeParseError::Malformed),
                Ordering::Equal if min_inclusive != max_inclusive => {
                    return Err(RangeParseError::Malformed);
                }
                _ => {}
            }
        }

        Ok(VersionRange {
            // An absent bound coerces its inclusivity flag off ("[,2.0]"
            // reports IsMinInclusive=false and prints "(, 2.0.0]").
            min_inclusive: min.is_some() && min_inclusive,
            max_inclusive: max.is_some() && max_inclusive,
            min,
            max,
            float,
        })
    }

    /// The lower bound, if present. For a floating requirement such as
    /// `1.2.*`, this is the minimum implied by the pattern (`1.2.0`).
    pub fn min_version(&self) -> Option<&NuGetVersion> {
        self.min.as_ref()
    }

    /// The upper bound, if present.
    pub fn max_version(&self) -> Option<&NuGetVersion> {
        self.max.as_ref()
    }

    /// Does the range include its lower bound? Returns `false` if there's no minimum.
    pub fn is_min_inclusive(&self) -> bool {
        self.min_inclusive
    }

    /// Does the range include its upper bound? Returns `false` if there's no maximum.
    pub fn is_max_inclusive(&self) -> bool {
        self.max_inclusive
    }

    /// Does the range specify a lower bound?
    pub fn has_lower_bound(&self) -> bool {
        self.min.is_some()
    }

    /// Does the range specify an upper bound?
    pub fn has_upper_bound(&self) -> bool {
        self.max.is_some()
    }

    /// Would NuGet need to choose a version using a floating pattern?
    /// The offline resolver declines these requirements.
    pub fn is_floating(&self) -> bool {
        self.float.is_some()
    }

    /// Which parts of the version can vary, or `None` for a non-floating range.
    pub fn float_behavior(&self) -> Option<FloatBehavior> {
        self.float.as_ref().map(|f| f.behavior)
    }

    /// Does `version` fall within the bounds?
    ///
    /// This checks only the bounds, as NuGet's `VersionRangeBase.Satisfies`
    /// does. A prerelease can fall between two stable versions. Similarly,
    /// `1.2.*` sets a minimum of `1.2.0` and leaves the upper bound open,
    /// so even `3.0` passes this check. Choosing which version to install
    /// requires the resolver's separate rules.
    ///
    /// ```
    /// use borzoi_nuget::{NuGetVersion, VersionRange};
    ///
    /// let interval = VersionRange::parse("[1.0, 2.0)").unwrap();
    /// assert!(interval.satisfies(&NuGetVersion::parse("2.0-beta").unwrap()));
    /// assert!(!interval.satisfies(&NuGetVersion::parse("2.0").unwrap()));
    ///
    /// let floating = VersionRange::parse("1.2.*").unwrap();
    /// assert!(floating.satisfies(&NuGetVersion::parse("3.0").unwrap()));
    /// ```
    pub fn satisfies(&self, version: &NuGetVersion) -> bool {
        if let Some(min) = &self.min {
            let ord = version.cmp(min);
            if self.min_inclusive {
                if ord == Ordering::Less {
                    return false;
                }
            } else if ord != Ordering::Greater {
                return false;
            }
        }
        if let Some(max) = &self.max {
            let ord = version.cmp(max);
            if self.max_inclusive {
                if ord == Ordering::Greater {
                    return false;
                }
            } else if ord != Ordering::Less {
                return false;
            }
        }
        true
    }

    /// Write both bounds in interval notation, as `Display` does. For example,
    /// `[1.0]` becomes `[1.0.0, 1.0.0]` and `1.2.*` becomes `[1.2.*, )`.
    ///
    /// Keep the parsed range if you need the exact minimum. For example,
    /// NuGet reads `1.9*` with a minimum of `1.90.0` but prints it as `[1.*, )`.
    pub fn to_normalized_string(&self) -> String {
        let min_text = match (&self.float, &self.min) {
            (Some(f), _) => f.pattern.clone(),
            (None, Some(v)) => v.to_normalized_string(),
            (None, None) => String::new(),
        };
        let open = if self.min_inclusive { '[' } else { '(' };
        let close = if self.max_inclusive { ']' } else { ')' };
        let max_text = match &self.max {
            Some(v) => v.to_normalized_string(),
            None => String::new(),
        };
        format!("{open}{min_text}, {max_text}{close}")
    }
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_normalized_string())
    }
}

impl FromStr for VersionRange {
    type Err = RangeParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        VersionRange::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> VersionRange {
        VersionRange::parse(s).unwrap_or_else(|e| panic!("{s:?} should parse: {e}"))
    }

    fn v(s: &str) -> NuGetVersion {
        NuGetVersion::parse(s).unwrap()
    }

    #[test]
    fn bare_version_is_inclusive_minimum() {
        let range = r("1.2.3");
        assert!(range.satisfies(&v("1.2.3")));
        assert!(range.satisfies(&v("99.0.0")));
        assert!(!range.satisfies(&v("1.2.2")));
        assert_eq!(range.to_normalized_string(), "[1.2.3, )");
    }

    #[test]
    fn interval_inclusivity() {
        let range = r("[1.0, 2.0)");
        assert!(range.satisfies(&v("1.0.0")));
        assert!(range.satisfies(&v("1.9.9")));
        assert!(!range.satisfies(&v("2.0.0")));
        assert!(!range.satisfies(&v("0.9.9")));
        assert_eq!(range.to_normalized_string(), "[1.0.0, 2.0.0)");
    }

    #[test]
    fn exact_pin() {
        let range = r("[1.0]");
        assert!(range.satisfies(&v("1.0.0")));
        assert!(!range.satisfies(&v("1.0.1")));
        assert_eq!(range.to_normalized_string(), "[1.0.0, 1.0.0]");
    }

    #[test]
    fn open_lower_bound() {
        let range = r("(, 2.0]");
        assert!(range.satisfies(&v("0.0.1")));
        assert!(range.satisfies(&v("2.0.0")));
        assert!(!range.satisfies(&v("2.0.1")));
    }

    #[test]
    fn prerelease_inside_stable_bounds_satisfies() {
        // NuGet's prerelease gating is a resolver concern, not Satisfies.
        let range = r("[1.0, 2.0]");
        assert!(range.satisfies(&v("1.5.0-beta")));
        // But a prerelease of the *excluded max* itself is below the max.
        assert!(r("[1.0, 2.0)").satisfies(&v("2.0.0-beta")));
    }

    #[test]
    fn floats_parse_and_bound_from_base() {
        let range = r("1.2.*");
        assert!(range.is_floating());
        assert_eq!(range.float_behavior(), Some(FloatBehavior::Patch));
        assert_eq!(range.min_version(), Some(&v("1.2.0")));
        assert!(range.satisfies(&v("1.2.5")));
        // Satisfies is bounds-only: the float does not cap the version.
        assert!(range.satisfies(&v("3.0.0")));
        assert!(!range.satisfies(&v("1.1.9")));
    }

    #[test]
    fn obvious_rejections() {
        for bad in [
            "",
            "[1.0",
            "1.0]",
            "[1.0,2.0,3.0]",
            "[,]",
            "(,)",
            "(1.0)",
            "[1.0,2.0.*]",
            "*.1",
            "1.*.2",
            "banana",
        ] {
            assert!(
                VersionRange::parse(bad).is_err(),
                "{bad:?} should not parse"
            );
        }
    }

    /// The LSP logs these errors when reading a package or restore graph.
    /// Check that each error names its cause, including any error in a bound.
    #[test]
    fn each_parse_error_renders_its_own_cause() {
        let cases = [
            ("", RangeParseError::Empty, "empty"),
            ("[1.0", RangeParseError::Malformed, "malformed"),
            (
                "banana",
                RangeParseError::BadVersion(VersionParseError::BadNumericPart),
                "bad version bound",
            ),
            (
                "1.0-",
                RangeParseError::BadVersion(VersionParseError::BadReleaseLabel),
                "bad version bound",
            ),
            ("1.+2.*", RangeParseError::BadFloat, "floating-version"),
        ];
        let mut rendered = Vec::new();
        for (input, expected, cause) in cases {
            let error = VersionRange::parse(input).expect_err(input);
            assert_eq!(error, expected, "{input:?}");
            let message = error.to_string();
            assert!(
                message.contains(cause),
                "{input:?}: {message:?} does not name its cause, {cause:?}"
            );
            if let RangeParseError::BadVersion(inner) = error {
                assert!(
                    message.contains(&inner.to_string()),
                    "{input:?}: {message:?} omits the bound's reason {inner}"
                );
            }
            assert!(
                !rendered.contains(&message),
                "{input:?} renders {message:?}, as an earlier variant does"
            );
            rendered.push(message);
        }
    }
}
