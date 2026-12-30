//! Compares our evaluation of a project that uses Doggerel's MSBuild step with real MSBuild's.
//!
//! `crates/generator` contains the step, and a project gets it either by importing the targets
//! file or by referencing the NuGet package `WoofWare.Doggerel`. Each project here is evaluated
//! by both sides. Whatever we claim to know has to be exactly what MSBuild says. We compare:
//!
//! - every property that our evaluation says anything about, and every property that the project,
//!   the step or NuGet sets;
//! - the `Compile` items, and the project and package references with their metadata;
//! - which file defines each of the step's targets.
//!
//! We also check what the step costs us. [`the_step_hides_nothing`] evaluates each project with
//! and without the step, and fails if anything else in the result differs.
//!
//! These tests only evaluate projects. `crates/cst/tests/all/generator/step.rs` and `package.rs`
//! build them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use borzoi_msbuild::document;
use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::test_support::{ReadProbe, parse_fsproj_reads};
use borzoi_msbuild::{
    ItemMetadataValue, ParsedProject, PropertyRead, ResolvedItem, resolve_sdk, workloads,
};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::par_map::par_map;
use serde_json::Value;
use tempfile::TempDir;

use crate::common::compile_order::full_path;
use crate::common::{self, Oracle, ReferenceClaim};

/// The properties that the step sets when a project is evaluated. (Its targets set others while
/// the project is being built.)
const PROPERTIES: [&str; 2] = ["DoggerelCommand", "_DoggerelSystem"];
/// The targets that the step defines.
const TARGETS: [&str; 3] = [
    "_DoggerelBeforeCompile",
    "DoggerelGenerate",
    "DoggerelCheck",
];
/// The platforms that the package has a program for.
const PLATFORMS: [&str; 3] = ["linux-x64", "linux-arm64", "osx-arm64"];

/// The project's frameworks, and the ones that a build evaluates it for. When there are several,
/// an outer build evaluates it for no framework in particular, and starts a build for each one.
const FRAMEWORKS: [(&str, &[Option<&str>]); 2] = [
    ("<TargetFramework>net10.0</TargetFramework>", &[None]),
    (
        "<TargetFrameworks>net6.0;net10.0;netstandard2.0</TargetFrameworks>",
        &[
            None,
            Some("net6.0"),
            Some("net10.0"),
            Some("netstandard2.0"),
        ],
    ),
];

/// How a project gets the step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Absent,
    /// It imports the targets file from a directory that is laid out like this.
    Import(Programs),
    /// It references the NuGet package.
    Package,
}

/// The programs that are beside an imported targets file, where the package would have them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Programs {
    /// There is no `tools` directory, as in this repository.
    Absent,
    /// There are programs, but none for the platform that is running the tests.
    ForAnotherPlatform,
    ForEveryPlatform,
}

const STEPS: [Step; 5] = [
    Step::Absent,
    Step::Import(Programs::Absent),
    Step::Import(Programs::ForAnotherPlatform),
    Step::Import(Programs::ForEveryPlatform),
    Step::Package,
];

/// What a project sets `DoggerelCommand` to, if anything.
const COMMANDS: [Option<&str>; 2] = [None, Some("../bin/doggerel")];

fn generator() -> PathBuf {
    let generator = Path::new(env!("CARGO_MANIFEST_DIR")).join("../generator");
    host_fs::canonicalize(&generator).unwrap()
}

fn dotnet(arguments: &[&str], project: &Path) {
    let mut command = Command::new("dotnet");
    command
        .args(arguments)
        .args(["-nologo", "-v:m", "-nodeReuse:false"])
        .arg(project);
    common::scrub_oracle_env(&mut command);
    // Where the devshell keeps the packages that the tests can restore. Without this, NuGet would
    // download packages from nuget.org.
    let sources = std::env::var_os("RestoreSources").expect("run the tests under `nix develop`");
    command.env("RestoreSources", sources);
    BoundedCommand::new(command).run_ok(format!("dotnet {arguments:?}"));
}

