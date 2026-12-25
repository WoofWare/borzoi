//! Differential: what the walk serves of a file a parse configuration may
//! skip some of, against `dotnet msbuild` on SDK 11, which reads one, and on
//! SDK 10, which does not (#1128).
//!
//! SDK 11's MSBuild skips an unrecognised attribute or child that a parse
//! configuration lists by its element and qualified name. A build reads the
//! `Directory.Parse.config` nearest above the directory of the project it
//! starts from, and every file `MSBUILD_PARSE_CONFIG` names. The resident
//! oracle cannot be asked: it evaluates in a `ProjectCollection` made with no
//! directory to look for one from, and `-getProperty` with no target evaluates
//! the same way. So each case builds a target that does nothing, with node
//! reuse and the MSBuild server off (a reused process keeps the configuration
//! it read first), and reads the properties and Compile items back.
//!
//! The grid: every kind of construct a configuration may skip (a prefixed
//! element and a prefixed import under `Project`; an attribute on a property
//! group, a property, an item group, an item and a target, prefixed or a case
//! variant of one MSBuild knows; a child of a task),
//! and the elements under `PropertyGroup`, `ItemGroup` and `Target` that no
//! configuration skips, since MSBuild reads each as a property, an item or a
//! task. Each sits in the entry project and in a file it imports, with a
//! configuration naming it beside the project, one above it, one the
//! environment names, one naming something else, a directory of the
//! configuration's name, and none.
//!
//! Each cell is held to certain-implies-exact: a rejection the walk claims is
//! MSBuild's, and a property or Compile list it commits is MSBuild's. Each
//! MSBuild's verdict on whether it loads the file is pinned too, as is the
//! walk's: not entered wherever a configuration may apply and the file holds
//! something one may skip.

use crate::common;
use crate::workload_locator_diff::SDK11_RELEASE_ROOT_VAR;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_msbuild::observed::Observer;
use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::{ParsedProject, ProjectFile};
use borzoi_oracle_harness::BoundedCommand;

const MSBUILD_TIMEOUT: Duration = Duration::from_secs(300);

/// The properties each case reads back.
const NAMES: [&str; 3] = ["P", "After", "Last"];

/// A construct, and the configuration entry that names it.
struct Kind {
    name: &'static str,
    /// `IgnoreChildren` or `IgnoreAttributes`.
    list: &'static str,
    /// The entry's `Element`.
    element: &'static str,
    /// The entry's `Name`.
    skipped: &'static str,
    body: &'static str,
    /// Whether a configuration naming it lets SDK 11 load the file, which
    /// SDK 10 refuses: `Some(true)` for a construct one may skip, `Some(false)`
    /// for one every MSBuild refuses, `None` for one every MSBuild loads.
    skippable: Option<bool>,
}

