//! The **debug** side of a managed PE: the embedded portable PDB.
//!
//! ECMA-335 metadata (the `reader` module) describes an assembly's *types and
//! members*; a *portable PDB* describes its *source* — which file each method
//! came from, the line/column of each IL offset, and (optionally) the source
//! text itself, embedded. A deterministic .NET build can carry that PDB
//! **inside** the DLL, as an `IMAGE_DEBUG_TYPE_EMBEDDEDPORTABLEPDB` entry in the
//! PE debug directory (a `DeflateStream`-compressed metadata image behind an
//! `MPDB` magic). The shipped `FSharp.Core.dll` does exactly this, with no
//! sidecar `.pdb` anywhere — so reading the embedded image is what makes
//! offline go-to-definition into FSharp.Core source possible.
//!
//! This module locates and inflates that embedded image, returning the raw
//! portable-PDB *metadata image* (a `BSJB`-rooted ECMA-335 container with
//! PDB-specific streams/tables); parsing its tables — `Document`,
//! `MethodDebugInformation` sequence points, embedded source — is built on top
//! ([`PortablePdb`]).
//!
//! Most assemblies (NuGet packages like FsUnit) instead ship a *sidecar*
//! `.pdb`: the DLL's debug directory carries only a CodeView (`RSDS`) pointer to
//! it. [`codeview_pdb_reference`] parses that pointer — the sidecar's file name
//! and the 20-byte id it must match ([`PortablePdb::id`]) — so a caller can find
//! the separate `.pdb` on disk and confirm it belongs to the DLL.

mod metadata;
pub use metadata::{ChecksumsOf, PortablePdb, SequencePoint, SourceChecksum};

use crate::fsharp_resource::{MAX_DEFLATE_OUTPUT_BYTES, decompress_deflate_limited};
use crate::reader::{Cursor, Section, rva_to_slice};

/// A structural failure reading the PE debug directory or the embedded PDB it
/// points at. Absence of an embedded PDB is **not** an error — a perfectly
/// valid PE simply has no such entry — so the locating API returns
/// `Ok(None)` for that case and reserves these variants for malformed input.
#[derive(Debug)]
pub enum PdbError {
    /// The bytes are not a PE image (no `MZ`/`PE` header, or an optional-header
    /// magic this reader doesn't recognise). Distinct from "a valid PE with no
    /// embedded PDB", which is `Ok(None)`.
    NotPortableExecutable,
    /// The PE's debug data directory, or one of its entries, is truncated or
    /// points outside the file.
    MalformedDebugDirectory,
    /// An `EmbeddedPortablePdb` entry was found but its payload is not a
    /// well-formed `MPDB` blob (bad magic, truncated, or the inflated length
    /// disagrees with the declared uncompressed size).
    BadEmbeddedPdb,
    /// The embedded PDB's deflate stream failed to decompress.
    Decompress(std::io::Error),
    /// The portable-PDB metadata image is malformed: a bad `BSJB` root, a
    /// truncated stream header, or a `#~` table-stream header this reader can't
    /// model (e.g. the `ExtraData` flag).
    BadMetadataImage,
    /// A required stream or heap is absent from the portable-PDB image (the
    /// `&'static str` names it, e.g. `"#~"` or `"#Blob"`).
    MissingPdbStream(&'static str),
    /// The portable-PDB `#~` stream marks a non-PDB table present (a portable
    /// PDB carries only tables `0x30..=0x37`); the offending index is carried.
    UnsupportedPdbTable(usize),
    /// A table row index, column span, or heap index falls outside the data it
    /// addresses.
    TableIndexOutOfRange,
    /// A `Document` row's name blob doesn't decode under the portable-PDB
    /// path-compression codec (truncated parts, or non-UTF-8 content).
    MalformedDocumentName,
    /// A `Document` row's checksum names an algorithm other than SHA-1 and
    /// SHA-256, holds a hash of another length than its algorithm's, or holds
    /// a hash with no algorithm.
    MalformedDocumentChecksum,
    /// A method's sequence-points blob is truncated or otherwise doesn't decode
    /// under the portable-PDB sequence-points delta codec.
    MalformedSequencePoints,
    /// A document's `Embedded Source` `CustomDebugInformation` value is
    /// truncated, declares a bad compression format/length, or isn't UTF-8.
    MalformedEmbeddedSource,
    /// The module's `SourceLink` `CustomDebugInformation` value isn't UTF-8 (its
    /// JSON content is otherwise returned verbatim for the caller to parse).
    MalformedSourceLink,
}

impl std::fmt::Display for PdbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PdbError::NotPortableExecutable => write!(f, "not a portable executable"),
            PdbError::MalformedDebugDirectory => write!(f, "malformed PE debug directory"),
            PdbError::BadEmbeddedPdb => write!(f, "malformed embedded portable PDB"),
            PdbError::Decompress(e) => write!(f, "embedded PDB decompression failed: {e}"),
            PdbError::BadMetadataImage => write!(f, "malformed portable-PDB metadata image"),
            PdbError::MissingPdbStream(s) => write!(f, "portable PDB is missing the {s} stream"),
            PdbError::UnsupportedPdbTable(t) => {
                write!(f, "unexpected non-PDB table {t:#x} in the portable PDB")
            }
            PdbError::TableIndexOutOfRange => write!(f, "portable-PDB table index out of range"),
            PdbError::MalformedDocumentName => write!(f, "malformed portable-PDB document name"),
            PdbError::MalformedDocumentChecksum => {
                write!(f, "malformed portable-PDB document checksum")
            }
            PdbError::MalformedSequencePoints => {
                write!(f, "malformed portable-PDB sequence-points blob")
            }
            PdbError::MalformedEmbeddedSource => {
                write!(f, "malformed portable-PDB embedded source")
            }
            PdbError::MalformedSourceLink => write!(f, "malformed portable-PDB SourceLink"),
        }
    }
}

impl std::error::Error for PdbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PdbError::Decompress(e) => Some(e),
            _ => None,
        }
    }
}

