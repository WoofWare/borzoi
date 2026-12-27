//! Build test .NET installations to see which SDK a build selects.
//!
//! For example, give a test project the SDK `Contoso.Sdk`. Use
//! [`lay_out_placement`] to install two SDK versions. Each supplies
//! its own `Contoso.Sdk`, which sets the MSBuild property `Picked` to
//! `high` or `low`. Compare the value reported by `dotnet msbuild` with
//! [`picked_in`] for the SDK that Borzoi selected.
//!
//! These fixtures use Unix symbolic links. Treat the linked files as
//! read-only because they belong to the original installation.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::odd_entry::{self, Odd};

/// The test SDK that sets the `Picked` property.
pub const SDK: &str = "Contoso.Sdk";

/// Returns the contents of an `Sdk.props` file that sets `Picked` to
/// `name`. Supply a name that is safe to insert directly into XML.
pub fn props(name: &str) -> String {
    format!("<Project><PropertyGroup><Picked>{name}</Picked></PropertyGroup></Project>")
}

/// Contents of the empty `Sdk.targets` file used in these fixtures.
pub const TARGETS: &str = "<Project />";

/// Create `dir` and write both SDK files there. The generated
/// `Sdk.props` sets `Picked` to `name`.
pub fn complete(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("Sdk.props"), props(name)).unwrap();
    std::fs::write(dir.join("Sdk.targets"), TARGETS).unwrap();
}

/// Read the value of `Picked` from the generated `Sdk.props` in `root`.
/// Return a diagnostic string if the file is unreadable or lacks the
/// expected tag.
pub fn picked_in(root: &Path) -> String {
    match std::fs::read_to_string(root.join("Sdk.props")) {
        Ok(text) => text
            .split_once("<Picked>")
            .and_then(|(_, rest)| rest.split_once("</Picked>"))
            .map_or_else(
                || format!("no Picked in {}", root.display()),
                |(name, _)| name.to_owned(),
            ),
        Err(err) => format!("unreadable {}: {err}", root.display()),
    }
}

/// Create `dir` and link each entry from the .NET installation at `real`
/// except `sdk/` and the `dotnet` executable.
pub fn link_install(real: &Path, dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    for entry in std::fs::read_dir(real).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name != "sdk" && name != "dotnet" {
            symlink(entry.path(), dir.join(&name)).unwrap();
        }
    }
}

/// Create a working copy of the .NET installation at `real` under `fake`.
/// You can add or remove SDK directories without changing the original.
/// The executable and entry assemblies are copies. Other files are links.
pub fn copy_dotnet_root(real: &Path, fake: &Path) {
    // The runtime resolves the entry assembly's real path to decide
    // where to load other files. A symlink here would send the build
    // back to the original installation.
    std::fs::create_dir_all(fake.join("sdk")).unwrap();
    crate::executable::copy(&real.join("dotnet"), &fake.join("dotnet")).unwrap();
    link_install(real, fake);
    for version in std::fs::read_dir(real.join("sdk")).unwrap() {
        let version = version.unwrap().path();
        let ours = fake.join("sdk").join(version.file_name().unwrap());
        std::fs::create_dir_all(ours.join("Sdks")).unwrap();
        for entry in std::fs::read_dir(&version).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            if ENTRY_ASSEMBLIES
                .iter()
                .any(|entry_assembly| name == *entry_assembly)
            {
                std::fs::copy(entry.path(), ours.join(&name)).unwrap();
            } else if name != "Sdks" {
                symlink(entry.path(), ours.join(&name)).unwrap();
            }
        }
        for sdk in std::fs::read_dir(version.join("Sdks")).unwrap() {
            let sdk = sdk.unwrap();
            symlink(sdk.path(), ours.join("Sdks").join(sdk.file_name())).unwrap();
        }
    }
}

/// The two possible entry assemblies for a build. The CLI runs MSBuild
/// in the same process as `dotnet.dll` or starts a separate process
/// using `MSBuild.dll`.
pub const ENTRY_ASSEMBLIES: [&str; 2] = ["dotnet.dll", "MSBuild.dll"];

