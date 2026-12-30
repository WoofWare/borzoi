//! NuGet packages that a test makes for a feed of its own.

use std::path::Path;

/// The content types part of a package. NuGet reads only that there is one.
const CONTENT_TYPES: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><Types \
     xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
     <Default Extension=\"nuspec\" ContentType=\"application/octet\"/>\
     <Default Extension=\"props\" ContentType=\"application/octet\"/>\
     <Default Extension=\"targets\" ContentType=\"application/octet\"/></Types>";

/// Put in the feed `feed`, a directory, the package `id` at `version`, which depends
/// on nothing and holds `files`: each one's path in it, with its text.
pub fn write_package(feed: &Path, id: &str, version: &str, files: &[(String, String)]) {
    let nuspec = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <package xmlns=\"http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd\"><metadata>\
         <id>{id}</id><version>{version}</version><authors>borzoi</authors>\
         <description>A test's.</description></metadata></package>"
    );
    let nuspec_name = format!("{id}.nuspec");
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
        (&nuspec_name, nuspec.as_bytes()),
    ];
    entries.extend(
        files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_bytes())),
    );
    std::fs::create_dir_all(feed).expect("the feed's directory");
    let name = format!("{}.{version}.nupkg", id.to_ascii_lowercase());
    std::fs::write(feed.join(name), stored_zip(&entries)).expect("the package is written");
}

/// A zip archive of `entries`, stored without compression: what a `.nupkg`
/// is, made without a zip library.
pub fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let (crc, size, offset) = (crc32(data), data.len() as u32, out.len() as u32);
        let name_len = name.len() as u16;
        // Version 2.0, UTF-8 names, stored, 1980-01-01.
        let common = |buf: &mut Vec<u8>| {
            for field in [20u16, 0x0800, 0, 0, 0x21] {
                buf.extend(field.to_le_bytes());
            }
            for field in [crc, size, size] {
                buf.extend(field.to_le_bytes());
            }
            buf.extend(name_len.to_le_bytes());
            buf.extend(0u16.to_le_bytes());
        };
        out.extend(0x0403_4b50u32.to_le_bytes());
        common(&mut out);
        out.extend(name.as_bytes());
        out.extend(*data);
        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        common(&mut central);
        for field in [0u16, 0, 0] {
            central.extend(field.to_le_bytes());
        }
        central.extend(0u32.to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (count, start, size) = (entries.len() as u16, out.len() as u32, central.len() as u32);
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    for field in [0u16, 0, count, count] {
        out.extend(field.to_le_bytes());
    }
    out.extend(size.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}