const KINDS: [Kind; 13] = [
    Kind {
        name: "a prefixed element under Project",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:PropertyGroup",
        body: "<ext:PropertyGroup><P>wrong</P></ext:PropertyGroup>",
        skippable: Some(true),
    },
    Kind {
        name: "a prefixed import",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:Import",
        body: "<ext:Import Project=\"b.props\" />",
        skippable: Some(true),
    },
    Kind {
        name: "an attribute on a property group",
        list: "IgnoreAttributes",
        element: "PropertyGroup",
        skipped: "ext:Condition",
        body: "<PropertyGroup ext:Condition=\"false\"><P>gated</P></PropertyGroup>",
        skippable: Some(true),
    },
    Kind {
        name: "an attribute on a property",
        list: "IgnoreAttributes",
        element: "Property",
        skipped: "ext:Condition",
        body: "<PropertyGroup><P ext:Condition=\"false\">gated</P></PropertyGroup>",
        skippable: Some(true),
    },
    Kind {
        name: "an attribute on an item group",
        list: "IgnoreAttributes",
        element: "ItemGroup",
        skipped: "ext:Condition",
        body: "<ItemGroup ext:Condition=\"false\"><Compile Include=\"gated.fs\" /></ItemGroup>",
        skippable: Some(true),
    },
    Kind {
        name: "an attribute on an item",
        list: "IgnoreAttributes",
        element: "Item",
        skipped: "ext:Exclude",
        body: "<ItemGroup><Compile Include=\"x.fs\" ext:Exclude=\"x.fs\" /></ItemGroup>",
        skippable: Some(true),
    },
    Kind {
        name: "a case variant of a property group's attribute",
        list: "IgnoreAttributes",
        element: "PropertyGroup",
        skipped: "condition",
        body: "<PropertyGroup condition=\"false\"><P>gated</P></PropertyGroup>",
        skippable: Some(true),
    },
    Kind {
        name: "a case variant of an item's attribute",
        list: "IgnoreAttributes",
        element: "Item",
        skipped: "exclude",
        body: "<ItemGroup><Compile Include=\"x.fs\" exclude=\"x.fs\" /></ItemGroup>",
        skippable: Some(true),
    },
    Kind {
        name: "an attribute on a target",
        list: "IgnoreAttributes",
        element: "Target",
        skipped: "ext:Condition",
        body: "<Target Name=\"T\" ext:Condition=\"false\" />",
        skippable: Some(true),
    },
    Kind {
        name: "a child of a task",
        list: "IgnoreChildren",
        element: "Task",
        skipped: "ext:Thing",
        body: "<Target Name=\"T\"><Message Text=\"x\"><ext:Thing /></Message></Target>",
        skippable: Some(true),
    },
    Kind {
        name: "a prefixed element under PropertyGroup",
        list: "IgnoreChildren",
        element: "PropertyGroup",
        skipped: "ext:P",
        body: "<PropertyGroup><ext:P>x</ext:P></PropertyGroup>",
        skippable: Some(false),
    },
    Kind {
        name: "a prefixed element under ItemGroup",
        list: "IgnoreChildren",
        element: "ItemGroup",
        skipped: "ext:Compile",
        body: "<ItemGroup><ext:Compile Include=\"y.fs\" /></ItemGroup>",
        skippable: Some(false),
    },
    Kind {
        name: "a prefixed element under Target",
        list: "IgnoreChildren",
        element: "Target",
        skipped: "ext:Thing",
        body: "<Target Name=\"T\"><ext:Thing /></Target>",
        skippable: None,
    },
];

/// Where a parse configuration stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// No configuration.
    None,
    /// `Directory.Parse.config` beside the project.
    Beside,
    /// `Directory.Parse.config` in the directory above it.
    Above,
    /// A file `MSBUILD_PARSE_CONFIG` names.
    Environment,
    /// `Directory.Parse.config` beside the project, naming something else.
    Other,
    /// A directory named `Directory.Parse.config` beside the project.
    Directory,
}

impl Placement {
    const ALL: [Placement; 6] = [
        Placement::None,
        Placement::Beside,
        Placement::Above,
        Placement::Environment,
        Placement::Other,
        Placement::Directory,
    ];

    /// Whether the configuration names the case's construct.
    fn names_it(self) -> bool {
        matches!(
            self,
            Placement::Beside | Placement::Above | Placement::Environment
        )
    }

    /// Whether the walk can see that a configuration may apply.
    fn may_apply(self) -> bool {
        self != Placement::None
    }
}

/// One cell's world: its directory, the entry project and the environment
/// that names a configuration.
struct World {
    _tmp: tempfile::TempDir,
    entry: PathBuf,
    environment: Vec<(String, String)>,
}