/// The packed package, and a NuGet packages folder to restore it into.
///
/// The folder starts with links to all of the packages in the devshell's folder, as the tests
/// can't download any others. We don't restore into the devshell's folder itself, because our
/// package would still be there on the next run, and NuGet would use that old copy.
struct Packed {
    root: PathBuf,
    _directory: TempDir,
}

/// Packs the package, or shares the existing copy if another project is still using it. The copy
/// is deleted when the last project using it is.
fn packed() -> Arc<Packed> {
    static PACKED: Mutex<Weak<Packed>> = Mutex::new(Weak::new());
    let mut packed = PACKED.lock().unwrap_or_else(PoisonError::into_inner);
    packed.upgrade().unwrap_or_else(|| {
        let new = Arc::new(pack());
        *packed = Arc::downgrade(&new);
        new
    })
}

fn pack() -> Packed {
    const VERSION: &str = "0.0.1-test";
    let directory = tempfile::tempdir().unwrap();
    let root = host_fs::canonicalize(directory.path()).unwrap();
    write_programs(&root.join("programs"), &PLATFORMS);
    let set = |name: &str, path: &str| format!("-p:{name}={}", root.join(path).display());
    dotnet(
        &[
            "pack",
            &set("DoggerelPrograms", "programs"),
            &set("PackageOutputPath", "packages"),
            &set("BaseIntermediateOutputPath", "obj/"),
            &set("BaseOutputPath", "bin/"),
            &format!("-p:Version={VERSION}"),
        ],
        &generator().join("package/WoofWare.Doggerel.csproj"),
    );
    let devshell = std::env::var_os("NUGET_PACKAGES").expect("run the tests under `nix develop`");
    for package in host_fs::read_dir(devshell).unwrap() {
        let package = package.unwrap();
        if package.file_name() == "woofware.doggerel" {
            continue;
        }
        let restored = root.join("restored").join(package.file_name());
        std::fs::create_dir_all(restored.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(package.path(), restored).unwrap();
    }
    Packed {
        root,
        _directory: directory,
    }
}

/// Evaluating a project never runs a program, so these are only placeholders.
fn write_programs(directory: &Path, platforms: &[&str]) {
    for platform in platforms {
        let programs = directory.join(platform);
        std::fs::create_dir_all(&programs).unwrap();
        std::fs::write(programs.join("doggerel"), "a placeholder").unwrap();
    }
}

fn current_platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "aarch64") => "osx-arm64",
        other => panic!("the package does not support {other:?}"),
    }
}

/// A project on disk, with a project that it refers to.
struct Project {
    root: PathBuf,
    /// The file that defines the step's targets, if the project uses the step.
    step: Option<PathBuf>,
    _packed: Arc<Packed>,
    _directory: TempDir,
}

