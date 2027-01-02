//! Two references with one name, in a real build: which DLL `dotnet build`'s F#
//! compiler reads, and which one our env holds.
//!
//! Where the SDK settles which of two DLLs the compiler gets, and only their file
//! versions differ, we use that one (`borzoi::reference_choice`), and one of any
//! copies of a file. This file compares that with real builds. In any other clash we go by version, which can be wrong (#1530).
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
//! - the references never count as incomplete because of a clash, and do because of
//!   an import that we can't decide;
//! - outside the clashes that aren't settled, our env holds exactly the DLLs that
//!   the compiler reads, and those that the build gives it;
//! - of each that isn't settled it holds the DLLs with the highest version of their
//!   name and key, and no others;
//! - every named entry has the outcome it was written for, and exactly those that
//!   say so are settled, so the test can't pass if we stop settling them.
//!
//! What was read, on both sides, is pinned in
//! `tests/manifests/reference_choice_msbuild_diff.txt`, the wrong DLLs of the
//! clashes that aren't settled among them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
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
use borzoi::workspace::Workspace;
use borzoi_assembly::{Ecma335Assembly, EcmaView};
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
    /// Its DLL is a copy of this package's, which comes before it in the table.
    copy_of: Option<&'static str>,
    /// What the XML file beside its DLL says, if there is one.
    docs: Option<&'static str>,
    /// What its `build/<id>.targets` has, if there is one.
    targets: Option<&'static str>,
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
        copy_of: None,
        docs: None,
        targets: None,
    }
}

/// A package holding a DLL with the name and the key of one of the framework's.
const fn frameworks(
    id: &'static str,
    name: &'static str,
    assembly_version: &'static str,
) -> Package {
    Package {
        key: Some(name),
        ..package(id, name, assembly_version, "1.0.0.0")
    }
}

/// The packages. Their ids are chosen so that no order of ids is an order of
/// versions. Random entries don't draw the last [`FOR_NAMED_ENTRIES`].
const PACKAGES: &[Package] = &[
    package("Low", "Shared", "1.0.0.0", "1.0.0.0"),
    package("High", "Shared", "2.0.0.0", "1.0.0.0"),
    package("Low.NewerFile", "Shared", "1.0.0.0", "3.0.0.0"),
    // `Low`'s identity and file version again.
    package("Low.Twin", "Shared", "1.0.0.0", "1.0.0.0"),
    // Lower still, and with an id that sorts first.
    package("A.Lowest", "Shared", "0.5.0.0", "9.0.0.0"),
    Package {
        file_version: None,
        ..package("NoFileVersion", "Shared", "1.0.0.0", "")
    },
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
    frameworks("Memory.Old", "System.Memory", "4.1.0.0"),
    frameworks("Memory.New", "System.Memory", "99.0.0.0"),
    // On the framework's list of packages it replaces, up to 5.0.0.
    Package {
        version: "4.9.9",
        ..frameworks("System.Memory", "System.Memory", "99.0.0.0")
    },
    frameworks("Tar.Old", "System.Formats.Tar", "1.0.0.0"),
    frameworks("Tar.New", "System.Formats.Tar", "99.0.0.0"),
    // The framework's identity, and an older file version.
    frameworks("Tar.Twin", "System.Formats.Tar", "10.0.0.0"),
    frameworks("Http.Old", "System.Net.Http", "1.0.0.0"),
    frameworks("Http.New", "System.Net.Http", "9.0.0.0"),
    Package {
        version: "5.0.0",
        ..frameworks("Http.Newest", "System.Net.Http", "9.0.0.0")
    },
    Package {
        file_version: Some(THE_FRAMEWORKS),
        ..frameworks("Tar.Tie", "System.Formats.Tar", "10.0.0.0")
    },
    Package {
        file_version: Some("99.0.0.0"),
        ..frameworks("Tar.NewerFile", "System.Formats.Tar", "10.0.0.0")
    },
    Package {
        copy_of: Some("Low"),
        ..package(COPY_OF_LOW, "Shared", "1.0.0.0", "1.0.0.0")
    },
    Package {
        copy_of: Some("Low"),
        docs: Some("one"),
        ..package("Docs.One", "Shared", "1.0.0.0", "1.0.0.0")
    },
    Package {
        copy_of: Some("Low"),
        docs: Some("one"),
        ..package("Docs.One.Too", "Shared", "1.0.0.0", "1.0.0.0")
    },
    Package {
        copy_of: Some("Low"),
        docs: Some("two"),
        ..package("Docs.Two", "Shared", "1.0.0.0", "1.0.0.0")
    },
    package("Tar.Unsigned", "System.Formats.Tar", "99.0.0.0", "1.0.0.0"),
    // The identity and file version of `NETStandard.Library`'s.
    Package {
        version: "5.0.0",
        file_version: Some("4.6.26419.02"),
        ..frameworks("Http.Twin", "System.Net.Http", "4.1.2.0")
    },
    // .NET tells these names apart, and Unicode's upper case doesn't.
    package("Sharp", "Straße", "1.0.0.0", "1.0.0.0"),
    package("DoubleS", "Strasse", "2.0.0.0", "1.0.0.0"),
    Package {
        targets: Some(
            "<Target Name=\"Hello\" BeforeTargets=\"CoreCompile\">\
             <Message Text=\"hello\" /></Target>",
        ),
        ..package("Brings.Target", "BringsTarget", "1.0.0.0", "1.0.0.0")
    },
    Package {
        targets: Some(
            "<ItemGroup><Reference Include=\"Shared\"><HintPath>$(MSBuildThisFileDirectory)\
             ../../../a.lowest/1.0.0/lib/netstandard2.0/Shared.dll</HintPath></Reference>\
             </ItemGroup>",
        ),
        ..package("Brings.Reference", "BringsReference", "1.0.0.0", "1.0.0.0")
    },
];

