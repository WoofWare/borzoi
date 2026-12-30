//! The `#if` symbols a build may hand fsc beside the evaluated
//! `$(DefineConstants)`.
//!
//! The .NET SDK's targets add names for the target framework and platform
//! (`GenerateTargetFrameworkDefineConstants` and its neighbours in
//! `Microsoft.NET.Sdk.BeforeCommon.targets`), and the `Fsc` task adds
//! `NULLABLE`. The walk runs neither, and does not work out whether the F#
//! SDK's props put `TRACE` in the list. What it knows is how such a name
//! begins or ends, and that is all this module says: a name of that form may be
//! defined or not, and any other is not theirs. `fsc_defines_grid` holds this to
//! real builds.
//!
//! What is claimed: beyond the evaluated list, a build adds only names of that
//! form, unless a document outside the SDK spells out a write to what the SDK's
//! targets make symbols of, or `$(OtherFlags)` holds a switch that defines one or
//! reads a file of switches. Then any name may be added. Every other input of the
//! compiler is taken for what it is named for (a source, a documentation file),
//! and nobody is taken to set the SDK's private names through a global or the
//! environment. `docs/sdk-implicit-defines-plan.md`, "Not claimed", lists what
//! this leaves out.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::properties::escaping::unescape;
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
    /// A document outside the SDK writes this property or item, of which the
    /// SDK's targets make symbols, or which a target hands the compiler.
    Written {
        /// The property or item.
        name: &'static str,
        /// The first document that writes it.
        file: PathBuf,
    },
    /// `$(OtherFlags)` is not known, or holds a switch that may define a symbol.
    Flags,
}

const FRAMEWORK: &str = "TargetFrameworkIdentifier";
const PLATFORM: &str = "TargetPlatformIdentifier";
const FLAGS: &str = "OtherFlags";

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
    let written = [
        // The one property that the SDK's targets join to the list where they
        // may not have assigned it, and the item type they join.
        (&foreign.properties, "BackwardsCompatFrameworkDefine"),
        (&foreign.items, "_ImplicitDefineConstant"),
        // What is read below, which a target may write over.
        (&foreign.build_time_properties, FRAMEWORK),
        (&foreign.build_time_properties, PLATFORM),
        (&foreign.build_time_properties, FLAGS),
    ]
    .into_iter()
    .find_map(|(table, name)| Some((name, first_to_write(table, name)?)));
    if let Some((name, file)) = written {
        return Some(AnyNameAdded::Written { name, file });
    }
    let may_define = match project.property(FLAGS) {
        PropertyRead::Value(flags) => may_define(&flags),
        PropertyRead::Unset => false,
        PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => true,
    };
    may_define.then_some(AnyNameAdded::Flags)
}

/// The first document that `table` has for `name`: spelt out, with or without
/// escapes, case and blanks at either end aside.
pub(crate) fn first_to_write(
    table: &BTreeMap<String, BTreeSet<PathBuf>>,
    name: &str,
) -> Option<PathBuf> {
    table
        .iter()
        .find(|(key, _)| unescape(key).trim().eq_ignore_ascii_case(name))
        .map(|(_, files)| files.first().cloned().unwrap_or_default())
}

/// An identifier in upper case, as the SDK writes it into a symbol. `None` for
/// one with a character that an item's `Include`, a list or another culture's
/// upper case may change.
fn symbol_of(identifier: &str) -> Option<String> {
    identifier
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.')
        .then(|| identifier.to_ascii_uppercase())
}

/// Whether a switch among the compiler flags `flags` defines a symbol, or reads
/// a file of switches. The `Fsc` task takes the quotes out, and splits on the
/// blanks outside them; a blank inside them is split on here too, which can only
/// find more.
fn may_define(flags: &str) -> bool {
    flags
        .replace('"', "")
        .to_ascii_lowercase()
        .split_whitespace()
        .any(|flag| {
            let switch = flag.trim_start_matches(['-', '/']);
            flag.starts_with('@')
                || switch.len() < flag.len()
                    && (switch.starts_with("define") || switch == "d" || switch.starts_with("d:"))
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

    /// The evaluation of a project that holds `body`.
    fn evaluated(body: &str) -> ParsedProject {
        crate::parse_fsproj(
            &crate::ProjectFile::buffer(
                std::path::Path::new("/repo/Demo.fsproj"),
                format!("<Project>{body}</Project>"),
            )
            .expect("a full path"),
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        )
        .expect("well-formed XML parses")
    }

    /// `fsc_defines_grid` has a build for each of these but the writes of the
    /// two identifiers.
    #[test]
    fn what_a_project_writes_for_the_sdk_to_make_symbols_of_counts() {
        let property = |name: &str| format!("<PropertyGroup><{name}>X</{name}></PropertyGroup>");
        let item = |name: &str| format!("<ItemGroup><{name} Include=\"X\" /></ItemGroup>");
        let target = |body: String| format!("<Target Name=\"Mine\">{body}</Target>");
        let compat = "BackwardsCompatFrameworkDefine";
        let list = "_ImplicitDefineConstant";
        for (body, name) in [
            (property(compat), Some(compat)),
            (target(property(compat)), Some(compat)),
            (item(list), Some(list)),
            (target(item(list)), Some(list)),
            (target(property(FRAMEWORK)), Some(FRAMEWORK)),
            (target(property(PLATFORM)), Some(PLATFORM)),
            (target(property(FLAGS)), Some(FLAGS)),
            (String::new(), None),
            (property(FRAMEWORK), None),
            (property(FLAGS), None),
            (target(property("Optimize")), None),
            (target(item("Compile")), None),
        ] {
            let why = any_name_added(&evaluated(&body));
            let written = match &why {
                Some(AnyNameAdded::Written { name, .. }) => Some(*name),
                Some(other) => panic!("{body}: {other:?}"),
                None => None,
            };
            assert_eq!(written, name, "{body}");
        }
        let flags = "<PropertyGroup><OtherFlags>--define:X</OtherFlags></PropertyGroup>";
        assert_eq!(any_name_added(&evaluated(flags)), Some(AnyNameAdded::Flags));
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
            "--doc:\"a b.xml\" --define:X",
        ] {
            assert!(may_define(flags), "{flags}");
        }
        for flags in [
            "",
            "--warnon:1182",
            "--debug:full --deterministic+",
            "--nowarn:NU1701;FS3370 --crossoptimize-",
            "--test:GraphBasedChecking --times",
            "--keyfile:\"/w/@acme/J. Döe (x)/key.snk\"",
            "--doc:define.xml --debug-",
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
