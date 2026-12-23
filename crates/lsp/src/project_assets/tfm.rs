//! Conversion of a Target Framework Moniker's long form to its short form,
//! and the platform split of a short form.
//!
//! `project.assets.json` carries the *long* form in
//! `targets[<consumer>][<lib>].framework` (e.g. `.NETStandard,Version=v2.0`),
//! and may key `targets` by it too, whereas `project.frameworks` is keyed
//! by the *short* alias (`netstandard2.0`).
//! Downstream code (the LSP protocol, MSBuild dispatch, csproj
//! enumeration) speaks the short form, so we normalise on read, as NuGet
//! converts: `borzoi_nuget`'s parser, which `crates/nuget`'s
//! `framework_diff` holds to the real NuGet.

use borzoi_nuget::NuGetFramework;

/// The short form of a framework name, as NuGet gives it: a name with a
/// comma is a long form, converted as `NuGetFramework.Parse` followed by
/// `GetShortFolderName` convert it; a name with none is returned unchanged
/// (callers compare short names by their text, so normalising an alias or
/// a user's spelling would change what they match).
///
/// `None` where a long form does not parse, parses to no specific framework
/// (unsupported, any, agnostic), carries a profile, has no short folder
/// name, or has one that NuGet parses back to another framework. Profiles
/// are declined because callers cut a short form at its first hyphen, so
/// `net40-client` would match a plain `net40`. The round trip is required
/// because callers compare short names by their text: an identifier NuGet
/// does not know (`N.E.T,Version=v4.7.2`) is given the short name
/// `net472`, which names `.NETFramework` 4.7.2.
pub fn short_framework_name(moniker: &str) -> Option<String> {
    if !moniker.contains(',') {
        return Some(moniker.to_string());
    }
    let framework = NuGetFramework::parse(moniker).ok()?;
    if !framework.is_specific_framework() || framework.profile().is_some() {
        return None;
    }
    let short = framework.short_folder_name()?;
    (NuGetFramework::parse(&short).ok()? == framework).then_some(short)
}

/// Split a short-form TFM into its base and optional platform suffix.
///
/// The suffix is everything after the *first* hyphen: NuGet's TFM
/// grammar is `<base>(-<platform>[<version>])?`, so further hyphens in
/// the tail belong to the platform name (e.g. an OS+version pair) and
/// stay together. Examples:
///
/// - `net8.0-windows7.0` → (`net8.0`, Some(`windows7.0`))
/// - `net8.0` → (`net8.0`, None)
/// - `netstandard2.0` → (`netstandard2.0`, None)
///
/// Lossless: joining the two halves with `-` reconstructs the input.
/// Inputs without a hyphen (the common case) round-trip as `(input, None)`.
pub fn split_platform(short_tfm: &str) -> (&str, Option<&str>) {
    match short_tfm.split_once('-') {
        Some((base, plat)) => (base, Some(plat)),
        None => (short_tfm, None),
    }
}

