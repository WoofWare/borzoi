//! Work out which `#if` symbols a build may define beyond the ones in the
//! evaluated `DefineConstants` property.
//!
//! The .NET SDK defines symbols such as `NET8_0` and `NET8_0_OR_GREATER` in
//! targets, which the evaluator doesn't run. The `Fsc` task defines `NULLABLE`,
//! and the evaluator leaves `TRACE` undecided. We can still recognise these
//! symbols by their names. If a file asks about a symbol with such a name and
//! the project doesn't define it itself, we can't tell which branch the
//! compiler reads. We treat any other missing symbol as undefined.
//!
//! Sometimes we can't rule out any name:
//!
//! - A file outside the SDK sets a property or item that can define symbols.
//! - `OtherFlags` contains `--define`, or names a response file.
//! - We can't tell what the target framework or platform is called.
//!
//! We assume that every other compiler input holds what its name suggests. For
//! example, we don't check for a source file called `--define:X`. "Builds we
//! don't handle" in `docs/completed/sdk-implicit-defines-plan.md` lists the cases this
//! misses. The `fsc_defines_grid` test compares our answers with real builds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::properties::escaping::unescape;
use crate::{ParsedProject, PropertyRead};

/// The symbols that a build may define even though they are missing from
/// [`ParsedProject::define_constants`]. Get one from
/// [`ParsedProject::build_added_symbols`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BuildAddedSymbols(Form);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Form {
    /// The build may define the symbols that the SDK can define in any project,
    /// and symbols that start with one of these identifiers. They come from the
    /// target framework and platform. For example, the platform `Windows` gives
    /// `WINDOWS`, which matches `WINDOWS10_0_19041_0`.
    Known { identifiers: Vec<String> },
    /// The build may define any symbol, for this reason.
    Any(AnyNameAdded),
}

/// Why we can't rule out any symbol by its name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AnyNameAdded {
    /// The SDK names symbols after this property, and we can't tell what those
    /// names will be. Either the property's value is uncertain, or it contains
    /// characters that MSBuild might change.
    Identifier {
        /// The property.
        property: &'static str,
    },
    /// A file outside the SDK sets a property or item that can define symbols.
    Written {
        /// The property or item.
        name: &'static str,
        /// The first file that sets it.
        file: PathBuf,
    },
    /// `OtherFlags` may define a symbol, or its value is uncertain.
    Flags,
}

const FRAMEWORK: &str = "TargetFrameworkIdentifier";
const PLATFORM: &str = "TargetPlatformIdentifier";
const FLAGS: &str = "OtherFlags";

impl BuildAddedSymbols {
    /// Read what we need from an evaluated project.
    pub(crate) fn of(project: &ParsedProject) -> BuildAddedSymbols {
        match any_name_added(project) {
            Some(why) => BuildAddedSymbols(Form::Any(why)),
            None => BuildAddedSymbols::of_identifiers(
                &project.property(FRAMEWORK),
                &project.property(PLATFORM),
            ),
        }
    }

