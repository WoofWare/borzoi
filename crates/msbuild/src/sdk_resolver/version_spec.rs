//! Choose an installed .NET SDK version that meets [`VersionSpec`].
//!
//! For example, `9.0.100` and `9.0.101` are patches in the same feature
//! band, `9.0.1xx`. Moving from `9.0.101` to `9.0.200` changes bands.
//! [`RollForward`] controls how far the selection can move and which
//! version wins when several qualify.

use super::SdkVersion;

/// How to select an installed .NET SDK when the project requests a version.
/// No policy accepts an older version.
///
/// For example, suppose a project requests `9.0.100` and you have both
/// `9.0.100` and `9.0.105` installed. [`Self::Patch`] prefers the exact
/// match, so it picks `9.0.100`. [`Self::LatestPatch`] and [`Self::Feature`]
/// both pick `9.0.105`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollForward {
    /// Require the exact version.
    Disable,
    /// Prefer the exact version. If it's missing, take the highest eligible
    /// patch in the same feature band. This is the default for a version
    /// specified in `global.json`.
    Patch,
    /// Keep the major and minor versions. Take the highest patch in the
    /// first eligible feature band, starting with the requested band.
    Feature,
    /// As for [`Self::Feature`], but try later minor versions in ascending
    /// order if necessary. Keep the major version.
    Minor,
    /// As for [`Self::Minor`], but also try later major versions in
    /// ascending order if necessary.
    Major,
    /// Take the highest eligible version in the requested feature band.
    LatestPatch,
    /// Take the highest eligible version with the same major and minor numbers.
    LatestFeature,
    /// Take the highest eligible version with the same major number.
    LatestMinor,
    /// Take the highest eligible version. This is the default when
    /// `global.json` specifies no version.
    LatestMajor,
}

/// The requested .NET SDK version, which newer versions can replace it
/// and whether prereleases are eligible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSpec {
    version: Option<SdkVersion>,
    roll_forward: RollForward,
    allow_prerelease: bool,
}

impl VersionSpec {
    /// Request `version` and allow newer versions according to `roll_forward`.
    /// Pass the effective prerelease setting, including any override from
    /// `global.json`. Requesting a prerelease always enables prereleases.
    pub fn with_version(
        version: SdkVersion,
        roll_forward: RollForward,
        allow_prerelease: bool,
    ) -> Self {
        let allow_prerelease = allow_prerelease || version.is_prerelease();
        Self {
            version: Some(version),
            roll_forward,
            allow_prerelease,
        }
    }

    /// Choose the highest installed version, excluding prereleases if
    /// `allow_prerelease` is false.
    pub fn any_version(allow_prerelease: bool) -> Self {
        Self {
            version: None,
            roll_forward: RollForward::LatestMajor,
            allow_prerelease,
        }
    }

    /// The requested version, if any, before checking what's installed.
    pub fn version(&self) -> Option<&SdkVersion> {
        self.version.as_ref()
    }

    /// Which policy to apply when choosing among the installed versions.
    pub fn roll_forward(&self) -> RollForward {
        self.roll_forward
    }

    /// Whether prerelease SDKs are eligible for selection.
    pub fn allow_prerelease(&self) -> bool {
        self.allow_prerelease
    }
}

/// Select an installed SDK that meets `spec`, or return `None` if none
/// qualifies. Without a version specification, choose the highest version
/// including prereleases.
pub fn select_sdk_version<'a>(
    candidates: &'a [SdkVersion],
    spec: Option<&VersionSpec>,
) -> Option<&'a SdkVersion> {
    let Some(spec) = spec else {
        return candidates.iter().max();
    };

    // Step 1: filter to the admitted set.
    let admitted: Vec<&SdkVersion> = candidates.iter().filter(|c| admits(c, spec)).collect();
    if admitted.is_empty() {
        return None;
    }

    // Step 2: apply the selection rule.
    let Some(pin) = spec.version.as_ref() else {
        // No pin ⇒ only `LatestMajor` makes sense (enforced by
        // constructors), and that means "highest".
        return admitted.into_iter().max();
    };

    match spec.roll_forward {
        RollForward::Disable => {
            // Admission already enforced exact match; just return it.
            admitted.into_iter().find(|c| *c == pin)
        }
        RollForward::LatestPatch
        | RollForward::LatestFeature
        | RollForward::LatestMinor
        | RollForward::LatestMajor => admitted.into_iter().max(),
        RollForward::Patch => {
            // Upstream's `exact_match_preferred()` is true for
            // `disable` and `patch`: probe the pin first, then fall
            // through to the cascade. Within Patch's admitted set
            // every candidate shares a band, so the cascade reduces
            // to "highest in band" — but the exact-pin shortcut can
            // still beat a strictly-higher patch in the same band.
            if let Some(exact) = admitted.iter().copied().find(|c| *c == pin) {
                return Some(exact);
            }
            cascade(&admitted)
        }
        RollForward::Feature | RollForward::Minor | RollForward::Major => cascade(&admitted),
    }
}