/// Build an SDK version directory at `dir` from `real_version`. The copy
/// contains `MSBuild.dll`, links to the other SDK files, and a test SDK
/// that sets `Picked` to `label`. Supply `dotnet.dll` yourself.
pub fn fill_sdk_dir(real_version: &Path, dir: &Path, label: &str) {
    std::fs::create_dir_all(dir.join("Sdks")).unwrap();
    for entry in std::fs::read_dir(real_version).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "MSBuild.dll" {
            std::fs::copy(entry.path(), dir.join(&name)).unwrap();
        } else if name != "dotnet.dll" && name != "Sdks" {
            symlink(entry.path(), dir.join(&name)).unwrap();
        }
    }
    for sdk in std::fs::read_dir(real_version.join("Sdks")).unwrap() {
        let sdk = sdk.unwrap();
        symlink(sdk.path(), dir.join("Sdks").join(sdk.file_name())).unwrap();
    }
    complete(&dir.join("Sdks").join(SDK).join("Sdk"), label);
}

/// What to put at `dotnet.dll` in the higher SDK version's directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryDll {
    /// A regular file, a copy of the real SDK's.
    Regular,
    /// A hard link to a copy of the DLL outside this directory.
    HardLink,
    /// An absolute link to the devshell SDK's own `dotnet.dll` of the same
    /// version, in another directory.
    SameVersionElsewhere,
    /// An absolute link to the lower SDK's `dotnet.dll` in this root.
    OtherVersion,
    /// A relative link to `../{low}/dotnet.dll`. If the higher version's
    /// directory is itself a symlink, the lower version isn't beside its
    /// target. The link then dangles and the host skips this SDK.
    RelativeOtherVersion,
    /// A link to a copy beside it named `dotnet-real.dll`.
    Sibling,
    /// Place a directory, FIFO or socket at `dotnet.dll`.
    Kind(NotRegular),
    /// An absolute symlink to a directory, FIFO or socket elsewhere.
    LinkTo(NotRegular),
    /// A dangling symlink. The host skips this SDK.
    Dangling,
}

impl EntryDll {
    pub const ALL: [EntryDll; 13] = [
        EntryDll::Regular,
        EntryDll::HardLink,
        EntryDll::SameVersionElsewhere,
        EntryDll::OtherVersion,
        EntryDll::RelativeOtherVersion,
        EntryDll::Sibling,
        EntryDll::Kind(NotRegular::Directory),
        EntryDll::Kind(NotRegular::Fifo),
        EntryDll::Kind(NotRegular::Socket),
        EntryDll::LinkTo(NotRegular::Directory),
        EntryDll::LinkTo(NotRegular::Fifo),
        EntryDll::LinkTo(NotRegular::Socket),
        EntryDll::Dangling,
    ];

    /// Returns the kind of special file at `dotnet.dll` after following
    /// links. Returns `None` for a regular file or dangling symlink.
    pub fn not_regular(self) -> Option<NotRegular> {
        match self {
            EntryDll::Kind(kind) | EntryDll::LinkTo(kind) => Some(kind),
            _ => None,
        }
    }
}

/// A path that exists but can't serve as an assembly. The host can
/// select this SDK even though it can't run a build from it (#1297).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotRegular {
    Directory,
    /// A named pipe, which a reader's `open` blocks on until a writer comes.
    Fifo,
    Socket,
}

impl NotRegular {
    pub const ALL: [NotRegular; 3] = [NotRegular::Directory, NotRegular::Fifo, NotRegular::Socket];

    /// Create the entry at `path`. For a socket, supply a separate
    /// directory `aside` where [`odd_entry::place`] can bind it.
    pub fn place(self, path: &Path, aside: &Path) {
        let odd = match self {
            NotRegular::Directory => Odd::Dir,
            NotRegular::Fifo => Odd::Fifo,
            NotRegular::Socket => Odd::Socket,
        };
        odd_entry::place(odd, path, "", aside);
    }
}

/// What to put at `MSBuild.dll` when testing how the CLI starts MSBuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsbuildDll {
    /// Copy the real SDK's file. If [`Placement::entry`] is set, the
    /// directory containing the copy is reached through a symbolic link,
    /// as in a Nix installation.
    Copy,
    /// A hard link to a copy of the DLL outside this directory.
    HardLink,
    /// An absolute link to the lower SDK's `MSBuild.dll` in this root.
    LinkToOtherSdk,
    /// An absolute link to the devshell SDK's own `MSBuild.dll` of the same
    /// version, in another directory.
    LinkToSameElsewhere,
    /// A link to a copy beside it in the entry, named `MSBuild-real.dll`.
    LinkWithinEntry,
}

