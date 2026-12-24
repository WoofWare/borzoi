//! What the F# SDK's `Fsc` task adds to the define list it is handed.
//!
//! `CoreCompile` (`Microsoft.FSharp.Targets`) hands the task
//! `$(DefineConstants)`, and two inputs more by which fsc comes to define a
//! symbol:
//!
//! - `Nullable`, which some SDKs' targets pass and others' do not (SDK 10 does,
//!   SDK 8 does not). Passed exactly `enable`, the task adds `NULLABLE`; its
//!   match is case-sensitive (`FSharp.Build/Fsc.fs`).
//! - `OtherFlags`, which it passes on as it is, and which may hold any option.
//!
//! Which inputs it is handed is read off the text of the SDK's own
//! `CoreCompile`, not told from the SDK's version. Only the SDK's is read: what
//! a target of the project's does before it invokes the compiler, and how, has
//! no end. So where a document outside the SDK may define that target or the
//! task, or writes one of the task's inputs from a target
//! ([`crate::ForeignDefinitions`]), the list declines, as it does for an input
//! the walk does not vouch for.
//!
//! Every other argument the task writes goes into the same file, a line each,
//! which fsc reads by line: a value holding a line break and then an option
//! hands it that option. [`crate::fsc::FSC_PARAMETERS`] is the whole list of
//! what the task is handed, held to every verified SDK by
//! `fsc_parameter_register`, so each value on it is looked at for one
//! ([`starts_another_option`]), and for an item expression, which only the build
//! expands. `fsc_defines_grid` holds this to real builds.

use super::property_reads::{PropertyRead, PropertyReads};
use crate::DefineConstantsUncertaintyCauseKind as Cause;
use crate::ForeignDefinitions;
use crate::ResolvedItem;
use crate::document::attribute;
use crate::fsc::{FSC_PARAMETERS, Feed};

/// The properties by which fsc comes to define a symbol. `FscOtherFlags` is
/// `OtherFlags` as `CoreCompile` hands it on, and `DisableDiagnosticTracing`
/// switches on the target that takes `TRACE` out of the list.
const INPUTS: [&str; 5] = [
    "DefineConstants",
    "Nullable",
    "OtherFlags",
    "FscOtherFlags",
    "DisableDiagnosticTracing",
];

/// The symbols the task adds, or why they are not known. `core_compile` is the
/// text of the last `CoreCompile` the walk met; a project without one compiles
/// nothing the walk knows of, and is added nothing.
pub(super) fn added_defines(
    core_compile: Option<&str>,
    foreign: &ForeignDefinitions,
    reads: &PropertyReads,
    held: impl Fn(&str) -> Option<String>,
    sources: &[ResolvedItem],
) -> Result<Vec<String>, Cause> {
    if foreign.defines_target("CoreCompile") || foreign.defines_task("Fsc") {
        return Err(Cause::CompilerTaskUnread);
    }
    if let Some(name) = INPUTS
        .into_iter()
        .find(|name| foreign.writes_compiler_input_at_build_time(name))
    {
        return Err(Cause::CompilerInputWrittenByTarget {
            name: name.to_string(),
        });
    }
    let Some(core_compile) = core_compile else {
        return Ok(Vec::new());
    };
    // What the walk holds of each, vouched for or not: the walk leaves many of
    // the SDK's own in doubt, and only a value a project makes odd is refused.
    let mut handed = FSC_PARAMETERS
        .iter()
        .flat_map(|parameter| match parameter.feed {
            Feed::Properties(names) => names,
            Feed::Items(_) | Feed::Literal => &[],
        })
        .chain(&INPUTS);
    if let Some(name) = handed.find(|name| {
        held(name).is_some_and(|value| starts_another_option(&value) || value.contains("@("))
    }) {
        return Err(Cause::CompilerInputUndecided {
            name: name.to_string(),
        });
    }
    if foreign.items_hold_line_breaks()
        || sources
            .iter()
            .any(|source| starts_another_option(&source.include.to_string_lossy()))
    {
        return Err(Cause::LineBreakInItem);
    }
    let passes_nullable = passes_nullable(core_compile).ok_or(Cause::CompilerTaskUnread)?;
    let input = |name: &str| match reads.read(name) {
        PropertyRead::Unset => Ok(String::new()),
        PropertyRead::Value(value) => Ok(value),
        _ => Err(Cause::CompilerInputUndecided {
            name: name.to_string(),
        }),
    };
    if may_define(&input("OtherFlags")?) {
        return Err(Cause::OtherFlagsMayDefine);
    }
    Ok(if passes_nullable && input("Nullable")? == "enable" {
        vec!["NULLABLE".to_string()]
    } else {
        Vec::new()
    })
}

