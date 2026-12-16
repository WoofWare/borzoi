//! Copies of a real dotnet root whose SDK directories a test can change, for
//! the differentials that hold an SDK pick to the .NET host and to
//! `dotnet msbuild` (`borzoi-msbuild`'s `sdk_directory_probe_diff`).
//!
//! A copy runs as the real root does wherever a build loads a file from it:
//! the muxer and each SDK's `dotnet.dll` are copied (the directory MSBuild
//! reports is the one `dotnet.dll` loads from), and everything else is
//! linked. Each SDK directory's `Sdks` also holds [`SDK`], whose `Sdk.props`
//! sets `Picked` to a name for its copy, so a build of a project that asks for
//! it says which copy it imported ([`picked_in`] reads the same off ours).
//!
//! Unix only: the layouts are links.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::odd_entry::{self, Odd};

/// The SDK name every copy's `Sdks` holds.
pub const SDK: &str = "Contoso.Sdk";

/// An `Sdk.props` that sets `Picked` to `name`.
pub fn props(name: &str) -> String {
    format!("<Project><PropertyGroup><Picked>{name}</Picked></PropertyGroup></Project>")
}

/// The `Sdk.targets` of every SDK directory written here.
pub const TARGETS: &str = "<Project />";

/// Write a complete SDK directory at `dir` whose `Sdk.props` names `name`.
pub fn complete(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("Sdk.props"), props(name)).unwrap();
    std::fs::write(dir.join("Sdk.targets"), TARGETS).unwrap();
}

/// The `Picked` that `root`'s `Sdk.props` sets, or why there is none.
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

/// Link everything of the dotnet root `real` but its `sdk/` and its muxer
/// into `dir`.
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

/// A copy of `real` (a dotnet root) whose SDK directories can be changed: the
/// muxer and each SDK's `dotnet.dll` copied, each SDK's `Sdks` a directory of
/// links, and everything else linked.
pub fn copy_dotnet_root(real: &Path, fake: &Path) {
    std::fs::create_dir_all(fake.join("sdk")).unwrap();
    std::fs::copy(real.join("dotnet"), fake.join("dotnet")).unwrap();
    link_install(real, fake);
    for version in std::fs::read_dir(real.join("sdk")).unwrap() {
        let version = version.unwrap().path();
        let ours = fake.join("sdk").join(version.file_name().unwrap());
        std::fs::create_dir_all(ours.join("Sdks")).unwrap();
        for entry in std::fs::read_dir(&version).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            if name == "dotnet.dll" {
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

/// Fill `dir` as an SDK version directory from the real one `real_version`:
/// every entry linked but `dotnet.dll` and `Sdks`, and `Sdks` a directory of
/// links that also holds a [`SDK`] whose `Sdk.props` names `label`.
pub fn fill_sdk_dir(real_version: &Path, dir: &Path, label: &str) {
    std::fs::create_dir_all(dir.join("Sdks")).unwrap();
    for entry in std::fs::read_dir(real_version).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name != "dotnet.dll" && name != "Sdks" {
            symlink(entry.path(), dir.join(&name)).unwrap();
        }
    }
    for sdk in std::fs::read_dir(real_version.join("Sdks")).unwrap() {
        let sdk = sdk.unwrap();
        symlink(sdk.path(), dir.join("Sdks").join(sdk.file_name())).unwrap();
    }
    complete(&dir.join("Sdks").join(SDK).join("Sdk"), label);
}

/// What a placement case puts at the selected entry's `dotnet.dll`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryDll {
    /// A regular file, a copy of the real SDK's.
    Regular,
    /// An absolute link to the devshell SDK's own `dotnet.dll` of the same
    /// version, in another directory.
    SameVersionElsewhere,
    /// An absolute link to the lower SDK's `dotnet.dll` in this root.
    OtherVersion,
    /// A relative link `../{low}/dotnet.dll`, which the kernel resolves from
    /// the entry's physical directory: the lower SDK where the entry is no
    /// link, nothing (so hostfxr passes the entry over) where it is.
    RelativeOtherVersion,
    /// A link to a copy beside it named `dotnet-real.dll`.
    Sibling,
    /// No regular file, in place.
    Kind(NotRegular),
    /// An absolute link to no regular file, in another directory.
    LinkTo(NotRegular),
    /// A link to nothing, which hostfxr's `access(F_OK)` does not find, so
    /// it passes the entry over.
    Dangling,
}

impl EntryDll {
    pub const ALL: [EntryDll; 12] = [
        EntryDll::Regular,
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

    /// What the `dotnet.dll` is once links are resolved, where it is a file
    /// but no regular one: `None` for a regular file or a dangling link.
    pub fn not_regular(self) -> Option<NotRegular> {
        match self {
            EntryDll::Kind(kind) | EntryDll::LinkTo(kind) => Some(kind),
            _ => None,
        }
    }
}

/// A file that is no regular file once links are resolved, of a kind
/// hostfxr's `access(F_OK)` finds: so hostfxr selects an entry whose
/// `dotnet.dll` is one, and the host runs no build from it (#1297).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotRegular {
    Directory,
    /// A named pipe, which a reader's `open` blocks on until a writer comes.
    Fifo,
    Socket,
}

impl NotRegular {
    pub const ALL: [NotRegular; 3] = [NotRegular::Directory, NotRegular::Fifo, NotRegular::Socket];

    /// Put one at `path`. A socket is bound under `aside`, as
    /// [`odd_entry::place`] binds one.
    pub fn place(self, path: &Path, aside: &Path) {
        let odd = match self {
            NotRegular::Directory => Odd::Dir,
            NotRegular::Fifo => Odd::Fifo,
            NotRegular::Socket => Odd::Socket,
        };
        odd_entry::place(odd, path, "", aside);
    }
}

/// What `{DOTNET_ROOT}/sdk` is in a placement case. hostfxr lists `sdk/` at
/// its real path and runs the frameworks of the directory above that real
/// path, so a link out of the root moves the runtime the build runs on
/// (#1295).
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

/// Where a placement case puts a symbolic link on the way from `DOTNET_ROOT`
/// to the selected SDK's `dotnet.dll`: each of the root and the entry
/// `sdk/{high}` is a link to a directory elsewhere or not, the root's `sdk/`
/// is one of [`SdkDir`], and the entry's `dotnet.dll` is one of [`EntryDll`].
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub root: bool,
    pub sdk: SdkDir,
    pub entry: bool,
    pub dll: EntryDll,
}

/// Every [`Placement`]: a hundred and forty-four.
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
                    });
                }
            }
        }
    }
    out
}

/// Lay `placement` out under `case_dir` from the devshell's root `real` and
/// its SDKs `high` and `low`, and return the dotnet root as spelt.
pub fn lay_out_placement(
    real: &Path,
    high: &str,
    low: &str,
    case_dir: &Path,
    placement: Placement,
) -> PathBuf {
    let physical_root = case_dir.join("root");
    link_install(real, &physical_root);
    std::fs::copy(real.join("dotnet"), physical_root.join("dotnet")).unwrap();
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
        // Named as the entry, as Nix names it: the walk reads the toolset's
        // version off the real directory's name (#1296).
        let elsewhere = case_dir.join("entry-elsewhere").join(high);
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
    if placement.root {
        let link = case_dir.join("root-link");
        symlink(&physical_root, &link).unwrap();
        link
    } else {
        physical_root
    }
}