impl Project {
    fn new(choice: Choice) -> Project {
        let Choice {
            step,
            command,
            frameworks,
            ..
        } = choice;
        let directory = tempfile::tempdir().unwrap();
        let root = host_fs::canonicalize(directory.path()).unwrap();
        let shared = packed();
        let packed = &shared.root;
        let mut import = String::new();
        let mut reference = "";
        let mut defined_in = None;
        match step {
            Step::Absent => {}
            Step::Import(programs) => {
                let build = root.join("step/build");
                std::fs::create_dir_all(&build).unwrap();
                let file = build.join("WoofWare.Doggerel.targets");
                let source = generator().join("command/msbuild/WoofWare.Doggerel.targets");
                std::fs::write(&file, host_fs::read(source).unwrap()).unwrap();
                let others = PLATFORMS.map(|platform| {
                    if platform == current_platform() {
                        "plan9-mips"
                    } else {
                        platform
                    }
                });
                match programs {
                    Programs::Absent => {}
                    Programs::ForAnotherPlatform => {
                        write_programs(&root.join("step/tools"), &others);
                    }
                    Programs::ForEveryPlatform => {
                        write_programs(&root.join("step/tools"), &PLATFORMS);
                    }
                }
                import = format!("<Import Project=\"{}\" />\n", file.display());
                defined_in = Some(file);
            }
            Step::Package => {
                reference = "<PackageReference Include=\"WoofWare.Doggerel\" \
                             Version=\"0.0.1-test\" PrivateAssets=\"all\" />";
                defined_in =
                    Some(packed.join(
                        "restored/woofware.doggerel/0.0.1-test/build/WoofWare.Doggerel.targets",
                    ));
            }
        }
        let command = command.map_or_else(String::new, |command| {
            format!("<DoggerelCommand>{command}</DoggerelCommand>")
        });
        // Every project has these two, so that only the step differs between them.
        let restore = format!(
            "<RestoreAdditionalProjectSources>{}</RestoreAdditionalProjectSources>\
             <RestorePackagesPath>{}</RestorePackagesPath>",
            packed.join("packages").display(),
            packed.join("restored").display(),
        );
        std::fs::create_dir_all(root.join("P/Generated")).unwrap();
        std::fs::create_dir(root.join("Q")).unwrap();
        std::fs::write(
            root.join("Q/Q.fsproj"),
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>\
                 <TargetFramework>netstandard2.0</TargetFramework>{restore}</PropertyGroup>\n\
                 </Project>\n"
            ),
        )
        .unwrap();
        let project = root.join("P/P.fsproj");
        std::fs::write(
            &project,
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>{frameworks}{command}\
                 {restore}</PropertyGroup>\n<ItemGroup>\
                 <ProjectReference Include=\"../Q/Q.fsproj\" PrivateAssets=\"all\" />\
                 <Compile Include=\"R.fs\" /><Compile Include=\"Generated/Record.fs\" />\
                 <Compile Include=\"Use.fs\" />{reference}</ItemGroup>\n{import}</Project>\n"
            ),
        )
        .unwrap();
        // The generated file isn't there, as in a clean checkout.
        for file in ["R.fs", "Use.fs"] {
            std::fs::write(root.join("P").join(file), "").unwrap();
        }
        dotnet(&["restore"], &project);
        Project {
            root,
            step: defined_in,
            _packed: shared,
            _directory: directory,
        }
    }

    fn path(&self) -> PathBuf {
        self.root.join("P/P.fsproj")
    }

    /// The name of every property that is set by a file outside the SDK: the project, the step, and
    /// the files that NuGet writes. We read these from the files themselves, so that a property is
    /// still compared if our evaluation misses the place that sets it.
    fn properties(&self) -> BTreeSet<String> {
        let written = |name: &str| self.root.join("P/obj").join(name);
        let mut files = vec![
            self.path(),
            written("P.fsproj.nuget.g.props"),
            written("P.fsproj.nuget.g.targets"),
        ];
        files.extend(self.step.clone());
        let mut names = BTreeSet::new();
        for file in files {
            let text = host_fs::read_to_string(&file).unwrap();
            let parsed = document::parse(&text).unwrap();
            let groups = parsed.descendants().filter(|&node| {
                node.is_element() && document::element_name(node) == "PropertyGroup"
            });
            let set = groups.flat_map(document::msbuild_children);
            names.extend(set.map(|node| document::element_name(node).to_string()));
        }
        names
    }

    fn evaluate(&self, framework: Option<&str>) -> Ours {
        let globals: HashMap<String, String> = globals(framework)
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.into_string().unwrap()))
            .collect();
        let environment = common::oracle_environment();
        let dotnet_root = common::dotnet_root_from_env();
        let (user_dotnet_root, overrides_present) = common::workload_env_from(&environment);
        let resolver = |name: &str, observer: &borzoi_msbuild::observed::Observer| {
            resolve_sdk(
                &dotnet_root,
                None,
                name,
                None,
                None,
                &workloads::WorkloadEnvironment {
                    user_dotnet_root: user_dotnet_root.as_deref(),
                    overrides_present,
                    global_json: Default::default(),
                    process_architecture: None,
                },
                observer,
            )
        };
        let text = host_fs::read_to_string(self.path()).unwrap();
        let file = borzoi_msbuild::ProjectFile::buffer(&self.path(), &text).unwrap();
        let (project, reads) = parse_fsproj_reads(
            &file,
            &globals,
            &environment,
            Some(&resolver as &borzoi_msbuild::SdkResolver<'_>),
            None,
            None,
            &ReadProbe {
                targets: TARGETS.map(str::to_owned).to_vec(),
                ..ReadProbe::default()
            },
        )
        .unwrap();
        // The language server reuses the files that it parsed for earlier evaluations. This
        // evaluates the project again in that way, which has to give the same result.
        let reusing = common::parse_fsproj_with_imports(
            &file,
            &globals,
            &environment,
            Some(&resolver as &borzoi_msbuild::SdkResolver<'_>),
            None,
        );
        assert!(reusing.unwrap() == project, "{framework:?}");
        Ours { project, reads }
    }
}

