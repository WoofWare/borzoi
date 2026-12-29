//! Build a portable PDB and a matching debug directory in memory for a test.
//! Give [`portable_pdb`] and [`pe_naming_pdb`] the same ID to simulate a match.
//! Use different IDs to simulate a stale `.pdb` file left over from another build.
//!
//! ```
//! use borzoi_assembly::pdb::{PortablePdb, codeview_pdb_reference};
//! use borzoi_assembly::test_support::debug_file::{
//!     WrittenDocument, pe_naming_pdb, portable_pdb, sha256_of,
//! };
//!
//! # fn main() -> Result<(), borzoi_assembly::pdb::PdbError> {
//! let id = [1; 20];
//! let source = b"module Orders";
//! let file = WrittenDocument {
//!     name: "src/Orders.fs".into(),
//!     checksum: Some(sha256_of(source)),
//! };
//! let bytes = portable_pdb(id, &[file]);
//! let pdb = PortablePdb::read(&bytes)?;
//! let image = pe_naming_pdb("Orders.pdb", id);
//! let reference = codeview_pdb_reference(&image)?.unwrap();
//! assert_eq!(reference.id, pdb.id());
//! assert_eq!(pdb.document_name(1)?, "src/Orders.fs");
//! assert!(pdb.document_checksum(1)?.unwrap().is_checksum_of(source));
//! # Ok(())
//! # }
//! ```
//!
//! The image has just enough information to read the debug directory.
//! An assembly reader will reject it because it has no managed metadata.

use crate::pdb::SourceChecksum;

/// One source file to list in a test PDB, with an optional checksum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenDocument {
    pub name: String,
    pub checksum: Option<SourceChecksum>,
}

/// The SHA-256 checksum of `bytes`, as a build records it.
pub fn sha256_of(bytes: &[u8]) -> SourceChecksum {
    use sha2::Digest as _;
    SourceChecksum::Sha256(sha2::Sha256::digest(bytes).into())
}

/// The SHA-1 checksum of `bytes`, as a build under
/// `PdbChecksumAlgorithm=SHA1` records it.
pub fn sha1_of(bytes: &[u8]) -> SourceChecksum {
    use sha1::Digest as _;
    SourceChecksum::Sha1(sha1::Sha1::digest(bytes).into())
}

/// `SHA1`'s and `SHA256`'s hash-algorithm GUIDs, in `#GUID` byte order.
const GUIDS: [[u8; 16]; 2] = [
    [
        0xec, 0x16, 0x18, 0xff, 0x5e, 0xaa, 0x10, 0x4d, 0x87, 0xf7, 0x6f, 0x49, 0x63, 0x83, 0x34,
        0x60,
    ],
    [
        0x0f, 0xd0, 0x29, 0x88, 0xb8, 0x11, 0x13, 0x42, 0x87, 0x8b, 0x77, 0x0e, 0x85, 0x97, 0xac,
        0x16,
    ],
];

/// `value` as an ECMA-335 II.23.2 compressed unsigned integer.
fn compressed(value: u32) -> Vec<u8> {
    match value {
        0..0x80 => vec![value as u8],
        0x80..0x4000 => (0x8000 | value as u16).to_be_bytes().to_vec(),
        _ => {
            assert!(value < 0x2000_0000, "a compressed integer holds 29 bits");
            (0xC000_0000 | value).to_be_bytes().to_vec()
        }
    }
}

/// A `#Blob` heap under construction, its empty blob at index 0.
struct Blobs(Vec<u8>);

impl Blobs {
    fn add(&mut self, bytes: &[u8]) -> u32 {
        if bytes.is_empty() {
            return 0;
        }
        let index = u32::try_from(self.0.len()).expect("a blob heap under 4 GiB");
        self.0
            .extend(compressed(u32::try_from(bytes.len()).expect("a blob")));
        self.0.extend_from_slice(bytes);
        index
    }
}

/// `bytes` padded with NULs to a multiple of four.
fn padded(mut bytes: Vec<u8>) -> Vec<u8> {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
    bytes
}

