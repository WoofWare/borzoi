//! The `#if` symbols a build may hand fsc beside the evaluated
//! `$(DefineConstants)`.
//!
//! The .NET SDK's targets add names for the target framework and platform
//! (`GenerateTargetFrameworkDefineConstants` and its neighbours in
//! `Microsoft.NET.Sdk.BeforeCommon.targets`), and the `Fsc` task adds
//! `NULLABLE`. The walk runs neither, and does not work out whether the F#
//! SDK's props put `TRACE` in the list. What it knows is how such a name
//! begins or ends, and that is all this module says: a name of that form may be
//! defined or not, and any other is not theirs. Where a document outside the
//! SDK hands those targets something of its own, or the compiler a flag that
//! may define a symbol, any name may be added. `fsc_defines_grid` holds this to
//! real builds.
//!
//! Not looked for: a property that a target outside the SDK writes under a name
//! that the build works out (`PropertyName="%(X.Identity)"`), as
//! Nerdbank.GitVersioning's does.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::{ParsedProject, PropertyRead};

/// The names whose presence in a build's `#if` symbols an evaluated list leaves
/// open ([`ParsedProject::build_added_symbols`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BuildAddedSymbols(Form);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Form {
    /// The names every SDK project may gain, and those that begin with one of
    /// these: the target framework's and platform's identifiers, as the SDK
    /// writes them into a symbol.
    Known {
        identifiers: Vec<String>,
    },
    Any(AnyNameAdded),
}

/// Why a build may add a symbol of any name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AnyNameAdded {
    /// The SDK writes this property's value into a symbol, and the value is
    /// not known, or not one that is sure to reach the symbol as it is.
    Identifier {
        /// The property.
        property: &'static str,
    },
    /// A document outside the SDK writes this property or item, which the SDK's
    /// targets make symbols of, or which a target hands the compiler.
    Written {
        /// The property or item.
        name: &'static str,
        /// The first document that writes it.
        file: PathBuf,
    },
    /// `$(OtherFlags)` is not known, or holds what may define a symbol.
    OtherFlags,
}

/// The properties that the SDK's define targets make symbols of beside the two
/// identifiers. The targets write each under conditions of their own, so one that
/// a project writes may come through.
const SYMBOL_PROPERTIES: [&str; 8] = [
    "VersionlessImplicitFrameworkDefine",
    "ImplicitFrameworkDefine",
    "BackwardsCompatFrameworkDefine",
    "_FrameworkIdentifierForImplicitDefine",
    "_FrameworkVersionForImplicitDefine",
    "_PlatformIdentifierForImplicitDefine",
    "_PlatformVersionForImplicitDefine",
    "EffectiveTargetPlatformVersion",
];

/// The items that the SDK's targets join to the list.
const SYMBOL_ITEMS: [&str; 1] = ["_ImplicitDefineConstant"];

/// The properties read for this verdict, which a target may write over.
const READ_PROPERTIES: [&str; 3] = [
    "TargetFrameworkIdentifier",
    "TargetPlatformIdentifier",
    "OtherFlags",
];

impl BuildAddedSymbols {
    /// For the build that `project` is an evaluation of.
    pub(crate) fn of(project: &ParsedProject) -> BuildAddedSymbols {
        let foreign = &project.foreign_definitions;
        let written = SYMBOL_PROPERTIES
            .iter()
            .map(|name| (&foreign.properties, name))
            .chain(SYMBOL_ITEMS.iter().map(|name| (&foreign.items, name)))
            .chain(
                READ_PROPERTIES
                    .iter()
                    .map(|name| (&foreign.build_time_properties, name)),
            )
            .find_map(|(table, name)| Some((*name, first_to_write(table, name)?)));
        if let Some((name, file)) = written {
            return BuildAddedSymbols(Form::Any(AnyNameAdded::Written { name, file }));
        }
        let flags = match project.property("OtherFlags") {
            PropertyRead::Value(flags) => !may_define(&flags),
            PropertyRead::Unset => true,
            PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => false,
        };
        if !flags {
            return BuildAddedSymbols(Form::Any(AnyNameAdded::OtherFlags));
        }
        BuildAddedSymbols::of_identifiers(
            &project.property("TargetFrameworkIdentifier"),
            &project.property("TargetPlatformIdentifier"),
        )
    }

