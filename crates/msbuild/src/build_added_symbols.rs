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
use std::path::{Path, PathBuf};

use crate::fsc_arguments::{FscArgument, other_flags};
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
            || name.ends_with("_OR_GREATER")
            || is_framework_name(name)
            || identifiers
                .iter()
                .any(|identifier| name.starts_with(identifier.as_str()))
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
        // The SDK adds the values of both of these to the list of symbols. It
        // always sets its other such properties first, so a project can't use
        // those to define a symbol.
        (&foreign.properties, "BackwardsCompatFrameworkDefine"),
        (&foreign.items, "_ImplicitDefineConstant"),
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

/// Find the first file that sets `name` ([`files_that_write`]).
pub(crate) fn first_to_write(
    table: &BTreeMap<String, BTreeSet<PathBuf>>,
    name: &str,
) -> Option<PathBuf> {
    files_that_write(table, name)
        .first()
        .map(|file| file.to_path_buf())
}

/// Find the files that set `name`. MSBuild ignores case in these names and
/// decodes escapes, so `Define%43onstants` matches `DefineConstants`.
pub(crate) fn files_that_write<'a>(
    table: &'a BTreeMap<String, BTreeSet<PathBuf>>,
    name: &str,
) -> Vec<&'a Path> {
    table
        .iter()
        .filter(|(key, _)| unescape(key).trim().eq_ignore_ascii_case(name))
        .flat_map(|(_, files)| files.iter().map(PathBuf::as_path))
        .collect()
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
/// `--define` or `-d`, however they're spelt, or by naming a response file.
///
/// The compiler wants these names in lower case, and stops with an error at
/// `--DEFINE:X`. We count that as defining a symbol too.
fn may_define(flags: &str) -> bool {
    other_flags(flags).iter().any(|argument| match argument {
        FscArgument::ResponseFile(_) => true,
        FscArgument::Option(option) => ["define", "d"]
            .iter()
            .any(|name| option.name().eq_ignore_ascii_case(name)),
        FscArgument::File(_) | FscArgument::NotAnOption(_) => false,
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

    const SDK_NAMES: [&str; 14] = [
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
    const OTHER_NAMES: [&str; 9] = [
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
    fn only_flags_that_may_define_a_symbol_are_noticed() {
        for flags in [
            "--define:X",
            "--warnon:1182 --DEFINE:X",
            "-d:X",
            "/d:X",
            "/define:X",
            "\\d:X",
            "sub\\A.fs //define:X",
            "/d:a/b",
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
            "/nooptimizationdata",
            "/define/d:X.fs",
            "--doc:\"a --define:X\"",
            "\"#--define:X\"",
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