/// Extract the platform-name portion of a platform suffix: the leading
/// run of ASCII alphabetics before any digit or other character. The
/// remainder is the platform's version, which NuGet's compatibility
/// rules treat as orderable within a platform family.
///
/// - `windows` → `windows`
/// - `windows7.0` → `windows`
/// - `windows10.0.19041.0` → `windows`
/// - `android` → `android`
///
/// Same-family comparison is enough for the consumer-side gating in
/// `pick_producer_tfm`: callers that need to *order* versions must do
/// their own parsing.
pub fn platform_family(suffix: &str) -> &str {
    let end = suffix
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(suffix.len());
    &suffix[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_name_with_no_comma_is_returned_unchanged() {
        for name in [
            "net8.0",
            "netstandard2.0",
            "net472",
            "NET8.0",
            "net8.0-windows",
            "",
        ] {
            assert_eq!(short_framework_name(name).as_deref(), Some(name));
        }
    }

    /// The issue's table (#1740), each long form as NuGet converts it:
    /// `v4.10.2` was run on real NuGet (#1717); the rest follow
    /// `borzoi_nuget`'s parser, which `framework_diff` grades.
    #[test]
    fn long_forms_convert_as_nuget_converts_them() {
        for (long, short) in [
            (".NETFramework,Version=v4.10.2", Some("net4.10.2")),
            (".NETFramework,Version=v4.7.0", Some("net47")),
            (".NETFramework,Version=v4", Some("net40")),
            (".NETFramework,Version=v4.7.2", Some("net472")),
            (".NETCoreApp,Version=v5", Some("net5.0")),
            (".NETCoreApp,Version=v8.0", Some("net8.0")),
            (".NETCoreApp,Version=v3.1", Some("netcoreapp3.1")),
            (".NETStandard,Version=v2.0", Some("netstandard2.0")),
            (".NETStandard,Version=v0.0", Some("netstandard")),
            (".NETCoreApp,Version=v0.0", Some("netcoreapp")),
            (".NETFramework,Version=v0.0", Some("net")),
            (".NETFramework,Version=v4x5", None),
            (".NETStandard,Version=v", None),
            (".NETFramework,Version=v4.0,Profile=Client", None),
            ("Unsupported,Version=v1.0", None),
            // An identifier NuGet does not know: its short name would name
            // another framework.
            ("N.E.T,Version=v4.7.2", None),
            ("N-E-T,Version=v4.8", None),
        ] {
            assert_eq!(short_framework_name(long).as_deref(), short, "{long}");
        }
    }

    /// Every long form that converts agrees with `borzoi_nuget`'s own
    /// conversion, and every one it declines is one that NuGet cannot
    /// convert, carries a profile, names no specific framework, or has a
    /// short name NuGet parses back to another framework.
    #[test]
    fn converts_exactly_where_nuget_does() {
        let frameworks = [
            ".NETFramework",
            ".NETCoreApp",
            ".NETStandard",
            ".NETPortable",
            "Any",
        ];
        let versions = [
            "v4.8", "v4", "v10.0", "v4.10.2", "v0.0", "v", "v1x", "v+5.0", "v5.0.0.0",
        ];
        let tails = ["", ",Profile=Client", ",Profile=", ",Version=v1.0"];
        for framework in frameworks {
            for version in versions {
                for tail in tails {
                    let long = format!("{framework},Version={version}{tail}");
                    let got = short_framework_name(&long);
                    let nuget = NuGetFramework::parse(&long).ok();
                    match &got {
                        Some(short) => {
                            let nuget = nuget.expect("converted, so NuGet parses it");
                            assert!(nuget.profile().is_none(), "{long}");
                            assert!(nuget.is_specific_framework(), "{long}");
                            assert_eq!(nuget.short_folder_name().as_ref(), Some(short), "{long}");
                            assert_eq!(NuGetFramework::parse(short).ok(), Some(nuget), "{long}");
                        }
                        None => assert!(
                            nuget.is_none_or(|n| n.profile().is_some()
                                || !n.is_specific_framework()
                                || n.short_folder_name().is_none_or(|short| {
                                    NuGetFramework::parse(&short).ok().as_ref() != Some(&n)
                                })),
                            "{long}"
                        ),
                    }
                }
            }
        }
    }

    #[test]
    fn split_platform_no_suffix() {
        assert_eq!(split_platform("net8.0"), ("net8.0", None));
        assert_eq!(split_platform("netstandard2.0"), ("netstandard2.0", None));
        assert_eq!(split_platform("netcoreapp3.1"), ("netcoreapp3.1", None));
        assert_eq!(split_platform("net472"), ("net472", None));
        assert_eq!(split_platform(""), ("", None));
    }

    #[test]
    fn split_platform_with_suffix() {
        assert_eq!(
            split_platform("net8.0-windows"),
            ("net8.0", Some("windows"))
        );
        assert_eq!(
            split_platform("net8.0-windows7.0"),
            ("net8.0", Some("windows7.0"))
        );
        assert_eq!(
            split_platform("net8.0-android"),
            ("net8.0", Some("android"))
        );
        // Only the *first* hyphen splits — RIDs and OS versions all live
        // in the suffix as a single opaque tail. That matches NuGet's
        // moniker grammar: `<base>(-<platform>[<version>])?`.
        assert_eq!(
            split_platform("net8.0-windows-extra"),
            ("net8.0", Some("windows-extra"))
        );
    }

    #[test]
    fn platform_family_extracts_alpha_prefix() {
        assert_eq!(platform_family("windows"), "windows");
        assert_eq!(platform_family("windows7.0"), "windows");
        assert_eq!(platform_family("windows10.0.19041.0"), "windows");
        assert_eq!(platform_family("android"), "android");
        assert_eq!(platform_family("ios13.0"), "ios");
        assert_eq!(platform_family(""), "");
        // Leading non-alpha: empty family. Defensive — real NuGet
        // suffixes start with a platform name, but the helper is
        // total over arbitrary strings.
        assert_eq!(platform_family("7.0"), "");
    }

    proptest! {
        // Joining the base with the suffix (via `-`) must reproduce the
        // input exactly. Catches any future cleverness that strips or
        // normalises components of the suffix.
        #[test]
        fn split_platform_roundtrips(
            base in "[a-z]+[0-9]+\\.[0-9]+",
            suffix in proptest::option::of("[a-z]+[0-9.]*")
        ) {
            let s = match &suffix {
                Some(p) => format!("{base}-{p}"),
                None => base.clone(),
            };
            let (got_base, got_suffix) = split_platform(&s);
            prop_assert_eq!(got_base, &base);
            prop_assert_eq!(got_suffix, suffix.as_deref());
        }
    }
}