/// Index of the Debug data directory within the PE optional header (II/PE).
const DEBUG_DIRECTORY: usize = 6;
/// Size of one `IMAGE_DEBUG_DIRECTORY` entry.
const DEBUG_ENTRY_SIZE: usize = 28;
/// `IMAGE_DEBUG_TYPE_EMBEDDEDPORTABLEPDB`.
const EMBEDDED_PORTABLE_PDB: u32 = 17;
/// `IMAGE_DEBUG_TYPE_CODEVIEW` — the sidecar-PDB pointer (an `RSDS` record
/// naming the `.pdb` and carrying the GUID half of its id).
const CODEVIEW: u32 = 2;
/// Magic prefixing the (compressed) embedded portable-PDB blob.
const MPDB_MAGIC: &[u8] = b"MPDB";
/// Magic prefixing a portable-PDB CodeView (`RSDS`) record.
const RSDS_MAGIC: &[u8] = b"RSDS";

/// The PE pieces this module needs: the section map (for RVA resolution) and
/// the Debug data directory `(RVA, size)`.
struct PeDebug {
    sections: Vec<Section>,
    debug_rva: u32,
    debug_size: u32,
}

/// Parse just enough of the PE container to reach the debug directory: DOS
/// stub → PE signature → COFF header → optional header (data directory 6) →
/// section headers. Mirrors the prefix of `reader::metadata` but stops
/// at the debug directory rather than the CLI header.
fn parse_pe_debug(image: &[u8]) -> Result<PeDebug, PdbError> {
    // `PdbError` isn't `Copy` (the `Decompress` variant wraps `io::Error`), so
    // each structural failure constructs a fresh unit variant rather than
    // reusing one binding.
    let pe = || PdbError::NotPortableExecutable;

    // DOS header: "MZ" magic, e_lfanew at 0x3C.
    if image.get(0..2) != Some(b"MZ") {
        return Err(pe());
    }
    let e_lfanew = Cursor::at(image, 0x3C).read_u32().ok_or_else(pe)? as usize;

    // PE signature + COFF file header.
    let mut c = Cursor::at(image, e_lfanew);
    if c.read_bytes(4) != Some(b"PE\0\0") {
        return Err(pe());
    }
    c.skip(2).ok_or_else(pe)?; // Machine
    let num_sections = c.read_u16().ok_or_else(pe)? as usize;
    c.skip(4 + 4 + 4).ok_or_else(pe)?; // TimeDateStamp, PtrToSymbols, NumSymbols
    let size_optional = c.read_u16().ok_or_else(pe)? as usize;
    c.skip(2).ok_or_else(pe)?; // Characteristics

    // Optional header: magic selects the data-directory offset (PE32 vs PE32+).
    let optional_start = c.position();
    let magic = c.read_u16().ok_or_else(pe)?;
    let data_dirs_at = match magic {
        0x10B => 96,  // PE32
        0x20B => 112, // PE32+
        _ => return Err(pe()),
    };

    // Debug data directory (index 6): RVA, Size. A short optional header that
    // doesn't reach data directory 6 is a malformed debug directory for our
    // purposes (a managed PE always carries all 16).
    let dbg_dir = optional_start + data_dirs_at + DEBUG_DIRECTORY * 8;
    let mut dc = Cursor::at(image, dbg_dir);
    let debug_rva = dc.read_u32().ok_or(PdbError::MalformedDebugDirectory)?;
    let debug_size = dc.read_u32().ok_or(PdbError::MalformedDebugDirectory)?;

    // Section headers (40 bytes each).
    let mut sc = Cursor::at(image, optional_start + size_optional);
    let mut sections = Vec::with_capacity(num_sections);
    for _ in 0..num_sections {
        sc.skip(8).ok_or_else(pe)?; // Name
        let virtual_size = sc.read_u32().ok_or_else(pe)?;
        let virtual_address = sc.read_u32().ok_or_else(pe)?;
        let raw_data_size = sc.read_u32().ok_or_else(pe)?;
        let raw_data_ptr = sc.read_u32().ok_or_else(pe)?;
        sc.skip(16).ok_or_else(pe)?; // relocs/linenums + counts + characteristics
        sections.push(Section {
            virtual_address,
            virtual_size,
            raw_data_ptr,
            raw_data_size,
        });
    }

    Ok(PeDebug {
        sections,
        debug_rva,
        debug_size,
    })
}

/// Locate and inflate the embedded portable PDB in a managed PE.
///
/// - `Ok(Some(image))` — the inflated portable-PDB *metadata image* (a
///   `BSJB`-rooted ECMA-335 container). This is the raw image; later slices
///   parse its tables.
/// - `Ok(None)` — the PE is well-formed but carries no `EmbeddedPortablePdb`
///   debug entry (e.g. a build with a *sidecar* `.pdb`, or none).
/// - `Err(PdbError)` — the input isn't a PE, or the debug directory / embedded
///   blob is malformed.
///
/// Reads only the file bytes already in hand: no sidecar `.pdb`, no symbol
/// server, no network.
pub fn embedded_portable_pdb(image: &[u8]) -> Result<Option<Vec<u8>>, PdbError> {
    let pe = parse_pe_debug(image)?;
    match find_embedded_pdb_payload(image, &pe.sections, pe.debug_rva, pe.debug_size)? {
        Some(payload) => inflate_embedded_pdb(payload).map(Some),
        None => Ok(None),
    }
}

/// The PE debug directory as a slice of whole 28-byte entries, bounds-checked
/// against both its declared `(rva, size)` span *and* the section that backs
/// it. `Ok(None)` when the PE declares no debug directory at all.
///
/// A `size` that isn't a whole number of 28-byte entries, or a directory that
/// runs past its section / off the file, is a malformed directory (`Err`) —
/// never silently floored to fewer entries or read past its end.
fn debug_directory<'a>(
    image: &'a [u8],
    sections: &[Section],
    debug_rva: u32,
    debug_size: u32,
) -> Result<Option<&'a [u8]>, PdbError> {
    if debug_rva == 0 || debug_size == 0 {
        return Ok(None); // No debug directory at all.
    }
    let dir_region =
        rva_to_slice(image, sections, debug_rva).ok_or(PdbError::MalformedDebugDirectory)?;
    // Bound to the *declared* size as well as the section: the directory is
    // exactly `debug_size` bytes, and that must be a whole number of entries.
    let dir = dir_region
        .get(..debug_size as usize)
        .ok_or(PdbError::MalformedDebugDirectory)?;
    if dir.len() % DEBUG_ENTRY_SIZE != 0 {
        return Err(PdbError::MalformedDebugDirectory);
    }
    Ok(Some(dir))
}

