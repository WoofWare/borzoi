//! Differential: a prefixed element is never one of MSBuild's own, against
//! `dotnet msbuild` on SDK 11, which reads a parse configuration, and on SDK
//! 10, which does not (#1128).
//!
//! MSBuild matches an element by its qualified name, prefix and all, so
//! `<ext:PropertyGroup>`, or `<m:Import>` with `m` bound to MSBuild's own
//! namespace, is no element it knows. SDK 10 refuses the file. SDK 11 refuses it
//! too, unless a parse configuration lists the element, and then skips it and
//! all it holds. A build reads the `Directory.Parse.config` nearest above the
//! directory of the project it starts from, and every file
//! `MSBUILD_PARSE_CONFIG` names. Whichever it reads, and whether the
//! configuration exists at all, the walk is exact by skipping the element too:
//! where MSBuild loads the project it skipped it, and where it refuses the
//! project there is no answer to match (`crates/msbuild/AGENTS.md`, "What is
//! out of domain"). Attributes are read only unprefixed
//! (`borzoi_msbuild::document::attribute`), and an attribute a configuration may
//! skip, prefixed or a case variant of one MSBuild knows, is in the grid too.
//!
//! The resident oracle cannot be asked: it evaluates in a `ProjectCollection`
//! made with no directory to look for a configuration from, and `-getProperty`
//! with no target evaluates the same way. So each case builds a target that does
//! nothing, with node reuse and the MSBuild server off (a reused process keeps
//! the configuration it read first), and reads the properties and Compile items
//! back.
//!
//! The grid: a prefixed element at every level that holds MSBuild's own
//! (`Project`, `ImportGroup`, `Choose`, `When`, `Otherwise`, `Target`,
//! `ItemDefinitionGroup`), in each of these whose condition the walk decides
//! and in each whose condition it cannot (`'É' == 'Ê'`, which MSBuild reads as
//! false, and `'é' == 'É'`, which it reads as true: the walk does not know the
//! build's culture), and nested in a `Choose` the walk does not decide; one
//! whose prefix is bound to MSBuild's namespace, and
//! listed elements holding an import, an `Sdk` element and an import of a file
//! that opts a global out; each kind of attribute a configuration may skip; and
//! the elements under `PropertyGroup` and `ItemGroup` that no configuration
//! skips, since MSBuild reads each as a property or an item and refuses its
//! name. Each sits in the entry project and in a file it imports, with a
//! configuration naming it beside the project, one above it, one the
//! environment names, one naming something else, a directory of the
//! configuration's name, and none.
//!
//! Wherever MSBuild loads the project the walk must commit, and to MSBuild's
//! answer: every property read back is exact, the Compile list is exact, and the
//! project rejects nothing. A decline there fails the cell, unless the walk
//! declines the same read of the file MSBuild reads, the skipped construct
//! taken out (its twin): skipped content may cost the walk nothing, and the
//! twin is held to MSBuild's answer too. MSBuild's verdict on whether it loads
//! the file is pinned for each cell as well.
//!
//! A configuration applies to the build, not to each project in it, so the last
//! case ([`a_project_a_build_reaches_reads_the_configuration_of_the_build`]) is
//! a project the build reaches through the `MSBuild` task, as it builds a
//! `ProjectReference`, with a configuration only above the project the build
//! starts from. The walk holds that build's values there, and still claims a
//! rejection that build does not make (#2099), which marks every read
//! untrusted; so the case holds the walk's raw values to the build, and pins
//! the rejection apart.

use crate::common;
use crate::workload_locator_diff::SDK11_RELEASE_ROOT_VAR;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_msbuild::observed::Observer;
use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::{ParsedProject, ProjectFile, PropertyRead};
use borzoi_oracle_harness::BoundedCommand;

const MSBUILD_TIMEOUT: Duration = Duration::from_secs(300);

/// The properties each case reads back.
const NAMES: [&str; 3] = ["P", "After", "Last"];

