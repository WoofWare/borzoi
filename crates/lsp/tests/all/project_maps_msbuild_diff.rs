//! Hold [`ProjectMaps`] to what MSBuild says of every project and framework.
//!
//! Each case is a folder of small projects that compile some shared files and
//! reference each other, each time in one of a table of ways ([`FILES`],
//! [`REFERENCES`]). One run of MSBuild evaluates each project for each
//! framework that it targets, and writes down what it compiles and references.
//! From those the test works out who compiles each file and who reaches each
//! project, and asks the maps the same.
//!
//! The claim is that a project in [`Related::certain`] does, and one in neither
//! list doesn't. [`Related::unsure`] claims nothing, so the test pins how many
//! answers are of each sort.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::inbox::Watch;
use borzoi::project_maps::{ProjectMaps, Related};
use borzoi_spawn::BoundedCommand;

use crate::common::host_fs;
use crate::reference_set_msbuild_diff::{
    MSBUILD_TIMEOUT, dotnet_command, fixture_root, server_workspace,
};

const PROJECTS: usize = 6;
/// Three that any project may compile, and one for the first project of a folder.
const SHARED: usize = 4;

/// How a project states its frameworks.
const FRAMEWORKS: [&str; 5] = [
    "<TargetFramework>net10.0</TargetFramework>",
    "<TargetFrameworks>net10.0</TargetFrameworks>",
    "<TargetFrameworks>net10.0;netstandard2.0</TargetFrameworks>",
    "<TargetFrameworks Condition=\"'$(TargetFramework)' == ''\">netstandard2.0;net10.0</TargetFrameworks>",
    "<TargetFramework>netstandard2.0</TargetFramework>",
];

/// Ways that leave us unsure which frameworks a project targets, or unable to
/// evaluate its build for one of them.
const ODD_FRAMEWORKS: [&str; 3] = [
    "<TargetFramework>netstandard2.0</TargetFramework>\
     <TargetFramework Condition=\"$([System.Guid]::NewGuid().ToString().Contains('a'))\">net10.0</TargetFramework>",
    LOCAL,
    // `LATE` may add a framework to this one's list.
    "<TargetFrameworks>net10.0</TargetFrameworks><MayGrow>true</MayGrow>",
];

/// A `Directory.Build.targets`, which the SDK reads once it has decided which
/// builds to run. In half of the folders it gives every project a framework
/// that comes too late to count, and it adds one to a list in a way that we
/// can't decide, so that MSBuild builds for a framework that we don't know of.
const LATE: &str = "<Project>
  <PropertyGroup Condition=\"'$(Late)' == 'true' And '$(TargetFramework)' == ''\">
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
  <PropertyGroup Condition=\"'$(MayGrow)' == 'true' And $([System.Guid]::NewGuid().ToString().Contains('-'))\">
    <TargetFrameworks>$(TargetFrameworks);netstandard2.0</TargetFrameworks>
  </PropertyGroup>
</Project>
";

/// One of [`ODD_FRAMEWORKS`], for a project that may overwrite the framework that
/// it's built for, and does.
const LOCAL: &str = "<TargetFrameworks>net10.0;netstandard2.0</TargetFrameworks>\
     <TargetFramework Condition=\"'$(TargetFramework)' == 'netstandard2.0'\">net10.0</TargetFramework>";

/// Conditions for a group of items: one that holds, one that doesn't, two that
/// each hold for one framework, two that depend on another property, one that
/// we can't decide, and one that we can't decide for one framework.
const CONDITIONS: [&str; 8] = [
    "'$(Configuration)' == 'Debug'",
    "'$(Configuration)' == 'Release'",
    "'$(TargetFramework)' == 'netstandard2.0'",
    "'$(TargetFramework)' == 'net10.0'",
    "'$(FromProps)' == 'yes'",
    "'$(IsTen)' == 'yes'",
    "$([System.Guid]::NewGuid().ToString().Contains('a'))",
    "'$(TargetFramework)' == 'netstandard2.0' And $([System.Guid]::NewGuid().ToString().Contains('a'))",
];

/// Ways to compile a shared file `@`, or not to.
const FILES: [&str; 9] = [
    "<Compile Include=\"../Shared/@\" />",
    "<Compile Include=\"..\\Shared\\@\" Link=\"@\" />",
    "<Compile Include=\"../P0/../Shared/./@\" />",
    "<Compile Include=\"../Linked/@\" />",
    "<Compile Include=\"../Alias-@\" />",
    "<Compile Include=\"../Shared/*.fs\" Exclude=\"../Shared/@\" />",
    "<Compile Include=\"../Shared/@\" /><Compile Remove=\"../Shared/@\" />",
    "<CompileBefore Include=\"../Shared/@\" />",
    "<None Include=\"../Shared/@\" />",
];