/// Does `spec` admit `candidate`? Implements the "admission predicate"
/// half of each [`RollForward`] variant's semantics.
fn admits(candidate: &SdkVersion, spec: &VersionSpec) -> bool {
    // Prerelease gating sits above the per-variant logic. If the pin
    // is itself a prerelease, `VersionSpec::with_version` coerced
    // `allow_prerelease` to `true`, so this branch only excludes
    // prereleases when the pin is stable (or no pin) and the caller
    // didn't opt in.
    if candidate.is_prerelease() && !spec.allow_prerelease {
        return false;
    }
    let Some(pin) = spec.version.as_ref() else {
        // No pin: only `LatestMajor` is meaningful, and it admits
        // anything past the prerelease filter.
        return matches!(spec.roll_forward, RollForward::LatestMajor);
    };
    match spec.roll_forward {
        RollForward::Disable => candidate == pin,
        RollForward::Patch => same_band(candidate, pin) && candidate >= pin,
        RollForward::Feature => {
            candidate.major() == pin.major() && candidate.minor() == pin.minor() && candidate >= pin
        }
        RollForward::Minor => candidate.major() == pin.major() && candidate >= pin,
        RollForward::Major => candidate >= pin,
        // The `Latest*` variants share their structural filter with
        // the non-latest variant of the same level; the difference
        // sits in the *selection rule* (max under filter vs. cascade
        // + exact-pin preference), not the admission predicate. In
        // particular, upstream's `matches_policy` enforces
        // `current >= requested_version` for every variant once a
        // pin is in play — including the `latest*` ones — so a
        // `latestMajor` pin to `9.0.100` still refuses `8.0.401`.
        RollForward::LatestPatch => same_band(candidate, pin) && candidate >= pin,
        RollForward::LatestFeature => {
            candidate.major() == pin.major() && candidate.minor() == pin.minor() && candidate >= pin
        }
        RollForward::LatestMinor => candidate.major() == pin.major() && candidate >= pin,
        RollForward::LatestMajor => candidate >= pin,
    }
}

/// Cascading selection for `Patch`/`Feature`/`Minor`/`Major`.
///
/// Mirrors upstream's pairwise `is_better_match` rule: among two
/// admitted candidates, take the higher when they share a
/// `(major, minor, feature_band)` triple, else take the lower
/// overall. Applied transitively, this picks the candidate whose
/// `(major, minor, feature_band)` triple is minimum and whose
/// version is maximum within that triple.
///
/// `Feature` keeps `(major, minor)` fixed via admission, so the key
/// effectively reduces to `feature_band`. `Patch` keeps the full
/// triple fixed, so the key is constant and the cascade degenerates
/// to "max in admitted". The exact-pin preference for `Patch` is
/// applied by the caller *before* invoking this function — upstream
/// only treats `disable` and `patch` as `exact_match_preferred`.
fn cascade<'a>(admitted: &[&'a SdkVersion]) -> Option<&'a SdkVersion> {
    let min_key = admitted.iter().map(|c| cascade_key(c)).min()?;
    admitted
        .iter()
        .copied()
        .filter(|c| cascade_key(c) == min_key)
        .max()
}

fn cascade_key(v: &SdkVersion) -> (u64, u64, u64) {
    (v.major(), v.minor(), v.feature_band())
}

fn same_band(a: &SdkVersion, b: &SdkVersion) -> bool {
    a.major() == b.major() && a.minor() == b.minor() && a.feature_band() == b.feature_band()
}

#[cfg(test)]
mod tests;