/// Whether the SDK's `CoreCompile` passes `$(Nullable)` to its one `<Fsc>`;
/// `None` where its text is not as every SDK read so far has it.
fn passes_nullable(core_compile: &str) -> Option<bool> {
    let document = crate::document::parse(core_compile).ok()?;
    let mut tasks = document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "Fsc");
    let task = tasks.next()?;
    let passes = |name: &str, value: &str| attribute(task, name).as_deref() == Some(value);
    if tasks.next().is_some()
        || !passes("DefineConstants", "$(DefineConstants)")
        || !passes("OtherFlags", "$(FscOtherFlags)")
    {
        return None;
    }
    match attribute(task, "Nullable").as_deref() {
        None => Some(false),
        Some("$(Nullable)") => Some(true),
        Some(_) => None,
    }
}

/// Whether `value`, written to fsc's response file, holds a line break and then
/// text fsc may read as an option (`-`, `/`) or another response file (`@`):
/// fsc trims each line before it reads it. Any other line is a source file's
/// name or a comment, which defines nothing, so a list of warnings laid out
/// over several lines is no trouble.
fn starts_another_option(value: &str) -> bool {
    value
        .split(['\r', '\n'])
        .skip(1)
        .any(|line| line.trim_start().starts_with(['-', '/', '@']))
}