/// The global properties of a build for `framework`. The language server sets the first two.
fn globals(framework: Option<&str>) -> Vec<(&'static str, OsString)> {
    let mut globals = vec![
        ("Configuration", OsString::from("Debug")),
        ("Platform", OsString::from("AnyCPU")),
    ];
    globals.extend(framework.map(|framework| ("TargetFramework", OsString::from(framework))));
    globals
}

struct Ours {
    project: ParsedProject,
    reads: borzoi_msbuild::test_support::EvaluationReads,
}

/// Every project that uses one of `steps`, with the frameworks that it is evaluated for.
fn projects(steps: &[Step]) -> Vec<Choice> {
    let mut projects = Vec::new();
    for &step in steps {
        for command in COMMANDS {
            for (frameworks, evaluated) in FRAMEWORKS {
                projects.push(Choice {
                    step,
                    command,
                    frameworks,
                    evaluated,
                });
            }
        }
    }
    projects
}

#[derive(Clone, Copy, Debug)]
struct Choice {
    step: Step,
    command: Option<&'static str>,
    frameworks: &'static str,
    evaluated: &'static [Option<&'static str>],
}

/// Everything that we claim to know about these projects is what MSBuild says, and we do know what
/// matters most: what is compiled, what it refers to, and where the step's targets are.
#[test]
fn we_evaluate_the_step_as_msbuild_does() {
    let oracle = Mutex::new(Oracle::spawn());
    let projects = projects(&STEPS);
    par_map(projects.len(), |i| {
        let choice = projects[i];
        let project = Project::new(choice);
        for &framework in choice.evaluated {
            let ours = project.evaluate(framework);
            let what = format!("{choice:?} for {framework:?}");
            let mut names = project.properties();
            assert!(
                PROPERTIES
                    .iter()
                    .all(|&name| names.contains(name) || choice.step == Step::Absent)
            );
            names.extend(PROPERTIES.map(str::to_owned));
            names.extend(ours.project.property_reads.named.keys().cloned());
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let theirs = oracle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .evaluated(
                    &project.path(),
                    &globals(framework),
                    &names,
                    &["Compile", "ProjectReference", "PackageReference"],
                    &TARGETS,
                );
            agrees(&project, &ours, &names, &theirs, &what);
            // NuGet doesn't set this in the outer build.
            let is_outer = framework.is_none() && choice.evaluated.len() > 1;
            if choice.step == Step::Package && !is_outer {
                let read = known(&ours.project.property("PkgWoofWare_Doggerel"));
                assert_eq!(read, Known::Value, "{what}");
            }
            // If the project doesn't choose a program, the step chooses one from the package by the
            // processor's name. We don't evaluate that, so we don't know which one it chooses.
            let read = known(&ours.project.property("DoggerelCommand"));
            let expected = match (choice.command, choice.step) {
                (Some(_), _) => Known::Value,
                (None, Step::Absent | Step::Import(Programs::Absent)) => Known::Unset,
                (None, _) => Known::No,
            };
            assert_eq!(read, expected, "{what}");
        }
    });
}

