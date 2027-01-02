//! A referenced library that builds somewhere else than the server looks.
//!
//! The server reads a library from `bin/<configuration>/<target framework>/`.
//! A project can be told to build elsewhere after it has built there, and then
//! the old build stays, however often the project is built again. In each case
//! here Lib is really built in the ordinary way, and then with one more
//! setting and a symbol that turns `Lib.value` from a number into a string.
//!
//! If the second build went elsewhere, the server must not answer from the
//! first. It must name the library, what the library says, and the build that it
//! found. Only once that's gone may it say that there's no build. If the second
//! build replaced the first, the server must answer from it.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use borzoi::handlers::{hover, references};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::uri::UriExt as _;
use borzoi_spawn::BoundedCommand;
use lsp_types::{
    HoverContents, HoverParams, Position, ReferenceContext, ReferenceParams,
    TextDocumentIdentifier, TextDocumentPositionParams, Uri,
};

use crate::common::host_fs;
use crate::restore_hostile_config_matrix::host_runtime_identifier;

/// Settings of Lib that send its build elsewhere, in each way that the server
/// looks for: properties of the project, and what its `Directory.Build.targets`
/// says. `HOST` stands for the runtime identifier of this machine, the only one
/// whose packs an offline restore finds.
const ELSEWHERE: &[(&str, &str)] = &[
    ("<OutputPath>out/</OutputPath>", ""),
    (
        "<outputpath Condition=\"'$(Configuration)' == 'Debug'\">../out/</outputpath>",
        "",
    ),
    (
        "",
        "<Target Name=\"T\" BeforeTargets=\"PrepareForBuild\"><PropertyGroup><OutputPath>out/</OutputPath>\
         <OutDir>out/</OutDir></PropertyGroup></Target>",
    ),
    ("<RuntimeIdentifier>HOST</RuntimeIdentifier>", ""),
    // The SDK picks a runtime itself.
    (
        "<OutputType>Exe</OutputType><SelfContained>true</SelfContained>",
        "",
    ),
];

/// The same in `Directory.Build.props`.
const EARLY: &[&str] = &[
    "<OutputPath>$(MSBuildThisFileDirectory)out/</OutputPath>",
    "<RuntimeIdentifier>HOST</RuntimeIdentifier>",
];

/// Settings that leave the build where it was.
const HERE: &[&str] = &[
    "",
    "<Configuration Condition=\"'$(Configuration)' == ''\">Debug</Configuration>\
     <Platform Condition=\"'$(Platform)' == ''\">AnyCPU</Platform>",
    "<OutputType>Exe</OutputType><PlatformTarget>x64</PlatformTarget><IsTestProject>true</IsTestProject>",
    "<RuntimeIdentifiers>HOST</RuntimeIdentifiers><AssemblyTitle>Lib</AssemblyTitle>",
    // As two libraries of the F# compiler's repository have it, and two more.
    "<RuntimeIdentifier Condition=\"'$(Configuration)' == 'Proto'\">HOST</RuntimeIdentifier>",
    "<RuntimeIdentifier></RuntimeIdentifier>",
];

const LIB: &str = "module Lib\n\n#if NEW\nlet value = \"text\"\n#else\nlet value = 1\n#endif\n\n\
                   #if EXE\n[<EntryPoint>]\nlet main _ = 0\n#endif\n";
const APP: &str = "module App\n\nlet mine = Lib.value\n";

fn build(dir: &Path, project: &str) -> Result<(), String> {
    let mut command = Command::new("dotnet");
    command
        .current_dir(dir)
        .args(["build", "-nologo", "-v:q", "-nodeReuse:false", project]);
    let out = BoundedCommand::new(command)
        .timeout(Duration::from_secs(1800))
        .run()
        .expect("dotnet runs");
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stdout);
    let errors: Vec<&str> = said.lines().filter(|l| l.contains("error")).collect();
    Err(format!("{project} doesn't build: {:?}", errors.first()))
}

fn project(properties: &str, items: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         {properties}</PropertyGroup><ItemGroup><Compile Include=\"Code.fs\" />{items}</ItemGroup></Project>"
    )
}

/// A request for the uses of the name at byte `at` of [`APP`].
fn uses_of(uri: &Uri, at: usize) -> ReferenceParams {
    let before = &APP[..at];
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let position = Position {
        line: u32::try_from(before.matches('\n').count()).expect("a short file"),
        character: u32::try_from(at - line_start).expect("a short line"),
    };
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position,
        },
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
        context: ReferenceContext {
            include_declaration: true,
        },
    }
}

/// What Lib's second version says, and whether that sends its build elsewhere.
struct Case {
    early: &'static str,
    setting: &'static str,
    late: &'static str,
    elsewhere: bool,
}

