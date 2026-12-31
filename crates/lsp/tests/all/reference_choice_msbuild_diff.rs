//! Two references with one name, in a real build: which DLL `dotnet build`'s F#
//! compiler reads, and which one our env holds.
//!
//! `borzoi::reference_choice` predicts both how MSBuild turns a project's
//! references into the compiler's list, and which DLL of that list the compiler
//! reads. This file holds the whole prediction to real builds. (The compiler's
//! half has its own test, `same_name_unification_diff`, which reaches lists no
//! build writes.)
//!
//! Every DLL here declares a type that no other DLL declares. An entry project
//! references some packages and projects, and its one source file names the type
//! of each, a line at a time. The compiler reads a DLL exactly if it accepts that
//! DLL's line, so the build log says what was read.
//!
//! There are two kinds of entry: the named ones ([`named_entries`]), each there
//! for a rule, and random ones from the same packages and projects
//! ([`random_entries`]), a few in the normal suite and hundreds in its `deep_`
//! twin. For every entry:
//!
//! - every DLL our env holds is one the compiler read;
//! - unless the env says that its references are incomplete, it holds every DLL
//!   the compiler read;
//! - every named entry has the outcome it was written for, and the ones we ought
//!   to decide are decided, so the test can't pass by declining.
//!
//! What was read, on both sides, is pinned in
//! `tests/manifests/reference_choice_msbuild_diff.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::assembly_cache::{AssemblyCache, DoubtedDlls};
use borzoi::handlers::served_resolution_with_range;
use borzoi::observed::Unobserved;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{DllCache, SemanticState, build_env_from_dll_paths};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};
use borzoi_sema::{Resolution, infer_project, resolve_project_files};

use crate::alias_resolve_through_diff::project_files;
use crate::common::host_fs;
use crate::common::inheritdoc_oracle::oracle;
use crate::common::{ensure_system_runtime_dll, write_offline_nuget_config};

/// A package holding one DLL.
struct Package {
    id: &'static str,
    version: &'static str,
    /// The DLL's assembly name.
    name: &'static str,
    /// Its file's name, where that's another.
    file: Option<&'static str>,
    assembly_version: &'static str,
    file_version: Option<&'static str>,
    /// Public-signed with this framework DLL's key.
    key: Option<&'static str>,
}

const fn package(
    id: &'static str,
    name: &'static str,
    assembly_version: &'static str,
    file_version: &'static str,
) -> Package {
    Package {
        id,
        version: "1.0.0",
        name,
        file: None,
        assembly_version,
        file_version: Some(file_version),
        key: None,
    }
}

/// The packages. Their ids are chosen so that no order of ids is an order of
/// versions.
const PACKAGES: &[Package] = &[
    package("Low", "Shared", "1.0.0.0", "1.0.0.0"),
    package("High", "Shared", "2.0.0.0", "1.0.0.0"),
    package("Low.NewerFile", "Shared", "1.0.0.0", "3.0.0.0"),
    // Three more of `Low`'s identity and file version: ties, which the order
    // of their ids decides. `_` sorts after letters and `-` before `.`.
    package("Low.Twin", "Shared", "1.0.0.0", "1.0.0.0"),
    package("Low-Twin", "Shared", "1.0.0.0", "1.0.0.0"),
    package("low_twin", "Shared", "1.0.0.0", "1.0.0.0"),
    Package {
        file_version: None,
        ..package("NoFileVersion", "Shared", "1.0.0.0", "")
    },
    package("OddFileVersion", "Shared", "1.0.0.0", "1.0.0-beta"),
    Package {
        key: Some("netstandard"),
        ..package("Low.KeyA", "Shared", "1.0.0.0", "1.0.0.0")
    },
    Package {
        key: Some("System.Runtime"),
        ..package("AKeyB", "Shared", "1.0.0.0", "1.0.0.0")
    },
    // Another assembly in a file of the same name, and the other way round.
    Package {
        file: Some("Shared"),
        ..package("Other.AsShared", "Other", "3.0.0.0", "3.0.0.0")
    },
    Package {
        file: Some("Renamed"),
        ..package("Shared.AsRenamed", "Shared", "1.5.0.0", "1.5.0.0")
    },
    package("Lowercase", "shared", "1.0.0.0", "1.0.0.0"),
    package("Memory.Old", "System.Memory", "4.1.0.0", "4.6.0.0"),
    package("Memory.New", "System.Memory", "99.0.0.0", "99.0.0.0"),
    // On the framework's list of packages it replaces, up to 5.0.0.
    Package {
        version: "4.9.9",
        ..package("System.Memory", "System.Memory", "99.0.0.0", "99.0.0.0")
    },
    package("Tar.Old", "System.Formats.Tar", "1.0.0.0", "1.0.0.0"),
    package("Tar.New", "System.Formats.Tar", "99.0.0.0", "99.0.0.0"),
    package("Http.Old", "System.Net.Http", "1.0.0.0", "1.0.0.0"),
    package("Http.New", "System.Net.Http", "9.0.0.0", "9.0.0.0"),
];

