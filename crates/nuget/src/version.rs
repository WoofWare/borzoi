//! Parse, compare and print NuGet package versions.
//!
//! A version can have one to four numeric parts. NuGet fills in missing
//! parts with zeroes and omits a zero revision when printing a version.
//! Use [`NuGetVersion::to_full_string`] if you want to keep build metadata.
//!
//! ```
//! use borzoi_nuget::NuGetVersion;
//!
//! let version = NuGetVersion::parse("1.2-Beta.3+build.7").unwrap();
//! assert_eq!(version.to_normalized_string(), "1.2.0-Beta.3");
//! assert_eq!(version.to_full_string(), "1.2.0-Beta.3+build.7");
//! assert_eq!(version, NuGetVersion::parse("1.2.0.0-beta.3").unwrap());
//! ```
//!
//! # Comparing versions
//!
//! A stable version sorts after its prereleases. For example,
//! `1.0-beta.2 < 1.0-beta.10 < 1.0`. NuGet compares each prerelease label
//! as a signed 32-bit integer when possible. Numeric labels sort before
//! text labels, which NuGet compares without regard to case. Neither
//! ordering nor equality takes build metadata into account.
//!
//! Two versions can tie in this ordering even when NuGet treats them as
//! distinct package versions. Use [`NuGetVersion::eq_strict`] when you need
//! to tell those versions apart.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

/// A package version such as `1.2.3` or `2.0-rc.1`.
///
/// `==` compares versions as NuGet sorts them. Use [`Self::eq_strict`] to
/// check whether NuGet considers two versions of a package identical.
#[derive(Debug, Clone)]
pub struct NuGetVersion {
    major: u32,
    minor: u32,
    patch: u32,
    revision: u32,
    /// Prerelease labels in their original case. Stable releases have none.
    release_labels: Vec<String>,
    /// Build metadata after `+`, in its original case.
    metadata: Option<String>,
}

/// Why [`NuGetVersion::parse`] rejected a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionParseError {
    /// The input was empty or contained only whitespace.
    Empty,
    /// A numeric part was empty, wasn't a number or exceeded `i32::MAX`.
    BadNumericPart,
    /// A version can have at most four numeric parts.
    WrongPartCount,
    /// A prerelease label was empty, used a character outside `[0-9A-Za-z-]`
    /// or consisted entirely of digits with a leading zero, such as `01`.
    BadReleaseLabel,
    /// A component of the build metadata was empty or contained a character
    /// outside `[0-9A-Za-z-]`. For example, `1.0+a..b` has an empty component.
    BadMetadata,
}

impl fmt::Display for VersionParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            VersionParseError::Empty => "empty version string",
            VersionParseError::BadNumericPart => {
                "numeric version component is empty, non-numeric, or exceeds Int32"
            }
            VersionParseError::WrongPartCount => "more than four numeric version components",
            VersionParseError::BadReleaseLabel => "empty or invalid release label",
            VersionParseError::BadMetadata => "empty or invalid build metadata",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for VersionParseError {}

/// Can this byte occur in a prerelease label or in build metadata?
fn is_label_or_metadata_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

/// Read one numeric part, allowing surrounding whitespace and leading zeroes.
fn parse_component(component: &str) -> Result<u32, VersionParseError> {
    // Oracle-verified: the AllowLeading/TrailingWhite trimming is full
    // Char.IsWhiteSpace (U+00A0 included), not the narrow ASCII set.
    let t = component.trim_matches(char::is_whitespace);
    let t = t.strip_prefix('+').unwrap_or(t);
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return Err(VersionParseError::BadNumericPart);
    }
    let significant = t.trim_start_matches('0');
    if significant.len() > 10 {
        return Err(VersionParseError::BadNumericPart);
    }
    let value: u64 = if significant.is_empty() {
        0
    } else {
        significant
            .parse()
            .map_err(|_| VersionParseError::BadNumericPart)?
    };
    if value > i32::MAX as u64 {
        return Err(VersionParseError::BadNumericPart);
    }
    Ok(value as u32)
}

impl NuGetVersion {
    /// Parse a NuGet version. Each numeric part can have leading zeroes and
    /// surrounding whitespace. For example, `01. 2` parses as `1.2.0`.
    ///
    /// Separate prerelease labels with dots. A label consisting entirely of
    /// digits must omit leading zeroes, so `1.0-rc.01` is invalid.
    pub fn parse(input: &str) -> Result<NuGetVersion, VersionParseError> {
        // NuGet trims the whole string up front (Char.IsWhiteSpace set,
        // which Rust's char::is_whitespace matches).
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(VersionParseError::Empty);
        }

