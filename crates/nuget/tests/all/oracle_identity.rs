//! The oracle's `restore` op runs the NuGet of the SDK it is given.
//!
//! Every resolver verdict `resolver_diff` establishes is a claim about one NuGet
//! build, and the one that matters is the build `dotnet restore` would run: a
//! NuGet release can change resolution while reading the same dependency-graph
//! spec (`docs/nuget-dgspec-boundary-plan.md`, *Per-SDK drift*). The SDKs
//! bundle unpublished release-candidate builds, so no package reference can
//! stand in for them; the oracle loads NuGet from the SDK directory instead
//! (see `tools/nuget-oracle/Program.fs`). This pins that it does, for every SDK
//! the devshell installs, so an oracle that loaded one fixed copy, or the
//! harness passing one fixed directory, would report the wrong DLL for the
//! others.
//!
//! The expected identity is read here, from the file, without the oracle's
//! help: the path is the SDK directory's `NuGet.Commands.dll`, and the
//! informational version is the value of that DLL's one `ProductVersion`
//! string, its Win32 version resource's entry, which the .NET build stamps
//! with the same string as the `AssemblyInformationalVersion` attribute the
//! oracle reports.
//!
//! Which SDK `dotnet restore` runs is [`common::sdk_dir`]'s choice, from
//! `dotnet --version` and `dotnet --list-sdks`; this test requires that
//! directory to be among those it checks, but does not check the choice.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::common::{Oracle, sdk_dir};

/// The smallest restore that runs the resolver: one package, required directly.
fn restore_request(engine: &str) -> serde_json::Value {
    let nuspec = r#"<?xml version="1.0"?>
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
  <metadata>
    <id>A</id>
    <version>1.0.0</version>
    <authors>a</authors>
    <description>d</description>
  </metadata>
</package>
"#;
    json!({
        "op": "restore",
        "engine": engine,
        "framework": "net10.0",
        "packages": [{ "id": "A", "version": "1.0.0", "nuspec": nuspec }],
        "direct": [{ "id": "A", "range": "1.0.0" }],
    })
}