/// An F# library.
struct Library {
    name: &'static str,
    assembly: &'static str,
    version: &'static str,
    /// Its package id. NuGet drops a project reached only through another one
    /// where a project referenced directly has its id.
    package_id: &'static str,
    references: &'static [&'static str],
}

const fn library(name: &'static str, assembly: &'static str, version: &'static str) -> Library {
    Library {
        name,
        assembly,
        version,
        package_id: name,
        references: &[],
    }
}

const LIBRARIES: &[Library] = &[
    library("R2", "Shared", "2.0.0"),
    library("S1", "Shared", "1.0.0"),
    library("t1", "Shared", "1.0.0"),
    library("Z9", "Shared", "9.0.0"),
    library("Tar", "System.Formats.Tar", "1.0.0"),
    library("Plain", "Other", "1.0.0"),
    Library {
        references: &["Z9"],
        ..library("OverZ9", "OverZ9", "1.0.0")
    },
    Library {
        package_id: "SameId",
        ..library("Id1", "Shared", "1.0.0")
    },
    Library {
        package_id: "SameId",
        ..library("Id5", "Shared", "5.0.0")
    },
    Library {
        references: &["Id5"],
        ..library("OverId5", "OverId5", "1.0.0")
    },
    Library {
        references: &["Id1"],
        ..library("OverId1", "OverId1", "1.0.0")
    },
];

/// The library that an entry calls `name`: with a `@` before it, the entry
/// references the project through [`LINK`].
fn library_named(name: &str) -> &'static Library {
    LIBRARIES
        .iter()
        .find(|l| l.name == name.trim_start_matches('@'))
        .unwrap_or_else(|| panic!("no library {name}"))
}

/// A link to the libraries' folder. MSBuild sorts a DLL by the path that the
/// project file spells, and this one sorts before every other.
const LINK: &str = "a-link";

/// The framework DLLs that some package or library here clashes with, each with
/// a type it declares.
const FRAMEWORK_TYPES: &[(&str, &str)] = &[
    ("System.Memory", "System.Buffers.BuffersExtensions"),
    ("System.Formats.Tar", "System.Formats.Tar.TarEntry"),
];

