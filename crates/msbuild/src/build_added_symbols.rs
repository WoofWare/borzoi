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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, PathBuf};

use crate::fsc::may_read_as_option;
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
    /// The SDK's targets make symbols of this property, and its value, from
    /// whichever document, global or environment variable, is not known or not
    /// one the SDK gives it.
    Valued {
        /// The property.
        property: &'static str,
    },
    /// These compiler flags are not known, or hold what may define a symbol.
    Flags {
        /// The property that holds them.
        property: &'static str,
    },
    /// The compiler may read one of the project's `Compile` items as a flag, or
    /// the items are not all known.
    Sources,
}

/// The properties whose values the SDK's define targets join to the list. The
/// targets write each under conditions of their own, so a value it has already
/// may come through.
const SYMBOL_PROPERTIES: [&str; 3] = [
    "VersionlessImplicitFrameworkDefine",
    "ImplicitFrameworkDefine",
    "BackwardsCompatFrameworkDefine",
];

/// The properties that those targets make the parts of a symbol of.
const PART_PROPERTIES: [&str; 5] = [
    "_FrameworkIdentifierForImplicitDefine",
    "_FrameworkVersionForImplicitDefine",
    "_PlatformIdentifierForImplicitDefine",
    "_PlatformVersionForImplicitDefine",
    "EffectiveTargetPlatformVersion",
];

/// The compiler's flags beside those the task writes.
const FLAG_PROPERTIES: [&str; 2] = ["OtherFlags", "FscOtherFlags"];

/// The items that the SDK's targets join to the list.
const SYMBOL_ITEMS: [&str; 1] = ["_ImplicitDefineConstant"];

const FRAMEWORK: &str = "TargetFrameworkIdentifier";
const PLATFORM: &str = "TargetPlatformIdentifier";

impl BuildAddedSymbols {
    /// For the build that `project` is an evaluation of.
    pub(crate) fn of(project: &ParsedProject) -> BuildAddedSymbols {
        match any_name_added(project) {
            Some(why) => BuildAddedSymbols(Form::Any(why)),
            None => BuildAddedSymbols::of_identifiers(
                &project.property(FRAMEWORK),
                &project.property(PLATFORM),
            ),
        }
    }