impl MsbuildDll {
    pub const ALL: [MsbuildDll; 5] = [
        MsbuildDll::Copy,
        MsbuildDll::HardLink,
        MsbuildDll::LinkToOtherSdk,
        MsbuildDll::LinkToSameElsewhere,
        MsbuildDll::LinkWithinEntry,
    ];
}

/// Where `DOTNET_ROOT/sdk` points. The host looks for runtimes in the
/// parent of the resolved directory. A symbolic link can therefore
/// change which runtime runs the build (#1295).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdkDir {
    /// A directory in the root.
    Own,
    /// A link to the `sdk/` of another install, which holds the runtime.
    IntoInstall,
    /// A link to the `sdk/` of a directory that holds no runtime.
    IntoBare,
}

impl SdkDir {
    pub const ALL: [SdkDir; 3] = [SdkDir::Own, SdkDir::IntoInstall, SdkDir::IntoBare];
}

/// One test layout for two SDK versions. Vary the path to the newer
/// version and the locations of the assemblies that start the build.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    /// Reach the .NET installation root through a symbolic link.
    pub root: bool,
    /// Location of the directory containing the SDK versions.
    pub sdk: SdkDir,
    /// Link the higher version's directory to a directory elsewhere.
    pub entry: bool,
    /// Location and file type of `dotnet.dll` in the higher version.
    pub dll: EntryDll,
    /// Location of `MSBuild.dll` in the higher version.
    pub msbuild: MsbuildDll,
    /// Run MSBuild in a separate process with
    /// `DOTNET_CLI_RUN_MSBUILD_OUTOFPROC=1`. The caller sets this variable.
    pub out_of_proc: bool,
}

/// All 156 combinations of links to the root, the SDK directories and
/// `dotnet.dll`. Each case uses a copy of `MSBuild.dll` and runs MSBuild
/// in the CLI process.
pub fn placements() -> Vec<Placement> {
    let mut out = Vec::new();
    for root in [false, true] {
        for sdk in SdkDir::ALL {
            for entry in [false, true] {
                for dll in EntryDll::ALL {
                    out.push(Placement {
                        root,
                        sdk,
                        entry,
                        dll,
                        msbuild: MsbuildDll::Copy,
                        out_of_proc: false,
                    });
                }
            }
        }
    }
    out
}

/// The 36 layouts that vary one entry assembly at a time while keeping
/// a regular copy of the other. Each pair runs in both process modes,
/// with the higher SDK directory either in place or linked elsewhere.
pub fn entry_assembly_placements() -> Vec<Placement> {
    let mut shapes: Vec<(EntryDll, MsbuildDll)> = [
        EntryDll::Regular,
        EntryDll::HardLink,
        EntryDll::OtherVersion,
        EntryDll::SameVersionElsewhere,
        EntryDll::Sibling,
    ]
    .into_iter()
    .map(|dll| (dll, MsbuildDll::Copy))
    .collect();
    shapes.extend(
        MsbuildDll::ALL
            .into_iter()
            .filter(|msbuild| *msbuild != MsbuildDll::Copy)
            .map(|msbuild| (EntryDll::Regular, msbuild)),
    );
    let mut out = Vec::new();
    for entry in [false, true] {
        for &(dll, msbuild) in &shapes {
            for out_of_proc in [false, true] {
                out.push(Placement {
                    root: false,
                    sdk: SdkDir::Own,
                    entry,
                    dll,
                    msbuild,
                    out_of_proc,
                });
            }
        }
    }
    out
}