    /// Take the values of `TargetFrameworkIdentifier` and
    /// `TargetPlatformIdentifier`, and assume that nothing outside the SDK
    /// defines symbols during the build.
    pub fn of_identifiers(framework: &PropertyRead, platform: &PropertyRead) -> BuildAddedSymbols {
        let mut identifiers = Vec::new();
        for (property, read) in [(FRAMEWORK, framework), (PLATFORM, platform)] {
            let identifier = match read {
                // The SDK removes dots from the framework identifier, but not from
                // the platform identifier.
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

    /// Check whether the build may define `name`. If this returns `false` and
    /// the evaluated list doesn't contain `name`, treat the symbol as undefined.
    pub fn may_add(&self, name: &str) -> bool {
        let Form::Known { identifiers } = &self.0 else {
            return true;
        };
        matches!(name, "TRACE" | "NULLABLE" | "CSWINRT3_0")
            || is_framework_name(name)
            || identifiers
                .iter()
                .any(|identifier| name.starts_with(identifier.as_str()))
            || name
                .strip_suffix("_OR_GREATER")
                .is_some_and(|stem| is_platform_version_name(stem, identifiers))
    }

    /// If the build may define a symbol with any name, say why.
    pub fn any_name(&self) -> Option<&AnyNameAdded> {
        match &self.0 {
            Form::Known { .. } => None,
            Form::Any(why) => Some(why),
        }
    }
}

/// Look for something in the project that could define a symbol with any name.
fn any_name_added(project: &ParsedProject) -> Option<AnyNameAdded> {
    let foreign = &project.foreign_definitions;
    let written = [
        // The SDK adds the values of both of these to the list of symbols.
        (&foreign.properties, "BackwardsCompatFrameworkDefine"),
        (&foreign.items, "_ImplicitDefineConstant"),
        // The SDK starts the framework's `_OR_GREATER` names with this. SDK 8
        // sets it while it evaluates, before `Directory.Build.targets`, so a
        // project can name them anything. The SDK's other such properties are
        // set in the targets that read them, or read while it evaluates, where
        // the evaluation sees them.
        (&foreign.properties, "_FrameworkIdentifierForImplicitDefine"),
        // We read the evaluated values of these below. A target could change
        // them afterwards.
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

/// Find the first file that sets `name`. MSBuild ignores case in these names and
/// decodes escapes, so `Define%43onstants` matches `DefineConstants`.
pub(crate) fn first_to_write(
    table: &BTreeMap<String, BTreeSet<PathBuf>>,
    name: &str,
) -> Option<PathBuf> {
    table
        .iter()
        .find(|(key, _)| unescape(key).trim().eq_ignore_ascii_case(name))
        .map(|(_, files)| files.first().cloned().unwrap_or_default())
}

/// Convert an identifier to upper case, as the SDK does when it names a symbol.
/// Return `None` for anything but ASCII letters, digits and dots. MSBuild might
/// trim, split or expand other characters, or convert their case differently.
fn symbol_of(identifier: &str) -> Option<String> {
    identifier
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.')
        .then(|| identifier.to_ascii_uppercase())
}

/// Check whether these compiler flags may define a symbol, either with
/// `--define` or `-d`, or by naming a response file.
///
/// The `Fsc` task removes quotes, and splits the flags at whitespace outside
/// them. We also split at whitespace inside quotes. That can give a false alarm
/// but can't miss a flag.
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

/// Check whether `stem` can be the start of a platform's `_OR_GREATER` name.
/// The SDK writes the platform identifier there with dots made underscores,
/// upper-cased in the build's culture, which can make a letter non-ASCII (a
/// Turkish culture makes `i` into `İ`), so any non-ASCII character matches any
/// letter.
fn is_platform_version_name(stem: &str, identifiers: &[String]) -> bool {
    identifiers.iter().any(|identifier| {
        let mut stem = stem.chars();
        identifier.chars().all(|expected| {
            stem.next().is_some_and(|c| {
                c == expected
                    || expected == '.' && c == '_'
                    || expected.is_ascii_alphabetic() && !c.is_ascii()
            })
        })
    })
}

/// Check for a name that the SDK gives to a version or family of .NET. Examples
/// are `NET`, `NET8_0`, `NET472`, `NETCOREAPP3_1` and `NETSTANDARD`.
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

    const SDK_NAMES: [&str; 13] = [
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
        "CSWINRT3_0",
    ];
    const OTHER_NAMES: [&str; 12] = [
        "DEBUG",
        "RELEASE",
        "COMPILED",
        "FABLE_COMPILER",
        "NETWORK",
        "NET_FOO",
        "net8_0",
        "trace",
        "WINDOWS",
        "IOS17_2_OR_GREATER",
        "TEST_NET6_0_OR_GREATER",
        "NET_FOO_OR_GREATER",
    ];

    #[test]
    fn in_an_ordinary_project_only_sdk_names_are_undecided() {
        for framework in [".NETCoreApp", ".NETStandard", ".NETFramework"] {
            let added = BuildAddedSymbols::of_identifiers(&value(framework), &PropertyRead::Unset);
            assert_eq!(may_add(&added, &SDK_NAMES), SDK_NAMES);
            assert_eq!(may_add(&added, &OTHER_NAMES), [""; 0]);
        }
    }

    #[test]
    fn the_target_platform_and_framework_give_their_names_to_symbols() {
        let added = BuildAddedSymbols::of_identifiers(&value(".NETCoreApp"), &value("Windows"));
        assert_eq!(
            may_add(&added, &["WINDOWS", "WINDOWS10_0_19041_0", "DEBUG"]),
            ["WINDOWS", "WINDOWS10_0_19041_0"]
        );
        // The SDK upper-cases the platform in the build's culture when it names
        // an `_OR_GREATER` symbol, so under a Turkish culture `i` becomes `İ`.
        assert_eq!(
            may_add(
                &added,
                &[
                    "WINDOWS10_0_17763_0_OR_GREATER",
                    "W\u{130}NDOWS10_0_17763_0_OR_GREATER",
                    "TEST_WINDOWS10_0_OR_GREATER",
                    "WINDOW_OR_GREATER",
                    "IOS17_2_OR_GREATER",
                ]
            ),
            [
                "WINDOWS10_0_17763_0_OR_GREATER",
                "W\u{130}NDOWS10_0_17763_0_OR_GREATER"
            ]
        );
        let added = BuildAddedSymbols::of_identifiers(&value(".NETCoreApp"), &value("My.Device"));
        assert_eq!(
            may_add(
                &added,
                &[
                    "MY.DEVICE1_0",
                    "MYDEVICE",
                    "MY",
                    "MY_DEVICE1_0_OR_GREATER",
                    "MYDEVICE1_0_OR_GREATER"
                ]
            ),
            ["MY.DEVICE1_0", "MY_DEVICE1_0_OR_GREATER"]
        );
        let added = BuildAddedSymbols::of_identifiers(&value(".My.Frame"), &PropertyRead::Unset);
        assert_eq!(
            may_add(&added, &["MYFRAME", "MYFRAME1_0", "MY", "DEBUG"]),
            ["MYFRAME", "MYFRAME1_0"]
        );
    }

    /// Evaluate a project with these contents.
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

    /// `fsc_defines_grid` tries most of these with real builds. The exceptions
    /// are the targets that set the framework and platform identifiers.
    #[test]
    fn settings_that_the_sdk_turns_into_symbols_are_noticed() {
        let property = |name: &str| format!("<PropertyGroup><{name}>X</{name}></PropertyGroup>");
        let item = |name: &str| format!("<ItemGroup><{name} Include=\"X\" /></ItemGroup>");
        let target = |body: String| format!("<Target Name=\"Mine\">{body}</Target>");
        let compat = "BackwardsCompatFrameworkDefine";
        let list = "_ImplicitDefineConstant";
        let prefix = "_FrameworkIdentifierForImplicitDefine";
        for (body, name) in [
            (property(prefix), Some(prefix)),
            (target(property(prefix)), Some(prefix)),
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
    fn only_flags_that_may_define_a_symbol_are_noticed() {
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

    /// If we can't tell what the SDK will turn an identifier into, we can't rule
    /// out any symbol.
    #[test]
    fn an_uncertain_identifier_leaves_every_symbol_undecided() {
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
                assert_eq!(may_add(&added, &OTHER_NAMES), OTHER_NAMES, "{doubted:?}");
            }
        }
    }
}