struct Entry {
    name: String,
    framework: &'static str,
    packages: Vec<&'static str>,
    libraries: Vec<&'static str>,
    /// Which DLLs the compiler must read of those that clash, and whether we
    /// have to know it. `None` for a random entry.
    expected: Option<(Vec<&'static str>, bool)>,
}

/// The entries written for a rule, each with the DLLs the compiler reads (a
/// package's id, a library's name or `framework:<assembly>`).
fn named_entries() -> Vec<Entry> {
    let entry = |name: &str, packages: &[&'static str], libraries: &[&'static str], reads| Entry {
        name: name.to_string(),
        framework: "net10.0",
        packages: packages.to_vec(),
        libraries: libraries.to_vec(),
        expected: Some((reads, true)),
    };
    let memory = "framework:System.Memory";
    let tar = "framework:System.Formats.Tar";
    let mut entries = vec![
        entry(
            "packages-higher-version",
            &["Low", "High"],
            &[],
            vec!["High"],
        ),
        entry(
            "packages-higher-file-version",
            &["Low", "Low.NewerFile"],
            &[],
            vec!["Low.NewerFile"],
        ),
        entry(
            "packages-tie",
            &["Low", "Low.Twin", "Low-Twin"],
            &[],
            vec!["Low.Twin"],
        ),
        entry(
            "packages-tie-underscore",
            &["low_twin", "Low.Twin"],
            &[],
            vec!["low_twin"],
        ),
        entry(
            "packages-tie-under-a-winner",
            &["Low", "Low.Twin", "High"],
            &[],
            vec!["High"],
        ),
        entry(
            "packages-tokens",
            &["Low.KeyA", "AKeyB"],
            &[],
            vec!["AKeyB"],
        ),
        entry(
            "packages-one-file-name",
            &["Low", "Other.AsShared"],
            &[],
            vec!["Other.AsShared"],
        ),
        entry(
            "packages-one-assembly-name",
            &["High", "Shared.AsRenamed"],
            &[],
            vec!["Shared.AsRenamed"],
        ),
        entry("framework-over-older", &["Memory.Old"], &[], vec![memory]),
        entry(
            "package-over-older",
            &["Memory.New"],
            &[],
            vec!["Memory.New"],
        ),
        entry("framework-override", &["System.Memory"], &[], vec![memory]),
        entry(
            "unlisted-framework-over-older",
            &["Tar.Old"],
            &[],
            vec![tar],
        ),
        entry("projects-by-path", &[], &["S1", "R2"], vec!["R2"]),
        entry("projects-by-path-reversed", &[], &["R2", "S1"], vec!["R2"]),
        entry("projects-lower-first", &[], &["Z9", "S1"], vec!["S1"]),
        entry("projects-transitive", &[], &["OverZ9", "S1"], vec!["S1"]),
        entry("package-equals-project", &["Low"], &["S1"], vec!["Low"]),
        entry("package-beside-project", &["Low"], &["R2"], vec!["R2"]),
        entry("framework-beside-project", &[], &["Tar"], vec![tar]),
        // NuGet keeps one project of a package id, except that the build also
        // references every project that the entry itself does.
        entry("one-package-id", &[], &["OverId1", "Id5"], vec!["Id5"]),
        entry(
            "one-package-id-both-indirect",
            &[],
            &["OverId1", "OverId5"],
            vec!["Id5"],
        ),
        entry("project-through-a-link", &[], &["@Z9", "S1"], vec!["@Z9"]),
        entry(
            "case-differs",
            &["Lowercase", "High"],
            &[],
            vec!["High", "Lowercase"],
        ),
        entry(
            "case-differs-in-one-identity",
            &["Lowercase", "Low"],
            &[],
            vec!["Lowercase"],
        ),
    ];
    // We don't know the order MSBuild meets projects in. Nor do we know which
    // projects are dropped if the assets file lists an indirect one in place of
    // a direct one, as it does where the project file lists the direct one first.
    for (name, libraries, read) in [
        ("undecided-equal-projects", ["S1", "t1"], "t1"),
        ("undecided-one-package-id", ["Id1", "OverId5"], "Id1"),
        ("undecided-one-package-id-higher", ["Id5", "OverId1"], "Id5"),
    ] {
        entries.push(Entry {
            expected: Some((vec![read], false)),
            ..entry(name, &[], &libraries, Vec::new())
        });
    }
    for (name, package, read, known) in [
        ("netstandard-over-older", "Http.Old", vec![], true),
        // The SDK's list of what `NETStandard.Library` replaces isn't read,
        // and a package this old could be on it.
        ("undecided-netstandard", "Http.New", vec!["Http.New"], false),
    ] {
        entries.push(Entry {
            framework: "netstandard2.0",
            expected: Some((read, known)),
            ..entry(name, &[package], &[], Vec::new())
        });
    }
    entries
}

/// `count` entries drawn from `seed`, the same on every run.
fn random_entries(seed: u64, count: usize) -> Vec<Entry> {
    // xorshift64*
    let mut state = seed;
    let mut below = |n: usize| {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % n
    };
    (0..count)
        .map(|i| {
            let mut packages = BTreeSet::new();
            for _ in 0..1 + below(4) {
                // The last two are for `netstandard2.0`.
                packages.insert(PACKAGES[below(PACKAGES.len() - 2)].id);
            }
            let mut libraries = Vec::new();
            for _ in 0..below(4) {
                let library = LIBRARIES[below(LIBRARIES.len())].name;
                if !libraries.contains(&library) {
                    libraries.push(library);
                }
            }
            Entry {
                name: format!("random-{i:02}"),
                framework: "net10.0",
                packages: packages.into_iter().collect(),
                libraries,
                expected: None,
            }
        })
        .collect()
}

/// A DLL that an entry may read: its label, the type only it declares, and its
/// path.
struct Marked {
    label: String,
    marker: String,
    dll: PathBuf,
}

/// The type the DLL called `label` declares.
fn marker(label: &str) -> String {
    let mut name = String::from("Only_");
    for c in label.chars() {
        match c {
            c if c.is_ascii_alphanumeric() => name.push(c),
            c => write!(name, "_{:x}_", c as u32).unwrap(),
        }
    }
    name
}

/// The packages folder, holding every package here beside the ones the SDK
/// needs, and each package's DLL.
fn write_packages(folder: &Path, scratch: &Path) -> BTreeMap<&'static str, PathBuf> {
    let vendored = PathBuf::from(
        std::env::var_os("NUGET_PACKAGES").expect("NUGET_PACKAGES unset; run under `nix develop`"),
    );
    for id in [
        "fsharp.core",
        "netstandard.library",
        "microsoft.netcore.platforms",
    ] {
        fs::create_dir_all(folder.join(id)).unwrap();
        for version in host_fs::read_dir(vendored.join(id)).unwrap() {
            let version = version.unwrap();
            let real = host_fs::canonicalize(version.path()).unwrap();
            std::os::unix::fs::symlink(real, folder.join(id).join(version.file_name())).unwrap();
        }
    }
    let netstandard = netstandard_folder(folder).join("netstandard.dll");
    let runtime = ensure_system_runtime_dll();
    let mut oracle = oracle().lock().unwrap();
    let mut dlls = BTreeMap::new();
    for package in PACKAGES {
        let file_version = package.file_version.map_or(String::new(), |v| {
            format!("[assembly: System.Reflection.AssemblyFileVersion(\"{v}\")]\n")
        });
        let source = format!(
            "#pragma warning disable 1607\n\
             [assembly: System.Reflection.AssemblyVersion(\"{}\")]\n{file_version}\
             namespace Marks {{ public class {} {{ }} }}\n",
            package.assembly_version,
            marker(package.id)
        );
        let built = scratch.join(package.id);
        let refs = std::slice::from_ref(&netstandard);
        let dll = match package.key {
            None => oracle.compile(&source, package.name, &built, refs),
            Some(key) => {
                let key = runtime.with_file_name(format!("{key}.dll"));
                oracle.compile_signed(&source, package.name, &built, refs, &key)
            }
        }
        .unwrap_or_else(|e| panic!("{} does not compile: {e:#?}", package.id));
        let file = package.file.unwrap_or(package.name);
        dlls.insert(
            package.id,
            write_package(folder, package.id, package.version, file, &dll),
        );
    }
    dlls
}