/// Ways to reference the project `@`, or not to.
const REFERENCES: [&str; 10] = [
    "<ProjectReference Include=\"../@/@.fsproj\" />",
    "<ProjectReference Include=\"..\\@\\@.fsproj\" ReferenceOutputAssembly=\"false\" />",
    "<ProjectReference Include=\"../Shared/../@/./@.fsproj\" />",
    "<ProjectReference Include=\"../Links/@/@.fsproj\" />",
    "<ProjectReference Include=\"../@/@.fsproj\" /><ProjectReference Remove=\"../@/@.fsproj\" />",
    "<ProjectReference Include=\"$(Folder)/@/@.fsproj\" />",
    "<None Include=\"../@/@.fsproj\" />",
    "<ProjectReference Include=\"../Sharp/Sharp.csproj\" />",
    "<ProjectReference Include=\"$(Folder)/../out/$(Case)/Out.fsproj\" />",
    "<ProjectReference Include=\"../Missing/Missing.fsproj\" />",
];

/// A small deterministic generator (SplitMix64).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) % n as u64).unwrap()
    }

    fn pick<'a>(&mut self, table: &[&'a str]) -> &'a str {
        table[self.below(table.len())]
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).expect("make a fixture's folder");
    std::fs::write(path, text).expect("write a fixture");
}

/// Write one folder of projects, and give every path of a project file that one
/// of them can name.
fn write_case(folder: &Path, rng: &mut Rng) -> Vec<PathBuf> {
    for file in 0..SHARED {
        write(&folder.join(format!("Shared/S{file}.fs")), "module S\n");
    }
    let case = folder.file_name().unwrap().display();
    let link = |to: &str, at: &str| {
        std::os::unix::fs::symlink(folder.join(to), folder.join(at)).expect("make a link");
    };
    link("Shared", "Linked");
    std::fs::create_dir(folder.join("Links")).expect("make a folder for links");
    for file in 0..SHARED {
        link(&format!("Shared/S{file}.fs"), &format!("Alias-S{file}.fs"));
    }
    write(
        &folder.join("Directory.Build.props"),
        &format!(
            "<Project><PropertyGroup><FromProps>yes</FromProps><Case>{case}</Case><Late>{}</Late>\
             <Folder>$(MSBuildThisFileDirectory)</Folder></PropertyGroup></Project>\n",
            rng.below(2) == 0
        ),
    );
    write(&folder.join("Directory.Build.targets"), LATE);
    // One outside the folder that the client opens, which leads back into it.
    let out = folder
        .with_file_name("out")
        .join(folder.file_name().unwrap());
    write(
        &out.join("Out.fsproj"),
        &format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\
             <ItemGroup><ProjectReference Include=\"../../{case}/P2/P2.fsproj\" /></ItemGroup></Project>\n"
        ),
    );
    // A C# project that references one of the others.
    write(
        &folder.join("Sharp/Sharp.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\
         <ItemGroup><ProjectReference Include=\"../P1/P1.fsproj\" /></ItemGroup></Project>\n",
    );
    let mut projects = vec![folder.join("Sharp/Sharp.csproj"), out.join("Out.fsproj")];
    for project in 0..PROJECTS {
        let frameworks = match rng.below(8) {
            // One in every folder that has several.
            _ if project == 0 => FRAMEWORKS[2],
            0 => rng.pick(&ODD_FRAMEWORKS),
            _ => rng.pick(&FRAMEWORKS),
        };
        let local = match frameworks {
            LOCAL => " TreatAsLocalProperty=\"TargetFramework\"",
            _ => "",
        };
        let mut text = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"{local}>\n  <PropertyGroup>{frameworks}\
             <IsTen Condition=\"'$(TargetFramework)' == 'net10.0'\">yes</IsTen></PropertyGroup>\n",
        );
        if project == 0 {
            // A late framework is there for the items, but not for the property.
            text.push_str(
                "  <ItemGroup Condition=\"'$(IsTen)' == 'yes'\"><Compile Include=\"../Shared/S3.fs\" /></ItemGroup>\n",
            );
        }
        for _ in 0..4 {
            let item = if rng.below(2) == 0 {
                rng.pick(&FILES)
                    .replace('@', &format!("S{}.fs", rng.below(SHARED - 1)))
            } else {
                rng.pick(&REFERENCES)
                    .replace('@', &format!("P{}", rng.below(PROJECTS)))
            };
            // Two groups in three have no condition, so that most projects say
            // something for certain.
            let condition = match rng.below(3) {
                0 => format!(" Condition=\"{}\"", rng.pick(&CONDITIONS)),
                _ => String::new(),
            };
            writeln!(text, "  <ItemGroup{condition}>{item}</ItemGroup>").unwrap();
        }
        text.push_str("</Project>\n");
        let path = format!("P{project}/P{project}.fsproj");
        write(&folder.join(&path), &text);
        projects.push(folder.join(&path));
        // What the project names is looked for beside the link, where only half
        // of the projects are.
        if project % 2 == 0 {
            link(&format!("P{project}"), &format!("Links/P{project}"));
            projects.push(folder.join("Links").join(&path));
        }
    }
    projects
}

