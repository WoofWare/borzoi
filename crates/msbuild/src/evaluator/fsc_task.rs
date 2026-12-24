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
//! Which inputs it is handed is read off the target the build runs, the last
//! `CoreCompile` the walk met, not told from the SDK's version. A target that
//! is not of the shape read here declines, and so does an input the walk does
//! not vouch for. `fsc_defines_grid` holds both to real builds.

use roxmltree::Node;

use super::collect_element_text;
use super::property_reads::{PropertyRead, PropertyReads};
use crate::DefineConstantsUncertaintyCauseKind as Cause;
use crate::document::attribute;

/// The symbols the task adds, where `core_compile` is the text of the
/// `<Target>` the build compiles by, or why they are not known. A project
/// without one compiles nothing the walk knows of, and is added nothing.
pub(super) fn added_defines(
    core_compile: Option<&str>,
    reads: &PropertyReads,
) -> Result<Vec<String>, Cause> {
    let Some(core_compile) = core_compile else {
        return Ok(Vec::new());
    };
    let inputs = TaskInputs::read(core_compile).ok_or(Cause::CompilerTaskUnread)?;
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
    Ok(
        if inputs.passes_nullable && input("Nullable")? == "enable" {
            vec!["NULLABLE".to_string()]
        } else {
            Vec::new()
        },
    )
}

/// How `CoreCompile` invokes the task.
struct TaskInputs {
    passes_nullable: bool,
}

impl TaskInputs {
    /// Read off the target's text; `None` where it is not the SDK's shape: one
    /// `<Fsc>`, handed `$(DefineConstants)` and `$(FscOtherFlags)`, which the
    /// target writes from `$(OtherFlags)` alone.
    fn read(core_compile: &str) -> Option<TaskInputs> {
        let document = crate::document::parse(core_compile).ok()?;
        let named = |name: &'static str| {
            document.descendants().filter(move |node: &Node<'_, '_>| {
                node.is_element() && node.tag_name().name() == name
            })
        };
        let mut tasks = named("Fsc");
        let task = tasks.next()?;
        if tasks.next().is_some()
            || attribute(task, "DefineConstants").as_deref() != Some("$(DefineConstants)")
            || attribute(task, "OtherFlags").as_deref() != Some("$(FscOtherFlags)")
        {
            return None;
        }
        let mut flags = named("FscOtherFlags").peekable();
        flags.peek()?;
        if !flags.all(|write| {
            matches!(
                collect_element_text(write).as_deref().map(str::trim),
                Some("$(OtherFlags)" | "--simpleresolution $(OtherFlags)")
            )
        }) {
            return None;
        }
        // Neither is an input a build may take from elsewhere in the target.
        if ["DefineConstants", "OtherFlags", "Nullable"]
            .into_iter()
            .any(|name| named(name).next().is_some())
        {
            return None;
        }
        match attribute(task, "Nullable").as_deref() {
            None => Some(TaskInputs {
                passes_nullable: false,
            }),
            Some("$(Nullable)") => Some(TaskInputs {
                passes_nullable: true,
            }),
            Some(_) => None,
        }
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
    use super::{TaskInputs, may_define};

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

    /// Only the SDK's own way of invoking the task is read.
    #[test]
    fn a_target_of_another_shape_is_not_read() {
        const TARGET: &str = r#"<Target Name="CoreCompile"><PropertyGroup>
            <FscOtherFlags Condition="'$(SimpleResolution)' != 'true'">$(OtherFlags)</FscOtherFlags>
          </PropertyGroup><Fsc DefineConstants="$(DefineConstants)" OtherFlags="$(FscOtherFlags)"
            Nullable="$(Nullable)"><Output TaskParameter="X" ItemName="Y" /></Fsc></Target>"#;
        let passes = |xml: &str| TaskInputs::read(xml).map(|inputs| inputs.passes_nullable);
        assert_eq!(passes(TARGET), Some(true));
        assert_eq!(
            passes(&TARGET.replace("Nullable=\"$(Nullable)\"", "")),
            Some(false)
        );
        for (from, to) in [
            ("Nullable=\"$(Nullable)\"", "Nullable=\"enable\""),
            (
                "DefineConstants=\"$(DefineConstants)\"",
                "DefineConstants=\"$(DefineConstants);X\"",
            ),
            ("DefineConstants=\"$(DefineConstants)\"", ""),
            (
                "OtherFlags=\"$(FscOtherFlags)\"",
                "OtherFlags=\"$(OtherFlags)\"",
            ),
            (">$(OtherFlags)<", ">$(OtherFlags) --define:X<"),
            (
                "</PropertyGroup>",
                "<Nullable>enable</Nullable></PropertyGroup>",
            ),
            (
                "</PropertyGroup>",
                "<DefineConstants>X</DefineConstants></PropertyGroup>",
            ),
            ("</Fsc>", "</Fsc><Fsc />"),
        ] {
            let other = TARGET.replacen(from, to, 1);
            assert_ne!(other, TARGET);
            assert_eq!(passes(&other), None, "{other}");
        }
        assert_eq!(passes("<Target Name=\"CoreCompile\" />"), None);
        assert_eq!(passes("not xml"), None);
    }
}