/// Write the package `id` as NuGet extracts one, with `dll` as its one asset,
/// and return the DLL's path.
fn write_package(folder: &Path, id: &str, version: &str, file: &str, dll: &Path) -> PathBuf {
    let root = folder.join(id.to_lowercase()).join(version);
    let asset = root.join(format!("lib/netstandard2.0/{file}.dll"));
    fs::create_dir_all(asset.parent().unwrap()).unwrap();
    fs::copy(dll, &asset).unwrap();
    fs::write(
        root.join(format!("{}.nuspec", id.to_lowercase())),
        format!(
            "<?xml version=\"1.0\"?><package><metadata><id>{id}</id><version>{version}</version>\
             <description>d</description><authors>a</authors></metadata></package>"
        ),
    )
    .unwrap();
    let hash = format!("{}.{version}.nupkg.sha512", id.to_lowercase());
    fs::write(root.join(hash), "deadbeef").unwrap();
    fs::write(
        root.join(".nupkg.metadata"),
        "{\"version\":2,\"contentHash\":\"deadbeef\",\"source\":null}",
    )
    .unwrap();
    asset
}

/// `netstandard2.0`'s reference assemblies in the packages folder.
fn netstandard_folder(packages: &Path) -> PathBuf {
    let versions = packages.join("netstandard.library");
    let mut folders: Vec<PathBuf> = host_fs::read_dir(&versions)
        .unwrap()
        .map(|v| v.unwrap().path().join("build/netstandard2.0/ref"))
        .collect();
    folders.sort();
    folders.pop().expect("a vendored NETStandard.Library")
}