/// Write the documents to a portable PDB in the order supplied.
/// Document 1 is the first entry. Separate path components with `/`.
pub fn portable_pdb(id: [u8; 20], documents: &[WrittenDocument]) -> Vec<u8> {
    let mut blobs = Blobs(vec![0]);
    let rows: Vec<(u32, u32, u32)> = documents
        .iter()
        .map(|document| {
            let mut name = vec![b'/'];
            for part in document.name.split('/') {
                name.extend(compressed(blobs.add(part.as_bytes())));
            }
            let name = blobs.add(&name);
            let (guid, hash) = match &document.checksum {
                None => (0, 0),
                Some(SourceChecksum::Sha1(hash)) => (1, blobs.add(hash)),
                Some(SourceChecksum::Sha256(hash)) => (2, blobs.add(hash)),
            };
            (name, guid, hash)
        })
        .collect();
    let wide_blobs = blobs.0.len() >= 0x1_0000;
    let blob_index = |index: u32| -> Vec<u8> {
        if wide_blobs {
            index.to_le_bytes().to_vec()
        } else {
            u16::try_from(index)
                .expect("a narrow blob index")
                .to_le_bytes()
                .to_vec()
        }
    };

    let mut tables = Vec::new();
    tables.extend(0u32.to_le_bytes()); // Reserved
    tables.extend([2, 0]); // Major, Minor
    tables.push(if wide_blobs { 0x04 } else { 0 }); // HeapSizes
    tables.push(1); // Reserved
    tables.extend((1u64 << 0x30).to_le_bytes()); // Valid: Document alone
    tables.extend(0u64.to_le_bytes()); // Sorted
    tables.extend(
        u32::try_from(rows.len())
            .expect("a row count")
            .to_le_bytes(),
    );
    for (name, guid, hash) in rows {
        tables.extend(blob_index(name));
        tables.extend((guid as u16).to_le_bytes());
        tables.extend(blob_index(hash));
        tables.extend(0u16.to_le_bytes()); // Language
    }

    let mut pdb = Vec::new();
    pdb.extend(id);
    pdb.extend(0u32.to_le_bytes()); // EntryPoint
    pdb.extend(0u64.to_le_bytes()); // ReferencedTypeSystemTables

    let streams: [(&[u8], Vec<u8>); 5] = [
        (b"#Pdb", padded(pdb)),
        (b"#~", padded(tables)),
        (b"#Strings", vec![0; 4]),
        (b"#Blob", padded(blobs.0)),
        (b"#GUID", GUIDS.concat()),
    ];
    // ECMA-335 II.24.2.1: the version string is NUL-terminated, then padded
    // to four bytes, as the SDK writes it (twelve bytes).
    let version = padded(b"PDB v1.0\0".to_vec());
    let headers_len: usize = streams
        .iter()
        .map(|(name, _)| 8 + padded([*name, b"\0"].concat()).len())
        .sum();
    let mut offset = 16 + version.len() + 4 + headers_len;
    let mut image = Vec::new();
    image.extend(0x424A_5342u32.to_le_bytes()); // BSJB
    image.extend(1u16.to_le_bytes());
    image.extend(1u16.to_le_bytes());
    image.extend(0u32.to_le_bytes());
    image.extend(
        u32::try_from(version.len())
            .expect("a version length")
            .to_le_bytes(),
    );
    image.extend(&version);
    image.extend(0u16.to_le_bytes()); // Flags
    image.extend((streams.len() as u16).to_le_bytes());
    for (name, body) in &streams {
        image.extend(u32::try_from(offset).expect("an offset").to_le_bytes());
        image.extend(u32::try_from(body.len()).expect("a size").to_le_bytes());
        image.extend(padded([*name, b"\0"].concat()));
        offset += body.len();
    }
    for (_, body) in &streams {
        image.extend(body);
    }
    image
}