/// Create the requested layout in a fresh `case_dir`. Pass a real .NET
/// installation containing SDK versions `high` and `low`. Use absolute
/// paths so the symbolic links resolve correctly.
///
/// Returns the root path to use for the test, preserving any symbolic
/// link requested by [`Placement::root`].
pub fn lay_out_placement(
    real: &Path,
    high: &str,
    low: &str,
    case_dir: &Path,
    placement: Placement,
) -> PathBuf {
    let physical_root = case_dir.join("root");
    link_install(real, &physical_root);
    crate::executable::copy(&real.join("dotnet"), &physical_root.join("dotnet")).unwrap();
    let sdk = match placement.sdk {
        SdkDir::Own => {
            let sdk = physical_root.join("sdk");
            std::fs::create_dir_all(&sdk).unwrap();
            sdk
        }
        SdkDir::IntoInstall | SdkDir::IntoBare => {
            let other = if placement.sdk == SdkDir::IntoInstall {
                let other = case_dir.join("other-install");
                link_install(real, &other);
                other
            } else {
                case_dir.join("bare")
            };
            let elsewhere = other.join("sdk");
            std::fs::create_dir_all(&elsewhere).unwrap();
            symlink(&elsewhere, physical_root.join("sdk")).unwrap();
            elsewhere
        }
    };
    let low_dir = sdk.join(low);
    fill_sdk_dir(&real.join("sdk").join(low), &low_dir, "low");
    std::fs::copy(
        real.join("sdk").join(low).join("dotnet.dll"),
        low_dir.join("dotnet.dll"),
    )
    .unwrap();
    let entry = if placement.entry {
        // An `sdk/{version}` of the entry's own version, as Nix's is: an entry
        // that leads anywhere else is declined.
        let elsewhere = case_dir.join("entry-elsewhere/sdk").join(high);
        std::fs::create_dir_all(&elsewhere).unwrap();
        symlink(&elsewhere, sdk.join(high)).unwrap();
        elsewhere
    } else {
        sdk.join(high)
    };
    let real_high = real.join("sdk").join(high);
    fill_sdk_dir(&real_high, &entry, "high");
    let dll = entry.join("dotnet.dll");
    match placement.dll {
        EntryDll::Regular => {
            std::fs::copy(real_high.join("dotnet.dll"), &dll).unwrap();
        }
        EntryDll::HardLink => hard_link_a_copy(&real_high.join("dotnet.dll"), case_dir, &dll),
        EntryDll::SameVersionElsewhere => symlink(
            std::fs::canonicalize(real_high.join("dotnet.dll")).unwrap(),
            &dll,
        )
        .unwrap(),
        EntryDll::OtherVersion => symlink(low_dir.join("dotnet.dll"), &dll).unwrap(),
        EntryDll::RelativeOtherVersion => {
            symlink(Path::new("..").join(low).join("dotnet.dll"), &dll).unwrap()
        }
        EntryDll::Sibling => {
            std::fs::copy(real_high.join("dotnet.dll"), entry.join("dotnet-real.dll")).unwrap();
            symlink("dotnet-real.dll", &dll).unwrap();
        }
        EntryDll::Kind(kind) => kind.place(&dll, &case_dir.join("aside")),
        EntryDll::LinkTo(kind) => {
            let elsewhere = case_dir.join("dll-elsewhere").join("dotnet.dll");
            kind.place(&elsewhere, &case_dir.join("aside"));
            symlink(&elsewhere, &dll).unwrap();
        }
        EntryDll::Dangling => symlink(case_dir.join("missing").join("dotnet.dll"), &dll).unwrap(),
    }
    let msbuild = entry.join("MSBuild.dll");
    if placement.msbuild != MsbuildDll::Copy {
        std::fs::remove_file(&msbuild).unwrap();
    }
    match placement.msbuild {
        MsbuildDll::Copy => {}
        MsbuildDll::HardLink => {
            hard_link_a_copy(&real_high.join("MSBuild.dll"), case_dir, &msbuild)
        }
        MsbuildDll::LinkToOtherSdk => symlink(low_dir.join("MSBuild.dll"), &msbuild).unwrap(),
        MsbuildDll::LinkToSameElsewhere => symlink(
            std::fs::canonicalize(real_high.join("MSBuild.dll")).unwrap(),
            &msbuild,
        )
        .unwrap(),
        MsbuildDll::LinkWithinEntry => {
            std::fs::copy(
                real_high.join("MSBuild.dll"),
                entry.join("MSBuild-real.dll"),
            )
            .unwrap();
            symlink("MSBuild-real.dll", &msbuild).unwrap();
        }
    }
    if placement.root {
        let link = case_dir.join("root-link");
        symlink(&physical_root, &link).unwrap();
        link
    } else {
        physical_root
    }
}

/// Copy `original` into `case_dir` and create a hard link to it at `at`.
fn hard_link_a_copy(original: &Path, case_dir: &Path, at: &Path) {
    // A hard link can't cross from the test filesystem into the Nix store.
    let aside = case_dir.join("hard-link-source");
    std::fs::create_dir_all(&aside).unwrap();
    let copy = aside.join(at.file_name().unwrap());
    std::fs::copy(original, &copy).unwrap();
    std::fs::hard_link(&copy, at).unwrap();
}