    /// For a build that only the SDK's targets and the `Fsc` task's own
    /// handling of `Nullable` add to, whose `$(TargetFrameworkIdentifier)` and
    /// `$(TargetPlatformIdentifier)` read so.
    pub fn of_identifiers(framework: &PropertyRead, platform: &PropertyRead) -> BuildAddedSymbols {
        let mut identifiers = Vec::new();
        for (property, read) in [(FRAMEWORK, framework), (PLATFORM, platform)] {
            let identifier = match read {
                // The SDK takes the dots out of a framework's identifier alone.
                PropertyRead::Value(value) if property == FRAMEWORK => {
                    symbol_of(value).map(|symbol| symbol.replace('.', ""))
                }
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

/// What of `project`'s own may add a symbol of any name to its list.
fn any_name_added(project: &ParsedProject) -> Option<AnyNameAdded> {
    let foreign = &project.foreign_definitions;
    let at_build_time = SYMBOL_PROPERTIES
        .iter()
        .chain(&PART_PROPERTIES)
        .chain(&FLAG_PROPERTIES)
        .chain(&[FRAMEWORK, PLATFORM])
        .map(|name| (&foreign.build_time_properties, name));
    let items = SYMBOL_ITEMS.iter().map(|name| (&foreign.items, name));
    let written = at_build_time
        .chain(items)
        .find_map(|(table, name)| Some((*name, first_to_write(table, name)?)));
    if let Some((name, file)) = written {
        return Some(AnyNameAdded::Written { name, file });
    }
    // Whether a property is unset, or has a value that `allowed` says yes to.
    let is = |property: &str, allowed: &dyn Fn(&str) -> bool| match project.property(property) {
        PropertyRead::Value(value) => value.is_empty() || allowed(&value),
        PropertyRead::Unset => true,
        PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => false,
    };
    let is_version = |value: &str| {
        value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
    };
    let valued = SYMBOL_PROPERTIES
        .iter()
        .find(|property| {
            !is(property, &|value| {
                is_version(value) && is_framework_name(value)
            })
        })
        .or_else(|| {
            PART_PROPERTIES
                .iter()
                .find(|property| !is(property, &is_version))
        });
    if let Some(property) = valued {
        return Some(AnyNameAdded::Valued { property });
    }
    if let Some(property) = FLAG_PROPERTIES
        .iter()
        .find(|property| !is(property, &|flags| !may_define(flags)))
    {
        return Some(AnyNameAdded::Flags { property });
    }
    let sources_alone = !project.items_uncertain
        && project.items.iter().all(|item| {
            item.include.components().all(|component| match component {
                Component::Normal(part) => {
                    let part = part.to_string_lossy();
                    !may_read_as_option(&part) && !part.contains([':', '\r', '\n'])
                }
                _ => true,
            })
        });
    (!sources_alone).then_some(AnyNameAdded::Sources)
}

/// The first document that `table` has for `name`, spelt out, case and blanks
/// at either end aside.
pub(crate) fn first_to_write(
    table: &BTreeMap<String, BTreeSet<PathBuf>>,
    name: &str,
) -> Option<PathBuf> {
    table
        .iter()
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, files)| files.first().cloned().unwrap_or_default())
}

/// An identifier in upper case, as the SDK writes it into a symbol. `None` for
/// one with a character that an item's `Include`, a list or another culture's
/// upper case may change, and for one of dots alone.
fn symbol_of(identifier: &str) -> Option<String> {
    let plain = identifier
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.');
    let named = identifier.is_empty() || identifier.contains(|c: char| c != '.');
    (plain && named).then(|| identifier.to_ascii_uppercase())
}

/// Whether the compiler flags `flags` may define a symbol: they name the option
/// (`--define:X`, `-d:X`), or hold a character that a plain flag has no need of
/// (a quote, which the task takes out, or the `@` of a file of flags).
fn may_define(flags: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || " \t\r\n:;,+-_./=".contains(c);
    let flags = flags.to_ascii_lowercase();
    !flags.chars().all(plain)
        || flags.contains("define")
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
        let added = BuildAddedSymbols::of_identifiers(&value(".NETCoreApp"), &value("My.Device"));
        assert_eq!(
            may_add(&added, &["MY.DEVICE1_0", "MYDEVICE", "MY"]),
            ["MY.DEVICE1_0"]
        );
        let added = BuildAddedSymbols::of_identifiers(&value(".My.Frame"), &PropertyRead::Unset);
        assert_eq!(
            may_add(&added, &["MYFRAME", "MYFRAME1_0", "MY", "DEBUG"]),
            ["MYFRAME", "MYFRAME1_0"]
        );
    }

    /// The evaluation of a project that holds `body`, under `global` and
    /// `environment`.
    fn evaluated(
        body: &str,
        global: Option<(&str, &str)>,
        environment: Option<(&str, &str)>,
    ) -> ParsedProject {
        let table = |entry: Option<(&str, &str)>| {
            entry
                .into_iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect()
        };
        crate::parse_fsproj(
            &crate::ProjectFile::buffer(
                std::path::Path::new("/repo/Demo.fsproj"),
                format!("<Project>{body}</Project>"),
            )
            .expect("a full path"),
            &table(global),
            &table(environment),
        )
        .expect("well-formed XML parses")
    }

    /// A value that the SDK's targets make symbols of doubts them wherever it
    /// comes from: a document, a global or the environment. `fsc_defines_grid`
    /// has a build that takes such a value for a symbol.
    #[test]
    fn a_value_the_sdk_makes_symbols_of_counts_from_every_source() {
        assert_eq!(any_name_added(&evaluated("", None, None)), None);
        let strange = SYMBOL_PROPERTIES
            .iter()
            .map(|property| (*property, "VENDOR", "NETSTANDARD"))
            .chain(
                PART_PROPERTIES
                    .iter()
                    .map(|property| (*property, "A B", "2.0")),
            );
        for (property, strange, plain) in strange {
            let document =
                |value| format!("<PropertyGroup><{property}>{value}</{property}></PropertyGroup>");
            for (value, why) in [
                (strange, Some(AnyNameAdded::Valued { property })),
                (plain, None),
            ] {
                for project in [
                    evaluated(&document(value), None, None),
                    evaluated("", Some((property, value)), None),
                    evaluated("", None, Some((property, value))),
                ] {
                    assert_eq!(any_name_added(&project), why, "{property}={value}");
                }
            }
        }
        for property in FLAG_PROPERTIES {
            for project in [
                evaluated("", Some((property, "--define:X")), None),
                evaluated("", None, Some((property, "--define:X"))),
            ] {
                assert_eq!(
                    any_name_added(&project),
                    Some(AnyNameAdded::Flags { property })
                );
            }
        }
    }

    /// Each property and item is looked for among the writes of a target too,
    /// which leave its evaluated value alone.
    #[test]
    fn a_target_that_writes_what_the_sdk_makes_symbols_of_counts() {
        let names = SYMBOL_PROPERTIES
            .iter()
            .chain(&PART_PROPERTIES)
            .chain(&FLAG_PROPERTIES)
            .chain(&[FRAMEWORK, PLATFORM])
            .map(|name| (*name, "PropertyGroup", format!("<{name}>2.0</{name}>")))
            .chain(
                SYMBOL_ITEMS
                    .iter()
                    .map(|name| (*name, "ItemGroup", format!("<{name} Include=\"X\" />"))),
            );
        for (name, group, write) in names {
            let project = evaluated(
                &format!("<Target Name=\"Mine\"><{group}>{write}</{group}></Target>"),
                None,
                None,
            );
            assert!(
                matches!(any_name_added(&project), Some(AnyNameAdded::Written { name: n, .. }) if n == name),
                "{name}"
            );
        }
    }

    /// fsc reads a source argument that is spelt as a flag as one.
    #[test]
    fn a_source_that_fsc_may_read_as_a_flag_counts() {
        for (include, why) in [
            ("A.fs", None),
            ("src/A.fs", None),
            ("--define:X", Some(AnyNameAdded::Sources)),
            ("src/-d:X", Some(AnyNameAdded::Sources)),
            ("@flags.rsp", Some(AnyNameAdded::Sources)),
        ] {
            let items = format!("<ItemGroup><Compile Include=\"{include}\" /></ItemGroup>");
            assert_eq!(
                any_name_added(&evaluated(&items, None, None)),
                why,
                "{include}"
            );
        }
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
            "--de\"fine\":X",
            "--warnon:1182 '-d':X",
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