/// Whether fsc may come to define a symbol from `flags`, which reach it split
/// into options by rules not modelled here. So this asks more than fsc does:
/// whether, quotes and backslashes aside, `-d:` or `-define:` stands anywhere
/// in them, behind a `-` or a `/` and in any case; or a response file (`@`),
/// or a control character, which may end an option and begin another.
fn may_define(flags: &str) -> bool {
    let bare: String = flags
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect::<String>()
        .to_ascii_lowercase();
    bare.contains('@')
        || bare.chars().any(char::is_control)
        || bare.match_indices(['-', '/']).any(|(at, _)| {
            ["d:", "define:"]
                .iter()
                .any(|name| bare[at + 1..].starts_with(name))
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{may_define, passes_nullable, starts_another_option};

    #[test]
    fn flags_that_may_define_a_symbol() {
        for flags in [
            "--define:X",
            "-d:X",
            "/d:X",
            "/define:X",
            "--warnon:1182 --define:X",
            "\"--define:X\"",
            "--de\"fine:X\"",
            "-D:X",
            "@flags.rsp",
            "--warnon:1182\n--define:X",
            "--warnon:1182\rX",
        ] {
            assert!(may_define(flags), "{flags:?}");
        }
        for flags in [
            "",
            "--warnon:3390 --nowarn:3218",
            "--debug:portable",
            "--simpleresolution --reflectionfree",
            "--keyfile:\"a b.snk\"",
            "--subsystemversion:6.00",
            "--compiling-fslib --maxerrors:100",
            "--pathmap:/a/b=/c",
        ] {
            assert!(!may_define(flags), "{flags:?}");
        }
    }

    #[test]
    fn a_line_that_starts_an_option() {
        for value in ["3\n--define:X", "3\r  -d:X", "a\n\n/d:X", "a\r\n@x.rsp"] {
            assert!(starts_another_option(value), "{value:?}");
        }
        for value in [
            "",
            "--define:X",
            "\n  1182;\n  3390\n",
            "a\n#-d:X",
            "a\nb-d:X",
        ] {
            assert!(!starts_another_option(value), "{value:?}");
        }
    }

    #[test]
    fn the_sdk_s_invocation_says_whether_it_passes_nullable() {
        const TARGET: &str = r#"<Target Name="CoreCompile"><Fsc
            DefineConstants="$(DefineConstants)" OtherFlags="$(FscOtherFlags)"
            Nullable="$(Nullable)"><Output TaskParameter="X" ItemName="Y" /></Fsc></Target>"#;
        assert_eq!(passes_nullable(TARGET), Some(true));
        let without = TARGET.replace("Nullable=\"$(Nullable)\"", "");
        assert_eq!(passes_nullable(&without), Some(false));
        for (from, to) in [
            ("Nullable=\"$(Nullable)\"", "Nullable=\"enable\""),
            ("\"$(DefineConstants)\"", "\"$(DefineConstants);X\""),
            ("\"$(FscOtherFlags)\"", "\"$(OtherFlags)\""),
            ("</Fsc>", "</Fsc><Fsc />"),
        ] {
            let other = TARGET.replacen(from, to, 1);
            assert_ne!(other, TARGET);
            assert_eq!(passes_nullable(&other), None, "{other}");
        }
        assert_eq!(passes_nullable("<Target Name=\"CoreCompile\" />"), None);
    }

    /// A target that writes a property under a computed name may write any of
    /// the compiler's inputs, but for the names Nerdbank.GitVersioning computes
    /// in its own files.
    #[test]
    fn a_computed_name_may_be_an_input() {
        let writes = |file: &str, name: &str| {
            let xml = format!(
                "<Project><Target Name=\"T\"><CreateProperty Value=\"x\">\
                 <Output TaskParameter=\"Value\" PropertyName=\"{name}\" />\
                 </CreateProperty></Target></Project>"
            );
            let document = crate::document::parse(&xml).expect("well-formed XML");
            let mut foreign = crate::ForeignDefinitions::default();
            foreign.record_document(document.root_element(), Path::new(file));
            foreign.writes_compiler_input_at_build_time("DefineConstants")
        };
        let package = "/packages/nerdbank.gitversioning/3.10.94/build/a.targets";
        let named = "%(NBGV_PropertyItems.Identity)";
        assert!(!writes(package, named));
        assert!(!writes(
            "/p/Nerdbank.GitVersioning/3.8.118/build/a.targets",
            named
        ));
        assert!(!writes(package, "%(_MSBuildPropertyUpdates_Vars.Identity)"));
        assert!(!writes(package, "BuildVersion"));
        for (file, name) in [
            // Another file's use of the name, and the package's of another.
            ("/repo/Directory.Build.targets", named),
            (
                "/packages/nerdbank.gitversioning.fork/1.0/build/a.targets",
                named,
            ),
            (package, "%(Other.Identity)"),
            (package, "$(Name)"),
            (package, "defineconstants"),
        ] {
            assert!(writes(file, name), "{file} {name}");
        }
    }

    /// The names the package computes are its own only while nothing else adds
    /// to the items they come from.
    #[test]
    fn a_package_s_names_are_known_while_its_items_are() {
        let foreign = |documents: &[(&str, &str)]| {
            let mut foreign = crate::ForeignDefinitions::default();
            for (file, body) in documents {
                let xml = format!("<Project>{body}</Project>");
                let document = crate::document::parse(&xml).expect("well-formed XML");
                foreign.record_document(document.root_element(), Path::new(file));
            }
            foreign
        };
        const PACKAGE: &str = "/packages/nerdbank.gitversioning/3.10.94/build/a.targets";
        const WRITES: &str = "<Target Name=\"T\"><A><Output TaskParameter=\"V\" \
                              PropertyName=\"%(NBGV_PropertyItems.Identity)\" /></A>\
                              <A><Output TaskParameter=\"V\" ItemName=\"NBGV_PropertyItems\" /></A></Target>";
        let writes = |more: (&str, &str)| {
            foreign(&[(PACKAGE, WRITES), more]).writes_compiler_input_at_build_time("Nullable")
        };
        assert!(!writes(("/repo/a.fsproj", "")));
        assert!(!writes((
            "/repo/a.fsproj",
            "<ItemGroup><Compile Include=\"A.fs\" /></ItemGroup>"
        )));
        for more in [
            "<ItemGroup><NBGV_PropertyItems Include=\"Nullable\" /></ItemGroup>",
            "<Target Name=\"U\"><ItemGroup><nbgv_propertyitems Include=\"Nullable\" /></ItemGroup></Target>",
            "<Target Name=\"U\"><A><Output TaskParameter=\"V\" ItemName=\"NBGV_PropertyItems\" /></A></Target>",
            "<Target Name=\"U\"><A><Output TaskParameter=\"V\" ItemName=\"$(Any)\" /></A></Target>",
        ] {
            assert!(writes(("/repo/a.fsproj", more)), "{more}");
        }
    }

    #[test]
    fn an_escaped_line_break_in_an_item_is_seen() {
        let holds = |body: &str| {
            let xml = format!("<Project>{body}</Project>");
            let document = crate::document::parse(&xml).expect("well-formed XML");
            let mut foreign = crate::ForeignDefinitions::default();
            foreign.record_document(document.root_element(), Path::new("/repo/a.fsproj"));
            foreign.items_hold_line_breaks()
        };
        for body in [
            "<ItemGroup><Compile Include=\"A%0A--define:X\" /></ItemGroup>",
            "<ItemGroup><R Include=\"a\" LogicalName=\"b%0d-d:X\" /></ItemGroup>",
            "<ItemGroup><R Include=\"a\"><L>b%0A-d:X</L></R></ItemGroup>",
            "<Target Name=\"T\"><ItemGroup><R Include=\"%0A\" /></ItemGroup></Target>",
            "<ItemDefinitionGroup><R><L>%0A</L></R></ItemDefinitionGroup>",
        ] {
            assert!(holds(body), "{body}");
        }
        for body in [
            "<ItemGroup><Compile Include=\"A.fs\" /></ItemGroup>",
            "<PropertyGroup><PackageReleaseNotes>a%0Ab</PackageReleaseNotes></PropertyGroup>",
        ] {
            assert!(!holds(body), "{body}");
        }
    }
}
