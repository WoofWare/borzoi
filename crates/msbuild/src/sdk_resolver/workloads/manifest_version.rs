//! The order in which `SdkDirectoryWorkloadManifestProvider.ResolveManifestDirectory`
//! picks a manifest's version directory: the provider's private
//! `VersionCompare`, folded over the candidates in enumeration order
//! (`Aggregate((d1, d2) => VersionCompare(d1, d2) > 0 ? d1 : d2)`).
//!
//! `VersionCompare(a, b)` is 0 when the names are equal (ordinal). Otherwise
//! it splits each name at its first `-` and compares the cores as
//! `System.Version` does (two to four components; a missing build or revision
//! is -1, below 0). Only when the cores are equal does it compare the rest
//! of each name, the `-` included, as the prerelease of a `ReleaseVersion`
//! (`1.1.1-…`, or none), so the first identifier always carries the `-` and
//! is never numeric: `1.0.0-10` sorts below `1.0.0-9`. (A provider older than
//! SDK 10.0.100 may read the rest without the `-`:
//! [`ManifestVersion::orders_alike_before_sdk_10`].)
//!
//! `ReleaseVersion`'s precedence: a version without a prerelease is above one
//! with; identifiers compare left to right, two all-digit ones by length and
//! then digit by digit (so `01` is above `2`), an all-digit one below any
//! other, and any other two ordinally; a longer list is above its prefix.
//!
//! [`ManifestVersion::parse`] certifies a subset of what both parsers take:
//! a core of two to four components of one to nine ASCII digits, and a rest
//! of dot-separated identifiers of ASCII letters, digits and `-`, none empty.
//! Outside it the reference may throw (a `System.Version` it cannot parse, a
//! prerelease `ReleaseVersion` refuses), so the provider's comparison is not
//! certainly ours; a name it never compares (the only candidate) needs no
//! parse at all. `workload_locator_diff` grades both against the resolver.

use std::cmp::Ordering;

/// A manifest version directory's name, as `VersionCompare` reads it.
#[derive(Debug)]
pub(super) struct ManifestVersion<'a> {
    name: &'a str,
    /// `System.Version`'s four fields, a missing one -1.
    core: [i64; 4],
    /// The name from its first `-` on, the `-` included.
    prerelease: Option<&'a str>,
}