        // The first '-' before any '+' starts the prerelease labels.
        // Everything after the first '+' is metadata. A second '+' is
        // therefore part of the metadata and fails validation there.
        let mut dash = None;
        let mut plus = None;
        for (i, c) in trimmed.char_indices() {
            match c {
                '-' if dash.is_none() && plus.is_none() => dash = Some(i),
                '+' if plus.is_none() => plus = Some(i),
                _ => {}
            }
        }
        let version_part = &trimmed[..dash.or(plus).unwrap_or(trimmed.len())];
        let release_part = dash.map(|d| &trimmed[d + 1..plus.unwrap_or(trimmed.len())]);
        let metadata_part = plus.map(|p| &trimmed[p + 1..]);

        if version_part.is_empty() {
            return Err(VersionParseError::BadNumericPart);
        }

        // System.Version needs >= 2 components, so NuGet appends ".0" to a
        // bare "1" before handing over.
        let padded;
        let effective = if version_part.contains('.') {
            version_part
        } else {
            padded = format!("{version_part}.0");
            &padded
        };
        let components: Vec<&str> = effective.split('.').collect();
        if components.len() > 4 {
            return Err(VersionParseError::WrongPartCount);
        }
        let mut nums = [0u32; 4];
        for (slot, component) in nums.iter_mut().zip(&components) {
            *slot = parse_component(component)?;
        }

        let mut release_labels = Vec::new();
        if let Some(release) = release_part {
            for label in release.split('.') {
                if label.is_empty() || !label.bytes().all(is_label_or_metadata_byte) {
                    return Err(VersionParseError::BadReleaseLabel);
                }
                // Only all-digit labels are subject to this rule. NuGet
                // accepts "-01" here, then compares it as the number -1.
                if label.len() > 1
                    && label.as_bytes()[0] == b'0'
                    && label.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(VersionParseError::BadReleaseLabel);
                }
                release_labels.push(label.to_owned());
            }
        }

        let metadata = match metadata_part {
            None => None,
            Some(m) => {
                if m.is_empty()
                    || m.split('.')
                        .any(|p| p.is_empty() || !p.bytes().all(is_label_or_metadata_byte))
                {
                    return Err(VersionParseError::BadMetadata);
                }
                Some(m.to_owned())
            }
        };

        Ok(NuGetVersion {
            major: nums[0],
            minor: nums[1],
            patch: nums[2],
            revision: nums[3],
            release_labels,
            metadata,
        })
    }

    /// Major component.
    pub fn major(&self) -> u32 {
        self.major
    }

    /// Minor component (0 when absent from the input).
    pub fn minor(&self) -> u32 {
        self.minor
    }

    /// Patch component (0 when absent from the input).
    pub fn patch(&self) -> u32 {
        self.patch
    }

    /// The fourth number, or zero if omitted. For example, `1.2.3.4` has
    /// revision 4.
    pub fn revision(&self) -> u32 {
        self.revision
    }

    /// The prerelease labels, with their original spelling. For example,
    /// `1.0-Beta.2` has labels `Beta` and `2`. A stable version has none.
    pub fn release_labels(&self) -> &[String] {
        &self.release_labels
    }

    /// The text after `+`, if present. Version comparisons ignore it.
    pub fn metadata(&self) -> Option<&str> {
        self.metadata.as_deref()
    }

    /// Does the version have prerelease labels?
    pub fn is_prerelease(&self) -> bool {
        !self.release_labels.is_empty()
    }

    /// Would NuGet treat these as the same version of a package?
    ///
    /// NuGet compares prerelease labels as text when checking identity
    /// (`VersionComparer.Default.Equals`). For example, the labels `-0`
    /// and `0` sort together as the number zero, but they name distinct
    /// versions. Both comparisons ignore case and build metadata.
    ///
    /// ```
    /// use borzoi_nuget::NuGetVersion;
    ///
    /// let a = NuGetVersion::parse("1.0--0").unwrap();
    /// let b = NuGetVersion::parse("1.0-0").unwrap();
    /// assert_eq!(a, b);
    /// assert!(!a.eq_strict(&b));
    /// ```
    pub fn eq_strict(&self, other: &NuGetVersion) -> bool {
        (self.major, self.minor, self.patch, self.revision)
            == (other.major, other.minor, other.patch, other.revision)
            && self.release_labels.len() == other.release_labels.len()
            && self
                .release_labels
                .iter()
                .zip(&other.release_labels)
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    }

    /// Print `major.minor.patch`, any nonzero revision, and any prerelease
    /// labels in their original case. This is also what `Display` prints.
    /// To include build metadata, use [`Self::to_full_string`].
    pub fn to_normalized_string(&self) -> String {
        let mut s = format!("{}.{}.{}", self.major, self.minor, self.patch);
        if self.revision != 0 {
            s.push('.');
            s.push_str(&self.revision.to_string());
        }
        if !self.release_labels.is_empty() {
            s.push('-');
            s.push_str(&self.release_labels.join("."));
        }
        s
    }

    /// Print the normalised version with any `+metadata` included.
    pub fn to_full_string(&self) -> String {
        let mut s = self.to_normalized_string();
        if let Some(m) = &self.metadata {
            s.push('+');
            s.push_str(m);
        }
        s
    }
}