const FOR_NAMED_ENTRIES: usize = 15;

/// The file version of the framework's DLL of the same name.
const THE_FRAMEWORKS: &str = "the framework's";

const COPY_OF_LOW: &str = "Z.Copy";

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

/// The libraries. Random entries don't draw the last one.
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
    library(GAINS_A_REFERENCE, GAINS_A_REFERENCE, "1.0.0"),
];

/// A library that comes to reference [`GAINED`] once everything is built, so that
/// its consumers' restores are out of date.
const GAINS_A_REFERENCE: &str = "Gains";
const GAINED: &str = "S1";

fn library_named(name: &str) -> &'static Library {
    LIBRARIES
        .iter()
        .find(|l| l.name == name)
        .unwrap_or_else(|| panic!("no library {name}"))
}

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
    rules: Rules,
    /// A DLL of the clash that the compiler reads, if one of the clash's has a
    /// type we could tell it by, and whether the clash is settled. `None` for a
    /// random entry.
    expected: Option<(Option<&'static str>, Answer)>,
}

/// What the entry's project has that may change how its build settles clashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rules {
    Sdks,
    /// A target that runs the SDK's task before there are references.
    OwnTarget,
    /// A reference to an older DLL of the clash.
    OwnReference,
    /// An import that we can't decide, in the build of one of its frameworks. (If the
    /// project names its one framework itself, we can't trust that name either, and
    /// have no references.) Its file says that the package `Low.Twin`
    /// replaces `Low.NewerFile`.
    HiddenImport,
    /// An alias for the entry's first package. The SDK's rule leaves such a reference
    /// out.
    Alias,
    /// The version of its targeting pack.
    OwnPack,
    /// `PackageConflictOverrides`: the package `Low.Twin` replaces `Low.NewerFile`.
    OwnOverride,
    /// `NetCoreTargetingPackRoot`: a folder with a pack that lists a lower file version
    /// of `System.Formats.Tar`.
    OwnPackRoot,
    /// An item in `ReferencePathWithRefAssemblies`, which is what the compiler gets.
    OwnReferencePath,
    /// An alias for every reference, by an `ItemDefinitionGroup`.
    OwnAliases,
}

impl Rules {
    fn project_xml(self) -> &'static str {
        match self {
            Rules::Sdks | Rules::Alias | Rules::HiddenImport => "",
            Rules::OwnTarget => {
                "  <Target Name=\"Mine\" BeforeTargets=\"BeforeBuild\" \
                 DependsOnTargets=\"_HandlePackageFileConflicts\" />\n"
            }
            Rules::OwnReference => {
                "  <ItemGroup>\n    <Reference Include=\"Shared\">\n\
                 \x20     <HintPath>../../packages/a.lowest/1.0.0/lib/netstandard2.0/Shared.dll\
                 </HintPath>\n    </Reference>\n  </ItemGroup>\n"
            }
            Rules::OwnOverride => {
                "  <ItemGroup>\n    <PackageConflictOverrides Include=\"Low.Twin\">\n\
                 \x20     <OverriddenPackages>Low.NewerFile|1.0.0</OverriddenPackages>\n\
                 \x20   </PackageConflictOverrides>\n  </ItemGroup>\n"
            }
            Rules::OwnPackRoot => {
                "  <PropertyGroup>\n    <NetCoreTargetingPackRoot>\
                 $(MSBuildProjectDirectory)/../../packs</NetCoreTargetingPackRoot>\n\
                 \x20 </PropertyGroup>\n"
            }
            Rules::OwnReferencePath => {
                "  <ItemGroup>\n    <ReferencePathWithRefAssemblies \
                 Include=\"../../packages/low.twin/1.0.0/lib/netstandard2.0/Shared.dll\" />\n\
                 \x20 </ItemGroup>\n"
            }
            Rules::OwnAliases => {
                "  <ItemDefinitionGroup>\n    <Reference>\n      <Aliases>global</Aliases>\n\
                 \x20   </Reference>\n  </ItemDefinitionGroup>\n"
            }
            Rules::OwnPack => {
                "  <ItemGroup>\n    <FrameworkReference Update=\"Microsoft.NETCore.App\" \
                 TargetingPackVersion=\"$(BundledNETCoreAppPackageVersion)\" />\n  </ItemGroup>\n"
            }
        }
    }
}