/// The value of the `ProductVersion` string in a DLL's version resource.
fn product_version(dll: &Path) -> String {
    let bytes = crate::common::host_fs::read(dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
    product_version_in(&bytes).unwrap_or_else(|e| panic!("{dll:?}: {e}"))
}

/// The value after the one UTF-16LE `ProductVersion` key in `bytes`, or why
/// there is none.
///
/// The key is searched for in the whole file, not in a parsed resource table:
/// in the DLLs the SDK ships it occurs once, as the version resource's string
/// entry, and a second occurrence anywhere is an error rather than a guess. A
/// `StringFileInfo` entry is `{wLength, wValueLength, wType}` (three `u16`s),
/// the key as NUL-terminated UTF-16LE, padding to a 32-bit boundary, then the
/// value as NUL-terminated UTF-16LE. Resource data is 32-bit aligned in the
/// file, so the padding is computed from the file offset. An error unless the
/// key occurs exactly once, or if the value has no terminator or is not
/// UTF-16.
fn product_version_in(bytes: &[u8]) -> Result<String, String> {
    let key = utf16z("ProductVersion");
    let hits: Vec<usize> = bytes
        .windows(key.len())
        .enumerate()
        .filter(|(_, window)| *window == key.as_slice())
        .map(|(offset, _)| offset)
        .collect();
    let [hit] = hits.as_slice() else {
        return Err(format!(
            "expected one ProductVersion entry, found {}",
            hits.len()
        ));
    };
    let value_start = (hit + key.len()).next_multiple_of(4);
    let units: Vec<u16> = bytes
        .get(value_start..)
        .unwrap_or_default()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect();
    let Some(end) = units.iter().position(|&unit| unit == 0) else {
        return Err("ProductVersion value has no NUL terminator".to_owned());
    };
    String::from_utf16(&units[..end]).map_err(|e| format!("ProductVersion is not UTF-16: {e}"))
}

/// `text` as NUL-terminated UTF-16LE.
fn utf16z(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// A version-resource string entry at `offset` in a buffer of `0xAA` bytes:
/// the key, zero padding to the 32-bit boundary, the UTF-16LE `value` units
/// and their NUL, then four more `0xAA` bytes.
fn file_with_entry(offset: usize, value: &[u16]) -> Vec<u8> {
    let key = utf16z("ProductVersion");
    let value_start = (offset + key.len()).next_multiple_of(4);
    let value: Vec<u8> = value
        .iter()
        .chain(&[0])
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let mut file = vec![0xAAu8; value_start + value.len() + 4];
    file[offset..offset + key.len()].copy_from_slice(&key);
    file[offset + key.len()..value_start].fill(0);
    file[value_start..value_start + value.len()].copy_from_slice(&value);
    file
}

/// The key is 30 bytes, so an entry at a 32-bit-aligned offset needs two
/// padding bytes and one at an offset 2 past alignment needs none: both sides
/// of the padding computation. The value holds U+0100, whose low byte is zero,
/// so it is read as whole little-endian units up to the NUL unit.
#[test]
fn product_version_reads_the_value_after_the_padding() {
    let value = "10.0.401-\u{100}+e34a38d2ae";
    let units: Vec<u16> = value.encode_utf16().collect();
    for offset in [0, 2, 4, 6] {
        assert_eq!(
            product_version_in(&file_with_entry(offset, &units)),
            Ok(value.to_owned()),
            "entry at {offset}"
        );
    }
}

/// No entry, two entries, a value with no terminator and a value that is not
/// UTF-16 are each an error naming its cause, not the first match, a truncated
/// read or a lossy decoding.
#[test]
fn product_version_refuses_all_but_one_terminated_utf16_entry() {
    let one = file_with_entry(4, &"1.0".encode_utf16().collect::<Vec<_>>());
    assert_eq!(
        product_version_in(&one[..4]),
        Err("expected one ProductVersion entry, found 0".to_owned())
    );
    let two = [one.as_slice(), &one].concat();
    assert_eq!(
        product_version_in(&two),
        Err("expected one ProductVersion entry, found 2".to_owned())
    );
    assert_eq!(
        product_version_in(&one[..one.len() - 6]),
        Err("ProductVersion value has no NUL terminator".to_owned())
    );
    let unpaired_surrogate = file_with_entry(4, &[u16::from(b'1'), 0xD800, u16::from(b'0')]);
    assert!(
        product_version_in(&unpaired_surrogate)
            .is_err_and(|e| e.starts_with("ProductVersion is not UTF-16")),
        "an unpaired surrogate is refused"
    );
}

/// Every SDK directory of the devshell's .NET install: the directories beside
/// [`sdk_dir`] that hold a `NuGet.Commands.dll`.
fn installed_sdks() -> Vec<PathBuf> {
    let root = sdk_dir().parent().expect("an SDK directory has a parent");
    let mut sdks: Vec<PathBuf> = std::fs::read_dir(root)
        .unwrap_or_else(|e| panic!("list {root:?}: {e}"))
        .map(|entry| {
            entry
                .unwrap_or_else(|e| panic!("list {root:?}: {e}"))
                .path()
        })
        .filter(|dir| dir.join("NuGet.Commands.dll").is_file())
        .collect();
    sdks.sort();
    sdks
}

#[test]
fn restore_runs_the_given_sdks_nuget_commands() {
    let sdks = installed_sdks();
    assert!(
        sdks.len() >= 2 && sdks.iter().any(|sdk| sdk == sdk_dir()),
        "expected the devshell to install {:?} and at least one other SDK, so that \
         an oracle loading one fixed NuGet fails here; found {sdks:?}",
        sdk_dir()
    );
    let mut versions = Vec::new();
    for sdk in &sdks {
        let expected_path = sdk.join("NuGet.Commands.dll");
        let expected_version = product_version(&expected_path);
        versions.push(expected_version.clone());
        let mut oracle = Oracle::spawn_on(sdk, &[]);

        for engine in ["legacy", "default"] {
            let response = oracle.request(&restore_request(engine));
            assert_eq!(
                response["resolved"],
                json!(true),
                "{sdk:?} {engine}: {response}"
            );
            assert_eq!(
                response["packages"],
                json!([{ "id": "a", "version": "1.0.0" }]),
                "{sdk:?} {engine}: the restore resolved the one direct reference: {response}"
            );
            let identity = &response["nugetCommands"];
            let path = identity["path"]
                .as_str()
                .unwrap_or_else(|| panic!("{sdk:?} {engine}: no nugetCommands.path in {response}"));
            assert_eq!(
                std::fs::canonicalize(path).expect("canonicalise the reported path"),
                std::fs::canonicalize(&expected_path).expect("canonicalise the SDK's path"),
                "{sdk:?} {engine}: the oracle ran a NuGet.Commands other than the SDK's",
            );
            assert_eq!(
                identity["informationalVersion"].as_str(),
                Some(expected_version.as_str()),
                "{sdk:?} {engine}: reported identity differs from {expected_path:?}'s",
            );
        }
    }
    versions.sort();
    versions.dedup();
    assert_eq!(
        versions.len(),
        sdks.len(),
        "each SDK's NuGet.Commands has its own informational version, so the \
         version comparison tells them apart: {versions:?}"
    );
}