/// What's wrong with the server's answer for Lib in `case`, if anything.
fn check(root: &Path, case: &Case) -> Result<(), String> {
    let here = |text: &str| text.replace("HOST", host_runtime_identifier());
    let (setting, elsewhere) = (&here(case.setting), case.elsewhere);
    let write = |file: &str, text: &str| {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("create it");
        std::fs::write(path, text).expect("write the file");
    };
    write("Lib/Code.fs", LIB);
    write("App/Code.fs", APP);
    write(
        "App/App.fsproj",
        &project("", "<ProjectReference Include=\"../Lib/Lib.fsproj\" />"),
    );
    write("Lib/Lib.fsproj", &project("", ""));
    build(&root.join("App"), "App.fsproj")?;
    let ordinary = root.join("Lib/bin/Debug/net10.0");
    let files = ["Lib.dll", "Lib.pdb"].map(|file| {
        let path = ordinary.join(file);
        let contents = host_fs::read(&path).expect("Lib's ordinary build");
        (path, contents)
    });

    let symbols = if setting.contains("Exe<") {
        "NEW;EXE"
    } else {
        "NEW"
    };
    write(
        "Lib/Lib.fsproj",
        &project(
            &format!("<DefineConstants>$(DefineConstants);{symbols}</DefineConstants>{setting}"),
            "",
        ),
    );
    write(
        "Lib/Directory.Build.props",
        &format!(
            "<Project><PropertyGroup>{}</PropertyGroup></Project>",
            here(case.early)
        ),
    );
    write(
        "Lib/Directory.Build.targets",
        &format!("<Project>{}</Project>", here(case.late)),
    );
    build(&root.join("Lib"), "Lib.fsproj")?;
    let replaced = host_fs::read(&files[0].0).is_ok_and(|now| now != files[0].1);
    if replaced == elsewhere {
        return Err("the real build doesn't go where this table says".to_owned());
    }
    if elsewhere {
        // Sometimes the second build deletes the first. It can't if it has
        // another `obj` folder, or if the first was made by a fresh checkout.
        for (path, contents) in &files {
            std::fs::write(path, contents).expect("put the old build back");
        }
    }

    let uri = Uri::from_file_path(root.join("App/Code.fs")).expect("a file URI");
    let at = APP.find("value").expect("the name");
    // What a hover over `Lib.value` says, and a request for its uses, if that's
    // refused. The server may drop what it read of the references while it
    // answers, and then it reads them for each request.
    let answers = |keeps_references: bool| -> (String, Option<String>) {
        let mut state = crate::common::state();
        if !keeps_references {
            state.semantic.set_name_table_cap(0);
        }
        state.workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
        state.docs.insert(uri.clone(), APP.to_owned());
        let hover = HoverParams {
            text_document_position_params: uses_of(&uri, at).text_document_position,
            work_done_progress_params: Default::default(),
        };
        let hover = match hover::handle(&mut state, hover).map(|hover| hover.contents) {
            Some(HoverContents::Markup(markup)) => markup.value,
            other => panic!("a hover is Markdown: {other:?}"),
        };
        let uses = references::handle(&mut state, uses_of(&uri, at));
        (hover, uses.err().map(|why| why.refusal()))
    };
    const NO_BUILD: &str = "has no built output where the analyzer looks for it";
    let (found, uses) = answers(true);
    if !elsewhere {
        let right = found.contains("value: string");
        return right.then_some(()).ok_or(found);
    }
    let says = [case.early, case.setting, case.late]
        .concat()
        .to_lowercase();
    let sign = if says.contains("<outputpath") {
        "because the `OutputPath` of "
    } else {
        "because the `RuntimeIdentifier` of "
    };
    let parts = [sign, "Lib/Lib.fsproj`", "Lib/bin/Debug/net10.0/Lib.dll`"];
    let right = |why: &str| parts.iter().all(|part| why.contains(part)) && !why.contains(NO_BUILD);
    if !right(&found) || !uses.as_deref().is_some_and(right) {
        return Err(format!(
            "with the old build there, the server says {found:?}, and of its uses {uses:?}"
        ));
    }
    let dropped = answers(false);
    if dropped != (found, uses) {
        return Err(format!(
            "without kept references, the server says {dropped:?}"
        ));
    }
    for (path, _) in &files {
        std::fs::remove_file(path).expect("remove the old build");
    }
    let (gone, _) = answers(true);
    if gone.contains(NO_BUILD) && !gone.contains(sign) {
        Ok(())
    } else {
        Err(format!("with no build there, the server says {gone:?}"))
    }
}

#[test]
fn a_library_that_builds_elsewhere_is_not_read_from_its_old_build() {
    let tmp = tempfile::Builder::new()
        .prefix("outputs-elsewhere-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let case = |early, setting, late, elsewhere| Case {
        early,
        setting,
        late,
        elsewhere,
    };
    let cases: Vec<Case> = (ELSEWHERE.iter())
        .map(|(setting, late)| case("", setting, late, true))
        .chain(EARLY.iter().map(|early| case(early, "", "", true)))
        .chain(HERE.iter().map(|setting| case("", setting, "", false)))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(case) = cases.get(at) else {
                        break;
                    };
                    let root = tmp.path().join(at.to_string());
                    if let Err(why) = check(&root, case) {
                        failures.lock().expect("no case panics here").push(format!(
                            "{}{}{}: {why}",
                            case.early, case.setting, case.late
                        ));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().expect("no case panics here");
    assert!(failures.is_empty(), "{failures:#?}");
}