const HIDDEN: &str = "<Project>\n  <ItemGroup>\n\
     \x20   <PackageConflictOverrides Include=\"Low.Twin\">\n\
     \x20     <OverriddenPackages>Low.NewerFile|1.0.0</OverriddenPackages>\n\
     \x20   </PackageConflictOverrides>\n  </ItemGroup>\n</Project>\n";

/// Writes down what the compiler is given. The build imports it by a property that we
/// don't know of, as a target of the project's would change our answer.
const WRITE_REFERENCES: &str = "<Project>\n\
     \x20 <Target Name=\"WriteReferences\" BeforeTargets=\"CoreCompile\">\n\
     \x20   <WriteLinesToFile File=\"$(MSBuildProjectDirectory)/references.txt\" \
     Lines=\"@(ReferencePath)\" Overwrite=\"true\" />\n\
     \x20 </Target>\n</Project>\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// The SDK's rules settle every clash, and we hold what the compiler reads.
    Settled,
    /// They don't, and we go by version.
    Unsettled,
}

/// The entries written for a rule, each with a DLL that the compiler reads (a
/// package's id, a library's name or `framework:<assembly>`).
fn named_entries() -> Vec<Entry> {
    use Answer::{Settled, Unsettled};
    const MEMORY: &str = "framework:System.Memory";
    const TAR: &str = "framework:System.Formats.Tar";
    type Row = (
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        &'static str,
        Answer,
    );
    let rows: &[Row] = &[
        ("no-clash", &["Low"], &["Plain"], "Low", Settled),
        ("packages-higher", &["Low", "High"], &[], "High", Unsettled),
        (
            "packages-tie-under-a-winner",
            &["Low", "Low.Twin", "High"],
            &[],
            "High",
            Unsettled,
        ),
        (
            "packages-higher-file-version-is-lower",
            &["Low.NewerFile", "High", "A.Lowest"],
            &[],
            "High",
            Unsettled,
        ),
        (
            "framework-over-older",
            &["Memory.Old"],
            &[],
            MEMORY,
            Unsettled,
        ),
        (
            "package-over-older",
            &["Memory.New"],
            &[],
            "Memory.New",
            Unsettled,
        ),
        (
            "unlisted-framework-over-older",
            &["Tar.Old"],
            &[],
            TAR,
            Unsettled,
        ),
        (
            "three-ways",
            &["Tar.Old", "Tar.New"],
            &[],
            "Tar.New",
            Unsettled,
        ),
        (
            "framework-replaces",
            &["System.Memory"],
            &[],
            MEMORY,
            Unsettled,
        ),
        (
            "framework-token",
            &["Tar.Unsigned"],
            &[],
            "Tar.Unsigned",
            Unsettled,
        ),
        ("framework-tie", &["Tar.Tie"], &[], TAR, Settled),
        ("framework-newer-file", &["Tar.Twin"], &[], TAR, Settled),
        (
            "framework-tie-newer-file",
            &["Tar.NewerFile"],
            &[],
            "Tar.NewerFile",
            Settled,
        ),
        ("copies", &["Low", COPY_OF_LOW], &[], "Low", Settled),
        (
            "copies-with-the-same-docs",
            &["Docs.One", "Docs.One.Too"],
            &[],
            TAR,
            Settled,
        ),
        // Hover could show either's, and the SDK keeps both.
        (
            "copies-with-other-docs",
            &["Docs.One", "Docs.Two"],
            &[],
            TAR,
            Unsettled,
        ),
        (
            "copies-one-with-docs",
            &["Low", "Docs.One"],
            &[],
            "Low",
            Settled,
        ),
        (
            "packages-tie",
            &["Low", "Low.Twin"],
            &[],
            "Low.Twin",
            Unsettled,
        ),
        (
            FILE_VERSIONS,
            &["Low", "Low.NewerFile"],
            &[],
            "Low.NewerFile",
            Settled,
        ),
        (
            "packages-tokens",
            &["Low.KeyA", "High"],
            &[],
            "High",
            Unsettled,
        ),
        (
            "packages-one-file-name",
            &["Low", "Other.AsShared"],
            &[],
            "Other.AsShared",
            Unsettled,
        ),
        (
            "packages-one-assembly-name",
            &["High", "Shared.AsRenamed"],
            &[],
            "Shared.AsRenamed",
            Unsettled,
        ),
        (
            "case-differs",
            &["Lowercase", "High"],
            &[],
            "Lowercase",
            Unsettled,
        ),
        ("sharp-s", &["Sharp", "DoubleS"], &[], "Sharp", Unsettled),
        ("projects", &[], &["S1", "R2"], "R2", Unsettled),
        ("projects-tie", &[], &["S1", "t1"], "t1", Unsettled),
        ("projects-indirect", &[], &["OverZ9", "S1"], "S1", Unsettled),
        (
            "projects-one-package-id",
            &[],
            &["OverId1", "Id5"],
            "Id5",
            Unsettled,
        ),
        // NuGet leaves `Id1` out of the build, and we don't work that out.
        (
            "projects-one-package-id-both-indirect",
            &[],
            &["OverId1", "OverId5"],
            "Id5",
            Unsettled,
        ),
        (
            "package-equals-project",
            &["Low"],
            &["S1"],
            "Low",
            Unsettled,
        ),
        ("package-beside-project", &["Low"], &["R2"], "R2", Unsettled),
        ("framework-beside-project", &[], &["Tar"], TAR, Unsettled),
        (STALE, &[], &[GAINS_A_REFERENCE, "Z9"], "Z9", Settled),
    ];
    let mut entries: Vec<Entry> = rows
        .iter()
        .map(|(name, packages, libraries, read, answer)| Entry {
            name: name.to_string(),
            framework: "net10.0",
            packages: packages.to_vec(),
            libraries: libraries.to_vec(),
            rules: Rules::Sdks,
            expected: Some((Some(read), *answer)),
        })
        .collect();
    // Two packages that tie, `Low.NewerFile` with the higher file version, and a
    // build that may not be the SDK's own. Given both, F# reads the last, which is
    // `Low.Twin`.
    const TIE: [&str; 2] = ["Low.NewerFile", "Low.Twin"];
    let with = |other| [&TIE[..], &[other]].concat();
    for (name, packages, rules, read, answer) in [
        (
            "own-target",
            TIE.to_vec(),
            Rules::OwnTarget,
            "Low.Twin",
            Unsettled,
        ),
        (
            "own-reference",
            TIE.to_vec(),
            Rules::OwnReference,
            "Low.NewerFile",
            Unsettled,
        ),
        (
            "hidden-import",
            TIE.to_vec(),
            Rules::HiddenImport,
            "Low.Twin",
            Unsettled,
        ),
        ("alias", TIE.to_vec(), Rules::Alias, "Low.Twin", Unsettled),
        (
            "package-target",
            with("Brings.Target"),
            Rules::Sdks,
            "Low.NewerFile",
            Settled,
        ),
        (
            "package-reference",
            with("Brings.Reference"),
            Rules::Sdks,
            "Low.NewerFile",
            Unsettled,
        ),
        (
            "own-override",
            TIE.to_vec(),
            Rules::OwnOverride,
            "Low.Twin",
            Unsettled,
        ),
        (
            "own-pack-root",
            vec!["Tar.Twin"],
            Rules::OwnPackRoot,
            "Tar.Twin",
            Unsettled,
        ),
        (
            "own-reference-path",
            TIE.to_vec(),
            Rules::OwnReferencePath,
            "Low.Twin",
            Unsettled,
        ),
        (
            "own-aliases",
            TIE.to_vec(),
            Rules::OwnAliases,
            "Low.Twin",
            Unsettled,
        ),
        ("own-pack", vec!["Tar.Tie"], Rules::OwnPack, TAR, Settled),
    ] {
        entries.push(Entry {
            name: name.to_string(),
            framework: "net10.0",
            packages,
            libraries: Vec::new(),
            rules,
            expected: Some((Some(read), answer)),
        });
    }
    // `NETStandard.Library` is a framework, but a package too.
    for (name, package, read, answer) in [
        ("netstandard-over-older", "Http.Old", None, Unsettled),
        (
            "netstandard-older-package",
            "Http.New",
            Some("Http.New"),
            Unsettled,
        ),
        // It isn't a targeting pack, so its DLL doesn't win a tie.
        ("netstandard-tie", "Http.Twin", Some("Http.Twin"), Unsettled),
        (
            "netstandard-newer-package",
            "Http.Newest",
            Some("Http.Newest"),
            Unsettled,
        ),
    ] {
        entries.push(Entry {
            name: name.to_string(),
            framework: "netstandard2.0",
            packages: vec![package],
            libraries: Vec::new(),
            rules: Rules::Sdks,
            expected: Some((read, answer)),
        });
    }
    entries
}

