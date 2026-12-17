//! `Ecma335Assembly::informational_version` and `assembly_file_version`, held
//! to the Win32 version resource over every managed assembly of every
//! installed SDK.
//!
//! The .NET build stamps the `ProductVersion` entry of an assembly's version
//! resource with the same string as its `AssemblyInformationalVersion`
//! attribute, and the `FileVersion` entry with its `AssemblyFileVersion`, so
//! each pair is two independent readings of one fact: the resource is read
//! here by a byte scan, without the metadata reader. The LSP keys its trust in
//! the restoring NuGet on the informational version (`borzoi::restore::
//! restoring_nuget`), and its `MSBuildVersion` seed on `Microsoft.Build.dll`'s
//! file version, where the reflection reading of the attribute is the oracle;
//! this sweep covers the reader on the rest of the SDK.
//!
//! Requires `DOTNET_ROOT` (the Nix devShell sets it).

use std::path::{Path, PathBuf};

use borzoi_assembly::{Ecma335Assembly, ImportError, assembly_file_version};

/// The value of the one `key` string (`ProductVersion`, `FileVersion`) in a PE
/// file's version resource, or `None` when the key does not occur exactly
/// once.
///
/// A `StringFileInfo` entry is `{wLength, wValueLength, wType}` (three
/// `u16`s), the key as NUL-terminated UTF-16LE, padding to a 32-bit boundary,
/// then the value as NUL-terminated UTF-16LE. Resource data is 32-bit aligned
/// in the file, so the padding can be computed from the file offset.
fn version_string(bytes: &[u8], key: &str) -> Option<String> {
    let key: Vec<u8> = format!("{key}\0")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let hits: Vec<usize> = bytes
        .windows(key.len())
        .enumerate()
        .filter(|(_, window)| *window == key.as_slice())
        .map(|(offset, _)| offset)
        .collect();
    let [hit] = hits.as_slice() else {
        return None;
    };
    let value_start = (hit + key.len()).next_multiple_of(4);
    let value: Vec<u16> = bytes[value_start..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16(&value).ok()
}

/// Every installed SDK's version directory.
fn sdk_dirs() -> Vec<PathBuf> {
    let root = std::env::var_os("DOTNET_ROOT")
        .map(PathBuf::from)
        .expect("DOTNET_ROOT unset — run under `nix develop`");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root.join("sdk"))
        .expect("DOTNET_ROOT has an sdk/ directory")
        .map(|entry| entry.expect("list sdk/").path())
        .filter(|path| path.join("NuGet.Commands.dll").is_file())
        .collect();
    dirs.sort();
    dirs
}

fn dlls_in(dir: &Path) -> Vec<PathBuf> {
    let mut dlls: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("list {dir:?}: {e}"))
        .map(|entry| entry.expect("list the SDK").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "dll"))
        .collect();
    dlls.sort();
    dlls
}