/// The bytes a debug-directory entry's data points at, bounded to `size_of_data`
/// and the file/section that backs it. The data is reachable both by file
/// offset (`PointerToRawData`) and by RVA (`AddressOfRawData`); prefer the
/// direct file offset, falling back to mapping the RVA when a linker left the
/// pointer zero.
fn debug_entry_data<'a>(
    image: &'a [u8],
    sections: &[Section],
    addr_raw: u32,
    ptr_raw: usize,
    size_of_data: usize,
) -> Result<&'a [u8], PdbError> {
    let payload = if ptr_raw != 0 {
        let end = ptr_raw
            .checked_add(size_of_data)
            .ok_or(PdbError::MalformedDebugDirectory)?;
        image.get(ptr_raw..end)
    } else {
        rva_to_slice(image, sections, addr_raw).and_then(|r| r.get(..size_of_data))
    };
    payload.ok_or(PdbError::MalformedDebugDirectory)
}

/// Scan the PE debug directory for the `EmbeddedPortablePdb` entry and return
/// its (still-compressed) payload bytes, or `None` if there is no such entry
/// (the API reserves `Ok(None)` for a *well-formed* directory with no
/// embedded-PDB entry — e.g. a build with a sidecar `.pdb`).
fn find_embedded_pdb_payload<'a>(
    image: &'a [u8],
    sections: &[Section],
    debug_rva: u32,
    debug_size: u32,
) -> Result<Option<&'a [u8]>, PdbError> {
    let Some(dir) = debug_directory(image, sections, debug_rva, debug_size)? else {
        return Ok(None);
    };

    for entry in dir.as_chunks::<DEBUG_ENTRY_SIZE>().0 {
        let mut ec = Cursor::new(entry);
        // Characteristics(4) TimeDateStamp(4) MajorVersion(2) MinorVersion(2).
        ec.skip(12).ok_or(PdbError::MalformedDebugDirectory)?;
        let kind = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)?;
        let size_of_data = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)? as usize;
        let addr_raw = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)?;
        let ptr_raw = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)? as usize;

        if kind != EMBEDDED_PORTABLE_PDB {
            continue;
        }
        let payload = debug_entry_data(image, sections, addr_raw, ptr_raw, size_of_data)?;
        return Ok(Some(payload));
    }

    Ok(None)
}

/// Decode one `EmbeddedPortablePdb` entry payload: `MPDB` magic, a 4-byte
/// uncompressed size, then a raw-deflate stream of the metadata image.
fn inflate_embedded_pdb(data: &[u8]) -> Result<Vec<u8>, PdbError> {
    let mut c = Cursor::new(data);
    if c.read_bytes(4) != Some(MPDB_MAGIC) {
        return Err(PdbError::BadEmbeddedPdb);
    }
    let uncompressed = c.read_u32().ok_or(PdbError::BadEmbeddedPdb)? as usize;
    if uncompressed > MAX_DEFLATE_OUTPUT_BYTES {
        return Err(PdbError::BadEmbeddedPdb);
    }
    // The deflate stream is the remainder of the entry data (its length is the
    // entry's `SizeOfData`, so there is no trailing padding to trip the reader).
    let deflated = data.get(8..).ok_or(PdbError::BadEmbeddedPdb)?;
    let out = match decompress_deflate_limited(deflated, uncompressed) {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            return Err(PdbError::BadEmbeddedPdb);
        }
        Err(e) => return Err(PdbError::Decompress(e)),
    };
    // The declared size is the authoritative length; a mismatch means a
    // corrupt or truncated stream.
    if out.len() != uncompressed {
        return Err(PdbError::BadEmbeddedPdb);
    }
    Ok(out)
}

/// A managed PE's pointer to its *sidecar* portable PDB, parsed from the
/// CodeView (`RSDS`) debug-directory entry. Present on any build that emits a
/// separate `.pdb` (most NuGet packages); a build that *embeds* its PDB also
/// carries one, pointing at the would-be sidecar name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdbReference {
    /// The PDB path the compiler recorded — typically an absolute build-machine
    /// path with the build OS's separators (e.g. `D:\repo\obj\Foo.pdb`). Only
    /// its file name ([`PdbReference::file_name`]) is meaningful for locating a
    /// sidecar next to the DLL.
    pub path: String,
    /// The 20-byte PDB id this DLL expects: the CodeView GUID (16 bytes)
    /// followed by the debug entry's 4-byte stamp. A sidecar `.pdb` belongs to
    /// this DLL exactly when its [`PortablePdb::id`] equals this — comparing
    /// them rejects a stale sidecar left next to a rebuilt assembly.
    pub id: [u8; 20],
}

impl PdbReference {
    /// The final component of the recorded [`path`](PdbReference::path),
    /// splitting on both `/` and `\` (the path is usually a *Windows* absolute
    /// path, so `std::path` on a Unix host would not split it). `None` for an
    /// empty path or one ending in a separator.
    pub fn file_name(&self) -> Option<&str> {
        self.path
            .rsplit(['/', '\\'])
            .next()
            .filter(|name| !name.is_empty())
    }
}

/// Locate the sidecar-PDB pointer in a managed PE's CodeView debug entry.
///
/// - `Ok(Some(reference))` — the PE carries an `RSDS` CodeView entry (its path +
///   the 20-byte id a matching sidecar must have).
/// - `Ok(None)` — a well-formed PE with no CodeView entry, or a CodeView entry
///   that isn't the portable-PDB `RSDS` form (an old NB10 record). Nothing to
///   follow.
/// - `Err(PdbError)` — the input isn't a PE, or the debug directory / entry is
///   malformed.
///
/// Reads only the bytes in hand: it does *not* open the sidecar `.pdb` (that
/// IO, and the id match against [`PortablePdb::id`], are the caller's).
pub fn codeview_pdb_reference(image: &[u8]) -> Result<Option<PdbReference>, PdbError> {
    let pe = parse_pe_debug(image)?;
    find_codeview_reference(image, &pe.sections, pe.debug_rva, pe.debug_size)
}