/// A minimal PE32 image whose one debug-directory entry is a CodeView
/// (`RSDS`) record naming `pdb_path` and carrying `id`: its first 16 bytes
/// the record's GUID, its last 4 the entry's stamp.
pub fn pe_naming_pdb(pdb_path: &str, id: [u8; 20]) -> Vec<u8> {
    const OPTIONAL_HEADER: usize = 224;
    const SECTION_RVA: u32 = 0x2000;
    const SECTION_FILE: usize = 0x200;
    const ENTRY: usize = 28;

    let mut record = b"RSDS".to_vec();
    record.extend(&id[..16]);
    record.extend(1u32.to_le_bytes()); // Age
    record.extend(pdb_path.as_bytes());
    record.push(0);

    let mut section = Vec::new();
    section.extend(0u32.to_le_bytes()); // Characteristics
    section.extend(&id[16..]); // TimeDateStamp
    section.extend(0x0100u16.to_le_bytes()); // MajorVersion
    section.extend(0x504Du16.to_le_bytes()); // MinorVersion
    section.extend(2u32.to_le_bytes()); // Type: CodeView
    section.extend(u32::try_from(record.len()).expect("a record").to_le_bytes());
    section.extend((SECTION_RVA + ENTRY as u32).to_le_bytes()); // AddressOfRawData
    section.extend(
        u32::try_from(SECTION_FILE + ENTRY)
            .expect("an offset")
            .to_le_bytes(),
    );
    section.extend(&record);
    let section = padded(section);

    let mut image = vec![0u8; 0x40];
    image[..2].copy_from_slice(b"MZ");
    image[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    image.extend(b"PE\0\0");
    image.extend(0x014Cu16.to_le_bytes()); // Machine
    image.extend(1u16.to_le_bytes()); // NumberOfSections
    image.extend([0; 12]); // TimeDateStamp, PointerToSymbolTable, NumberOfSymbols
    image.extend((OPTIONAL_HEADER as u16).to_le_bytes());
    image.extend(0x2102u16.to_le_bytes()); // Characteristics: a DLL
    let mut optional = vec![0u8; OPTIONAL_HEADER];
    optional[..2].copy_from_slice(&0x10Bu16.to_le_bytes()); // PE32
    // NumberOfRvaAndSizes: the sixteen data directories PE32 defines.
    optional[92..96].copy_from_slice(&16u32.to_le_bytes());
    // Data directory 6, Debug: one entry.
    optional[96 + 6 * 8..96 + 6 * 8 + 4].copy_from_slice(&SECTION_RVA.to_le_bytes());
    optional[96 + 6 * 8 + 4..96 + 7 * 8].copy_from_slice(&(ENTRY as u32).to_le_bytes());
    image.extend(optional);
    let size = u32::try_from(section.len()).expect("a section");
    image.extend(b".text\0\0\0");
    image.extend(size.to_le_bytes()); // VirtualSize
    image.extend(SECTION_RVA.to_le_bytes()); // VirtualAddress
    image.extend(size.to_le_bytes()); // SizeOfRawData
    image.extend(
        u32::try_from(SECTION_FILE)
            .expect("an offset")
            .to_le_bytes(),
    );
    image.extend([0; 16]);
    image.resize(SECTION_FILE, 0);
    image.extend(section);
    image
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdb::{PortablePdb, codeview_pdb_reference, embedded_portable_pdb};

    fn id(seed: u8) -> [u8; 20] {
        std::array::from_fn(|i| seed.wrapping_add(i as u8))
    }

    #[test]
    fn a_written_debug_file_reads_back_as_written() {
        let documents = vec![
            WrittenDocument {
                name: "/work/Lib/Lib.fs".to_string(),
                checksum: Some(sha256_of(b"module Lib\n")),
            },
            WrittenDocument {
                name: "/work/Lib/unknown".to_string(),
                checksum: None,
            },
            WrittenDocument {
                name: "C:\\w\\Lib\\Sig.fsi".to_string(),
                checksum: Some(sha1_of(b"module Sig\n")),
            },
            WrittenDocument {
                name: "/work/Lib/Sub dir \u{e9}//x.fs".to_string(),
                checksum: Some(sha256_of(b"")),
            },
        ];
        let image = portable_pdb(id(7), &documents);
        let pdb = PortablePdb::read(&image).expect("the written debug file reads");
        assert_eq!(pdb.id(), id(7));
        assert_eq!(pdb.document_count(), documents.len() as u32);
        for (rid, document) in (1..).zip(&documents) {
            assert_eq!(pdb.document_name(rid).unwrap(), document.name);
            assert_eq!(pdb.document_checksum(rid).unwrap(), document.checksum);
        }
    }

    #[test]
    fn a_debug_file_past_64_kib_of_blobs_reads_back() {
        let documents: Vec<WrittenDocument> = (0..2000)
            .map(|i| WrittenDocument {
                name: format!("/work/{}/{i}.fs", "d".repeat(40)),
                checksum: Some(sha256_of(&i.to_string().into_bytes())),
            })
            .collect();
        let image = portable_pdb(id(1), &documents);
        let pdb = PortablePdb::read(&image).expect("the written debug file reads");
        for (rid, document) in (1..).zip(&documents) {
            assert_eq!(pdb.document_name(rid).unwrap(), document.name);
            assert_eq!(pdb.document_checksum(rid).unwrap(), document.checksum);
        }
    }

    #[test]
    fn a_written_pe_names_its_debug_file() {
        let pe = pe_naming_pdb("/work/Lib/obj/Lib.pdb", id(3));
        let reference = codeview_pdb_reference(&pe)
            .expect("the PE's debug directory reads")
            .expect("it has a CodeView entry");
        assert_eq!(reference.path, "/work/Lib/obj/Lib.pdb");
        assert_eq!(reference.file_name(), Some("Lib.pdb"));
        assert_eq!(reference.id, id(3));
        assert!(embedded_portable_pdb(&pe).unwrap().is_none());
    }
}