    /// For a build that only the SDK's targets and the `Fsc` task's own
    /// handling of `Nullable` add to, whose `$(TargetFrameworkIdentifier)` and
    /// `$(TargetPlatformIdentifier)` read so.
    pub fn of_identifiers(framework: &PropertyRead, platform: &PropertyRead) -> BuildAddedSymbols {
        let mut identifiers = Vec::new();
        for (property, read) in [
            ("TargetFrameworkIdentifier", framework),
            ("TargetPlatformIdentifier", platform),
        ] {
            let identifier = match read {
                PropertyRead::Value(value) => symbol_of(value),
                PropertyRead::Unset => Some(String::new()),
                PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => None,
            };
            match identifier {
                None => {
                    return BuildAddedSymbols(Form::Any(AnyNameAdded::Identifier { property }));
                }
                Some(identifier) if identifier.is_empty() => {}
                Some(identifier) => identifiers.push(identifier),
            }
        }
        BuildAddedSymbols(Form::Known { identifiers })
    }

    /// Whether the build may add `name` to the evaluated list. `false` says
    /// that nothing this module knows of adds it.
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

    /// Why any name may be added, where it may.
    pub fn any_name(&self) -> Option<&AnyNameAdded> {
        match &self.0 {
            Form::Known { .. } => None,
            Form::Any(why) => Some(why),
        }
    }
}

/// The first document that `table` has for `name`, spelt out, case and blanks
/// at either end aside.
fn first_to_write(
    table: &BTreeMap<String, std::collections::BTreeSet<PathBuf>>,
    name: &str,
) -> Option<PathBuf> {
    table
        .iter()
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, files)| files.first().cloned().unwrap_or_default())
}

/// An identifier as the SDK writes it into a symbol: without its dots, in upper
/// case. `None` for one with a character that an item's `Include`, a list or
/// another culture's upper case may change.
fn symbol_of(identifier: &str) -> Option<String> {
    identifier
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.')
        .then(|| identifier.replace('.', "").to_ascii_uppercase())
        .filter(|symbol| identifier.is_empty() || !symbol.is_empty())
}

/// Whether the compiler flags `flags` may define a symbol: they name the option
/// (`--define:X`, `-d:X`), or a file to read options from.
fn may_define(flags: &str) -> bool {
    let flags = flags.to_ascii_lowercase();
    flags.contains("define")
        || flags.contains('@')
        || ["-d", "/d"].iter().any(|option| {
            flags.match_indices(option).any(|(at, _)| {
                flags[at + option.len()..]
                    .chars()
                    .next()
                    .is_none_or(|next| !next.is_ascii_alphanumeric())
            })
        })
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
            let added = BuildAddedSymbols::of_identifiers(&value(framework), &PropertyRead::Unset);
            assert_eq!(may_add(&added, &THEIRS), THEIRS);
            assert_eq!(may_add(&added, &NOT_THEIRS), [""; 0]);
        }
    }

    #[test]
    fn a_platform_and_a_framework_of_another_name_add_their_own() {
        let added = BuildAddedSymbols::of_identifiers(&value(".NETCoreApp"), &value("Windows"));
        assert_eq!(
            may_add(&added, &["WINDOWS", "WINDOWS10_0_19041_0", "DEBUG"]),
            ["WINDOWS", "WINDOWS10_0_19041_0"]
        );
        let added = BuildAddedSymbols::of_identifiers(&value(".My.Frame"), &PropertyRead::Unset);
        assert_eq!(
            may_add(&added, &["MYFRAME", "MYFRAME1_0", "MY", "DEBUG"]),
            ["MYFRAME", "MYFRAME1_0"]
        );
    }

    #[test]
    fn a_flag_that_may_define_a_symbol_is_told_from_one_that_does_not() {
        for flags in [
            "--define:X",
            "--warnon:1182 --DEFINE:X",
            "-d:X",
            "/d:X",
            "-d X",
            "--optimize+ -d",
            "@flags.rsp",
        ] {
            assert!(may_define(flags), "{flags}");
        }
        for flags in [
            "",
            "--warnon:1182",
            "--debug:full --deterministic+",
            "--nowarn:NU1701;FS3370 --crossoptimize-",
            "--test:GraphBasedChecking --times",
        ] {
            assert!(!may_define(flags), "{flags}");
        }
    }

    /// An identifier that is not known, or that may reach a symbol changed (by
    /// another culture's upper case, or by an item's `Include`, which trims,
    /// splits and globs), may give any name.
    #[test]
    fn an_identifier_not_known_may_add_any_name() {
        for doubted in [
            PropertyRead::UnsetInexact(InexactUnset::Toolset),
            value("Straße"),
            value("."),
            value(" Device"),
            value("Device\n"),
            value("A;B"),
            value("De*ice"),
            value("@(X)"),
        ] {
            for (framework, platform) in [
                (doubted.clone(), PropertyRead::Unset),
                (value(".NETCoreApp"), doubted.clone()),
            ] {
                let added = BuildAddedSymbols::of_identifiers(&framework, &platform);
                assert_eq!(may_add(&added, &NOT_THEIRS), NOT_THEIRS, "{doubted:?}");
            }
        }
    }
}