/// MSBuild's own namespace.
const MSBUILD_NAMESPACE: &str = "http://schemas.microsoft.com/developer/msbuild/2003";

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
    /// The global properties of the build.
    globals: &'static [(&'static str, &'static str)],
}

const KINDS: [Kind; 34] = [
    Kind {
        name: "a prefixed property group under Project",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:PropertyGroup",
        body: "<ext:PropertyGroup><P>wrong</P></ext:PropertyGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a property group whose prefix is MSBuild's own namespace",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "m:PropertyGroup",
        body: "<m:PropertyGroup><m:P>wrong</m:P></m:PropertyGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed item group under Project",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:ItemGroup",
        body: "<ext:ItemGroup><Compile Include=\"wrong.fs\" /></ext:ItemGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed import",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:Import",
        body: "<ext:Import Project=\"b.props\" />",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "an import whose prefix is MSBuild's own namespace",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "m:Import",
        body: "<m:Import Project=\"b.props\" />",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed import group holding an import",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:ImportGroup",
        body: "<ext:ImportGroup><Import Project=\"b.props\" /></ext:ImportGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed Sdk element",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:Sdk",
        body: "<ext:Sdk Name=\"Microsoft.NET.Sdk\" />",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed import of a file that opts the global P out",
        list: "IgnoreChildren",
        element: "Project",
        skipped: "ext:Import",
        body: "<ext:Import Project=\"local.props\" />",
        skippable: Some(true),
        globals: &[("P", "right")],
    },
    Kind {
        name: "a prefixed import under ImportGroup",
        list: "IgnoreChildren",
        element: "ImportGroup",
        skipped: "ext:Import",
        body: "<ImportGroup><ext:Import Project=\"b.props\" /></ImportGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed When under Choose",
        list: "IgnoreChildren",
        element: "Choose",
        skipped: "ext:When",
        body: "<Choose><When Condition=\"false\" />\
               <ext:When Condition=\"true\"><PropertyGroup><P>wrong</P></PropertyGroup></ext:When>\
               <Otherwise><PropertyGroup><After>2</After></PropertyGroup></Otherwise></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed Otherwise under Choose",
        list: "IgnoreChildren",
        element: "Choose",
        skipped: "ext:Otherwise",
        body: "<Choose><When Condition=\"false\" />\
               <ext:Otherwise><PropertyGroup><P>wrong</P></PropertyGroup></ext:Otherwise></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed property group under When",
        list: "IgnoreChildren",
        element: "When",
        skipped: "ext:PropertyGroup",
        body: "<Choose><When Condition=\"true\"><PropertyGroup><After>2</After></PropertyGroup>\
               <ext:PropertyGroup><P>wrong</P></ext:PropertyGroup></When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed item group under Otherwise",
        list: "IgnoreChildren",
        element: "Otherwise",
        skipped: "ext:ItemGroup",
        body: "<Choose><When Condition=\"false\" /><Otherwise>\
               <ItemGroup><Compile Include=\"c.fs\" /></ItemGroup>\
               <ext:ItemGroup><Compile Include=\"wrong.fs\" /></ext:ItemGroup></Otherwise></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed item type under ItemDefinitionGroup",
        list: "IgnoreChildren",
        element: "ItemDefinitionGroup",
        skipped: "ext:Compile",
        body: "<ItemDefinitionGroup><ext:Compile><CompileOrder>CompileLast</CompileOrder></ext:Compile></ItemDefinitionGroup>",
        skippable: None,
        globals: &[],
    },
    Kind {
        name: "a prefixed element under Target",
        list: "IgnoreChildren",
        element: "Target",
        skipped: "ext:PropertyGroup",
        body: "<Target Name=\"T\"><ext:PropertyGroup /></Target>",
        skippable: None,
        globals: &[],
    },
    Kind {
        name: "a prefixed property group under an undecided When",
        list: "IgnoreChildren",
        element: "When",
        skipped: "ext:PropertyGroup",
        body: "<Choose><When Condition=\"'É' == 'Ê'\"><ext:PropertyGroup><P>wrong</P></ext:PropertyGroup></When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed property group under an undecided When MSBuild takes",
        list: "IgnoreChildren",
        element: "When",
        skipped: "ext:PropertyGroup",
        body: "<Choose><When Condition=\"'é' == 'É'\"><ext:PropertyGroup><P>wrong</P></ext:PropertyGroup></When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed item group under an undecided When",
        list: "IgnoreChildren",
        element: "When",
        skipped: "ext:ItemGroup",
        body: "<Choose><When Condition=\"'É' == 'Ê'\"><ext:ItemGroup><Compile Include=\"wrong.fs\" /></ext:ItemGroup></When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed Choose under an undecided When",
        list: "IgnoreChildren",
        element: "When",
        skipped: "ext:Choose",
        body: "<Choose><When Condition=\"'é' == 'É'\"><ext:Choose><When Condition=\"true\">\
               <PropertyGroup><P>wrong</P></PropertyGroup></When></ext:Choose></When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed property group in a Choose nested in an undecided When",
        list: "IgnoreChildren",
        element: "When",
        skipped: "ext:PropertyGroup",
        body: "<Choose><When Condition=\"'é' == 'É'\"><Choose><When Condition=\"true\">\
               <ext:PropertyGroup><P>wrong</P></ext:PropertyGroup></When></Choose></When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed When in a Choose nested in an undecided When",
        list: "IgnoreChildren",
        element: "Choose",
        skipped: "ext:When",
        body: "<Choose><When Condition=\"'é' == 'É'\"><Choose><When Condition=\"false\" />\
               <ext:When Condition=\"true\"><PropertyGroup><P>wrong</P></PropertyGroup></ext:When>\
               </Choose></When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed When after an undecided When",
        list: "IgnoreChildren",
        element: "Choose",
        skipped: "ext:When",
        body: "<Choose><When Condition=\"'É' == 'Ê'\" />\
               <ext:When Condition=\"true\"><PropertyGroup><P>wrong</P></PropertyGroup></ext:When></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed Otherwise after an undecided When",
        list: "IgnoreChildren",
        element: "Choose",
        skipped: "ext:Otherwise",
        body: "<Choose><When Condition=\"'É' == 'Ê'\" />\
               <ext:Otherwise><PropertyGroup><P>wrong</P></PropertyGroup></ext:Otherwise></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed item group under an Otherwise after an undecided When",
        list: "IgnoreChildren",
        element: "Otherwise",
        skipped: "ext:ItemGroup",
        body: "<Choose><When Condition=\"'é' == 'É'\" /><Otherwise>\
               <ext:ItemGroup><Compile Include=\"wrong.fs\" /></ext:ItemGroup></Otherwise></Choose>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed import under an undecided ImportGroup",
        list: "IgnoreChildren",
        element: "ImportGroup",
        skipped: "ext:Import",
        body: "<ImportGroup Condition=\"'É' == 'Ê'\"><ext:Import Project=\"b.props\" /></ImportGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed item type under an undecided ItemDefinitionGroup",
        list: "IgnoreChildren",
        element: "ItemDefinitionGroup",
        skipped: "ext:Compile",
        body: "<ItemDefinitionGroup Condition=\"'é' == 'É'\"><ext:Compile><CompileOrder>CompileLast</CompileOrder></ext:Compile></ItemDefinitionGroup>",
        skippable: None,
        globals: &[],
    },
    Kind {
        name: "a prefixed element under an undecided Target",
        list: "IgnoreChildren",
        element: "Target",
        skipped: "ext:PropertyGroup",
        body: "<Target Name=\"T\" Condition=\"'É' == 'Ê'\"><ext:PropertyGroup /></Target>",
        skippable: None,
        globals: &[],
    },
    Kind {
        name: "an attribute on a property group",
        list: "IgnoreAttributes",
        element: "PropertyGroup",
        skipped: "ext:Condition",
        body: "<PropertyGroup ext:Condition=\"false\"><After>2</After></PropertyGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "an attribute on a property",
        list: "IgnoreAttributes",
        element: "Property",
        skipped: "ext:Condition",
        body: "<PropertyGroup><After ext:Condition=\"false\">2</After></PropertyGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "an attribute on an item",
        list: "IgnoreAttributes",
        element: "Item",
        skipped: "ext:Exclude",
        body: "<ItemGroup><Compile Include=\"x.fs\" ext:Exclude=\"x.fs\" /></ItemGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a case variant of a property group's attribute",
        list: "IgnoreAttributes",
        element: "PropertyGroup",
        skipped: "condition",
        body: "<PropertyGroup condition=\"false\"><After>2</After></PropertyGroup>",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "an attribute on a target",
        list: "IgnoreAttributes",
        element: "Target",
        skipped: "ext:Condition",
        body: "<Target Name=\"T\" ext:Condition=\"false\" />",
        skippable: Some(true),
        globals: &[],
    },
    Kind {
        name: "a prefixed element under PropertyGroup",
        list: "IgnoreChildren",
        element: "PropertyGroup",
        skipped: "ext:P",
        body: "<PropertyGroup><ext:P>x</ext:P></PropertyGroup>",
        skippable: Some(false),
        globals: &[],
    },
    Kind {
        name: "a prefixed element under ItemGroup",
        list: "IgnoreChildren",
        element: "ItemGroup",
        skipped: "ext:Compile",
        body: "<ItemGroup><ext:Compile Include=\"y.fs\" /></ItemGroup>",
        skippable: Some(false),
        globals: &[],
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
}

/// One cell's world: its directory, the entry project, whether the construct
/// is in a file the entry imports, the environment that names a configuration,
/// and the build's globals.
struct World {
    _tmp: tempfile::TempDir,
    entry: PathBuf,
    imported: bool,
    environment: Vec<(String, String)>,
    globals: HashMap<String, String>,
}

/// A target that does nothing, which each case builds.
const NOP: &str = "<Target Name=\"BorzoiNop\" />";

impl World {
    /// Write the file that holds the construct, the entry project or the file
    /// it imports, holding `body`.
    fn hold(&self, body: &str) {
        let file = file_holding(body);
        if self.imported {
            write(&self.entry.with_file_name("i.props"), &file);
        } else {
            write(
                &self.entry,
                &file.replace("</Project>", &format!("  {NOP}\n</Project>")),
            );
        }
    }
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

/// The files every case's imports may reach: `b.props`, which writes `P` and a
/// Compile item the walk must not see, and `local.props`, which opts `P` out
/// and writes it.
fn write_reachable(dir: &Path) {
    write(
        &dir.join("b.props"),
        "<Project><PropertyGroup><P>wrong</P></PropertyGroup>\
         <ItemGroup><Compile Include=\"wrong.fs\" /></ItemGroup></Project>\n",
    );
    write(
        &dir.join("local.props"),
        "<Project TreatAsLocalProperty=\"P\"><PropertyGroup><P>wrong</P></PropertyGroup>\
         <ItemGroup><Compile Include=\"wrong.fs\" /></ItemGroup></Project>\n",
    );
}

/// A project file holding `body` between a property group and an item group.
fn file_holding(body: &str) -> String {
    format!(
        "<Project xmlns:ext=\"urn:x\" xmlns:m=\"{MSBUILD_NAMESPACE}\">\n  \
         <PropertyGroup><P>right</P><After>1</After></PropertyGroup>\n  \
         {body}\n  <ItemGroup><Compile Include=\"a.fs\" /></ItemGroup>\n</Project>\n"
    )
}

/// Lay out `kind` in the entry project or in a file it imports, under
/// `placement`.
fn world(kind: &Kind, imported: bool, placement: Placement) -> World {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let dir = root.join("proj");
    write_reachable(&dir);
    let entry = dir.join("p.proj");
    if imported {
        write(
            &entry,
            &format!(
                "<Project>\n  <Import Project=\"i.props\" />\n  \
                 <PropertyGroup><Last>1</Last></PropertyGroup>\n  {NOP}\n</Project>\n"
            ),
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
    let world = World {
        _tmp: tmp,
        entry,
        imported,
        environment,
        globals: kind
            .globals
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    };
    world.hold(kind.body);
    world
}

/// What MSBuild made of the case.
#[derive(Debug, PartialEq, Eq)]
struct Theirs {
    properties: HashMap<String, String>,
    compile: Vec<String>,
}

/// A `dotnet msbuild` of `project` with the `dotnet` of `dotnet_root`, from the
/// project's directory, under `environment` and `globals`, building `targets`,
/// with node reuse and the MSBuild server off. `None` where MSBuild refused it.
fn msbuild_json(
    dotnet_root: &Path,
    project: &Path,
    environment: &[(String, String)],
    globals: &HashMap<String, String>,
    targets: &str,
    reads: &[String],
) -> Option<serde_json::Value> {
    let mut cmd = Command::new(dotnet_root.join("dotnet"));
    cmd.current_dir(project.parent().unwrap());
    cmd.env_clear();
    for (key, value) in common::oracle_environment() {
        cmd.env(key, value);
    }
    cmd.env("DOTNET_ROOT", dotnet_root)
        .env("MSBUILDUSESERVER", "0")
        .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1");
    for (key, value) in environment {
        cmd.env(key, value);
    }
    cmd.arg("msbuild")
        .arg(project.file_name().unwrap())
        .args(["-nologo", "-nr:false"])
        .arg(format!("-t:{targets}"));
    let mut globals: Vec<_> = globals.iter().collect();
    globals.sort();
    for (name, value) in globals {
        cmd.arg(format!("-p:{name}={value}"));
    }
    cmd.args(reads);
    let out = BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run()
        .unwrap_or_else(|e| panic!("dotnet msbuild of {}: {e}", project.display()));
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stdout.contains("error MSB") || stderr.contains("error MSB"),
            "dotnet msbuild failed with no MSBuild error:\n{stdout}\n{stderr}"
        );
        return None;
    }
    Some(
        serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("dotnet msbuild printed no JSON ({e}):\n{stdout}")),
    )
}

/// The full paths of an item list MSBuild printed.
fn full_paths(items: &serde_json::Value) -> Vec<String> {
    items
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["FullPath"].as_str().expect("a FullPath").to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Build the do-nothing target of `world` with the `dotnet` of `dotnet_root`.
fn msbuild(dotnet_root: &Path, world: &World) -> Option<Theirs> {
    let mut reads: Vec<String> = NAMES
        .iter()
        .map(|name| format!("-getProperty:{name}"))
        .collect();
    reads.push("-getItem:Compile".to_owned());
    let json = msbuild_json(
        dotnet_root,
        &world.entry,
        &world.environment,
        &world.globals,
        "BorzoiNop",
        &reads,
    )?;
    let properties = NAMES
        .iter()
        .map(|name| {
            let value = json["Properties"][name]
                .as_str()
                .unwrap_or_else(|| panic!("no {name} in {json}"));
            ((*name).to_owned(), value.to_owned())
        })
        .collect();
    Some(Theirs {
        properties,
        compile: full_paths(&json["Items"]["Compile"]),
    })
}

fn ours(
    entry: &Path,
    environment: &[(String, String)],
    globals: &HashMap<String, String>,
) -> ParsedProject {
    let mut env = common::oracle_environment();
    env.extend(environment.iter().cloned());
    let project = ProjectFile::read(entry, &Observer::new()).expect("the project reads back");
    common::parse_fsproj_with_imports(&project, globals, &env, None, None)
        .expect("the project parses")
}

/// The walk's committed Compile list, or why it has none.
fn our_compile(parsed: &ParsedProject) -> Result<Vec<String>, String> {
    if parsed.items_uncertain {
        return Err(format!(
            "declines the Compile list: {:?}",
            parsed.compile_item_uncertainties
        ));
    }
    Ok(parsed
        .items
        .iter()
        .map(|item| item.include.to_str().unwrap().to_owned())
        .collect())
}

/// One way the walk falls short of MSBuild on a project MSBuild loads.
#[derive(Debug)]
struct Shortfall {
    /// What it is about: a property's name, `Compile`, or `rejection`.
    about: String,
    /// Whether the walk declines, rather than answers otherwise than MSBuild.
    declines: bool,
    text: String,
}

/// Every way the walk falls short of MSBuild on a project MSBuild loads, as
/// `theirs`: a claimed rejection, a property it declines or reads other than
/// MSBuild, a Compile list it declines or lists other than MSBuild, or a
/// `wrong.fs` in it.
fn shortfalls(parsed: &ParsedProject, theirs: &Theirs, names: &[&str]) -> Vec<Shortfall> {
    let mut wrong = Vec::new();
    let mut push = |about: &str, declines: bool, text: String| {
        wrong.push(Shortfall {
            about: about.to_owned(),
            declines,
            text,
        });
    };
    if let Some(rejection) = &parsed.rejection {
        push(
            "rejection",
            false,
            format!("claims {rejection:?}, and MSBuild loads it"),
        );
    }
    for name in names {
        let read = parsed.property(name);
        let committed = match &read {
            PropertyRead::Value(value) => Some(value.as_str()),
            PropertyRead::Unset => Some(""),
            _ => None,
        };
        match committed {
            None => push(
                name,
                true,
                format!(
                    "declines {name} ({read:?}), and MSBuild's is {:?}",
                    theirs.properties[*name]
                ),
            ),
            Some(value) if value != theirs.properties[*name] => push(
                name,
                false,
                format!(
                    "{name} reads {read:?}, and MSBuild's is {:?}",
                    theirs.properties[*name]
                ),
            ),
            Some(_) => {}
        }
    }
    match our_compile(parsed) {
        Err(decline) => push("Compile", true, decline),
        Ok(compile) if compile != theirs.compile => push(
            "Compile",
            false,
            format!(
                "Compile is {compile:?}, and MSBuild's is {:?}",
                theirs.compile
            ),
        ),
        Ok(_) => {}
    }
    if theirs.compile.iter().any(|path| path.ends_with("wrong.fs")) {
        push(
            "Compile",
            false,
            format!("MSBuild compiles wrong.fs: {:?}", theirs.compile),
        );
    }
    wrong
}

/// `body` without the construct `kind` lists: what MSBuild reads where it
/// skips it.
fn without_skipped(kind: &Kind) -> String {
    let body = kind.body;
    if kind.list == "IgnoreAttributes" {
        let start = body
            .find(&format!(" {}=\"", kind.skipped))
            .unwrap_or_else(|| panic!("{} holds no {}", kind.name, kind.skipped));
        let value = start + kind.skipped.len() + 3;
        let end = value + body[value..].find('"').expect("a quoted value") + 1;
        return format!("{}{}", &body[..start], &body[end..]);
    }
    let open = format!("<{}", kind.skipped);
    let start = body
        .find(&format!("{open} "))
        .or_else(|| body.find(&format!("{open}>")))
        .or_else(|| body.find(&format!("{open}/")))
        .unwrap_or_else(|| panic!("{} holds no {}", kind.name, kind.skipped));
    let tag_end = start + body[start..].find('>').expect("a closed tag") + 1;
    let end = if body[..tag_end].ends_with("/>") {
        tag_end
    } else {
        let close = format!("</{}>", kind.skipped);
        tag_end + body[tag_end..].find(&close).expect("an end tag") + close.len()
    };
    assert!(
        !body[end..].contains(&open),
        "{} holds {} twice",
        kind.name,
        kind.skipped
    );
    format!("{}{}", &body[..start], &body[end..])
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

/// The grid, run whole. A cell fails where MSBuild loads the project and the
/// walk does not commit MSBuild's answer, and on an MSBuild whose verdict on
/// loading the file is not the one pinned for its SDK (SDK 11 loads a file whose
/// construct a configuration names and skips; SDK 10 never reads one).
#[test]
fn a_prefixed_element_is_never_read_as_msbuilds_own() {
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
    let (failures, excused): (Vec<String>, Vec<String>) = std::thread::scope(|scope| {
        let chunks: Vec<_> = cells
            .chunks(cells.len().div_ceil(8))
            .map(|chunk| {
                scope.spawn(move || {
                    let mut failures = Vec::new();
                    let mut excused = Vec::new();
                    for &(major, root, kind, imported, placement) in chunk {
                        let world = world(kind, imported, placement);
                        let theirs = msbuild(root, &world);
                        let parsed = ours(&world.entry, &world.environment, &world.globals);
                        let cell = format!(
                            "SDK {major}, {} {}, configuration {placement:?}",
                            kind.name,
                            if imported {
                                "in an import"
                            } else {
                                "in the project"
                            },
                        );
                        if let Some(theirs) = &theirs {
                            // What the walk makes of the file MSBuild reads,
                            // the construct gone: a decline there is the
                            // walk's own, which skipping may keep, and every
                            // other shortfall fails.
                            world.hold(&without_skipped(kind));
                            let twin = ours(&world.entry, &world.environment, &world.globals);
                            let twins = shortfalls(&twin, theirs, &NAMES);
                            for wrong in &twins {
                                if !wrong.declines {
                                    failures.push(format!(
                                        "{cell}, the construct gone: {}",
                                        wrong.text
                                    ));
                                }
                            }
                            for wrong in shortfalls(&parsed, theirs, &NAMES) {
                                let the_walks_own = wrong.declines
                                    && twins
                                        .iter()
                                        .any(|twin| twin.declines && twin.about == wrong.about);
                                if the_walks_own {
                                    excused.push(kind.name.to_owned());
                                } else {
                                    failures.push(format!("{cell}: {}", wrong.text));
                                }
                            }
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
                    }
                    (failures, excused)
                })
            })
            .collect();
        chunks
            .into_iter()
            .map(|handle| handle.join().expect("a cell panicked"))
            .fold((Vec::new(), Vec::new()), |(mut f, mut e), (cf, ce)| {
                f.extend(cf);
                e.extend(ce);
                (f, e)
            })
    });
    let mut kinds: Vec<&String> = excused.iter().collect();
    kinds.sort();
    kinds.dedup();
    eprintln!(
        "parse configuration grid: {} cells; {} declines the walk makes of the file MSBuild \
         reads too, in {kinds:?}",
        cells.len(),
        excused.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {} cells:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
}

/// A project a build reaches through the `MSBuild` task, as it builds a
/// `ProjectReference`, is read under the configuration of the build, which is
/// the one above the project the build starts from: `lib/Lib.proj` holds a
/// prefixed property group and a prefixed import, which SDK 11 skips when a
/// build of `app/start/App.proj` reaches it, and refuses when a build starts
/// from `Lib.proj`, which no configuration is above.
///
/// The walk skips both, as the build that loads `Lib.proj` does, so the values
/// it holds are that build's. It still claims the loader's rejection, as it
/// looks for a configuration only above `Lib.proj` itself: that claim is wrong
/// for the build of `App.proj` (#2099), and is pinned here so that its fix
/// moves this test.
#[test]
fn a_project_a_build_reaches_reads_the_configuration_of_the_build() {
    let [(_, sdk11), (_, sdk10)] = dotnet_roots();
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let lib_dir = root.join("lib");
    write_reachable(&lib_dir);
    let lib = lib_dir.join("Lib.proj");
    write(
        &lib,
        &file_holding(
            "<ext:PropertyGroup><P>wrong</P></ext:PropertyGroup><ext:Import Project=\"b.props\" />\n  \
             <Target Name=\"GetP\" Returns=\"$(P)\" />\n  \
             <Target Name=\"GetCompile\" Returns=\"@(Compile->'%(FullPath)')\" />",
        ),
    );
    write(
        &root.join("app/Directory.Parse.config"),
        "<ParseConfig><IgnoreChildren>\
         <Ignore Element=\"Project\" Name=\"ext:PropertyGroup\" />\
         <Ignore Element=\"Project\" Name=\"ext:Import\" />\
         </IgnoreChildren></ParseConfig>\n",
    );
    let app = root.join("app/start/App.proj");
    write(
        &app,
        "<Project>\n  <ItemGroup><ProjectReference Include=\"../../lib/Lib.proj\" /></ItemGroup>\n  \
         <Target Name=\"Collect\">\n    \
         <MSBuild Projects=\"@(ProjectReference)\" Targets=\"GetP\">\
         <Output TaskParameter=\"TargetOutputs\" ItemName=\"LibP\" /></MSBuild>\n    \
         <MSBuild Projects=\"@(ProjectReference)\" Targets=\"GetCompile\">\
         <Output TaskParameter=\"TargetOutputs\" ItemName=\"LibCompile\" /></MSBuild>\n  \
         </Target>\n</Project>\n",
    );
    let reads = ["-getItem:LibP".to_owned(), "-getItem:LibCompile".to_owned()];
    let none = HashMap::new();
    let json = msbuild_json(&sdk11, &app, &[], &none, "Collect", &reads)
        .expect("SDK 11 builds App.proj, skipping what its configuration lists in Lib.proj");
    let p: Vec<&str> = json["Items"]["LibP"]
        .as_array()
        .expect("LibP")
        .iter()
        .map(|item| item["Identity"].as_str().unwrap())
        .collect();
    let theirs = Theirs {
        properties: HashMap::from([("P".to_owned(), p.concat())]),
        compile: full_paths(&json["Items"]["LibCompile"]),
    };
    assert_eq!(p, ["right"], "{json}");
    // Where the build starts from Lib.proj, no configuration is above it, and
    // neither SDK loads it: there is no other answer to match.
    for dotnet_root in [&sdk11, &sdk10] {
        assert_eq!(
            msbuild_json(dotnet_root, &lib, &[], &none, "GetP", &[]),
            None,
            "{} loads Lib.proj with no configuration above it",
            dotnet_root.display()
        );
    }
    let parsed = ours(&lib, &[], &none);
    // The claimed rejection marks every read untrusted, so the verdicts commit
    // nothing here: the walk's raw values are held to the build's instead, and
    // must be its exactly.
    assert_eq!(
        parsed.properties.get("P").map(String::as_str),
        Some(theirs.properties["P"].as_str()),
        "Lib.proj's P, as the walk holds it"
    );
    let raw: Vec<String> = parsed
        .items
        .iter()
        .map(|item| item.include.to_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        raw, theirs.compile,
        "Lib.proj's Compile list, as the walk holds it"
    );
    // #2099: the rejection the walk claims, which the build of App.proj does
    // not make. Once it is gone, hold the verdicts to the build with
    // `shortfalls` too.
    assert!(
        matches!(
            &parsed.rejection,
            Some(rejection) if format!("{rejection:?}").contains("UnrecognizedChild")
        ),
        "the walk no longer claims Lib.proj's rejection (#2099): {:?}; hold it to \
         the build of App.proj with `shortfalls`",
        parsed.rejection
    );
}