/// What MSBuild says a project compiles, by where the files really are, and what
/// it references, by the paths that MSBuild has for those.
#[derive(Default)]
struct Items {
    files: BTreeSet<PathBuf>,
    references: BTreeSet<PathBuf>,
}

/// The file in which the build of a project for one framework writes down its
/// items, without the framework: the project's path with other separators.
fn items_file(project: &Path) -> String {
    project.display().to_string().replace('/', "!")
}

/// Ask MSBuild for the items of each of `projects`, over its frameworks.
fn msbuild_items(root: &Path, projects: &[PathBuf]) -> BTreeMap<PathBuf, Items> {
    let written = root.join("items");
    let inner = root.join("inner.targets");
    let mut writes = String::new();
    for (tag, item) in [
        ("F", "Compile"),
        ("F", "CompileBefore"),
        ("F", "CompileAfter"),
        ("R", "ProjectReference"),
    ] {
        write!(
            writes,
            "<_Line Include=\"@({item}->'{tag}|%(FullPath)')\" />"
        )
        .unwrap();
    }
    write(
        &inner,
        &format!(
            "<Project>\n  <Target Name=\"WriteItems\">\n    <ItemGroup>{writes}</ItemGroup>\n    \
             <WriteLinesToFile File=\"{}/$(MSBuildProjectFullPath.Replace('/', '!')).$(TargetFramework)\" \
             Lines=\"@(_Line)\" Overwrite=\"true\" />\n  </Target>\n</Project>\n",
            written.display()
        ),
    );
    let outer = root.join("outer.targets");
    write(
        &outer,
        "<Project>\n  <Target Name=\"WriteItems\">\n    \
         <ItemGroup><_Framework Include=\"$(TargetFrameworks)\" /></ItemGroup>\n    \
         <MSBuild Projects=\"$(MSBuildProjectFullPath)\" Targets=\"WriteItems\" \
         Properties=\"TargetFramework=%(_Framework.Identity)\" />\n  </Target>\n</Project>\n",
    );
    let driver = root.join("driver.proj");
    let mut text = String::from("<Project>\n  <ItemGroup>\n");
    for project in projects {
        writeln!(text, "    <Case Include=\"{}\" />", project.display()).unwrap();
    }
    write!(
        text,
        "  </ItemGroup>\n  <Target Name=\"All\">\n    <MSBuild Projects=\"@(Case)\" \
         Targets=\"WriteItems\" BuildInParallel=\"true\" \
         Properties=\"CustomAfterMicrosoftCommonTargets={};\
         CustomAfterMicrosoftCommonCrossTargetingTargets={}\" />\n  </Target>\n</Project>\n",
        inner.display(),
        outer.display()
    )
    .unwrap();
    write(&driver, &text);
    let mut command = dotnet_command(root);
    command
        .args(["msbuild", "-nologo", "-v:q", "-m:4", "-t:All"])
        .arg(&driver);
    BoundedCommand::new(command)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok("`dotnet msbuild` of the cases (run under `nix develop`)");
    let mut all = BTreeMap::new();
    for entry in host_fs::read_dir(&written).unwrap() {
        let path = entry.unwrap().path();
        // The framework may hold a full stop itself.
        let name = path.file_name().unwrap().to_str().unwrap();
        let end = name.find("proj.").expect("a project's name") + "proj".len();
        let items: &mut Items = all.entry(name[..end].to_owned()).or_default();
        for line in host_fs::read_to_string(&path).unwrap().lines() {
            let (tag, file) = line.split_once('|').expect("a tagged line");
            match tag {
                "F" => items.files.insert(real(Path::new(file))),
                _ => items.references.insert(PathBuf::from(file)),
            };
        }
    }
    projects
        .iter()
        .map(|project| {
            let items = all.remove(&items_file(project));
            let items = items.unwrap_or_else(|| panic!("nothing of {}", project.display()));
            (project.clone(), items)
        })
        .collect()
}