fn agrees(project: &Project, ours: &Ours, names: &[&str], all: &Value, what: &str) {
    let theirs = all;
    let mut count = 0;
    for &name in names {
        let mut theirs = theirs["properties"][name].as_str().map(str::to_owned);
        if name.eq_ignore_ascii_case("MSBuildExtensionsPath") {
            // The oracle runs MSBuild in its own process, where this lacks the final slash that it
            // has in a real build (`dotnet msbuild -getProperty:MSBuildExtensionsPath`).
            theirs = theirs.map(|path| path.trim_end_matches('/').to_owned() + "/");
        }
        match ours.project.property(name) {
            PropertyRead::Value(ours) => {
                assert_eq!(Some(ours), theirs, "{what}: {name}");
                count += 1;
            }
            PropertyRead::Unset => assert_eq!(None, theirs, "{what}: {name}"),
            PropertyRead::Untrusted(_) | PropertyRead::UnsetInexact(_) => {}
        }
    }
    assert!(count > 100, "{what}: we only know {count} properties");
    for target in TARGETS {
        let theirs = &theirs["targets"][target];
        let is_exact = common::check_target(&ours.reads.targets[target], theirs);
        assert_eq!(is_exact, Ok(true), "{what}: {target}");
        let file = theirs["file"].as_str().map(Path::new);
        assert_eq!(file, project.step.as_deref(), "{what}: {target}");
    }
    let directory = project.root.join("P");
    let theirs = |item: &str| -> Vec<String> {
        let items = theirs["items"][item].as_array().unwrap().iter();
        items
            .map(|item| full_path(&directory.join(item["identity"].as_str().unwrap())))
            .collect()
    };
    let paths = |items: &[ResolvedItem]| -> Vec<String> {
        items.iter().map(|item| full_path(&item.include)).collect()
    };
    assert!(!ours.project.items_uncertain, "{what}");
    assert_eq!(paths(&ours.project.items), theirs("Compile"), "{what}");
    assert_eq!(ours.project.items.len(), 3, "{what}");
    let (claim, references) = common::reference_claim(&ours.project);
    assert_eq!(claim, ReferenceClaim::Exact, "{what}");
    assert_eq!(paths(references), theirs("ProjectReference"), "{what}");
    let [reference] = references else {
        panic!("{what}: {references:?}")
    };
    let metadata = |item: &Value, name: &str| -> Option<String> {
        let value = item["metadata"][name].as_str().map(str::to_owned);
        value.filter(|value| !value.is_empty())
    };
    for (name, ours) in reference.published_metadata() {
        let theirs = metadata(&all["items"]["ProjectReference"][0], name);
        assert_eq!(ours, &ItemMetadataValue::Known(theirs), "{what}: {name}");
    }
    assert!(!ours.project.package_references_uncertain, "{what}");
    let packages = ours.project.package_references.iter().map(|package| {
        let set = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
        [
            Some(package.id.clone()),
            set(&package.version),
            set(&package.version_override),
            set(&package.include_assets),
            set(&package.exclude_assets),
            set(&package.private_assets),
        ]
    });
    let theirs = all["items"]["PackageReference"].as_array().unwrap().iter();
    let theirs = theirs.map(|package| {
        [
            package["identity"].as_str().map(str::to_owned),
            metadata(package, "Version"),
            metadata(package, "VersionOverride"),
            metadata(package, "IncludeAssets"),
            metadata(package, "ExcludeAssets"),
            metadata(package, "PrivateAssets"),
        ]
    });
    assert_eq!(
        packages.collect::<Vec<_>>(),
        theirs.collect::<Vec<_>>(),
        "{what}"
    );
}

/// How much we know about a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    Value,
    Unset,
    No,
}

fn known(read: &PropertyRead) -> Known {
    match read {
        PropertyRead::Value(_) => Known::Value,
        PropertyRead::Unset => Known::Unset,
        PropertyRead::Untrusted(_) | PropertyRead::UnsetInexact(_) => Known::No,
    }
}

