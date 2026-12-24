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
//! the walk does not vouch for. `fsc_defines_grid` holds this to real builds.

use super::property_reads::{PropertyRead, PropertyReads};
use crate::DefineConstantsUncertaintyCauseKind as Cause;
use crate::ForeignDefinitions;
use crate::document::attribute;

/// The properties by which fsc comes to define a symbol. `FscOtherFlags` is
/// `OtherFlags` as `CoreCompile` hands it on.
const INPUTS: [&str; 4] = ["DefineConstants", "Nullable", "OtherFlags", "FscOtherFlags"];

/// The symbols the task adds, or why they are not known. `core_compile` is the
/// text of the last `CoreCompile` the walk met; a project without one compiles
/// nothing the walk knows of, and is added nothing.
pub(super) fn added_defines(
    core_compile: Option<&str>,
    foreign: &ForeignDefinitions,
    reads: &PropertyReads,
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

    use super::{may_define, passes_nullable};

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
}