impl<'a> ManifestVersion<'a> {
    /// `name` as `VersionCompare` reads it, if it lies in the certified
    /// subset (see the module docs).
    pub(super) fn parse(name: &'a str) -> Option<Self> {
        let (core, prerelease) = match name.find('-') {
            Some(dash) => (&name[..dash], Some(&name[dash..])),
            None => (name, None),
        };
        let components: Vec<&str> = core.split('.').collect();
        if !(2..=4).contains(&components.len())
            || !components
                .iter()
                .all(|c| (1..=9).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let mut fields = [-1i64; 4];
        for (field, component) in fields.iter_mut().zip(&components) {
            *field = component.parse().ok()?;
        }
        if let Some(prerelease) = prerelease
            && !prerelease.split('.').all(|identifier| {
                !identifier.is_empty()
                    && identifier
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return None;
        }
        Some(ManifestVersion {
            name,
            core: fields,
            prerelease,
        })
    }

    /// Whether every provider orders this version among others as
    /// [`Self::compare`] does, those older than SDK 10.0.100 included. SDK
    /// 8.0.4xx's parses `1.1.1` and the rest of the name as one version, and SDK
    /// 8.0.1xx's the name itself, so the first identifier loses its `-`: an
    /// all-digit one compares as a number (`1.0.0-10` above `1.0.0-9`), and an
    /// empty one is refused.
    pub(super) fn orders_alike_before_sdk_10(&self) -> bool {
        self.prerelease.is_none_or(|prerelease| {
            let first = prerelease[1..].split('.').next().unwrap_or_default();
            !first.bytes().all(|b| b.is_ascii_digit())
        })
    }

    /// `VersionCompare(self, other)`: `Equal` for two names it cannot tell
    /// apart as well as for one name.
    pub(super) fn compare(&self, other: &ManifestVersion<'_>) -> Ordering {
        if self.name == other.name {
            return Ordering::Equal;
        }
        self.core
            .cmp(&other.core)
            .then_with(|| compare_prereleases(self.prerelease, other.prerelease))
    }
}

/// `ReleaseVersion.CompareIdentifiers` of two prereleases.
fn compare_prereleases(a: Option<&str>, b: Option<&str>) -> Ordering {
    let (a, b) = match (a, b) {
        (None, None) => return Ordering::Equal,
        (None, Some(_)) => return Ordering::Greater,
        (Some(_), None) => return Ordering::Less,
        (Some(a), Some(b)) => (a, b),
    };
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split('.').collect(), b.split('.').collect());
    for (x, y) in a.iter().zip(&b) {
        let numeric = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        let order = match (numeric(x), numeric(y)) {
            // `CompareNumericIdentifier`: the longer is above; of two as
            // long, the first digit that differs decides.
            (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmp(a: &str, b: &str) -> Ordering {
        ManifestVersion::parse(a)
            .unwrap()
            .compare(&ManifestVersion::parse(b).unwrap())
    }

    /// The orders the resolver was seen to pick (`workload_locator_diff`
    /// grades them all).
    #[test]
    fn versions_order_as_version_compare_orders_them() {
        assert_eq!(cmp("1.0.0", "1.0"), Ordering::Greater);
        assert_eq!(cmp("1.0.0", "1.0.0.0"), Ordering::Less);
        assert_eq!(cmp("1.0.0", "1.0.0-rc.1"), Ordering::Greater);
        assert_eq!(cmp("1.0.0-rc.1", "1.0.0-rc.01"), Ordering::Less);
        assert_eq!(cmp("1.0.0-rc.2", "1.0.0-rc.01"), Ordering::Less);
        assert_eq!(cmp("1.0.0-rc.10", "1.0.0-rc.01"), Ordering::Greater);
        assert_eq!(cmp("1.0.0-10", "1.0.0-9"), Ordering::Less);
        assert_eq!(cmp("1.0.0-rc.1", "1.0.0-rc.a"), Ordering::Less);
        assert_eq!(cmp("1.0.0-a", "1.0.0-A"), Ordering::Greater);
        assert_eq!(cmp("1.0.0-rc.1", "1.0.0-rc.1.2"), Ordering::Less);
        assert_eq!(cmp("1.0.0", "01.0.0"), Ordering::Equal);
        assert_eq!(cmp("1.0.0.0-rc.1", "1.0.0"), Ordering::Greater);
    }

    #[test]
    fn names_outside_the_certified_subset_are_refused() {
        for name in [
            "1",
            "1.0.0.0.0",
            "foo",
            "-1",
            "1.0.0+x",
            "1.0.0-rc+x",
            "1.0.0-rc..1",
            "1.0.0-rc_1",
            " 1.0.0",
            "1234567890.0.0",
            "1.0.0-é",
        ] {
            assert!(ManifestVersion::parse(name).is_none(), "{name}");
        }
    }

    /// One prerelease identifier as `CompareIdentifiers` orders it, by the
    /// derived order: every all-digit identifier below every other; two
    /// all-digit ones by length, then digit by digit; two others by byte,
    /// which on the certified ASCII alphabet is `string.CompareOrdinal`.
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum Identifier<'a> {
        Numeric { length: usize, digits: &'a [u8] },
        Other(&'a [u8]),
    }

    /// What follows a core, by the derived order: any prerelease below none,
    /// and two prereleases as their identifier lists compare as `Vec`s, the
    /// first identifier that differs deciding and a longer list above its
    /// prefix.
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum Tail<'a> {
        Prerelease(Vec<Identifier<'a>>),
        Release,
    }

    fn identifier(text: &str) -> Identifier<'_> {
        if text.bytes().all(|b| b.is_ascii_digit()) {
            Identifier::Numeric {
                length: text.len(),
                digits: text.as_bytes(),
            }
        } else {
            Identifier::Other(text.as_bytes())
        }
    }

    /// The reference's sort key of a certified `name`: `System.Version`'s
    /// four fields (a missing one -1), then the [`Tail`] from the first `-`.
    fn key(name: &str) -> ([i64; 4], Tail<'_>) {
        let (core, tail) = match name.find('-') {
            Some(dash) => (
                &name[..dash],
                Tail::Prerelease(name[dash..].split('.').map(identifier).collect()),
            ),
            None => (name, Tail::Release),
        };
        let mut fields = [-1; 4];
        for (field, run) in fields.iter_mut().zip(core.split('.')) {
            *field = run.parse().unwrap();
        }
        (fields, tail)
    }

    /// `VersionCompare` as the module documents it, as a key comparison:
    /// `Equal` for one name, otherwise the keys' order.
    fn reference(a: &str, b: &str) -> Ordering {
        if a == b {
            Ordering::Equal
        } else {
            key(a).cmp(&key(b))
        }
    }

    /// The certified subset as the module documents it: up to the first `-`,
    /// two to four dot-separated runs of one to nine ASCII digits; from it,
    /// the `-` included, dot-separated identifiers of ASCII letters, digits
    /// and `-`, none empty.
    fn certified(name: &str) -> bool {
        let (core, prerelease) = match name.split_once('-') {
            Some((core, rest)) => (core, Some(format!("-{rest}"))),
            None => (name, None),
        };
        let runs: Vec<&str> = core.split('.').collect();
        (2..=4).contains(&runs.len())
            && runs.iter().all(|run| {
                !run.is_empty() && run.len() <= 9 && run.chars().all(|c| c.is_ascii_digit())
            })
            && prerelease.is_none_or(|prerelease| {
                prerelease.split('.').all(|id| {
                    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
            })
    }

    /// Cores at each boundary of `System.Version`'s comparison: two, three
    /// and four components; each field the one that differs, and two fields
    /// that differ in opposite directions; a leading zero; the widest
    /// certified component; a missing field against a zero one.
    const CORES: &[&str] = &[
        "1.0",
        "1.0.0",
        "01.0.0",
        "1.0.0.0",
        "1.0.1",
        "1.1.0",
        "2.0.0",
        "1.9.0",
        "1.0.999999999",
        "1.0.0.1",
        "0.0.0.1",
        "9.0.0",
        "10.0.0",
    ];

    /// Prereleases at each boundary of `CompareIdentifiers`: none; a lone
    /// `-`, and `-` inside and as a whole identifier; a first identifier
    /// that is all digits but for its `-`; all-digit identifiers of one
    /// length differing first and last (`10`, `11`, `19`), of different
    /// lengths, and with a leading zero; letters that are hexadecimal digits
    /// and that are not, in either case; identifiers of digits and letters
    /// that start with either; lists that are prefixes of each other, and
    /// lists whose first difference and length disagree.
    const PRERELEASES: &[&str] = &[
        "", "-", "--", "--1", "-1", "-9", "-10", "-a", "-rc", "-rc-1", "-rc-2", "-rc.1", "-rc.01",
        "-rc.2", "-rc.10", "-rc.11", "-rc.19", "-rc.a", "-rc.A", "-rc.f", "-rc.g", "-rc.G",
        "-rc.0a", "-rc.a1", "-rc.-", "-rc.1.2", "-rc.1.a", "-rc.10.a", "-a.2.0", "-b.1",
    ];

    /// Every ordered pair of [`CORES`] × [`PRERELEASES`], the same name
    /// twice included, compares as the [`reference`] orders it. Every name
    /// of the grid lies in the certified subset, so a parse that refuses one
    /// fails here too.
    #[test]
    fn every_pair_of_the_boundary_grid_orders_as_the_reference() {
        let names: Vec<String> = CORES
            .iter()
            .flat_map(|core| PRERELEASES.iter().map(move |pre| format!("{core}{pre}")))
            .collect();
        let parsed: Vec<ManifestVersion<'_>> = names
            .iter()
            .map(|name| {
                assert!(certified(name), "{name} is outside the certified subset");
                ManifestVersion::parse(name)
                    .unwrap_or_else(|| panic!("{name} is certified and refused"))
            })
            .collect();
        for (a, parsed_a) in names.iter().zip(&parsed) {
            for (b, parsed_b) in names.iter().zip(&parsed) {
                assert_eq!(
                    parsed_a.compare(parsed_b),
                    reference(a, b),
                    "{a} against {b}"
                );
            }
        }
    }

    /// Core components at each boundary of the certified subset: in it (a
    /// leading zero, nine digits) and out of it (empty, ten digits, a sign
    /// the integer parser takes, a space either side, a letter, a non-ASCII
    /// digit).
    const CORE_RUNS: &[&str] = &[
        "1",
        "01",
        "999999999",
        "",
        "1000000000",
        "+1",
        " 1",
        "1 ",
        "a",
        "\u{0661}",
    ];

    /// Endings at each boundary of the prerelease's grammar: none, a lone
    /// `-`, identifiers with and without an inner `-` (`-.rc` is the
    /// identifier `-` then `rc`: the first identifier holds the `-`, so it
    /// is never empty); an empty identifier between and last; a character
    /// outside the alphabet (`_`, `+`, a space, a non-ASCII letter); and a
    /// `+` or `.` with no `-`, which lands in the core.
    const ENDINGS: &[&str] = &[
        "", "-", "-rc", "-rc.1", "-rc-1", "-rc.", "-.rc", "-rc..1", "-rc_1", "-rc+x", "-rc 1",
        "-rc.é", "+x", ".",
    ];

    /// For each count of one to five core components, each position and each
    /// of [`CORE_RUNS`] there (every other component `1`), and each of
    /// [`ENDINGS`]: the name parses exactly when it lies in the [`certified`]
    /// subset, and a name it parses holds the core and prerelease
    /// [`key`] reads from it.
    #[test]
    fn a_name_parses_exactly_when_it_is_certified() {
        let (mut accepted, mut refused) = (0, 0);
        for count in 1..=5 {
            for position in 0..count {
                for run in CORE_RUNS {
                    let mut runs = vec!["1"; count];
                    runs[position] = *run;
                    let core = runs.join(".");
                    for ending in ENDINGS {
                        let name = format!("{core}{ending}");
                        let parsed = ManifestVersion::parse(&name);
                        assert_eq!(parsed.is_some(), certified(&name), "{name:?}");
                        let Some(parsed) = parsed else {
                            refused += 1;
                            continue;
                        };
                        accepted += 1;
                        assert_eq!(parsed.core, key(&name).0, "{name:?}");
                        assert_eq!(
                            parsed.prerelease,
                            name.find('-').map(|dash| &name[dash..]),
                            "{name:?}"
                        );
                    }
                }
            }
        }
        assert!(accepted > 0 && refused > 0, "{accepted} {refused}");
    }
}
