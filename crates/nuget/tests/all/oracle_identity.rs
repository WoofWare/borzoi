//! The oracle's `restore` op runs the devshell SDK's own NuGet.
//!
//! Every resolver verdict `resolver_diff` establishes is a claim about one NuGet
//! build, and the one that matters is the build `dotnet restore` would run: a
//! NuGet release can change resolution while reading the same dependency-graph
//! spec (`docs/nuget-dgspec-boundary-plan.md`, *Per-SDK drift*). The SDKs
//! bundle unpublished release-candidate builds, so no package reference can
//! stand in for them; the oracle loads NuGet from the SDK directory instead
//! (see `tools/nuget-oracle/Program.fs`). This pins that it does.
//!
//! The expected identity is read here, from the file, without the oracle's
//! help: the path is the `NuGet.Commands.dll` of [`common::sdk_dir`], and the
//! informational version is the `ProductVersion` entry of that DLL's Win32
//! version resource, which the .NET build stamps with the same string as the
//! `AssemblyInformationalVersion` attribute the oracle reports.
//!
//! [`common::sdk_dir`] is also the directory `Oracle::spawn` hands the oracle,
//! so what this pins is that the oracle loads NuGet from the SDK directory it
//! is given, not from a package build or another copy. Which SDK that
//! directory is, `sdk_dir` decides from `dotnet --version` and
//! `dotnet --list-sdks`; this test does not check that choice.

use std::path::Path;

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

/// The value of the `ProductVersion` string in a PE file's version resource.
fn product_version(dll: &Path) -> String {
    let bytes = crate::common::host_fs::read(dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
    product_version_of(&bytes).unwrap_or_else(|e| panic!("{dll:?}: {e}"))
}

/// [`product_version`] of a PE image's bytes, or why it has none.
fn product_version_of(image: &[u8]) -> Result<String, String> {
    resource_table(image).and_then(product_version_in)
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, String> {
    bytes
        .get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| format!("truncated PE: no u16 at {at:#x}"))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| format!("truncated PE: no u32 at {at:#x}"))
}

/// The bytes of a PE file's resource table, where its version resource lives.
///
/// The table is located by the optional header's data directory, not by a
/// section name: the SDK's ReadyToRun DLLs have no `.rsrc` section and keep
/// their resources in `.text`. `e_lfanew` (at `0x3C`) locates the `PE\0\0`
/// signature; the COFF header after it gives the section count (offset 2) and
/// the optional header's size (offset 16). The optional header's magic is
/// `0x10B` (PE32, data directories at offset 96) or `0x20B` (PE32+, at 112),
/// preceded by their count; the resource table is directory 2, an RVA and a
/// size. The section table follows the optional header; each 40-byte entry
/// holds `VirtualAddress` (offset 12), `SizeOfRawData` (16) and
/// `PointerToRawData` (20), which map the RVA to a file offset.
fn resource_table(bytes: &[u8]) -> Result<&[u8], String> {
    let pe = u32_at(bytes, 0x3C)? as usize;
    if bytes.get(pe..pe + 4) != Some(b"PE\0\0".as_slice()) {
        return Err(format!("no PE signature at {pe:#x}"));
    }
    let coff = pe + 4;
    let sections = usize::from(u16_at(bytes, coff + 2)?);
    let optional = coff + 20;
    let table = optional + usize::from(u16_at(bytes, coff + 16)?);
    let directories = match u16_at(bytes, optional)? {
        0x10B => optional + 96,
        0x20B => optional + 112,
        magic => return Err(format!("unknown optional-header magic {magic:#x}")),
    };
    if u32_at(bytes, directories - 4)? < 3 {
        return Err("no resource data directory".to_owned());
    }
    let rva = u32_at(bytes, directories + 16)? as usize;
    let size = u32_at(bytes, directories + 20)? as usize;
    if size == 0 {
        return Err("empty resource data directory".to_owned());
    }
    if !rva.is_multiple_of(4) {
        return Err(format!("resource table at unaligned RVA {rva:#x}"));
    }
    for index in 0..sections {
        let header = table + 40 * index;
        let address = u32_at(bytes, header + 12)? as usize;
        let raw_size = u32_at(bytes, header + 16)? as usize;
        let raw = u32_at(bytes, header + 20)? as usize;
        if address <= rva && rva + size <= address + raw_size {
            let start = raw + (rva - address);
            return bytes
                .get(start..start + size)
                .ok_or_else(|| format!("truncated PE: resource table at {start:#x}+{size:#x}"));
        }
    }
    Err(format!(
        "no section holds the resource table at RVA {rva:#x}+{size:#x}"
    ))
}