fn write_project(root: &Path, name: &str, properties: &str, items: &str, source: &str) -> PathBuf {
    let folder = root.join(name);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("P.fs"), source).unwrap();
    let project = folder.join(format!("{name}.fsproj"));
    fs::write(
        &project,
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             \x20 <PropertyGroup>\n{properties}\
             \x20   <RestoreEnablePackagePruning>false</RestoreEnablePackagePruning>\n\
             \x20 </PropertyGroup>\n\
             \x20 <ItemGroup>\n    <Compile Include=\"P.fs\" />\n{items}  </ItemGroup>\n\
             </Project>\n"
        ),
    )
    .unwrap();
    project
}

fn project_references(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| {
            let (folder, name) = match name.strip_prefix('@') {
                Some(name) => (LINK, name),
                None => ("libs", *name),
            };
            format!("    <ProjectReference Include=\"../../{folder}/{name}/{name}.fsproj\" />\n")
        })
        .collect()
}

/// Build every library and then every entry, and return the errors in the log.
/// An entry's build is meant to fail.
fn build(root: &Path, packages: &Path) -> String {
    let log = root.join("errors.log");
    fs::write(
        root.join("all.proj"),
        "<Project>\n\
         \x20 <ItemGroup>\n\
         \x20   <Library Include=\"libs/*/*.fsproj\" />\n\
         \x20   <Entry Include=\"entries/*/*.fsproj\" />\n\
         \x20 </ItemGroup>\n\
         \x20 <Target Name=\"All\">\n\
         \x20   <MSBuild Projects=\"@(Library);@(Entry)\" Targets=\"Restore\" Properties=\"Phase=Restore\" BuildInParallel=\"true\" />\n\
         \x20   <MSBuild Projects=\"@(Library)\" Targets=\"Build\" BuildInParallel=\"true\" />\n\
         \x20   <MSBuild Projects=\"@(Entry)\" Targets=\"Build\" BuildInParallel=\"true\" ContinueOnError=\"true\" />\n\
         \x20 </Target>\n\
         </Project>\n",
    )
    .unwrap();
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(root).env_clear();
    for (key, value) in std::env::vars_os() {
        let kept = key.to_str().is_some_and(|key| {
            ["PATH", "HOME", "TMPDIR"].contains(&key) || key.starts_with("DOTNET_")
        });
        if kept {
            cmd.env(key, value);
        }
    }
    cmd.env("NUGET_PACKAGES", packages)
        .args(["msbuild", "all.proj", "-nologo", "-v:q", "-m:4", "-t:All"])
        .arg(format!("-flp:LogFile={};ErrorsOnly", log.display()));
    let output = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(900))
        .run()
        .unwrap_or_else(|e| panic!("run MSBuild: {e}"));
    host_fs::read_to_string(&log).unwrap_or_else(|e| {
        panic!(
            "no log of the build: {e}\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// The labels of `marked` that the compiler read in the entry whose source is
/// `source`: those whose line it found nothing wrong with. It can't see
/// the types of the others.
fn read_by_compiler(marked: &[Marked], source: &Path, log: &str) -> BTreeSet<String> {
    let here = format!("{}(", source.display());
    let mut wrong_lines = BTreeSet::new();
    for error in log.lines() {
        let Some((_, at)) = error.split_once(&here) else {
            continue;
        };
        assert!(
            at.contains("error FS0039"),
            "an error the entry wasn't written to have: {error}"
        );
        wrong_lines.insert(at.split(',').next().unwrap().parse::<usize>().unwrap());
    }
    // The first line is the module's, and the last names a type that no DLL
    // declares.
    assert!(
        wrong_lines.contains(&(marked.len() + 2)),
        "the compiler didn't check {}:\n{log}",
        source.display()
    );
    marked
        .iter()
        .enumerate()
        .filter(|(i, _)| !wrong_lines.contains(&(i + 2)))
        .map(|(_, m)| m.label.clone())
        .collect()
}

/// Which of `marked` our env for `project` holds, whether it says that its
/// references are complete, and all the DLLs it holds.
fn read_by_us(
    marked: &[Marked],
    project: &Path,
    cache: &Path,
) -> (BTreeSet<String>, bool, Vec<PathBuf>) {
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    // Within a generation, the second question is answered from the env that
    // the first one builds.
    workspace.begin_generation(borzoi::vfs::Nanos(now.as_nanos() as i128));
    let root = workspace.dotnet_root_for_project(project);
    let framework = workspace.served_tfm_for_project(project);
    let mut state = SemanticState::new();
    state.set_assembly_cache(AssemblyCache::at(cache.to_path_buf()));
    state.begin_generation();
    let (dlls, _) =
        state.env_reference_dlls_for_project(project, root.as_deref(), &framework, &workspace);
    let shortfall =
        state.env_reference_shortfall_for_project(project, root.as_deref(), &framework, &workspace);
    let held: BTreeSet<PathBuf> = dlls
        .iter()
        .map(|dll| host_fs::canonicalize(dll).unwrap())
        .collect();
    let read = marked
        .iter()
        .filter(|m| held.contains(&host_fs::canonicalize(&m.dll).unwrap()))
        .map(|m| m.label.clone())
        .collect();
    (read, shortfall.is_none(), dlls)
}

/// What `Length` resolves to on a parameter written `string`, in a file checked
/// against `dlls`.
fn string_length_resolves_to(dlls: &[PathBuf]) -> Option<String> {
    let source = "module M\n\nlet f (x: string) = x.Length\n";
    let files = project_files(&[(PathBuf::from("/m/M.fs"), source.to_string())]);
    let (env, _) = build_env_from_dll_paths(
        dlls.iter().map(PathBuf::as_path),
        DllCache::Used {
            cache: &AssemblyCache::disabled(),
            installed: &Default::default(),
            doubted: &DoubtedDlls::default(),
        },
        &Unobserved::Harness.dated_observer(),
    );
    let resolved = resolve_project_files(&files, &env);
    let inferred = infer_project(&files, &resolved, &env);
    let at = source.find("Length").unwrap() + 1;
    match served_resolution_with_range(resolved.file(0), inferred.file(0), at)? {
        (_, Resolution::Member { parent, .. }) => Some(env.entity_full_name(parent)),
        _ => None,
    }
}

const SEED: u64 = 0x1852_0001_9e37_79b9;

#[test]
fn the_env_holds_the_dlls_that_a_builds_compiler_reads() {
    let entries = named_entries()
        .into_iter()
        .chain(random_entries(SEED, 12))
        .collect();
    let lines = compare_with_real_builds(entries);
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests/reference_choice_msbuild_diff.txt"),
        &Manifest::from_entries(lines).expect("manifest entries"),
        &format!(
            "{UPDATE_ENV}=1 cargo test -p borzoi --test all \
             reference_choice_msbuild_diff::the_env_holds_the_dlls_that_a_builds_compiler_reads"
        ),
    );
}

/// Many more random entries, or `BORZOI_REFERENCE_CHOICE_CASES` of them, from
/// another seed or `BORZOI_REFERENCE_CHOICE_SEED`.
#[test]
#[ignore = "builds hundreds of projects; run by hand after changing reference_choice"]
fn deep_the_env_holds_the_dlls_that_a_builds_compiler_reads() {
    let number = |name: &str| std::env::var(name).ok().map(|n| n.parse().unwrap());
    let seed = number("BORZOI_REFERENCE_CHOICE_SEED").unwrap_or(SEED + 1);
    let count = number("BORZOI_REFERENCE_CHOICE_CASES").unwrap_or(200);
    let lines = compare_with_real_builds(random_entries(seed, count as usize));
    let undecided = lines.iter().filter(|l| l.ends_with("undecided")).count();
    eprintln!(
        "{} entries agree, {undecided} of them undecided",
        lines.len()
    );
}

/// Build `entries` and hold our env for each to what its compiler read. Return
/// a line for each, saying what was read.
fn compare_with_real_builds(entries: Vec<Entry>) -> Vec<String> {
    let temp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(temp.path()).unwrap();
    write_offline_nuget_config(&root);
    let packages = root.join("packages");
    let package_dlls = write_packages(&packages, &root.join("built"));

    // The old `System.Runtime` that packages used to bring in beside the
    // framework's: both define what a bare `string` abbreviates.
    let old_runtime = write_package(
        &packages,
        "Runtime.Old",
        "1.0.0",
        "System.Runtime",
        &netstandard_folder(&packages).join("System.Runtime.dll"),
    );

    for library in LIBRARIES {
        write_project(
            &root.join("libs"),
            library.name,
            &format!(
                "    <TargetFramework>netstandard2.0</TargetFramework>\n\
                 \x20   <AssemblyName>{}</AssemblyName>\n    <Version>{}</Version>\n\
                 \x20   <PackageId>{}</PackageId>\n",
                library.assembly, library.version, library.package_id
            ),
            &project_references(library.references),
            &format!(
                "namespace Marks\n\ntype {}() = class end\n",
                marker(library.name)
            ),
        );
    }

    std::os::unix::fs::symlink(root.join("libs"), root.join(LINK)).unwrap();

    let framework_folder = ensure_system_runtime_dll().parent().unwrap().to_path_buf();
    let mut written: Vec<(PathBuf, Vec<Marked>)> = Vec::new();
    for entry in &entries {
        let mut marked: Vec<Marked> = Vec::new();
        for id in &entry.packages {
            marked.push(Marked {
                label: (*id).to_string(),
                marker: format!("Marks.{}", marker(id)),
                dll: package_dlls[id].clone(),
            });
        }
        let mut reached: Vec<&str> = entry.libraries.clone();
        let mut next = 0;
        while let Some(name) = reached.get(next).copied() {
            next += 1;
            for reference in library_named(name).references {
                if !reached.contains(reference) {
                    reached.push(reference);
                }
            }
        }
        for name in reached {
            let assembly = library_named(name).assembly;
            let label = name;
            let name = name.trim_start_matches('@');
            marked.push(Marked {
                label: label.to_string(),
                marker: format!("Marks.{}", marker(name)),
                dll: root.join(format!(
                    "libs/{name}/bin/Debug/netstandard2.0/{assembly}.dll"
                )),
            });
        }
        // `netstandard2.0`'s types are all in `netstandard.dll`, so none of them
        // says which other DLL was read.
        if entry.framework == "net10.0" {
            for (assembly, declared) in FRAMEWORK_TYPES {
                marked.push(Marked {
                    label: format!("framework:{assembly}"),
                    marker: (*declared).to_string(),
                    dll: framework_folder.join(format!("{assembly}.dll")),
                });
            }
        }
        let mut source = String::from("module P\n");
        for (i, m) in marked.iter().enumerate() {
            writeln!(source, "let f{i} (x: {}) = ignore x", m.marker).unwrap();
        }
        source.push_str("let last (x: Marks.Nowhere) = ignore x\n");
        let package_items: String = entry
            .packages
            .iter()
            .map(|id| {
                let version = PACKAGES.iter().find(|p| p.id == *id).unwrap().version;
                format!("    <PackageReference Include=\"{id}\" Version=\"{version}\" />\n")
            })
            .collect();
        let project = write_project(
            &root.join("entries"),
            &entry.name,
            &format!(
                "    <TargetFramework>{}</TargetFramework>\n",
                entry.framework
            ),
            &(package_items + &project_references(&entry.libraries)),
            &source,
        );
        written.push((project, marked));
    }
    let runtime_entry = write_project(
        &root.join("entries"),
        "old-system-runtime",
        "    <TargetFramework>net10.0</TargetFramework>\n",
        "    <PackageReference Include=\"Runtime.Old\" Version=\"1.0.0\" />\n",
        "module P\nlet f (x: string) = x\n",
    );

    let log = build(&root, &packages);

    // Our side of each entry, a few at a time: a named entry first, alone, to
    // fill the cache that the others read the framework from.
    let cache = root.join("assembly-cache");
    let ours: Vec<(BTreeSet<String>, bool, Vec<PathBuf>)> = {
        let first = read_by_us(&written[0].1, &written[0].0, &cache);
        let next = std::sync::atomic::AtomicUsize::new(1);
        let mut rest: Vec<(usize, _)> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let mut mine = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((project, marked)) = written.get(i) else {
                                return mine;
                            };
                            mine.push((i, read_by_us(marked, project, &cache)));
                        }
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().expect("a worker"))
                .collect()
        });
        rest.sort_by_key(|(i, _)| *i);
        std::iter::once(first)
            .chain(rest.into_iter().map(|(_, ours)| ours))
            .collect()
    };

    let mut failures = Vec::new();
    let mut lines = Vec::new();
    for ((entry, (project, marked)), (ours, complete, _)) in entries.iter().zip(&written).zip(&ours)
    {
        assert!(
            host_fs::metadata(project.with_file_name("obj/project.assets.json")).is_ok(),
            "{} was not restored:\n{log}",
            entry.name
        );
        let theirs = read_by_compiler(marked, &project.with_file_name("P.fs"), &log);
        let list = |labels: &BTreeSet<String>| {
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            format!("[{}]", labels.join(","))
        };
        let line = format!(
            "{}\tpackages [{}] projects [{}] | read {} | ours {}{}",
            entry.name,
            entry.packages.join(","),
            entry.libraries.join(","),
            list(&theirs),
            list(ours),
            if *complete { "" } else { " and undecided" }
        );
        let wrong = ours.difference(&theirs).next().is_some();
        let missing = theirs.difference(ours).next().is_some();
        if wrong || (*complete && missing) {
            failures.push(format!("  [WRONG] {line}"));
        }
        if let Some((expected, known)) = &entry.expected {
            if !expected.iter().all(|label| theirs.contains(*label)) {
                failures.push(format!("  [PREMISE] expected {expected:?}: {line}"));
            }
            if known != complete {
                failures.push(format!("  [DECIDED] expected {known}: {line}"));
            }
        }
        lines.push(line);
    }

    // A workspace that the editor opens through a link, while the build went by
    // its real path.
    let elsewhere = tempfile::TempDir::new().unwrap();
    let link = elsewhere.path().join("workspace");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    for name in ["projects-by-path", "projects-lower-first"] {
        let Some(i) = entries.iter().position(|e| e.name == name) else {
            continue;
        };
        let (project, marked) = &written[i];
        let linked = link.join(project.strip_prefix(&root).unwrap());
        let (through_link, complete, _) = read_by_us(marked, &linked, &cache);
        if (&through_link, complete) != (&ours[i].0, true) {
            failures.push(format!(
                "  [WRONG] {name} through a link: {through_link:?}, complete {complete}"
            ));
        }
    }

    let (_, complete, dlls) = read_by_us(&[], &runtime_entry, &cache);
    let dlls: Vec<PathBuf> = dlls
        .iter()
        .map(|dll| host_fs::canonicalize(dll).unwrap())
        .collect();
    let old_runtime = host_fs::canonicalize(old_runtime).unwrap();
    let framework_runtime =
        host_fs::canonicalize(framework_folder.join("System.Runtime.dll")).unwrap();
    if !complete || dlls.contains(&old_runtime) || !dlls.contains(&framework_runtime) {
        failures.push(format!(
            "  [WRONG] the old System.Runtime: complete {complete}, {} DLLs",
            dlls.len()
        ));
    }
    let string = string_length_resolves_to(&dlls);
    if string.as_deref() != Some("System.String") {
        failures.push(format!("  [WRONG] `string`'s Length is on {string:?}"));
    }
    if log.contains("old-system-runtime") {
        failures.push("  [PREMISE] the entry with the old System.Runtime fails to build".into());
    }

    assert!(
        failures.is_empty(),
        "{} of {} entries fail:\n{}",
        failures.len(),
        entries.len() + 1,
        failures.join("\n")
    );
    lines
}