fn configuration(list: &str, element: &str, name: &str) -> String {
    format!(
        "<ParseConfig><{list}><Ignore Element=\"{element}\" Name=\"{name}\" /></{list}></ParseConfig>\n"
    )
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Lay out `kind` in the entry project or in a file it imports, under
/// `placement`.
fn world(kind: &Kind, imported: bool, placement: Placement) -> World {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let dir = root.join("proj");
    let file = format!(
        "<Project xmlns:ext=\"urn:x\">\n  <PropertyGroup><P>right</P><After>1</After></PropertyGroup>\n  \
         {}\n  <ItemGroup><Compile Include=\"a.fs\" /></ItemGroup>\n</Project>\n",
        kind.body
    );
    write(
        &dir.join("b.props"),
        "<Project><PropertyGroup><P>wrong</P></PropertyGroup>\
         <ItemGroup><Compile Include=\"wrong.fs\" /></ItemGroup></Project>\n",
    );
    let nop = "<Target Name=\"BorzoiNop\" />";
    let entry = dir.join("p.proj");
    if imported {
        write(&dir.join("i.props"), &file);
        write(
            &entry,
            &format!(
                "<Project>\n  <Import Project=\"i.props\" />\n  \
                 <PropertyGroup><Last>1</Last></PropertyGroup>\n  {nop}\n</Project>\n"
            ),
        );
    } else {
        write(
            &entry,
            &file.replace("</Project>", &format!("  {nop}\n</Project>")),
        );
    }
    let naming = configuration(kind.list, kind.element, kind.skipped);
    let mut environment = Vec::new();
    match placement {
        Placement::None => {}
        Placement::Beside => write(&dir.join("Directory.Parse.config"), &naming),
        Placement::Above => write(&root.join("Directory.Parse.config"), &naming),
        Placement::Environment => {
            let named = root.join("cfg/parse.config");
            write(&named, &naming);
            environment.push((
                "MSBUILD_PARSE_CONFIG".to_owned(),
                named.to_str().unwrap().to_owned(),
            ));
        }
        Placement::Other => write(
            &dir.join("Directory.Parse.config"),
            &configuration(kind.list, kind.element, "ext:Other"),
        ),
        Placement::Directory => {
            std::fs::create_dir_all(dir.join("Directory.Parse.config")).unwrap();
        }
    }
    World {
        _tmp: tmp,
        entry,
        environment,
    }
}

/// What MSBuild made of the case: `None` where it refused it.
#[derive(Debug, PartialEq, Eq)]
struct Theirs {
    properties: HashMap<String, String>,
    compile: Vec<String>,
}

/// Build the do-nothing target of `world` with the `dotnet` of `dotnet_root`.
fn msbuild(dotnet_root: &Path, world: &World) -> Option<Theirs> {
    let mut cmd = Command::new(dotnet_root.join("dotnet"));
    cmd.current_dir(world.entry.parent().unwrap());
    cmd.env_clear();
    for (key, value) in common::oracle_environment() {
        cmd.env(key, value);
    }
    cmd.env("DOTNET_ROOT", dotnet_root)
        .env("MSBUILDUSESERVER", "0")
        .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1");
    for (key, value) in &world.environment {
        cmd.env(key, value);
    }
    cmd.args(["msbuild", "p.proj", "-nologo", "-nr:false", "-t:BorzoiNop"]);
    for name in NAMES {
        cmd.arg(format!("-getProperty:{name}"));
    }
    cmd.arg("-getItem:Compile");
    let out = BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run()
        .unwrap_or_else(|e| panic!("dotnet msbuild in {}: {e}", world.entry.display()));
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stdout.contains("error MSB") || stderr.contains("error MSB"),
            "dotnet msbuild failed with no MSBuild error:\n{stdout}\n{stderr}"
        );
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("dotnet msbuild printed no JSON ({e}):\n{stdout}"));
    let properties = NAMES
        .iter()
        .map(|name| {
            let value = json["Properties"][name]
                .as_str()
                .unwrap_or_else(|| panic!("no {name} in {json}"));
            ((*name).to_owned(), value.to_owned())
        })
        .collect();
    let compile = json["Items"]["Compile"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["FullPath"].as_str().expect("a FullPath").to_owned())
                .collect()
        })
        .unwrap_or_default();
    Some(Theirs {
        properties,
        compile,
    })
}

fn ours(world: &World) -> ParsedProject {
    let mut environment = common::oracle_environment();
    environment.extend(world.environment.iter().cloned());
    let project =
        ProjectFile::read(&world.entry, &Observer::new()).expect("the project reads back");
    common::parse_fsproj_with_imports(&project, &HashMap::new(), &environment, None, None)
        .expect("the project parses")
}

/// Whether the walk did not enter a file of the case.
fn not_entered(parsed: &ParsedProject) -> bool {
    format!("{:?}", parsed.hidden_content).contains("FileNotEntered")
}