/// Scan the PE debug directory for the `RSDS` CodeView entry and parse it into a
/// [`PdbReference`]. Split from [`codeview_pdb_reference`] (which parses the PE
/// to reach the directory) so it can be tested against a synthetic directory +
/// section map, exactly as [`find_embedded_pdb_payload`] is.
fn find_codeview_reference(
    image: &[u8],
    sections: &[Section],
    debug_rva: u32,
    debug_size: u32,
) -> Result<Option<PdbReference>, PdbError> {
    let Some(dir) = debug_directory(image, sections, debug_rva, debug_size)? else {
        return Ok(None);
    };

    for entry in dir.as_chunks::<DEBUG_ENTRY_SIZE>().0 {
        let mut ec = Cursor::new(entry);
        ec.skip(4).ok_or(PdbError::MalformedDebugDirectory)?; // Characteristics
        let stamp = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)?; // TimeDateStamp
        ec.skip(4).ok_or(PdbError::MalformedDebugDirectory)?; // Major/Minor version
        let kind = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)?;
        let size_of_data = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)? as usize;
        let addr_raw = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)?;
        let ptr_raw = ec.read_u32().ok_or(PdbError::MalformedDebugDirectory)? as usize;

        if kind != CODEVIEW {
            continue;
        }
        let data = debug_entry_data(image, sections, addr_raw, ptr_raw, size_of_data)?;
        // Portable-PDB CodeView record: "RSDS"(4) + Guid(16) + Age(4) + path
        // (NUL-terminated UTF-8). A non-`RSDS` (e.g. legacy NB10) record carries
        // no portable-PDB id, so there is nothing to follow.
        let mut rc = Cursor::new(data);
        if rc.read_bytes(4) != Some(RSDS_MAGIC) {
            return Ok(None);
        }
        let guid = rc.read_bytes(16).ok_or(PdbError::MalformedDebugDirectory)?;
        rc.skip(4).ok_or(PdbError::MalformedDebugDirectory)?; // Age
        let path_bytes = data.get(24..).ok_or(PdbError::MalformedDebugDirectory)?;
        // The path is NUL-terminated; trailing bytes after the NUL are padding.
        let path_bytes = match path_bytes.iter().position(|&b| b == 0) {
            Some(nul) => &path_bytes[..nul],
            None => path_bytes,
        };
        let path =
            std::str::from_utf8(path_bytes).map_err(|_| PdbError::MalformedDebugDirectory)?;

        let mut id = [0u8; 20];
        id[..16].copy_from_slice(guid);
        id[16..].copy_from_slice(&stamp.to_le_bytes());
        return Ok(Some(PdbReference {
            path: path.to_string(),
            id,
        }));
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Range;

    /// One section mapping RVA `0x2000` to file offset `0x200`, backing the
    /// half-open file range `[0x200, 0x400)`.
    fn one_section() -> Vec<Section> {
        vec![Section {
            virtual_address: 0x2000,
            virtual_size: 0x200,
            raw_data_ptr: 0x200,
            raw_data_size: 0x200,
        }]
    }

    /// A 28-byte `IMAGE_DEBUG_DIRECTORY` entry with the fields this reader uses.
    fn debug_entry(kind: u32, size_of_data: u32, addr_raw: u32, ptr_raw: u32) -> [u8; 28] {
        let mut e = [0u8; 28];
        e[12..16].copy_from_slice(&kind.to_le_bytes()); // Type
        e[16..20].copy_from_slice(&size_of_data.to_le_bytes()); // SizeOfData
        e[20..24].copy_from_slice(&addr_raw.to_le_bytes()); // AddressOfRawData
        e[24..28].copy_from_slice(&ptr_raw.to_le_bytes()); // PointerToRawData
        e
    }

    /// A 0x400-byte image with `entry_bytes` laid down at the debug directory's
    /// file offset (`0x200`, where RVA `0x2000` maps).
    fn image_with_directory(entry_bytes: &[u8]) -> Vec<u8> {
        let mut img = vec![0u8; 0x400];
        img[0x200..0x200 + entry_bytes.len()].copy_from_slice(entry_bytes);
        img
    }

    #[test]
    fn size_not_a_multiple_of_entry_is_malformed() {
        let img = image_with_directory(&[0u8; 28]);
        // 27, 29 and 30 are within the section but not a whole number of
        // 28-byte entries.
        for size in [27, 29, 30] {
            let err = find_embedded_pdb_payload(&img, &one_section(), 0x2000, size).unwrap_err();
            assert!(matches!(err, PdbError::MalformedDebugDirectory), "{size}");
        }
    }

    #[test]
    fn directory_overrunning_its_section_is_malformed() {
        let mut img = image_with_directory(&[0u8; 28]);
        img.resize(0x500, 0);
        // The section backs only 0x200 bytes from RVA 0x2000; a directory of
        // 19 whole entries (0x214 bytes) runs past it, though not past the
        // file (it would otherwise read the next section).
        let err = find_embedded_pdb_payload(&img, &one_section(), 0x2000, 0x214).unwrap_err();
        assert!(matches!(err, PdbError::MalformedDebugDirectory));
    }

    #[test]
    fn well_formed_directory_without_embedded_entry_is_none() {
        // A lone CodeView (type 2) entry — the sidecar-PDB pointer — is not an
        // embedded PDB, so a well-formed directory yields `Ok(None)`.
        let entry = debug_entry(2, 0, 0, 0);
        let img = image_with_directory(&entry);
        let found = find_embedded_pdb_payload(&img, &one_section(), 0x2000, 28).unwrap();
        assert!(found.is_none());
    }

    #[test]
    fn embedded_entry_payload_is_returned_by_file_offset() {
        // An embedded-PDB (type 17) entry whose payload sits at file offset
        // 0x100 (reached via PointerToRawData, outside the directory's section).
        let payload = [0xAB, 0xCD, 0xEF, 0x01, 0x02];
        let mut img = image_with_directory(&debug_entry(
            17, // IMAGE_DEBUG_TYPE_EMBEDDEDPORTABLEPDB
            payload.len() as u32,
            0,
            0x100,
        ));
        img[0x100..0x100 + payload.len()].copy_from_slice(&payload);
        let found = find_embedded_pdb_payload(&img, &one_section(), 0x2000, 28)
            .unwrap()
            .expect("embedded entry found");
        assert_eq!(found, &payload);
    }

    #[test]
    fn embedded_entry_payload_overrunning_the_file_is_malformed() {
        // PointerToRawData + SizeOfData runs one byte off the end of the image.
        let img = image_with_directory(&debug_entry(17, 2, 0, 0x3FF));
        let err = find_embedded_pdb_payload(&img, &one_section(), 0x2000, 28).unwrap_err();
        assert!(matches!(err, PdbError::MalformedDebugDirectory));
    }

    /// A 28-byte CodeView (`type 2`) debug entry with the given TimeDateStamp,
    /// data size, and PointerToRawData (file offset of its `RSDS` payload).
    fn codeview_entry(stamp: u32, size_of_data: u32, ptr_raw: u32) -> [u8; 28] {
        let mut e = [0u8; 28];
        e[4..8].copy_from_slice(&stamp.to_le_bytes()); // TimeDateStamp
        e[12..16].copy_from_slice(&2u32.to_le_bytes()); // Type: IMAGE_DEBUG_TYPE_CODEVIEW
        e[16..20].copy_from_slice(&size_of_data.to_le_bytes()); // SizeOfData
        e[24..28].copy_from_slice(&ptr_raw.to_le_bytes()); // PointerToRawData
        e
    }

    /// An `RSDS` CodeView payload: magic + 16-byte GUID + 4-byte age + a
    /// NUL-terminated path.
    fn rsds_payload(guid: [u8; 16], age: u32, path: &str) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(b"RSDS");
        p.extend_from_slice(&guid);
        p.extend_from_slice(&age.to_le_bytes());
        p.extend_from_slice(path.as_bytes());
        p.push(0);
        p
    }

    #[test]
    fn codeview_rsds_reference_is_parsed() {
        // The 20-byte id is GUID ++ stamp (little-endian), matching the head of
        // the partner `.pdb`'s `#Pdb` stream.
        let guid = [
            0x53, 0xd3, 0x48, 0x77, 0x89, 0x52, 0xc9, 0x45, 0xbf, 0x36, 0x29, 0x1a, 0x91, 0x57,
            0xe7, 0xfc,
        ];
        let stamp = 0x93c5_22ad;
        let payload = rsds_payload(guid, 1, r"D:\repo\obj\Release\net6.0\FsUnit.NUnit.pdb");
        let mut img = image_with_directory(&codeview_entry(stamp, payload.len() as u32, 0x100));
        img[0x100..0x100 + payload.len()].copy_from_slice(&payload);

        let reference = find_codeview_reference(&img, &one_section(), 0x2000, 28)
            .unwrap()
            .expect("CodeView reference found");
        assert_eq!(
            reference.path,
            r"D:\repo\obj\Release\net6.0\FsUnit.NUnit.pdb"
        );
        assert_eq!(reference.file_name(), Some("FsUnit.NUnit.pdb"));
        let mut expected = [0u8; 20];
        expected[..16].copy_from_slice(&guid);
        expected[16..].copy_from_slice(&stamp.to_le_bytes());
        assert_eq!(reference.id, expected);
    }

    #[test]
    fn file_name_splits_on_either_separator() {
        let win = PdbReference {
            path: r"C:\a\b\Foo.pdb".to_string(),
            id: [0u8; 20],
        };
        assert_eq!(win.file_name(), Some("Foo.pdb"));
        let unix = PdbReference {
            path: "/x/y/Foo.pdb".to_string(),
            id: [0u8; 20],
        };
        assert_eq!(unix.file_name(), Some("Foo.pdb"));
        let bare = PdbReference {
            path: "Foo.pdb".to_string(),
            id: [0u8; 20],
        };
        assert_eq!(bare.file_name(), Some("Foo.pdb"));
        let trailing = PdbReference {
            path: r"C:\a\".to_string(),
            id: [0u8; 20],
        };
        assert_eq!(trailing.file_name(), None);
        for path in [r"C:\a/Foo.pdb", r"C:/a\Foo.pdb"] {
            let mixed = PdbReference {
                path: path.to_string(),
                id: [0u8; 20],
            };
            assert_eq!(mixed.file_name(), Some("Foo.pdb"), "{path:?}");
        }
        for path in ["/x/y/", ""] {
            let reference = PdbReference {
                path: path.to_string(),
                id: [0u8; 20],
            };
            assert_eq!(reference.file_name(), None, "{path:?}");
        }
    }

    #[test]
    fn non_rsds_codeview_entry_is_none() {
        // A legacy `NB10` CodeView record carries no portable-PDB id, even
        // one long enough to read as an `RSDS` record with a path.
        let mut payload = b"NB10".to_vec();
        payload.extend_from_slice(&[0u8; 20]);
        payload.extend_from_slice(b"C:\\x\\Foo.pdb\0");
        let mut img = image_with_directory(&codeview_entry(1, payload.len() as u32, 0x100));
        img[0x100..0x100 + payload.len()].copy_from_slice(&payload);
        let found = find_codeview_reference(&img, &one_section(), 0x2000, 28).unwrap();
        assert!(found.is_none());
    }

    #[test]
    fn section_whose_span_overflows_the_address_space_maps_nothing() {
        // A section at 0xFFFF_FF00 whose 0x200-byte span would end past
        // u32::MAX backs no RVA, so a directory at its start is malformed.
        let sections = [Section {
            virtual_address: 0xFFFF_FF00,
            virtual_size: 0x200,
            raw_data_ptr: 0x200,
            raw_data_size: 0x200,
        }];
        let img = image_with_directory(&debug_entry(17, 0, 0, 0));
        let rva = 0xFFFF_FF00;
        let dir = debug_directory(&img, &sections, rva, 28);
        assert!(matches!(dir, Err(PdbError::MalformedDebugDirectory)));
        let embedded = find_embedded_pdb_payload(&img, &sections, rva, 28);
        assert!(matches!(embedded, Err(PdbError::MalformedDebugDirectory)));
        let codeview = find_codeview_reference(&img, &sections, rva, 28);
        assert!(matches!(codeview, Err(PdbError::MalformedDebugDirectory)));
    }

    #[test]
    fn directory_without_codeview_entry_is_none() {
        // Only an embedded-PDB (type 17) entry: no sidecar pointer to follow.
        let entry = debug_entry(17, 0, 0, 0);
        let img = image_with_directory(&entry);
        let found = find_codeview_reference(&img, &one_section(), 0x2000, 28).unwrap();
        assert!(found.is_none());
    }

    // A model of the debug directory, its entries' data, and the two scans
    // over it, read off the PE/COFF debug-directory layout and the CodeView
    // `RSDS` record with literal offsets, kinds and magic. The cases lay a
    // directory and its entries' data into an image of their own and hold
    // the readers to the model on it, so what they answer, and from which
    // bytes, is the model's.

    /// The model's image: one section, `VA` mapped from file offset
    /// `RAW_PTR` for `RAW_SIZE` bytes, inside an image that runs on past
    /// the section's raw data, so running past the section and running off
    /// the file are different; some cases cut it shorter. No address the
    /// cases use comes near `u32::MAX`.
    const IMAGE_LEN: usize = 0x600;
    const VA: u32 = 0x2000;
    const RAW_PTR: u32 = 0x200;
    const RAW_SIZE: u32 = 0x200;

    /// The virtual sizes the cases give the section: its raw size, less
    /// (the span ends before the raw data does), more (the span runs past
    /// it), and zero (the span is the raw size).
    const VIRTUAL_SIZES: [u32; 4] = [RAW_SIZE, 0x100, 0x300, 0];

    fn section(virtual_size: u32) -> Vec<Section> {
        vec![Section {
            virtual_address: VA,
            virtual_size,
            raw_data_ptr: RAW_PTR,
            raw_data_size: RAW_SIZE,
        }]
    }

    /// The file bytes an RVA reaches, to the end of its section's raw
    /// data: an RVA inside the section's span (its virtual size, or its raw
    /// size where that is zero) whose offset into the section is inside the
    /// raw data, in an image of `image_len` bytes that holds the raw data
    /// whole.
    fn model_map(image_len: usize, virtual_size: u32, rva: u32) -> Option<Range<usize>> {
        let span = if virtual_size == 0 {
            RAW_SIZE
        } else {
            virtual_size
        };
        if rva < VA || rva - VA >= span || rva - VA >= RAW_SIZE {
            return None;
        }
        if image_len < (RAW_PTR + RAW_SIZE) as usize {
            return None;
        }
        let start = (RAW_PTR + (rva - VA)) as usize;
        Some(start..(RAW_PTR + RAW_SIZE) as usize)
    }

    fn le32(image: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(image[at..at + 4].try_into().unwrap())
    }

    /// The directory's bytes: none for a zero RVA or size; else `size`
    /// bytes from where the RVA maps, refused when the RVA maps nowhere,
    /// when they run past the section's raw data, or when they are not a
    /// whole number of 28-byte entries.
    fn model_directory(
        image: &[u8],
        virtual_size: u32,
        rva: u32,
        size: u32,
    ) -> Result<Option<Range<usize>>, ()> {
        if rva == 0 || size == 0 {
            return Ok(None);
        }
        let mapped = model_map(image.len(), virtual_size, rva).ok_or(())?;
        let size = size as usize;
        if size > mapped.len() || !size.is_multiple_of(28) {
            return Err(());
        }
        Ok(Some(mapped.start..mapped.start + size))
    }

    /// The data of the entry at `at`: `SizeOfData` (offset 16) bytes from
    /// `PointerToRawData` (offset 24) when that is not zero, else from
    /// where `AddressOfRawData` (offset 20) maps; refused when they run off
    /// the file or past the section's raw data, or the address maps nowhere.
    fn model_entry_data(image: &[u8], virtual_size: u32, at: usize) -> Result<Range<usize>, ()> {
        let size = le32(image, at + 16) as usize;
        let addr = le32(image, at + 20);
        let ptr = le32(image, at + 24) as usize;
        let start = if ptr != 0 {
            ptr
        } else {
            let mapped = model_map(image.len(), virtual_size, addr).ok_or(())?;
            if size > mapped.len() {
                return Err(());
            }
            mapped.start
        };
        if start + size > image.len() {
            return Err(());
        }
        Ok(start..start + size)
    }

    /// The offsets of the directory's entries, and each one's `Type`
    /// (offset 12).
    fn model_entries(image: &[u8], dir: Range<usize>) -> Vec<(usize, u32)> {
        dir.step_by(28)
            .map(|at| (at, le32(image, at + 12)))
            .collect()
    }

    /// The data of the first entry of type 17 (`EmbeddedPortablePdb`).
    fn model_embedded(
        image: &[u8],
        virtual_size: u32,
        rva: u32,
        size: u32,
    ) -> Result<Option<Range<usize>>, ()> {
        let Some(dir) = model_directory(image, virtual_size, rva, size)? else {
            return Ok(None);
        };
        match model_entries(image, dir)
            .into_iter()
            .find(|&(_, kind)| kind == 17)
        {
            Some((at, _)) => model_entry_data(image, virtual_size, at).map(Some),
            None => Ok(None),
        }
    }

    /// The first entry of type 2 (CodeView): none unless its data starts
    /// `RSDS`; else refused unless the data holds the 16-byte GUID and the
    /// 4-byte age; the path, the bytes after them up to the first NUL or
    /// the end, refused unless UTF-8; and the id, the GUID then the entry's
    /// `TimeDateStamp` (offset 4) little-endian.
    fn model_codeview(
        image: &[u8],
        virtual_size: u32,
        rva: u32,
        size: u32,
    ) -> Result<Option<(String, [u8; 20])>, ()> {
        let Some(dir) = model_directory(image, virtual_size, rva, size)? else {
            return Ok(None);
        };
        let Some((at, _)) = model_entries(image, dir)
            .into_iter()
            .find(|&(_, kind)| kind == 2)
        else {
            return Ok(None);
        };
        let data = &image[model_entry_data(image, virtual_size, at)?];
        if data.len() < 4 || &data[..4] != b"RSDS" {
            return Ok(None);
        }
        if data.len() < 24 {
            return Err(());
        }
        let path: Vec<u8> = data[24..].iter().copied().take_while(|&b| b != 0).collect();
        let path = String::from_utf8(path).map_err(|_| ())?;
        let mut id = [0u8; 20];
        id[..16].copy_from_slice(&data[4..20]);
        id[16..].copy_from_slice(&image[at + 4..at + 8]);
        Ok(Some((path, id)))
    }

    /// Where `slice` lies in `image`.
    fn offsets(image: &[u8], slice: &[u8]) -> Range<usize> {
        let start = (slice.as_ptr() as usize)
            .checked_sub(image.as_ptr() as usize)
            .expect("a slice of the image");
        assert!(start + slice.len() <= image.len(), "a slice of the image");
        start..start + slice.len()
    }

    /// A reader's answer with its slice as offsets into `image`, and its
    /// error as the model's: every refusal here is a malformed directory.
    fn answer<T>(result: Result<T, PdbError>) -> Result<T, ()> {
        result.map_err(|e| assert!(matches!(e, PdbError::MalformedDebugDirectory), "{e:?}"))
    }

    /// Holds [`debug_directory`] and both scans to the model on `image`.
    fn check(image: &[u8], virtual_size: u32, rva: u32, size: u32, what: &dyn std::fmt::Debug) {
        let sections = section(virtual_size);
        let dir = answer(debug_directory(image, &sections, rva, size));
        assert_eq!(
            dir.map(|d| d.map(|d| offsets(image, d))),
            model_directory(image, virtual_size, rva, size),
            "debug_directory {what:?}"
        );
        let embedded = answer(find_embedded_pdb_payload(image, &sections, rva, size));
        assert_eq!(
            embedded.map(|p| p.map(|p| offsets(image, p))),
            model_embedded(image, virtual_size, rva, size),
            "find_embedded_pdb_payload {what:?}"
        );
        let codeview = answer(find_codeview_reference(image, &sections, rva, size));
        assert_eq!(
            codeview.map(|r| r.map(|r| (r.path, r.id))),
            model_codeview(image, virtual_size, rva, size),
            "find_codeview_reference {what:?}"
        );
    }

    /// A debug-directory entry as the cases lay it: its `Type`, its
    /// `TimeDateStamp`, and its data's size, RVA and file offset. The
    /// other fields hold bytes no reader should take for these.
    #[derive(Clone, Copy, Debug)]
    struct Entry {
        kind: u32,
        stamp: u32,
        size: u32,
        addr: u32,
        ptr: u32,
    }

    fn put(image: &mut [u8], at: usize, bytes: &[u8]) {
        image[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn put_entry(image: &mut [u8], at: usize, e: Entry) {
        put(image, at, &0xC1C2_C3C4u32.to_le_bytes()); // Characteristics
        put(image, at + 4, &e.stamp.to_le_bytes()); // TimeDateStamp
        put(image, at + 8, &[0xD1, 0xD2, 0xD3, 0xD4]); // Major/MinorVersion
        put(image, at + 12, &e.kind.to_le_bytes()); // Type
        put(image, at + 16, &e.size.to_le_bytes()); // SizeOfData
        put(image, at + 20, &e.addr.to_le_bytes()); // AddressOfRawData
        put(image, at + 24, &e.ptr.to_le_bytes()); // PointerToRawData
    }

    /// An image of no zero byte, so no field or terminator the cases do
    /// not lay is read as one.
    fn blank_image() -> Vec<u8> {
        (0..IMAGE_LEN).map(|i| (i % 251) as u8 + 1).collect()
    }

    /// An `RSDS` record: the magic, a GUID of 16 distinct bytes keyed by
    /// `key`, a 4-byte age, and `path`.
    fn rsds(key: u8, path: &[u8]) -> Vec<u8> {
        let mut r = b"RSDS".to_vec();
        r.extend((0..16).map(|i| key.wrapping_mul(17).wrapping_add(i)));
        r.extend([0xA1, 0xA2, 0xA3, 0xA4]);
        r.extend(path);
        r
    }

    /// Every directory from a grid, over each section shape: an RVA of
    /// zero, just before the section, at its start, inside it, at the end
    /// of the shorter span, one entry and two entries short of the raw
    /// data's end, at its last byte, at its end and past the longer span;
    /// and sizes of zero, on each side of one, two and three entries, the
    /// most whole entries that fit from the section's start and one more,
    /// one entry plus 2^16 bytes, and the largest. Four entries are laid
    /// from the RVA when it maps, whose types run through each pair of 2,
    /// 17, another, and 2 or 17 plus 2^16, each with
    /// its own `RSDS` data, so a scan that reads past the directory's
    /// size, stops at the wrong entry, or reads the wrong one, is seen.
    /// Each image is also cut before the entries' data, and inside the
    /// section's raw data (at its last byte, and inside the first entry).
    #[test]
    fn every_directory_matches_the_model() {
        let rvas = [
            0,
            VA - 1,
            VA,
            VA + 0x1C,
            VA + 0xFF,
            VA + 0x100,
            VA + RAW_SIZE - 56,
            VA + RAW_SIZE - 28,
            VA + RAW_SIZE - 1,
            VA + RAW_SIZE,
            VA + 0x300,
        ];
        let sizes = [
            0,
            1,
            27,
            28,
            29,
            55,
            56,
            57,
            83,
            84,
            85,
            504,
            532,
            0x1_001C,
            u32::MAX,
        ];
        let mut kinds = vec![];
        for a in [2, 17, 16, 0x1_0002, 0x1_0011] {
            for b in [2, 17, 18] {
                kinds.push([a, b, 17, 2]);
                kinds.push([a, b, 0, 0]);
            }
        }
        for virtual_size in VIRTUAL_SIZES {
            for rva in rvas {
                for kinds in &kinds {
                    let mut image = blank_image();
                    if let Some(mapped) = model_map(IMAGE_LEN, virtual_size, rva) {
                        for (i, &kind) in kinds.iter().enumerate() {
                            let at = mapped.start + 28 * i;
                            if at + 28 > IMAGE_LEN {
                                break;
                            }
                            let record = rsds(i as u8, format!("C:\\b\\p{i}.pdb\0").as_bytes());
                            let ptr = 0x480 + 0x30 * i;
                            put(&mut image, ptr, &record);
                            let e = Entry {
                                kind,
                                stamp: 0x5000_0000 + i as u32,
                                size: record.len() as u32,
                                addr: 0,
                                ptr: ptr as u32,
                            };
                            put_entry(&mut image, at, e);
                        }
                    }
                    for len in [IMAGE_LEN, 0x400, 0x3FF, 0x21B] {
                        for size in sizes {
                            check(
                                &image[..len],
                                virtual_size,
                                rva,
                                size,
                                &(len, virtual_size, rva, size, kinds),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Where a case lays its target entry's data, and how it points there.
    #[derive(Clone, Copy, Debug)]
    enum Place {
        /// By file offset, with no RVA.
        Ptr(u32),
        /// By file offset, with an RVA too, which maps to the RSDS decoy.
        PtrAndAddr(u32),
        /// By RVA, with no file offset.
        Addr(u32),
    }

    /// Every entry's data from a grid, read through a directory at a fixed
    /// RVA over each section shape, whose target entry (type 2 or 17) is
    /// first, after one or two of other types, or after another of its own
    /// type whose data is an `RSDS` record or a legacy `NB10` one; its data
    /// placed by file offset (inside the file, ending at its end, one past
    /// it, 2^16 past a place inside it), by both (the offset wins, inside
    /// the file or one past it), or by RVA (inside the section, ending at
    /// its raw data's end, one past it, at its end, 2^16 past a place
    /// inside it, unmapped); and its data an `RSDS` record of a path with
    /// a NUL and bytes after it, without a NUL, empty, of only a NUL, with
    /// a NUL inside it, not UTF-8 before or after its NUL, or of more than
    /// one byte per character, or such a record with `SizeOfData` cut at
    /// each of its fields' ends and on each side of them, or set to 2^8, or
    /// to 2^16 past its length (so a size cut to 16 bits reads the whole
    /// record), or another magic.
    #[test]
    fn every_entry_data_matches_the_model() {
        let dir_rva = VA + 0x40;
        let dir_at = (RAW_PTR + 0x40) as usize;
        let full = rsds(9, b"C:\\x\\Foo.pdb\0zz");
        let mut records: Vec<(Vec<u8>, u32)> = vec![];
        for path in [
            &b"C:\\x\\Foo.pdb\0zz"[..],
            b"/x/y/Foo.pdb",
            b"",
            b"\0",
            b"a\0b\0",
            b"\xFF\0",
            b"a\0\xFF",
            "C:\\é\\Fö.pdb\0".as_bytes(),
        ] {
            let r = rsds(7, path);
            let n = r.len() as u32;
            records.push((r, n));
        }
        let past_16_bits = 0x1_0000 + full.len() as u32;
        for size in [
            0,
            3,
            4,
            5,
            19,
            20,
            21,
            23,
            24,
            25,
            28,
            29,
            0x100,
            past_16_bits,
        ] {
            records.push((full.clone(), size));
        }
        for magic in [b"NB10", b"rsds", b"RSDT", b"SDS\0", b"XSDS"] {
            let mut r = full.clone();
            r[..4].copy_from_slice(magic);
            let n = r.len() as u32;
            records.push((r, n));
        }
        // Entries before the target point at one of two decoys, inside the
        // shortest span the section takes.
        let decoy_at = RAW_PTR + 0xC0;
        let decoy = rsds(3, b"decoy\0");
        let legacy_at = RAW_PTR + 0xE0;
        let mut legacy = b"NB10".to_vec();
        legacy.extend([0xB1; 20]);
        legacy.extend(b"legacy\0");
        let mut cases = 0;
        for virtual_size in VIRTUAL_SIZES {
            for target in [2, 17] {
                for before in [
                    &[][..],
                    &[(0, false)],
                    &[(16, false), (18, false)],
                    &[(target, false)],
                    &[(target, true)],
                ] {
                    for (record, size) in &records {
                        let n = *size as usize;
                        // Offsets and addresses with bits past the low 16
                        // that, cut to 16 bits, would land inside the file
                        // or the section.
                        let mut places = vec![
                            Place::Ptr(0x480),
                            Place::Ptr(0x1_0480),
                            Place::PtrAndAddr(0x480),
                            Place::Addr(VA + 0x100),
                            Place::Addr(0x1_0000 + VA + 0x100),
                            Place::Addr(VA + RAW_SIZE),
                            Place::Addr(0),
                        ];
                        if n <= RAW_SIZE as usize {
                            let past_end = (IMAGE_LEN - n + 1) as u32;
                            places.extend([
                                Place::Ptr((IMAGE_LEN - n) as u32),
                                Place::Ptr(past_end),
                                Place::PtrAndAddr(past_end),
                                Place::Addr(VA + RAW_SIZE - n as u32),
                                Place::Addr(VA + RAW_SIZE - n as u32 + 1),
                            ]);
                        }
                        for place in places {
                            let mut image = blank_image();
                            put(&mut image, decoy_at as usize, &decoy);
                            put(&mut image, legacy_at as usize, &legacy);
                            let (addr, ptr) = match place {
                                Place::Ptr(ptr) => (0, ptr),
                                Place::PtrAndAddr(ptr) => (VA + 0xC0, ptr),
                                Place::Addr(addr) => (addr, 0),
                            };
                            let at = match place {
                                Place::Ptr(ptr) | Place::PtrAndAddr(ptr) => Some(ptr as usize),
                                Place::Addr(addr) => {
                                    model_map(IMAGE_LEN, RAW_SIZE, addr).map(|m| m.start)
                                }
                            };
                            if let Some(at) = at
                                && at + record.len().min(n) <= IMAGE_LEN
                            {
                                let len = record.len().min(IMAGE_LEN - at);
                                put(&mut image, at, &record[..len]);
                            }
                            let mut entries: Vec<Entry> = before
                                .iter()
                                .enumerate()
                                .map(|(i, &(kind, is_legacy))| {
                                    let (ptr, data) = if is_legacy {
                                        (legacy_at, &legacy)
                                    } else {
                                        (decoy_at, &decoy)
                                    };
                                    Entry {
                                        kind,
                                        stamp: 0x6000_0000 + i as u32,
                                        size: data.len() as u32,
                                        addr: 0,
                                        ptr,
                                    }
                                })
                                .collect();
                            entries.push(Entry {
                                kind: target,
                                stamp: 0x7000_0000,
                                size: *size,
                                addr,
                                ptr,
                            });
                            for (i, e) in entries.iter().enumerate() {
                                put_entry(&mut image, dir_at + 28 * i, *e);
                            }
                            let dir_size = 28 * entries.len() as u32;
                            let what = (virtual_size, target, before, place, size, record);
                            check(&image, virtual_size, dir_rva, dir_size, &what);
                            cases += 1;
                        }
                    }
                }
            }
        }
        // Every record but the one past 16 bits takes all twelve places.
        assert_eq!(cases, 4 * 2 * 5 * (26 * 12 + 7));
    }

    /// `file_name` on every path of up to five characters over a letter,
    /// a two-byte letter, a dot and both separators: the characters after
    /// the last separator, or none where that is empty.
    #[test]
    fn file_name_of_every_short_path_matches_the_model() {
        let alphabet = ['a', 'é', '.', '/', '\\'];
        let mut paths = vec![String::new()];
        let mut layer = vec![String::new()];
        for _ in 0..5 {
            layer = layer
                .iter()
                .flat_map(|p| alphabet.iter().map(move |c| format!("{p}{c}")))
                .collect();
            paths.extend(layer.iter().cloned());
        }
        for path in paths {
            let start = path
                .char_indices()
                .filter(|&(_, c)| c == '/' || c == '\\')
                .map(|(i, c)| i + c.len_utf8())
                .next_back()
                .unwrap_or(0);
            let want = Some(&path[start..]).filter(|name| !name.is_empty());
            let reference = PdbReference {
                path: path.clone(),
                id: [0; 20],
            };
            assert_eq!(reference.file_name(), want, "{path:?}");
        }
    }
}