/// Adding the step changes nothing in our evaluation that isn't part of the step. This compares
/// everything in the result, including what we aren't sure of and why, after taking out what is
/// expected to differ (see [`without_the_step`]).
#[test]
fn the_step_hides_nothing() {
    // Some properties contain the package's path, so every project has to use the same copy.
    let _packed = packed();
    let without = projects(&[Step::Absent]);
    par_map(without.len(), |i| {
        let expected = Project::new(without[i]);
        for step in STEPS.into_iter().filter(|&step| step != Step::Absent) {
            let choice = Choice { step, ..without[i] };
            let project = Project::new(choice);
            for &framework in choice.evaluated {
                same(
                    &without_the_step(&project, framework),
                    &without_the_step(&expected, framework),
                    &format!("{choice:?} for {framework:?}"),
                );
            }
        }
    });
}

/// Our evaluation of the project, as text, without these:
///
/// - the package itself, and the properties of the step and of NuGet's that name its files;
/// - the record of which files define what, and which files were read. The step's file is in both;
/// - where each diagnostic is, and how many there are of each. We report each target and each
///   expression that we don't evaluate, and the step has some of its own.
fn without_the_step(project: &Project, framework: Option<&str>) -> String {
    let mut ours = project.evaluate(framework).project;
    // `PkgWoofWare_Doggerel` is the package's directory. NuGet sets it for any package that is
    // only used during development.
    let of_the_step = |name: &str| {
        let mut names = PROPERTIES.into_iter().chain(["PkgWoofWare_Doggerel"]);
        names.any(|own| own.eq_ignore_ascii_case(name))
    };
    ours.package_references
        .retain(|package| package.id != "WoofWare.Doggerel");
    ours.foreign_definitions = Default::default();
    ours.read_set = Default::default();
    ours.read_counts = Default::default();
    // These two have no order, so they are described in order here.
    let properties: BTreeMap<_, _> = std::mem::take(&mut ours.properties).into_iter().collect();
    let reads: BTreeMap<_, _> = std::mem::take(&mut ours.property_reads.named)
        .into_iter()
        .collect();
    let diagnostics = std::mem::take(&mut ours.diagnostics).into_iter();
    let diagnostics: BTreeSet<String> = diagnostics.map(|it| format!("{:?}", it.kind)).collect();
    let mut text = String::new();
    // The step sets `_DoggerelSystem` from the name of the processor, which we don't evaluate.
    let of_the_processor = ["OSArchitecture", "_DoggerelSystem"];
    for kind in &diagnostics {
        if !of_the_processor.iter().any(|name| kind.contains(name)) {
            writeln!(text, "{kind}").unwrap();
        }
    }
    for (name, value) in properties.iter().filter(|(name, _)| !of_the_step(name)) {
        writeln!(text, "{name} = {value}").unwrap();
    }
    for (name, read) in reads.iter().filter(|(name, _)| !of_the_step(name)) {
        writeln!(text, "{name}: {read:?}").unwrap();
    }
    writeln!(text, "{ours:#?}").unwrap();
    // One property contains the project's directory without the first slash.
    let root = project.root.to_str().unwrap().trim_start_matches('/');
    // Some positions are of the whole `Project` element, whose length depends on the step.
    let whole = host_fs::read_to_string(project.path())
        .unwrap()
        .trim_end()
        .len();
    text.replace(root, "(root)")
        .replace(&format!("span: 0..{whole},"), "span: (the project),")
}

/// Fails with the lines that differ, as the whole text is long.
fn same(with: &str, without: &str, what: &str) {
    let lines = |text: &str| -> BTreeSet<String> { text.lines().map(str::to_owned).collect() };
    let (with_lines, without_lines) = (lines(with), lines(without));
    assert!(
        with == without,
        "{what}\nonly with the step: {:#?}\nonly without it: {:#?}",
        with_lines.difference(&without_lines).collect::<Vec<_>>(),
        without_lines.difference(&with_lines).collect::<Vec<_>>(),
    );
}