/// Every wrong answer of the walk on one cell: a claimed rejection MSBuild
/// does not make, or a committed value that is not MSBuild's.
fn wrong_answers(parsed: &ParsedProject, theirs: Option<&Theirs>) -> Vec<String> {
    let Some(theirs) = theirs else {
        return Vec::new();
    };
    let mut wrong = Vec::new();
    if let Some(rejection) = &parsed.rejection {
        wrong.push(format!("claims {rejection:?}, and MSBuild loads it"));
    }
    for name in NAMES {
        let read = parsed.property(name);
        let committed = match &read {
            borzoi_msbuild::PropertyRead::Value(value) => Some(value.as_str()),
            borzoi_msbuild::PropertyRead::Unset => Some(""),
            _ => None,
        };
        if let Some(value) = committed
            && value != theirs.properties[name]
        {
            wrong.push(format!(
                "{name} reads {read:?}, and MSBuild's is {:?}",
                theirs.properties[name]
            ));
        }
    }
    if !parsed.items_uncertain {
        let compile: Vec<String> = parsed
            .items
            .iter()
            .map(|item| item.include.to_str().unwrap().to_owned())
            .collect();
        if compile != theirs.compile {
            wrong.push(format!(
                "Compile is {compile:?}, and MSBuild's is {:?}",
                theirs.compile
            ));
        }
    }
    wrong
}

/// The dotnet roots asked: SDK 11's release, and the devshell's default,
/// whose newest SDK is 10.
fn dotnet_roots() -> [(u32, PathBuf); 2] {
    let release = std::env::var_os(SDK11_RELEASE_ROOT_VAR)
        .unwrap_or_else(|| panic!("{SDK11_RELEASE_ROOT_VAR} is not set; run under nix develop"));
    [
        (11, PathBuf::from(release)),
        (10, common::dotnet_root_from_env()),
    ]
}

/// The grid, run whole. A cell fails on a wrong answer of the walk, on an
/// MSBuild whose verdict on loading the file is not the one pinned for its
/// SDK (SDK 11 loads a file whose construct a configuration names and skips;
/// SDK 10 never reads one), and on a walk that enters, or does not enter, a
/// file other than as `rejection::judge_load_time` says.
#[test]
fn a_file_a_parse_configuration_may_skip_some_of_is_served_as_msbuild_serves_it() {
    let roots = dotnet_roots();
    let mut cells: Vec<(u32, &Path, &Kind, bool, Placement)> = Vec::new();
    for (major, root) in &roots {
        for kind in &KINDS {
            for imported in [false, true] {
                for placement in Placement::ALL {
                    cells.push((*major, root, kind, imported, placement));
                }
            }
        }
    }
    let failures: Vec<String> = std::thread::scope(|scope| {
        let chunks: Vec<_> = cells
            .chunks(cells.len().div_ceil(8))
            .map(|chunk| {
                scope.spawn(move || {
                    let mut failures = Vec::new();
                    for &(major, root, kind, imported, placement) in chunk {
                        let world = world(kind, imported, placement);
                        let theirs = msbuild(root, &world);
                        let parsed = ours(&world);
                        let cell = format!(
                            "SDK {major}, {} {}, configuration {placement:?}",
                            kind.name,
                            if imported {
                                "in an import"
                            } else {
                                "in the project"
                            },
                        );
                        for wrong in wrong_answers(&parsed, theirs.as_ref()) {
                            failures.push(format!("{cell}: {wrong}"));
                        }
                        let loads = match kind.skippable {
                            None => true,
                            Some(false) => false,
                            Some(true) => major == 11 && placement.names_it(),
                        };
                        if theirs.is_some() != loads {
                            failures.push(format!(
                                "{cell}: MSBuild {} the file",
                                if theirs.is_some() { "loads" } else { "refuses" }
                            ));
                        }
                        let skip = kind.skippable == Some(true) && placement.may_apply();
                        if not_entered(&parsed) != skip {
                            failures.push(format!(
                                "{cell}: the walk {} the file: {:?}",
                                if skip { "enters" } else { "does not enter" },
                                parsed.hidden_content
                            ));
                        }
                    }
                    failures
                })
            })
            .collect();
        chunks
            .into_iter()
            .flat_map(|handle| handle.join().expect("a cell panicked"))
            .collect()
    });
    assert!(
        failures.is_empty(),
        "{} of {} cells:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
}
