//! Conversion of a Target Framework Moniker's long form to its short form.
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
