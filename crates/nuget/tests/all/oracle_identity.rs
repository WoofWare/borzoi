//! Check that each installed .NET SDK runs its own copy of NuGet in our tests.
//!
//! Two SDKs may read the same restore graph and choose different package
//! versions. For each SDK we ask the oracle to restore a package under both
//! dependency resolvers. We compare the reported path and version of
//! `NuGet.Commands.dll` with the file in that SDK's directory.
//!
//! We also check the SDK selected by [`common::sdk_dir`]. These tests check
//! which library ran a successful restore. The tests in `resolver_diff`
//! check the choice of resolver.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::common::{Oracle, sdk_dir};

/// Ask the resolver to restore a project with one direct dependency.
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

/// Read the value of the DLL's `ProductVersion` entry. Return an error if
/// the key is missing or repeated, or if the value isn't a NUL-terminated
/// UTF-16 string.
fn product_version_in(bytes: &[u8]) -> Result<String, String> {
    // The SDK stamps ProductVersion with the informational version the
    // oracle reports. Search for the unique key in the whole DLL. The
    // version resource aligns its UTF-16LE value to a four-byte boundary
    // after the key's terminator, so we can compute padding from the offset.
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

/// The key `ProductVersion` and its NUL as UTF-16LE, spelled out byte by byte
/// rather than through [`utf16z`], which the reader uses.
const KEY_LE: &[u8; 30] = b"P\0r\0o\0d\0u\0c\0t\0V\0e\0r\0s\0i\0o\0n\0\0\0";

/// Build a version resource entry at `offset`. Include text after the first
/// terminator so the test can detect a reader that goes too far.
fn file_with_entry(offset: usize, value: &[u16]) -> Vec<u8> {
    let value_start = (offset + KEY_LE.len()).next_multiple_of(4);
    let value: Vec<u8> = value
        .iter()
        .chain(&[0, u16::from(b'A'), 0])
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let mut file = vec![0xAAu8; value_start + value.len()];
    file[offset..offset + KEY_LE.len()].copy_from_slice(KEY_LE);
    file[offset + KEY_LE.len()..value_start].fill(0);
    file[value_start..].copy_from_slice(&value);
    file
}

/// The key is 30 bytes, so an entry at a 32-bit-aligned offset needs two
/// padding bytes and one at an offset 2 past alignment needs none: both sides
/// of the padding computation. The value holds U+0100, whose low byte is zero,
/// and U+1F600, a surrogate pair, so it is decoded as UTF-16LE text rather than
/// byte by byte or unit by unit; it ends at its NUL, not at a later one. An
/// empty value is read as empty.
#[test]
fn product_version_reads_the_value_after_the_padding() {
    for value in ["10.0.401-\u{100}\u{1F600}+e34a38d2ae", ""] {
        let units: Vec<u16> = value.encode_utf16().collect();
        for offset in [0, 2, 4, 6] {
            assert_eq!(
                product_version_in(&file_with_entry(offset, &units)),
                Ok(value.to_owned()),
                "{value:?} at {offset}"
            );
        }
    }
}

/// No entry, two entries (even at an odd offset), a value with no terminator
/// (whether the file ends inside the value or before the padding) and a value
/// that is not UTF-16 are each an error naming its cause, not the first match,
/// a panic, a truncated read or a lossy decoding.
#[test]
fn product_version_refuses_all_but_one_terminated_utf16_entry() {
    let one = file_with_entry(4, &"1.0".encode_utf16().collect::<Vec<_>>());
    assert_eq!(
        product_version_in(&one[..4]),
        Err("expected one ProductVersion entry, found 0".to_owned())
    );
    for gap in [0, 1] {
        let two = [one.as_slice(), &vec![0xAA; gap], &one].concat();
        assert_eq!(
            product_version_in(&two),
            Err("expected one ProductVersion entry, found 2".to_owned()),
            "second key {gap} bytes after the first entry"
        );
    }
    let terminator = 4 + KEY_LE.len() + 2 + 6;
    for (end, place) in [
        (terminator, "inside the value"),
        (4 + KEY_LE.len(), "at the key's end"),
    ] {
        assert_eq!(
            product_version_in(&one[..end]),
            Err("ProductVersion value has no NUL terminator".to_owned()),
            "file ending {place}"
        );
    }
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

/// Restore under each engine through `oracle`, and require the
/// `NuGet.Commands` that ran to be `sdk`'s, by path and informational version.
/// Returns that version.
fn assert_runs_sdk(oracle: &mut Oracle, sdk: &Path, label: &str) -> String {
    let expected_path = sdk.join("NuGet.Commands.dll");
    let expected_version = product_version(&expected_path);
    for engine in ["legacy", "default"] {
        let response = oracle.request(&restore_request(engine));
        assert_eq!(
            response["resolved"],
            json!(true),
            "{label} {engine}: {response}"
        );
        assert_eq!(
            response["packages"],
            json!([{ "id": "a", "version": "1.0.0" }]),
            "{label} {engine}: the restore resolved the one direct reference: {response}"
        );
        let identity = &response["nugetCommands"];
        let path = identity["path"]
            .as_str()
            .unwrap_or_else(|| panic!("{label} {engine}: no nugetCommands.path in {response}"));
        assert_eq!(
            std::fs::canonicalize(path).expect("canonicalise the reported path"),
            std::fs::canonicalize(&expected_path).expect("canonicalise the SDK's path"),
            "{label} {engine}: the oracle ran a NuGet.Commands other than {sdk:?}'s",
        );
        assert_eq!(
            identity["informationalVersion"].as_str(),
            Some(expected_version.as_str()),
            "{label} {engine}: reported identity differs from {expected_path:?}'s",
        );
    }
    expected_version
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
        let label = format!("Oracle::spawn_on({sdk:?})");
        versions.push(assert_runs_sdk(
            &mut Oracle::spawn_on(sdk, &[]),
            sdk,
            &label,
        ));
    }
    assert_runs_sdk(&mut Oracle::spawn(), sdk_dir(), "Oracle::spawn()");
    versions.sort();
    versions.dedup();
    assert_eq!(
        versions.len(),
        sdks.len(),
        "each SDK's NuGet.Commands has its own informational version, so the \
         version comparison tells them apart: {versions:?}"
    );
}