/// The value of the `ProductVersion` string in a resource table, or why there
/// is not exactly one.
///
/// A `StringFileInfo` entry is `{wLength, wValueLength, wType}` (three `u16`s),
/// the key as NUL-terminated UTF-16LE, padding to a 32-bit boundary, then the
/// value as NUL-terminated UTF-16LE. `rsrc` starts at a 32-bit-aligned RVA
/// (see [`resource_table`]), so the padding is computed from the offset within
/// it. An error unless the key occurs exactly once, or if the value has no
/// terminator or is not UTF-16.
fn product_version_in(rsrc: &[u8]) -> Result<String, String> {
    let key: Vec<u8> = "ProductVersion\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let hits: Vec<usize> = rsrc
        .windows(key.len())
        .enumerate()
        .filter(|(_, window)| *window == key.as_slice())
        .map(|(offset, _)| offset)
        .collect();
    let [hit] = hits.as_slice() else {
        return Err(format!(
            "expected one ProductVersion entry in .rsrc, found {}",
            hits.len()
        ));
    };
    let value_start = (hit + key.len()).next_multiple_of(4);
    let units: Vec<u16> = rsrc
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

/// A version-resource string entry at `offset` in a zeroed buffer: the key,
/// the padding [`product_version_in`] computes, then `value`.
fn resource_with_entry(offset: usize, value: &str) -> Vec<u8> {
    let key = utf16z("ProductVersion");
    let value_start = (offset + key.len()).next_multiple_of(4);
    let value = utf16z(value);
    let mut rsrc = vec![0xAAu8; value_start + value.len() + 4];
    rsrc[offset..offset + key.len()].copy_from_slice(&key);
    rsrc[offset + key.len()..value_start].fill(0);
    rsrc[value_start..value_start + value.len()].copy_from_slice(&value);
    rsrc
}

/// The key is 30 bytes, so an entry at a 32-bit-aligned offset needs two
/// padding bytes and one at an offset 2 past alignment needs none: both
/// sides of the padding computation, and the value read up to its NUL.
#[test]
fn product_version_reads_the_value_after_the_padding() {
    for offset in [0, 2, 4, 6] {
        let rsrc = resource_with_entry(offset, "10.0.401-rtm+e34a38d2ae");
        assert_eq!(
            product_version_in(&rsrc),
            Ok("10.0.401-rtm+e34a38d2ae".to_owned()),
            "entry at {offset}"
        );
    }
}

/// No entry, two entries, and a value with no terminator are each an error,
/// not the first match or a truncated read.
#[test]
fn product_version_refuses_all_but_one_terminated_entry() {
    let one = resource_with_entry(4, "1.0");
    let found = |rsrc: &[u8]| product_version_in(rsrc).map_err(|e| e.contains("found"));

    assert_eq!(found(&one[..4]), Err(true), "no entry");
    let mut two = one.clone();
    two.extend_from_slice(&one);
    assert_eq!(found(&two), Err(true), "two entries");

    let unterminated = &one[..one.len() - 6];
    assert_eq!(
        product_version_in(unterminated),
        Err("ProductVersion value has no NUL terminator".to_owned())
    );
}

/// A minimal PE image: the optional header `magic` (`0x10B` or `0x20B`) with
/// its sixteen data directories, and one section per entry of `sections`, the
/// `i`th at RVA `0x1000 * (i + 1)` and at its own 512-byte-aligned file
/// offset. The resource directory is `(rva, size)`.
fn pe_image(magic: u16, sections: &[&[u8]], resource: (u32, u32)) -> Vec<u8> {
    let pe = 0x80usize;
    let optional = pe + 24;
    let (optional_size, directories) = match magic {
        0x10B => (224u16, optional + 96),
        0x20B => (240, optional + 112),
        _ => unreachable!("a PE32 or PE32+ image"),
    };
    let table = optional + usize::from(optional_size);
    let mut image = vec![0u8; (table + 40 * sections.len()).next_multiple_of(512)];
    fn put(image: &mut [u8], at: usize, bytes: &[u8]) {
        image[at..at + bytes.len()].copy_from_slice(bytes);
    }
    put(&mut image, 0x3C, &u32::try_from(pe).unwrap().to_le_bytes());
    put(&mut image, pe, b"PE\0\0");
    let count = u16::try_from(sections.len()).unwrap();
    put(&mut image, pe + 6, &count.to_le_bytes());
    put(&mut image, pe + 20, &optional_size.to_le_bytes());
    put(&mut image, optional, &magic.to_le_bytes());
    put(&mut image, directories - 4, &16u32.to_le_bytes());
    put(&mut image, directories + 16, &resource.0.to_le_bytes());
    put(&mut image, directories + 20, &resource.1.to_le_bytes());
    for (index, data) in sections.iter().enumerate() {
        let header = table + 40 * index;
        let address = 0x1000 * (u32::try_from(index).unwrap() + 1);
        let pointer = u32::try_from(image.len()).unwrap();
        let size = u32::try_from(data.len()).unwrap();
        put(&mut image, header, b".text\0\0\0");
        put(&mut image, header + 12, &address.to_le_bytes());
        put(&mut image, header + 16, &size.to_le_bytes());
        put(&mut image, header + 20, &pointer.to_le_bytes());
        image.extend_from_slice(data);
        image.resize(image.len().next_multiple_of(512), 0);
    }
    image
}

/// The entry is read from the resource table the data directory names and
/// nowhere else, in PE32 and PE32+ images: whichever section holds the table,
/// at whatever offset in it, an entry in another section or past the table's
/// end in the same section is not seen.
#[test]
fn product_version_reads_only_the_resource_table() {
    let table = resource_with_entry(0, "10.0.401");
    let size = u32::try_from(table.len()).unwrap();
    let decoy = resource_with_entry(0, "9.9.9");
    for magic in [0x10B, 0x20B] {
        for (section, offset) in [(0u32, 0u32), (0, 0x40), (1, 0), (1, 0x40)] {
            let mut holder = vec![0x55u8; offset as usize];
            holder.extend_from_slice(&table);
            holder.extend_from_slice(&decoy);
            let sections: [&[u8]; 2] = if section == 0 {
                [&holder, &decoy]
            } else {
                [&decoy, &holder]
            };
            let rva = 0x1000 * (section + 1) + offset;
            let image = pe_image(magic, &sections, (rva, size));
            assert_eq!(
                product_version_of(&image),
                Ok("10.0.401".to_owned()),
                "magic {magic:#x}, table in section {section} at {offset:#x}"
            );
        }

        let filler = [0x55u8; 64];
        let elsewhere = pe_image(magic, &[&filler, &decoy], (0x1000, 64));
        assert!(
            product_version_of(&elsewhere).is_err_and(|e| e.contains("found 0")),
            "magic {magic:#x}: a key outside the resource table is not its entry"
        );
    }
}

/// A resource directory the image cannot back is an error, not a read of
/// whatever bytes sit there.
#[test]
fn resource_table_refuses_a_directory_it_cannot_map() {
    let table = resource_with_entry(0, "10.0.401");
    let size = u32::try_from(table.len()).unwrap();
    let error = |image: Vec<u8>| resource_table(&image).map(<[u8]>::len).unwrap_err();

    assert!(error(pe_image(0x20B, &[&table], (0x2000, size))).starts_with("no section holds"));
    assert!(error(pe_image(0x20B, &[&table], (0x1000, size + 1))).starts_with("no section holds"));
    assert!(error(pe_image(0x20B, &[&table], (0x1002, 4))).contains("unaligned"));
    assert!(error(pe_image(0x20B, &[&table], (0x1000, 0))).contains("empty"));
    let mut unknown = pe_image(0x20B, &[&table], (0x1000, size));
    unknown[0x80 + 24] = 0x0C;
    assert!(error(unknown).contains("magic"));
}

#[test]
fn restore_runs_the_devshell_sdks_nuget_commands() {
    let expected_path = sdk_dir().join("NuGet.Commands.dll");
    let expected_version = product_version(&expected_path);
    let mut oracle = Oracle::spawn();

    for engine in ["legacy", "default"] {
        let response = oracle.request(&restore_request(engine));
        assert_eq!(response["resolved"], json!(true), "{engine}: {response}");
        assert_eq!(
            response["packages"],
            json!([{ "id": "a", "version": "1.0.0" }]),
            "{engine}: the restore resolved the one direct reference: {response}"
        );
        let identity = &response["nugetCommands"];
        let path = identity["path"]
            .as_str()
            .unwrap_or_else(|| panic!("{engine}: no nugetCommands.path in {response}"));
        assert_eq!(
            std::fs::canonicalize(path).expect("canonicalise the reported path"),
            std::fs::canonicalize(&expected_path).expect("canonicalise the SDK's path"),
            "{engine}: the oracle ran a NuGet.Commands other than the SDK's",
        );
        assert_eq!(
            identity["informationalVersion"].as_str(),
            Some(expected_version.as_str()),
            "{engine}: reported identity differs from {expected_path:?}'s",
        );
    }
}