/// Where the file at `path` really is. A missing project has only the one path.
fn real(path: &Path) -> PathBuf {
    host_fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// Every project that `from`'s references lead to, by where it really is.
fn reached(items: &BTreeMap<PathBuf, Items>, from: &Path) -> BTreeSet<PathBuf> {
    let mut reached = BTreeSet::new();
    let mut pending: Vec<&PathBuf> = items[from].references.iter().collect();
    while let Some(project) = pending.pop() {
        if reached.insert(project.clone()) {
            pending.extend(items.get(project).iter().flat_map(|i| &i.references));
        }
    }
    reached.iter().map(|project| real(project)).collect()
}

/// How many answers were of each sort.
#[derive(Debug, Default, PartialEq, Eq)]
struct Tally {
    yes: usize,
    no: usize,
    unsure: usize,
}

/// Hold `related` to `truth`, what MSBuild says of each project.
fn grade(
    tally: &mut Tally,
    related: &Related<'_>,
    truth: &BTreeMap<&PathBuf, bool>,
    question: &str,
) {
    let certain: BTreeSet<PathBuf> = related.certain.iter().map(|p| real(p)).collect();
    let unsure: BTreeSet<PathBuf> = related.unsure.iter().map(|(p, _)| real(p)).collect();
    assert!(certain.is_disjoint(&unsure), "{question}: {related:?}");
    assert!(
        certain.iter().chain(&unsure).all(|p| truth.contains_key(p)),
        "{question}: a project outside the folder is in {related:?}"
    );
    assert_eq!(
        certain.len() + unsure.len(),
        related.certain.len() + related.unsure.len(),
        "{question}: a project is listed twice in {related:?}"
    );
    for (&project, &truth) in truth {
        let ours = certain.contains(project);
        if unsure.contains(project) {
            tally.unsure += 1;
            continue;
        }
        assert_eq!(ours, truth, "{question}: {}", project.display());
        if truth {
            tally.yes += 1;
        } else {
            tally.no += 1;
        }
    }
}

fn run(label: &str, cases: usize) -> (Tally, Tally) {
    let root = fixture_root(label);
    let mut rng = Rng(0x175);
    let mut folders = Vec::new();
    let mut projects = Vec::new();
    for case in 0..cases {
        let folder = root.join(format!("case{case}"));
        projects.extend(write_case(&folder, &mut rng));
        folders.push(folder);
    }
    let items = msbuild_items(&root, &projects);
    let (mut compile, mut reach) = (Tally::default(), Tally::default());
    for folder in folders {
        let maps = ProjectMaps::build(
            &mut server_workspace(),
            std::slice::from_ref(&folder),
            &Watch::unwatched(),
        )
        .expect("nothing stops it");
        assert_eq!(maps.found().fsharp.len(), PROJECTS);
        assert_eq!(maps.found().unread, [] as [PathBuf; 0]);
        let ours: BTreeMap<&PathBuf, &Items> = items
            .iter()
            .filter(|(p, _)| {
                p.extension().unwrap() == "fsproj"
                    && p.starts_with(&folder)
                    && !p.starts_with(folder.join("Links"))
            })
            .collect();
        for file in 0..SHARED {
            for spelling in ["Shared/", "Linked/", "Alias-"] {
                let file = folder.join(format!("{spelling}S{file}.fs"));
                let truth = ours
                    .iter()
                    .map(|(&p, items)| (p, items.files.contains(&real(&file))))
                    .collect();
                let question = format!("who compiles {}", file.display());
                grade(&mut compile, &maps.compile(&file), &truth, &question);
            }
        }
        for &target in ours.keys() {
            let truth = ours
                .keys()
                .filter(|&&p| p != target)
                .map(|&p| (p, reached(&items, p).contains(target)))
                .collect();
            let question = format!("who reaches {}", target.display());
            grade(&mut reach, &maps.reach(target), &truth, &question);
        }
    }
    (compile, reach)
}

#[test]
fn the_maps_agree_with_msbuild() {
    let compile = Tally {
        yes: 210,
        no: 342,
        unsure: 312,
    };
    let reach = Tally {
        yes: 60,
        no: 73,
        unsure: 227,
    };
    let pinned = (compile, reach);
    assert_eq!(
        run("project-maps", 12),
        pinned,
        "who compiles, and who reaches"
    );
}

/// More of the same. Takes some minutes.
#[test]
#[ignore = "a wider run of `the_maps_agree_with_msbuild`: by hand, with --ignored"]
fn deep_the_maps_agree_with_msbuild() {
    run("project-maps-deep", 120);
}