/// The entry where two packages have only their file versions apart.
const FILE_VERSIONS: &str = "packages-file-version";

/// The entry that references [`GAINS_A_REFERENCE`].
const STALE: &str = "stale-restore";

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
                packages.insert(PACKAGES[below(PACKAGES.len() - FOR_NAMED_ENTRIES)].id);
            }
            let mut libraries = Vec::new();
            for _ in 0..below(4) {
                let library = LIBRARIES[below(LIBRARIES.len() - 1)].name;
                if !libraries.contains(&library) {
                    libraries.push(library);
                }
            }
            Entry {
                name: format!("random-{i:02}"),
                framework: "net10.0",
                packages: packages.into_iter().collect(),
                libraries,
                rules: Rules::Sdks,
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
    let mut dlls: BTreeMap<&'static str, PathBuf> = BTreeMap::new();
    let write_package = |package: &Package, file: &str, dll: &Path| {
        let written = write_package(folder, package.id, package.version, file, dll);
        if let Some(docs) = package.docs {
            let text = format!(
                "<doc><assembly><name>{}</name></assembly><members>\
                 <member name=\"T:X\">{docs}</member></members></doc>",
                package.name
            );
            fs::write(written.with_extension("xml"), text).unwrap();
        }
        if let Some(targets) = package.targets {
            let build = written.ancestors().nth(3).unwrap().join("build");
            fs::create_dir_all(&build).unwrap();
            fs::write(
                build.join(format!("{}.targets", package.id)),
                format!("<Project>{targets}</Project>"),
            )
            .unwrap();
        }
        written
    };
    for package in PACKAGES {
        let file = package.file.unwrap_or(package.name);
        if let Some(original) = package.copy_of {
            let copy = write_package(package, file, &dlls[original]);
            dlls.insert(package.id, copy);
            continue;
        }
        let frameworks = || {
            let dll = host_fs::read(runtime.with_file_name(format!("{file}.dll"))).unwrap();
            let version = Ecma335Assembly::parse(&dll).unwrap().file_version();
            version.unwrap().expect("a file version")
        };
        let file_version = package.file_version.map(|v| match v {
            THE_FRAMEWORKS => frameworks(),
            given => given.to_string(),
        });
        let file_version = file_version.map_or(String::new(), |v| {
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
        dlls.insert(package.id, write_package(package, file, &dll));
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

/// The SDK's packs in the folder `packs`, but the targeting pack's list of its DLLs
/// gives `System.Formats.Tar` a file version lower than any package's.
fn write_pack(packs: &Path, framework_folder: &Path) {
    // `<packs>/<id>/<version>/ref/<tfm>`.
    let version = framework_folder.ancestors().nth(2).unwrap();
    let id = version.parent().unwrap();
    let written = packs
        .join(id.file_name().unwrap())
        .join(version.file_name().unwrap());
    fs::create_dir_all(written.join("data")).unwrap();
    // A restore asks for the others.
    for pack in host_fs::read_dir(id.parent().unwrap()).unwrap() {
        let pack = pack.unwrap();
        if Some(&*pack.file_name()) != id.file_name() {
            std::os::unix::fs::symlink(pack.path(), packs.join(pack.file_name())).unwrap();
        }
    }
    std::os::unix::fs::symlink(version.join("ref"), written.join("ref")).unwrap();
    for file in host_fs::read_dir(version.join("data")).unwrap() {
        let file = file.unwrap();
        let mut text = host_fs::read_to_string(file.path()).unwrap();
        if file.file_name() == "FrameworkList.xml" {
            let at = text.find("System.Formats.Tar.dll").unwrap();
            let start = at + text[at..].find(" FileVersion=\"").unwrap() + " FileVersion=\"".len();
            let end = start + text[start..].find('"').unwrap();
            text.replace_range(start..end, "0.0.0.1");
        }
        fs::write(written.join("data").join(file.file_name()), text).unwrap();
    }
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

fn write_project(
    root: &Path,
    name: &str,
    properties: &str,
    items: &str,
    more: &str,
    source: &str,
) -> PathBuf {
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
             \x20 <ItemGroup>\n    <Compile Include=\"P.fs\" />\n{items}  </ItemGroup>\n{more}\
             </Project>\n"
        ),
    )
    .unwrap();
    project
}

fn write_library(root: &Path, library: &Library, references: &[&str]) {
    write_project(
        &root.join("libs"),
        library.name,
        &format!(
            "    <TargetFramework>netstandard2.0</TargetFramework>\n\
             \x20   <AssemblyName>{}</AssemblyName>\n    <Version>{}</Version>\n\
             \x20   <PackageId>{}</PackageId>\n",
            library.assembly, library.version, library.package_id
        ),
        &project_references(references),
        "",
        &format!(
            "namespace Marks\n\ntype {}() = class end\n",
            marker(library.name)
        ),
    );
}

fn project_references(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| {
            format!("    <ProjectReference Include=\"../../libs/{name}/{name}.fsproj\" />\n")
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
    let write_references = root.join("write-references.targets");
    fs::write(&write_references, WRITE_REFERENCES).unwrap();
    cmd.env("NUGET_PACKAGES", packages)
        .env("CustomAfterMicrosoftCommonTargets", write_references)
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

/// Our env for a project.
struct Ours {
    /// The labels of the marked DLLs it holds.
    read: BTreeSet<String>,
    /// Whether it says that its references are complete.
    complete: bool,
    /// The DLLs it holds.
    held: BTreeSet<PathBuf>,
    /// The DLLs of the clashes that aren't settled, which it's chosen from.
    unsettled: BTreeSet<PathBuf>,
}

fn real<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> BTreeSet<PathBuf> {
    paths
        .into_iter()
        .map(|dll| host_fs::canonicalize(dll).unwrap())
        .collect()
}

fn read_by_us(marked: &[Marked], project: &Path, cache: &Path) -> Ours {
    let env = SdkDiscoveryEnv::from_process_env();
    read_in(crate::common::workspace(env), false, marked, project, cache)
}

/// [`read_by_us`], and `restore` says whether we may restore a project that isn't.
fn read_in(
    mut workspace: Workspace,
    restore: bool,
    marked: &[Marked],
    project: &Path,
    cache: &Path,
) -> Ours {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    // Within a generation, the second question is answered from the env that
    // the first one builds.
    workspace.begin_generation(borzoi::vfs::Nanos(now.as_nanos() as i128));
    let root = workspace.dotnet_root_for_project(project);
    let framework = workspace.served_tfm_for_project(project);
    let mut state = SemanticState::new();
    state.set_on_demand_restore_enabled(restore);
    state.set_assembly_cache(AssemblyCache::at(cache.to_path_buf()));
    state.begin_generation();
    let (dlls, _) =
        state.env_reference_dlls_for_project(project, root.as_deref(), &framework, &workspace);
    let shortfall =
        state.env_reference_shortfall_for_project(project, root.as_deref(), &framework, &workspace);
    let unsettled = state.unsettled_reference_dlls_for_project(
        project,
        root.as_deref(),
        &framework,
        &workspace,
    );
    let held = real(&dlls);
    // A copy of a DLL declares its type too.
    let is_held = |dll: &Path| {
        let mut same_name = held.iter().filter(|h| h.file_name() == dll.file_name());
        same_name.any(|h| host_fs::read(h).unwrap() == host_fs::read(dll).unwrap())
    };
    let read = marked
        .iter()
        .filter(|m| is_held(&m.dll))
        .map(|m| m.label.clone())
        .collect();
    Ours {
        read,
        complete: shortfall.is_none(),
        held,
        unsettled: real(&unsettled),
    }
}

/// The DLLs of `dlls` with the highest version of their name and key.
fn highest_versions(dlls: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let identity = |dll: &PathBuf| {
        let bytes = host_fs::read(dll).unwrap();
        let identity = Ecma335Assembly::parse(&bytes).unwrap().identity().clone();
        (
            (identity.name.clone(), identity.public_key_token),
            identity.version,
        )
    };
    let all: Vec<_> = dlls.iter().map(|dll| (dll, identity(dll))).collect();
    all.iter()
        .filter(|(_, (key, version))| {
            all.iter()
                .all(|(_, (other, higher))| other != key || higher <= version)
        })
        .map(|(dll, _)| (*dll).clone())
        .collect()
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
    let lines = compare_with_real_builds(entries)
        .into_iter()
        .map(|(line, _)| line);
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
    let compared = compare_with_real_builds(random_entries(seed, count as usize));
    let count = |wanted: Verdict| compared.iter().filter(|(_, v)| *v == wanted).count();
    eprintln!(
        "{} entries: {} settled, {} not settled but right, {} not settled and wrong",
        compared.len(),
        count(Verdict::Settled),
        count(Verdict::Unsettled),
        count(Verdict::Wrong)
    );
}

/// What came of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Every clash is settled, and we hold what the compiler reads.
    Settled,
    /// Some clash isn't, and we hold what the compiler reads all the same.
    Unsettled,
    /// Some clash isn't, and we hold something else.
    Wrong,
}

/// Build `entries` and hold our env for each to what its compiler read. Return
/// a line for each, saying what was read, and its verdict.
fn compare_with_real_builds(entries: Vec<Entry>) -> Vec<(String, Verdict)> {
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
        write_library(&root, library, library.references);
    }

    let framework_folder = ensure_system_runtime_dll().parent().unwrap().to_path_buf();
    write_pack(&root.join("packs"), &framework_folder);
    let mut written: Vec<(PathBuf, Vec<Marked>)> = Vec::new();
    for entry in &entries {
        let mut marked: Vec<Marked> = Vec::new();
        for id in &entry.packages {
            let package = PACKAGES.iter().find(|p| p.id == *id).unwrap();
            if package.copy_of.is_some() {
                // Its type is the original's.
                continue;
            }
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
            marked.push(Marked {
                label: name.to_string(),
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
            .enumerate()
            .map(|(i, id)| {
                let version = PACKAGES.iter().find(|p| p.id == *id).unwrap().version;
                // An alias of `global` leaves the package's types where they are.
                let alias = match entry.rules {
                    Rules::Alias if i == 0 => " Aliases=\"global\"",
                    _ => "",
                };
                format!("    <PackageReference Include=\"{id}\" Version=\"{version}\"{alias} />\n")
            })
            .collect();
        let project = write_project(
            &root.join("entries"),
            &entry.name,
            &match entry.rules {
                Rules::HiddenImport => format!(
                    "    <TargetFrameworks>{}</TargetFrameworks>\n",
                    entry.framework
                ),
                _ => format!(
                    "    <TargetFramework>{}</TargetFramework>\n",
                    entry.framework
                ),
            },
            &(package_items + &project_references(&entry.libraries)),
            entry.rules.project_xml(),
            &source,
        );
        if entry.rules == Rules::HiddenImport {
            fs::write(project.with_file_name("own.targets"), HIDDEN).unwrap();
            fs::write(
                project.with_file_name("Directory.Build.targets"),
                "<Project>\n  <Import Project=\"own.targets\" Condition=\"'$(TargetFramework)' != '' \
                 and $([System.DateTime]::Now.Year) &gt; 2000\" />\n</Project>\n",
            )
            .unwrap();
        }
        written.push((project, marked));
    }
    let runtime_entry = write_project(
        &root.join("entries"),
        "old-system-runtime",
        "    <TargetFramework>net10.0</TargetFramework>\n",
        "    <PackageReference Include=\"Runtime.Old\" Version=\"1.0.0\" />\n",
        "",
        "module P\nlet f (x: string) = x\n",
    );

    let log = build(&root, &packages);

    // Our side of each entry, a few at a time: a named entry first, alone, to
    // fill the cache that the others read the framework from.
    let cache = root.join("assembly-cache");
    let ours: Vec<Ours> = {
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
    for ((entry, (project, marked)), ours) in entries.iter().zip(&written).zip(&ours) {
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
        let settled = ours.unsettled.is_empty();
        let verdict = match (settled, ours.read == theirs) {
            (true, _) => Verdict::Settled,
            (false, true) => Verdict::Unsettled,
            (false, false) => Verdict::Wrong,
        };
        let line = format!(
            "{}\tpackages [{}] projects [{}] | F# reads {} | {}",
            entry.name,
            entry.packages.join(","),
            entry.libraries.join(","),
            list(&theirs),
            match verdict {
                Verdict::Settled => "settled, and we have the same".to_string(),
                Verdict::Unsettled => "not settled, and we have the same".to_string(),
                Verdict::Wrong => format!(
                    "not settled, and WRONG (#1530): we have {}",
                    list(&ours.read)
                ),
            }
        );
        // An import that we can't decide may bring references.
        if ours.complete == (entry.rules == Rules::HiddenImport) {
            failures.push(format!("  [INCOMPLETE] {line}: {}", ours.complete));
        }
        // What's in no clash, or in one that's settled.
        let sure = |labels: &BTreeSet<String>| -> BTreeSet<String> {
            marked
                .iter()
                .filter(|m| labels.contains(&m.label))
                .filter(|m| {
                    !ours
                        .unsettled
                        .contains(&host_fs::canonicalize(&m.dll).unwrap())
                })
                .map(|m| m.label.clone())
                .collect()
        };
        if sure(&ours.read) != sure(&theirs) {
            failures.push(format!("  [WRONG] {line}, really {}", list(&ours.read)));
        }
        // Where there's no clash left, the compiler reads all that it's given.
        let given = project.with_file_name("references.txt");
        let given =
            host_fs::read_to_string(&given).unwrap_or_else(|e| panic!("{}: {e}", given.display()));
        let given: Vec<PathBuf> = given.lines().map(PathBuf::from).collect();
        let given: BTreeSet<PathBuf> = &real(&given) - &ours.unsettled;
        let held = &ours.held - &ours.unsettled;
        // It doesn't matter which of two copies of a file is read.
        let not_in = |ones: &BTreeSet<PathBuf>, others: &BTreeSet<PathBuf>| -> Vec<PathBuf> {
            let read = |dll: &PathBuf| host_fs::read(dll).unwrap();
            let is_copy = |dll: &&PathBuf| {
                others
                    .iter()
                    .filter(|other| other.file_name() == dll.file_name())
                    .any(|other| read(other) == read(dll))
            };
            ones.difference(others)
                .filter(|dll| !is_copy(dll))
                .cloned()
                .collect()
        };
        let (missing, extra) = (not_in(&given, &held), not_in(&held, &given));
        if !(missing.is_empty() && extra.is_empty()) {
            failures.push(format!(
                "  [WRONG] {}: only the build has {missing:?}, and only we have {extra:?}",
                entry.name
            ));
        }
        let names: BTreeSet<_> = held.iter().map(|dll| dll.file_name()).collect();
        if names.len() != held.len() {
            failures.push(format!(
                "  [WRONG] {}: two of one name in {held:?}",
                entry.name
            ));
        }
        let (chosen, wanted) = (
            &ours.held & &ours.unsettled,
            highest_versions(&ours.unsettled),
        );
        if chosen != wanted {
            failures.push(format!(
                "  [BY VERSION] {}: we have {chosen:?}, and not {wanted:?}",
                entry.name
            ));
        }
        if let Some((read, answer)) = &entry.expected {
            if !read.is_none_or(|label| theirs.contains(label)) {
                failures.push(format!("  [PREMISE] expected {read:?}: {line}"));
            }
            if (*answer == Answer::Settled) != settled {
                failures.push(format!("  [ANSWER] expected {answer:?}: {line}"));
            }
        }
        lines.push((line, verdict));
    }

    // One of the entry's projects now references a third, and nobody has restored
    // or built since. The next build has a clash.
    if let Some(i) = entries.iter().position(|e| e.name == STALE) {
        write_library(&root, library_named(GAINS_A_REFERENCE), &[GAINED]);
        let (project, marked) = &written[i];
        let ours = read_by_us(marked, project, &cache);
        if ours.unsettled.is_empty() {
            failures.push(format!(
                "  [WRONG] {STALE}, once {GAINS_A_REFERENCE} references {GAINED}: settled"
            ));
        }
    }

    // The project drops its alias, and nobody restores. The build still goes by the
    // assets file.
    if let Some(i) = entries.iter().position(|e| e.rules == Rules::Alias) {
        let (project, marked) = &written[i];
        let text = host_fs::read_to_string(project).unwrap();
        let without = text.replace(" Aliases=\"global\"", "");
        assert_ne!(text, without, "an alias");
        fs::write(project, without).unwrap();
        if read_by_us(marked, project, &cache).unsettled.is_empty() {
            failures.push("  [WRONG] an alias that only the assets file has: settled".into());
        }
    }

    // A property that the caller gives may change the build, and so may the files that
    // a restore of ours writes, as we've evaluated the project without them.
    if let Some(i) = entries.iter().position(|e| e.name == FILE_VERSIONS) {
        let (project, marked) = &written[i];
        let mut env = SdkDiscoveryEnv::from_process_env();
        let given = HashMap::from([("Given".to_string(), "yes".to_string())]);
        let workspace = crate::common::workspace_with_build_properties(env.clone(), given);
        if read_in(workspace, false, marked, project, &cache)
            .unsettled
            .is_empty()
        {
            failures.push("  [WRONG] a property of the caller's: settled".into());
        }
        crate::common::assert_host_has_a_user_nuget_config();
        env.build_environment
            .insert("NUGET_PACKAGES".into(), packages.display().to_string());
        env.nuget_packages_dir = Some(packages.clone());
        fs::remove_dir_all(project.with_file_name("obj")).unwrap();
        let workspace = crate::common::workspace(env);
        let ours = read_in(workspace, true, marked, project, &cache);
        if !ours.read.contains("Low.NewerFile") {
            failures.push("  [PREMISE] our own restore fails".into());
        }
        if ours.unsettled.is_empty() {
            failures.push("  [WRONG] after a restore of ours: settled".into());
        }
    }

    let Ours { complete, held, .. } = read_by_us(&[], &runtime_entry, &cache);
    let dlls: Vec<PathBuf> = held.into_iter().collect();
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