#[test]
fn the_informational_version_is_the_version_resources_product_version() {
    let sdks = sdk_dirs();
    assert!(!sdks.is_empty(), "no SDK under DOTNET_ROOT");
    for sdk in sdks {
        let mut compared = 0usize;
        let mut nuget_commands = None;
        for dll in dlls_in(&sdk) {
            let bytes = std::fs::read(&dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
            let assembly = match Ecma335Assembly::parse(&bytes) {
                Ok(assembly) => assembly,
                // A native library beside the managed ones.
                Err(ImportError::NotAManagedAssembly) => continue,
                Err(e) => panic!("{dll:?}: {e:?}"),
            };
            let ours = assembly
                .informational_version()
                .unwrap_or_else(|e| panic!("{dll:?}: {e:?}"));
            let Some(resource) = version_string(&bytes, "ProductVersion") else {
                continue;
            };
            assert_eq!(
                ours.as_deref(),
                Some(resource.as_str()),
                "{dll:?}: the attribute and the version resource disagree"
            );
            compared += 1;
            if dll
                .file_name()
                .is_some_and(|name| name == "NuGet.Commands.dll")
            {
                nuget_commands = ours;
            }
        }
        assert!(
            compared >= 20,
            "{sdk:?}: only {compared} assemblies compared"
        );
        let nuget_commands =
            nuget_commands.unwrap_or_else(|| panic!("{sdk:?}: NuGet.Commands.dll not compared"));
        assert!(
            nuget_commands.contains('+'),
            "{sdk:?}: NuGet.Commands names no commit: {nuget_commands}"
        );
    }
}

#[test]
fn the_file_version_is_the_version_resources_file_version() {
    let sdks = sdk_dirs();
    assert!(!sdks.is_empty(), "no SDK under DOTNET_ROOT");
    for sdk in sdks {
        let mut compared = 0usize;
        let mut microsoft_build = None;
        for dll in dlls_in(&sdk) {
            let bytes = std::fs::read(&dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
            let ours = match assembly_file_version(&bytes) {
                Ok(ours) => ours,
                // A native library beside the managed ones.
                Err(ImportError::NotAManagedAssembly) => continue,
                Err(e) => panic!("{dll:?}: {e:?}"),
            };
            let Some(resource) = version_string(&bytes, "FileVersion") else {
                continue;
            };
            assert_eq!(
                ours.as_deref(),
                Some(resource.as_str()),
                "{dll:?}: the attribute and the version resource disagree"
            );
            compared += 1;
            if dll
                .file_name()
                .is_some_and(|name| name == "Microsoft.Build.dll")
            {
                microsoft_build = ours;
            }
        }
        assert!(
            compared >= 20,
            "{sdk:?}: only {compared} assemblies compared"
        );
        let microsoft_build =
            microsoft_build.unwrap_or_else(|| panic!("{sdk:?}: Microsoft.Build.dll not compared"));
        assert_eq!(
            microsoft_build.split('.').count(),
            4,
            "{sdk:?}: Microsoft.Build's file version is not four fields: {microsoft_build}"
        );
    }
}

/// `bytes` with the one occurrence of `from` replaced by `to`, of its length.
fn patched(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let hits: Vec<usize> = bytes
        .windows(from.len())
        .enumerate()
        .filter(|(_, window)| *window == from)
        .map(|(offset, _)| offset)
        .collect();
    let [hit] = hits.as_slice() else {
        panic!("{} occurrences of {from:?}", hits.len());
    };
    let mut out = bytes.to_vec();
    out[*hit..*hit + to.len()].copy_from_slice(to);
    out
}

/// The attribute counted is the runtime's own type, which a `TypeRef` names
/// through a reference to a core library by name and public-key token: a
/// `Microsoft.Build.dll` whose `System.Runtime` reference is renamed, or
/// whose reference token is changed, names a namesake whose identity with it
/// is not established, and establishes no file version.
#[test]
fn a_file_version_attribute_of_another_assembly_is_not_read() {
    let sdk = sdk_dirs()
        .into_iter()
        .next_back()
        .expect("an SDK under DOTNET_ROOT");
    let bytes = std::fs::read(sdk.join("Microsoft.Build.dll")).expect("read Microsoft.Build.dll");
    assert!(
        matches!(assembly_file_version(&bytes), Ok(Some(_))),
        "the unpatched assembly reads"
    );
    let renamed = patched(&bytes, b"\0System.Runtime\0", b"\0System.Runtimf\0");
    assert!(
        matches!(assembly_file_version(&renamed), Ok(None)),
        "a reference renamed away from System.Runtime"
    );
    let token = [0xb0, 0x3f, 0x5f, 0x7f, 0x11, 0xd5, 0x0a, 0x3a];
    let mut other = token;
    other[7] ^= 1;
    let mut blob = vec![8u8];
    blob.extend(token);
    let mut other_blob = vec![8u8];
    other_blob.extend(other);
    let retokened = patched(&bytes, &blob, &other_blob);
    assert!(
        matches!(assembly_file_version(&retokened), Ok(None)),
        "a System.Runtime reference with another public-key token"
    );
}

/// The attribute counts only as reflection instantiates it: an instance
/// `.ctor(string)`. A `Microsoft.Build.dll` whose constructor reference is
/// renamed, or whose `(string)` constructor signature is made static,
/// establishes no file version.
#[test]
fn only_an_instance_string_constructor_is_read() {
    let sdk = sdk_dirs()
        .into_iter()
        .next_back()
        .expect("an SDK under DOTNET_ROOT");
    let bytes = std::fs::read(sdk.join("Microsoft.Build.dll")).expect("read Microsoft.Build.dll");
    let renamed = patched(&bytes, b"\0.ctor\0", b"\0.ctos\0");
    assert!(
        matches!(assembly_file_version(&renamed), Ok(None)),
        "a constructor reference named otherwise"
    );
    // The blob of `instance void (string)`: its length, `HASTHIS`, one
    // parameter, `void`, `string`.
    let made_static = patched(&bytes, &[4, 0x20, 1, 1, 0x0e], &[4, 0x00, 1, 1, 0x0e]);
    assert!(
        matches!(assembly_file_version(&made_static), Ok(None)),
        "a static constructor signature"
    );
}

/// `System.Private.CoreLib` defines `AssemblyFileVersionAttribute` itself, and
/// its own assembly attribute is of that local type: whether it is the type
/// reflection looks for is not established here, so it reads none, though the
/// version resource carries a file version.
#[test]
fn the_core_library_establishes_no_file_version() {
    let root = std::env::var_os("DOTNET_ROOT")
        .map(PathBuf::from)
        .expect("DOTNET_ROOT unset — run under `nix develop`");
    let runtimes: Vec<PathBuf> =
        std::fs::read_dir(root.join("shared").join("Microsoft.NETCore.App"))
            .expect("DOTNET_ROOT has a shared runtime")
            .map(|entry| entry.expect("list the runtimes").path())
            .collect();
    assert!(!runtimes.is_empty(), "no runtime under DOTNET_ROOT");
    for runtime in runtimes {
        let dll = runtime.join("System.Private.CoreLib.dll");
        let bytes = std::fs::read(&dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
        assert!(
            version_string(&bytes, "FileVersion").is_some(),
            "{dll:?} carries a file version"
        );
        assert!(
            matches!(assembly_file_version(&bytes), Ok(None)),
            "{dll:?}: {:?}",
            assembly_file_version(&bytes)
        );
    }
}