impl fmt::Display for NuGetVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_normalized_string())
    }
}

impl FromStr for NuGetVersion {
    type Err = VersionParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        NuGetVersion::parse(s)
    }
}

/// How NuGet orders a prerelease label. A number too large for `i32`
/// sorts as text.
enum LabelKey<'a> {
    Numeric(i32),
    Alpha(&'a str),
}

fn label_key(label: &str) -> LabelKey<'_> {
    match parse_numeric_label(label) {
        Some(n) => LabelKey::Numeric(n),
        None => LabelKey::Alpha(label),
    }
}

/// Parse a prerelease label as a signed 32-bit integer, if possible.
fn parse_numeric_label(label: &str) -> Option<i32> {
    let (negative, digits) = match label.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, label),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let significant = digits.trim_start_matches('0');
    if significant.len() > 10 {
        return None;
    }
    let magnitude: i64 = if significant.is_empty() {
        0
    } else {
        significant.parse().ok()?
    };
    let value = if negative { -magnitude } else { magnitude };
    i32::try_from(value).ok()
}

fn compare_labels(a: &str, b: &str) -> Ordering {
    match (label_key(a), label_key(b)) {
        (LabelKey::Numeric(x), LabelKey::Numeric(y)) => x.cmp(&y),
        // Numeric labels sort below alphanumeric ones.
        (LabelKey::Numeric(_), LabelKey::Alpha(_)) => Ordering::Less,
        (LabelKey::Alpha(_), LabelKey::Numeric(_)) => Ordering::Greater,
        (LabelKey::Alpha(x), LabelKey::Alpha(y)) => {
            // OrdinalIgnoreCase; labels are validated ASCII so this is exact.
            x.bytes()
                .map(|b| b.to_ascii_lowercase())
                .cmp(y.bytes().map(|b| b.to_ascii_lowercase()))
        }
    }
}

impl Ord for NuGetVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        let nums = (self.major, self.minor, self.patch, self.revision).cmp(&(
            other.major,
            other.minor,
            other.patch,
            other.revision,
        ));
        if nums != Ordering::Equal {
            return nums;
        }
        match (self.is_prerelease(), other.is_prerelease()) {
            (false, false) => Ordering::Equal,
            // A stable version outranks any prerelease of the same numbers.
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (true, true) => {
                for (a, b) in self.release_labels.iter().zip(&other.release_labels) {
                    let ord = compare_labels(a, b);
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
                // Shared prefix equal: the longer label list is greater
                // (1.0-a < 1.0-a.b).
                self.release_labels.len().cmp(&other.release_labels.len())
            }
        }
    }
}

