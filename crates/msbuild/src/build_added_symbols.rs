//! The `#if` symbols a build may hand fsc beside the evaluated
//! `$(DefineConstants)`.
//!
//! The .NET SDK's targets add names for the target framework and platform
//! (`GenerateTargetFrameworkDefineConstants` and its neighbours in
//! `Microsoft.NET.Sdk.BeforeCommon.targets`), and the `Fsc` task adds
//! `NULLABLE`. The walk runs neither, and does not work out whether the F#
//! SDK's props put `TRACE` in the list. What it knows is how such a name
//! begins or ends, and that is all this module says: a name of that form may be
//! defined or not, and any other is not theirs. `fsc_defines_grid` holds it to
//! real builds.

use crate::PropertyRead;

/// The names whose presence in a build's `#if` symbols an evaluated list leaves
/// open ([`crate::ParsedProject::build_added_symbols`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BuildAddedSymbols(Form);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Form {
    /// The names every SDK project may gain, and those that begin with one of
    /// these: the target framework's and platform's identifiers, as the SDK
    /// writes them into a symbol.
    Known { identifiers: Vec<String> },
    /// Any name: an identifier is not known, or not one whose upper case is
    /// the same in every culture.
    Any,
}

impl BuildAddedSymbols {
    /// For a project whose `$(TargetFrameworkIdentifier)` and
    /// `$(TargetPlatformIdentifier)` read so.
    pub fn new(framework: &PropertyRead, platform: &PropertyRead) -> BuildAddedSymbols {
        let mut identifiers = Vec::new();
        for read in [framework, platform] {
            let value = match read {
                PropertyRead::Value(value) => value.as_str(),
                PropertyRead::Unset => "",
                PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => {
                    return BuildAddedSymbols(Form::Any);
                }
            };
            if value.is_empty() {
                continue;
            }
            let identifier = value.replace('.', "").to_ascii_uppercase();
            if identifier.is_empty() || !identifier.is_ascii() {
                return BuildAddedSymbols(Form::Any);
            }
            identifiers.push(identifier);
        }
        BuildAddedSymbols(Form::Known { identifiers })
    }

    /// Whether the build may add `name` to the evaluated list. `false` says
    /// that neither the SDK's targets nor the `Fsc` task's own handling of
    /// `Nullable` adds it; a project's own target or compiler flags still may.
    pub fn may_add(&self, name: &str) -> bool {
        let Form::Known { identifiers } = &self.0 else {
            return true;
        };
        matches!(name, "TRACE" | "NULLABLE" | "CSWINRT3_0")
            || name.ends_with("_OR_GREATER")
            || is_framework_name(name)
            || identifiers
                .iter()
                .any(|identifier| name.starts_with(identifier.as_str()))
    }
}

/// Whether `name` is one the SDK writes for .NET, .NET Core, .NET Standard or
/// .NET Framework: `NET`, `NET8_0`, `NET472`, `NETCOREAPP3_1`, `NETSTANDARD`.
fn is_framework_name(name: &str) -> bool {
    name.strip_prefix("NET").is_some_and(|rest| {
        rest.is_empty()
            || rest.starts_with(|c: char| c.is_ascii_digit())
            || ["COREAPP", "STANDARD", "FRAMEWORK"]
                .iter()
                .any(|family| rest.starts_with(family))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InexactUnset;

    fn value(text: &str) -> PropertyRead {
        PropertyRead::Value(text.to_string())
    }

    fn may_add<'a>(added: &BuildAddedSymbols, names: &[&'a str]) -> Vec<&'a str> {
        names.iter().copied().filter(|n| added.may_add(n)).collect()
    }

    const THEIRS: [&str; 14] = [
        "TRACE",
        "NULLABLE",
        "NET",
        "NET8_0",
        "NET472",
        "NETCOREAPP",
        "NETCOREAPP3_1",
        "NETSTANDARD",
        "NETSTANDARD2_0",
        "NETFRAMEWORK",
        "NET8_0_OR_GREATER",
        "NETCOREAPP1_0_OR_GREATER",
        "IOS17_2_OR_GREATER",
        "CSWINRT3_0",
    ];
    const NOT_THEIRS: [&str; 9] = [
        "DEBUG",
        "RELEASE",
        "COMPILED",
        "FABLE_COMPILER",
        "NETWORK",
        "NET_FOO",
        "net8_0",
        "trace",
        "WINDOWS",
    ];

    #[test]
    fn an_ordinary_project_may_gain_the_sdk_s_names_alone() {
        for framework in [".NETCoreApp", ".NETStandard", ".NETFramework"] {
            let added = BuildAddedSymbols::new(&value(framework), &PropertyRead::Unset);
            assert_eq!(may_add(&added, &THEIRS), THEIRS);
            assert_eq!(may_add(&added, &NOT_THEIRS), [""; 0]);
        }
    }

    #[test]
    fn a_platform_and_a_framework_of_another_name_add_their_own() {
        let added = BuildAddedSymbols::new(&value(".NETCoreApp"), &value("Windows"));
        assert_eq!(
            may_add(&added, &["WINDOWS", "WINDOWS10_0_19041_0", "DEBUG"]),
            ["WINDOWS", "WINDOWS10_0_19041_0"]
        );
        let added = BuildAddedSymbols::new(&value(".My.Frame"), &PropertyRead::Unset);
        assert_eq!(
            may_add(&added, &["MYFRAME", "MYFRAME1_0", "MY", "DEBUG"]),
            ["MYFRAME", "MYFRAME1_0"]
        );
    }

    /// An identifier that is not known, or whose upper case another culture
    /// spells otherwise, may give any name.
    #[test]
    fn an_identifier_not_known_may_add_any_name() {
        for doubted in [
            PropertyRead::UnsetInexact(InexactUnset::Toolset),
            value("Straße"),
            value("."),
        ] {
            for (framework, platform) in [
                (doubted.clone(), PropertyRead::Unset),
                (value(".NETCoreApp"), doubted.clone()),
            ] {
                let added = BuildAddedSymbols::new(&framework, &platform);
                assert_eq!(may_add(&added, &NOT_THEIRS), NOT_THEIRS, "{doubted:?}");
            }
        }
    }
}