impl PartialOrd for NuGetVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for NuGetVersion {
    fn eq(&self, other: &Self) -> bool {
        // Rust's Eq and Ord must agree. NuGet's Compare and Equals can
        // disagree on numeric labels, so eq_strict exposes Equals separately.
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for NuGetVersion {}

impl Hash for NuGetVersion {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.major, self.minor, self.patch, self.revision).hash(state);
        state.write_usize(self.release_labels.len());
        for label in &self.release_labels {
            // Rust requires equal values to hash alike. The labels "-0" and
            // "0" sort together, so hash both as the integer zero.
            match label_key(label) {
                LabelKey::Numeric(n) => {
                    state.write_u8(0);
                    state.write_i32(n);
                }
                LabelKey::Alpha(a) => {
                    state.write_u8(1);
                    for b in a.bytes() {
                        state.write_u8(b.to_ascii_lowercase());
                    }
                    state.write_u8(0xff); // terminator, not a valid label byte
                }
            }
        }
        // Metadata deliberately excluded: 1.0+a == 1.0+b.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> NuGetVersion {
        NuGetVersion::parse(s).unwrap_or_else(|e| panic!("{s:?} should parse: {e}"))
    }

    #[test]
    fn partial_versions_pad_with_zeros() {
        assert_eq!(v("1").to_normalized_string(), "1.0.0");
        assert_eq!(v("1.2").to_normalized_string(), "1.2.0");
        assert_eq!(v("1.2.3").to_normalized_string(), "1.2.3");
    }

    #[test]
    fn revision_kept_only_when_nonzero() {
        assert_eq!(v("1.2.3.4").to_normalized_string(), "1.2.3.4");
        assert_eq!(v("1.2.3.0").to_normalized_string(), "1.2.3");
    }

    #[test]
    fn leading_zeros_normalise_away() {
        assert_eq!(v("01.002.0003").to_normalized_string(), "1.2.3");
    }

    #[test]
    fn whole_string_and_component_whitespace_tolerated() {
        assert_eq!(v(" 1.0.0\t").to_normalized_string(), "1.0.0");
        // System.Version also accepts whitespace after a dot.
        assert_eq!(v("1. 2.3").to_normalized_string(), "1.2.3");
    }

    #[test]
    fn ordering_basics() {
        assert!(v("1.0.0") < v("1.0.1"));
        assert!(v("1.0.0.1") > v("1.0.0"));
        assert!(v("1.0.0-beta") < v("1.0.0"));
        assert!(v("1.0.0-alpha") < v("1.0.0-beta"));
        assert!(v("1.0.0-beta.2") < v("1.0.0-beta.11"), "numeric labels");
        assert!(v("1.0.0-a") < v("1.0.0-a.b"), "longer label list wins");
        assert!(v("1.0.0-1") < v("1.0.0-a"), "numeric below alphanumeric");
    }

    #[test]
    fn negative_numeric_labels_are_numeric() {
        // int.TryParse("-1") succeeds, so "-1" is a numeric label.
        assert!(v("1.0.0--1") < v("1.0.0-0"));
        assert!(v("1.0.0--1") < v("1.0.0-a"));
    }

    #[test]
    fn equality_ignores_case_and_metadata() {
        assert_eq!(v("1.0.0-BETA"), v("1.0.0-beta"));
        assert_eq!(v("1.0.0+left"), v("1.0.0+right"));
        assert_eq!(v("1.0.0+meta"), v("1.0.0"));
    }

    #[test]
    fn strict_equality_is_nugets_identity() {
        // == follows Compare; eq_strict follows Equals. They disagree
        // exactly where NuGet's comparer is inconsistent with itself:
        // "-0" and "0" are both the integer zero to Compare but different
        // strings to Equals. ("01" vs "1" would be another such pair, but
        // leading-zero numeric labels don't parse in the first place.)
        assert_eq!(v("1.0.0--0"), v("1.0.0-0"));
        assert!(!v("1.0.0--0").eq_strict(&v("1.0.0-0")));
        assert!(v("1.0.0-BETA").eq_strict(&v("1.0.0-beta")));
        assert!(v("1.0.0+left").eq_strict(&v("1.0.0+right")));
    }

    #[test]
    fn full_string_carries_metadata() {
        assert_eq!(
            v("1.0.0-rc.1+build.5").to_full_string(),
            "1.0.0-rc.1+build.5"
        );
        assert_eq!(v("1.0.0-rc.1+build.5").to_normalized_string(), "1.0.0-rc.1");
    }

    #[test]
    fn obvious_rejections() {
        for bad in [
            "",
            "1.0.0-",
            "1.0.0+",
            "1..0",
            "1.0.0.0.0",
            "-1.0.0",
            "banana",
        ] {
            assert!(
                NuGetVersion::parse(bad).is_err(),
                "{bad:?} should not parse"
            );
        }
    }
}
