//! The portable-PDB **metadata image**: a `BSJB`-rooted ECMA-335 container
//! (the inflated embedded PDB from [`super::embedded_portable_pdb`]).
//!
//! Structurally this is the same container as an assembly's metadata — the same
//! root header, the same `#Strings`/`#Blob`/`#GUID` heaps, the same `#~`
//! table-stream layout (II.24.2) — but it carries a different set of tables: the
//! portable-PDB debug tables `0x30..=0x37` (`Document`, `MethodDebugInformation`,
//! `LocalScope`, …) instead of the type-system tables. The PE-coupled
//! PE-coupled `reader::metadata`/`reader::tables` can't be pointed at it
//! directly (it has no PE, and a portable PDB sizes some of its indexes from
//! *referenced* type-system tables that live in the partner assembly, not in the
//! PDB — their row counts come from the `#Pdb` stream), so this is a small
//! dedicated reader over the same `Cursor`.
//!
//! It reads:
//! - the **`Document` table** (0x30) — source file names, in the portable-PDB
//!   path-compression encoding, and the checksum each records of its file
//!   ([`PortablePdb::document_checksum`]);
//! - the **`MethodDebugInformation` table** (0x31) — parallel to the partner
//!   assembly's `MethodDef` table, whose `SequencePoints` blob maps IL offsets to
//!   source `(document, line, column)` via a delta codec
//!   ([`PortablePdb::method_first_sequence_point`]);
//! - the **`CustomDebugInformation` table** (0x37) — from which
//!   [`PortablePdb::document_embedded_source`] recovers a document's *embedded
//!   source text* when the build embeds it (offline go-to-definition). Not every
//!   document embeds its source: FSharp.Core embeds only generated files and
//!   SourceLinks the rest, so a `None` here means "fetch via SourceLink instead".

use super::PdbError;
use crate::fsharp_resource::decompress_deflate_exact;
use crate::reader::Cursor;

/// `BSJB`, the metadata-root signature (II.24.2.1), little-endian.
const METADATA_SIGNATURE: u32 = 0x424A_5342;

// Portable-PDB table indices.
const TABLE_DOCUMENT: usize = 0x30;
const TABLE_METHOD_DEBUG_INFO: usize = 0x31;
const TABLE_LOCAL_SCOPE: usize = 0x32;
const TABLE_LOCAL_VARIABLE: usize = 0x33;
const TABLE_LOCAL_CONSTANT: usize = 0x34;
const TABLE_IMPORT_SCOPE: usize = 0x35;
const TABLE_STATE_MACHINE_METHOD: usize = 0x36;
const TABLE_CUSTOM_DEBUG_INFO: usize = 0x37;
/// `MethodDef` — a *type-system* table the PDB references (rows from `#Pdb`).
const TABLE_METHOD_DEF: usize = 0x06;

/// Tag-bit count of the `HasCustomDebugInformation` coded index (27 encodable
/// tables ⇒ 5 bits).
const HCDI_TAG_BITS: u32 = 5;
/// `HasCustomDebugInformation` tag selecting the `Document` table.
const HCDI_TAG_DOCUMENT: u32 = 22;
/// Tables a `HasCustomDebugInformation` coded index can reference — the
/// type-system `HasCustomAttribute` set plus the portable-PDB tables. Only used
/// to size the index (the largest member's row count decides 2 vs 4 bytes).
const HCDI_TABLES: [usize; 27] = [
    0x06, 0x04, 0x01, 0x02, 0x08, 0x09, 0x0A, 0x00, 0x0E, 0x17, 0x14, 0x11, 0x1A, 0x1B, 0x20, 0x23,
    0x26, 0x27, 0x28, 0x2A, 0x2C, 0x2B, 0x30, 0x32, 0x33, 0x34, 0x35,
];

/// `Embedded Source` `CustomDebugInformation` kind GUID
/// `0E8A571B-6926-466E-B4AD-8AB04611F5FE`, in metadata `#GUID` byte order.
const EMBEDDED_SOURCE_GUID: [u8; 16] = [
    0x1b, 0x57, 0x8a, 0x0e, 0x26, 0x69, 0x6e, 0x46, 0xb4, 0xad, 0x8a, 0xb0, 0x46, 0x11, 0xf5, 0xfe,
];

/// `SourceLink` `CustomDebugInformation` kind GUID
/// `CC110556-A091-4D38-9FEC-25AB9A351A6A`, in metadata `#GUID` byte order. This
/// record is module-scoped and its value is the SourceLink JSON document.
const SOURCE_LINK_GUID: [u8; 16] = [
    0x56, 0x05, 0x11, 0xcc, 0x91, 0xa0, 0x38, 0x4d, 0x9f, 0xec, 0x25, 0xab, 0x9a, 0x35, 0x1a, 0x6a,
];

/// `SHA1` document hash-algorithm GUID `FF1816EC-AA5E-4D10-87F7-6F4963833460`,
/// in metadata `#GUID` byte order.
const SHA1_GUID: [u8; 16] = [
    0xec, 0x16, 0x18, 0xff, 0x5e, 0xaa, 0x10, 0x4d, 0x87, 0xf7, 0x6f, 0x49, 0x63, 0x83, 0x34, 0x60,
];

/// `SHA256` document hash-algorithm GUID `8829D00F-11B8-4213-878B-770E8597AC16`,
/// in metadata `#GUID` byte order.
const SHA256_GUID: [u8; 16] = [
    0x0f, 0xd0, 0x29, 0x88, 0xb8, 0x11, 0x13, 0x42, 0x87, 0x8b, 0x77, 0x0e, 0x85, 0x97, 0xac, 0x16,
];

/// The checksum a `Document` row records for its source file: the hash, under
/// the row's algorithm, of the file's raw bytes when the compiler wrote the
/// debug file. The F# compiler hashes the file's raw bytes (`checkSum` in
/// `ilwritepdb.fs` opens and hashes the file stream), so no decoding of the
/// text comes between the two. It opens the file again to do so, after
/// parsing it, so a file saved while the compiler ran is hashed as saved,
/// which can differ from what it parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceChecksum {
    /// A SHA-1 hash.
    Sha1([u8; 20]),
    /// A SHA-256 hash.
    Sha256([u8; 32]),
}

impl SourceChecksum {
    /// Whether `bytes` hash, under this checksum's algorithm, to its value.
    pub fn is_checksum_of(&self, bytes: &[u8]) -> bool {
        use sha1::Digest as _;
        match self {
            SourceChecksum::Sha1(hash) => sha1::Sha1::digest(bytes).as_slice() == hash,
            SourceChecksum::Sha256(hash) => sha2::Sha256::digest(bytes).as_slice() == hash,
        }
    }
}

/// One file's bytes, to compare with many checksums: each algorithm's hash of
/// them is computed once, when a checksum of that algorithm is first
/// compared, and every comparison after it reads that hash.
pub struct ChecksumsOf<'a> {
    bytes: &'a [u8],
    sha1: std::cell::OnceCell<[u8; 20]>,
    sha256: std::cell::OnceCell<[u8; 32]>,
    hashed: std::cell::Cell<usize>,
}

impl<'a> ChecksumsOf<'a> {
    /// `bytes`, hashed under no algorithm yet.
    pub fn new(bytes: &'a [u8]) -> Self {
        ChecksumsOf {
            bytes,
            sha1: std::cell::OnceCell::new(),
            sha256: std::cell::OnceCell::new(),
            hashed: std::cell::Cell::new(0),
        }
    }

    /// Whether the bytes hash, under `checksum`'s algorithm, to its value.
    pub fn is(&self, checksum: &SourceChecksum) -> bool {
        match checksum {
            SourceChecksum::Sha1(hash) => self.sha1() == hash,
            SourceChecksum::Sha256(hash) => self.sha256() == hash,
        }
    }

    /// The bytes' SHA-1 hash, computed the first time it is asked for.
    pub fn sha1(&self) -> &[u8; 20] {
        use sha1::Digest as _;
        self.sha1.get_or_init(|| {
            self.hashed.set(self.hashed.get() + 1);
            sha1::Sha1::digest(self.bytes).into()
        })
    }

    /// The bytes' SHA-256 hash, computed the first time it is asked for.
    pub fn sha256(&self) -> &[u8; 32] {
        use sha2::Digest as _;
        self.sha256.get_or_init(|| {
            self.hashed.set(self.hashed.get() + 1);
            sha2::Sha256::digest(self.bytes).into()
        })
    }

    /// How many times the bytes have been hashed: at most one for each
    /// algorithm.
    pub fn hashed(&self) -> usize {
        self.hashed.get()
    }
}

/// Heap-index byte widths (2 or 4) from the `#~` `HeapSizes` byte.
#[derive(Clone, Copy)]
struct HeapWidths {
    string: usize,
    guid: usize,
    blob: usize,
}

/// One column's on-disk kind, enough to compute its byte width.
#[derive(Clone, Copy)]
enum Col {
    /// 2-byte fixed integer.
    U16,
    /// 4-byte fixed integer.
    U32,
    /// `#Strings` heap index.
    Str,
    /// `#GUID` heap index.
    Guid,
    /// `#Blob` heap index.
    Blob,
    /// Simple index into the table with this index (2 or 4 bytes by its rows).
    Simple(usize),
    /// `HasCustomDebugInformation` coded index.
    HasCustomDebugInfo,
}

/// The columns of portable-PDB table `t`, in order, or `&[]` for a
/// non-PDB/undefined index.
fn pdb_schema(t: usize) -> &'static [Col] {
    use Col::{Blob, Guid, HasCustomDebugInfo, Simple, Str, U16, U32};
    match t {
        TABLE_DOCUMENT => &[Blob, Guid, Blob, Guid],
        TABLE_METHOD_DEBUG_INFO => &[Simple(TABLE_DOCUMENT), Blob],
        TABLE_LOCAL_SCOPE => &[
            Simple(TABLE_METHOD_DEF),
            Simple(TABLE_IMPORT_SCOPE),
            Simple(TABLE_LOCAL_VARIABLE),
            Simple(TABLE_LOCAL_CONSTANT),
            U32,
            U32,
        ],
        TABLE_LOCAL_VARIABLE => &[U16, U16, Str],
        TABLE_LOCAL_CONSTANT => &[Str, Blob],
        TABLE_IMPORT_SCOPE => &[Simple(TABLE_IMPORT_SCOPE), Blob],
        TABLE_STATE_MACHINE_METHOD => &[Simple(TABLE_METHOD_DEF), Simple(TABLE_METHOD_DEF)],
        TABLE_CUSTOM_DEBUG_INFO => &[HasCustomDebugInfo, Guid, Blob],
        _ => &[],
    }
}

/// Byte width of `col` given the heap widths and the (combined) row counts.
fn col_width(col: Col, heap: &HeapWidths, rows: &[u32; 64]) -> usize {
    match col {
        Col::U16 => 2,
        Col::U32 => 4,
        Col::Str => heap.string,
        Col::Guid => heap.guid,
        Col::Blob => heap.blob,
        Col::Simple(t) => simple_index_width(rows[t]),
        Col::HasCustomDebugInfo => hcdi_width(rows),
    }
}

/// Simple-index byte width into a table with `row_count` rows (II.24.2.6): 2
/// bytes when the count fits in 16 bits, else 4.
fn simple_index_width(row_count: u32) -> usize {
    if row_count < (1 << 16) { 2 } else { 4 }
}

/// `HasCustomDebugInformation` coded-index width: 2 bytes when the largest
/// member table's row count fits in `16 - tag_bits` bits, else 4.
fn hcdi_width(rows: &[u32; 64]) -> usize {
    let max = HCDI_TABLES.iter().map(|&t| rows[t]).max().unwrap_or(0);
    if u64::from(max) < (1u64 << (16 - HCDI_TAG_BITS)) {
        2
    } else {
        4
    }
}

/// A parsed portable-PDB metadata image, borrowing the inflated bytes.
pub struct PortablePdb<'a> {
    /// `#Blob` heap.
    blobs: &'a [u8],
    /// `#GUID` heap (`CustomDebugInformation.Kind`).
    guids: &'a [u8],
    /// The `#~` table region following its header — raw table rows.
    tables: &'a [u8],
    /// Combined row counts: the PDB tables `0x30..=0x37` (from `#~`) and the
    /// referenced type-system tables (from `#Pdb`), so coded/simple indexes size
    /// correctly.
    rows: [u32; 64],
    /// Heap-index widths.
    heap: HeapWidths,
    /// Byte stride of one row of each PDB table (`0x30..=0x37`).
    stride: [usize; 64],
    /// Byte offset of each PDB table within the `#~` region.
    offset: [usize; 64],
    /// The 20-byte PDB id from the head of the `#Pdb` stream: a 16-byte GUID
    /// followed by a 4-byte stamp. It uniquely identifies this PDB, and a
    /// sidecar `.pdb` matches its DLL exactly when this equals the DLL's
    /// CodeView debug-directory id ([`super::PdbReference::id`]).
    id: [u8; 20],
}

/// The source location of one sequence point: a row id into the [`Document`
/// table](PortablePdb::document_name) plus a 1-based line and column.
///
/// [`Document` table]: PortablePdb::document_name
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequencePoint {
    /// `Document` table row id (1-based) the point maps into. Resolve to a file
    /// name with [`PortablePdb::document_name`].
    pub document: u32,
    /// 1-based source line.
    pub start_line: u32,
    /// 1-based source column.
    pub start_column: u32,
}

impl<'a> PortablePdb<'a> {
    /// Parse the portable-PDB metadata image (the inflated embedded PDB).
    ///
    /// Fails (`BadMetadataImage` / `MissingPdbStream` / `UnsupportedPdbTable` /
    /// `TableIndexOutOfRange`) only on a structurally malformed image; it
    /// interprets no row here beyond laying out the tables.
    pub fn read(image: &'a [u8]) -> Result<PortablePdb<'a>, PdbError> {
        let bad = || PdbError::BadMetadataImage;

        // --- Metadata root (II.24.2.1) — the image *is* the BSJB blob. ---
        let mut m = Cursor::new(image);
        if m.read_u32().ok_or_else(bad)? != METADATA_SIGNATURE {
            return Err(PdbError::BadMetadataImage);
        }
        m.skip(2 + 2 + 4).ok_or_else(bad)?; // Major, Minor, Reserved
        let version_len = m.read_u32().ok_or_else(bad)? as usize;
        let version_padded = version_len.checked_add(3).ok_or_else(bad)? & !3;
        m.skip(version_padded).ok_or_else(bad)?;
        m.skip(2).ok_or_else(bad)?; // Flags
        let stream_count = m.read_u16().ok_or_else(bad)? as usize;

        // --- Stream headers. ---
        let mut blobs: Option<&[u8]> = None;
        let mut guids: Option<&[u8]> = None;
        let mut tilde: Option<&[u8]> = None;
        let mut pdb: Option<&[u8]> = None;
        for _ in 0..stream_count {
            let off = m.read_u32().ok_or_else(bad)? as usize;
            let size = m.read_u32().ok_or_else(bad)? as usize;
            let name = read_stream_name(&mut m).ok_or_else(bad)?;
            let end = off.checked_add(size).ok_or_else(bad)?;
            let region = image.get(off..end).ok_or_else(bad)?;
            match name.as_slice() {
                b"#Blob" => blobs = Some(region),
                b"#GUID" => guids = Some(region),
                b"#~" => tilde = Some(region),
                b"#Pdb" => pdb = Some(region),
                _ => {} // #Strings / #US: not read by the current accessors.
            }
        }
        let tilde = tilde.ok_or(PdbError::MissingPdbStream("#~"))?;
        let blobs = blobs.ok_or(PdbError::MissingPdbStream("#Blob"))?;
        let pdb = pdb.ok_or(PdbError::MissingPdbStream("#Pdb"))?;

        // --- "#~" table-stream header (II.24.2.6): heap widths + PDB-table rows.
        let mut t = Cursor::new(tilde);
        t.skip(4 + 1 + 1).ok_or_else(bad)?; // Reserved, Major, Minor
        let heap_sizes_byte = t.read_u8().ok_or_else(bad)?;
        // The `ExtraData` flag (0x40) inserts a field this reader doesn't skip.
        if heap_sizes_byte & 0x40 != 0 {
            return Err(PdbError::BadMetadataImage);
        }
        t.skip(1).ok_or_else(bad)?; // Reserved (== 1)
        let valid = t.read_u64().ok_or_else(bad)?;
        t.skip(8).ok_or_else(bad)?; // Sorted
        let mut rows = [0u32; 64];
        for (i, row) in rows.iter_mut().enumerate() {
            if valid & (1u64 << i) != 0 {
                // A portable PDB's `#~` carries only the PDB-specific tables.
                if !(TABLE_DOCUMENT..=TABLE_CUSTOM_DEBUG_INFO).contains(&i) {
                    return Err(PdbError::UnsupportedPdbTable(i));
                }
                *row = t.read_u32().ok_or_else(bad)?;
            }
        }
        let tables = tilde.get(t.position()..).ok_or_else(bad)?;

        // --- "#Pdb" stream: referenced type-system table row counts. These size
        // simple/coded indexes that point into the partner assembly's tables. ---
        let mut p = Cursor::new(pdb);
        let id: [u8; 20] = p
            .read_bytes(20)
            .ok_or_else(bad)?
            .try_into()
            .expect("read_bytes(20) yields exactly 20 bytes");
        p.skip(4).ok_or_else(bad)?; // EntryPoint token
        let referenced = p.read_u64().ok_or_else(bad)?;
        for (i, row) in rows.iter_mut().enumerate() {
            if referenced & (1u64 << i) != 0 {
                let count = p.read_u32().ok_or_else(bad)?;
                // Referenced tables are type-system tables; never the PDB tables
                // (whose rows came from `#~`). Read every referenced count to
                // stay aligned, but never clobber a PDB row count.
                if i < TABLE_DOCUMENT {
                    *row = count;
                }
            }
        }

        let heap = HeapWidths {
            string: if heap_sizes_byte & 0x01 != 0 { 4 } else { 2 },
            guid: if heap_sizes_byte & 0x02 != 0 { 4 } else { 2 },
            blob: if heap_sizes_byte & 0x04 != 0 { 4 } else { 2 },
        };

        // --- Lay out the PDB tables consecutively in index order. ---
        let mut stride = [0usize; 64];
        let mut offset = [0usize; 64];
        let mut running = 0usize;
        for table in TABLE_DOCUMENT..=TABLE_CUSTOM_DEBUG_INFO {
            offset[table] = running;
            let s: usize = pdb_schema(table)
                .iter()
                .map(|&c| col_width(c, &heap, &rows))
                .sum();
            stride[table] = s;
            let bytes = (rows[table] as usize)
                .checked_mul(s)
                .ok_or(PdbError::TableIndexOutOfRange)?;
            running = running
                .checked_add(bytes)
                .ok_or(PdbError::TableIndexOutOfRange)?;
        }
        if running > tables.len() {
            return Err(PdbError::TableIndexOutOfRange);
        }

        Ok(PortablePdb {
            blobs,
            guids: guids.unwrap_or(&[]),
            tables,
            rows,
            heap,
            stride,
            offset,
            id,
        })
    }

    /// The 20-byte PDB id (16-byte GUID + 4-byte stamp) from the head of the
    /// `#Pdb` stream. A sidecar `.pdb` belongs to a given DLL exactly when this
    /// equals the DLL's CodeView debug-directory id
    /// ([`super::PdbReference::id`]); comparing them rejects a stale sidecar
    /// left next to a rebuilt assembly.
    pub fn id(&self) -> [u8; 20] {
        self.id
    }

    /// The little-endian value of column `col` (0-based) in row `row` (0-based)
    /// of PDB `table` — a fixed integer, heap index, simple index, or coded
    /// index. The row/column are bounds-checked against the `#~` region.
    fn col_value(&self, table: usize, row: u32, col: usize) -> Result<u32, PdbError> {
        let schema = pdb_schema(table);
        let row_off = self.offset[table]
            .checked_add(
                (row as usize)
                    .checked_mul(self.stride[table])
                    .ok_or(PdbError::TableIndexOutOfRange)?,
            )
            .ok_or(PdbError::TableIndexOutOfRange)?;
        let col_off: usize = schema[..col]
            .iter()
            .map(|&c| col_width(c, &self.heap, &self.rows))
            .sum();
        let width = col_width(schema[col], &self.heap, &self.rows);
        let start = row_off
            .checked_add(col_off)
            .ok_or(PdbError::TableIndexOutOfRange)?;
        let bytes = self
            .tables
            .get(start..start + width)
            .ok_or(PdbError::TableIndexOutOfRange)?;
        Ok(read_heap_index(bytes))
    }

    /// Number of rows in the `Document` table (1-based RIDs run `1..=count`).
    pub fn document_count(&self) -> u32 {
        self.rows[TABLE_DOCUMENT]
    }

    /// The source file name of `Document` row `rid` (1-based), decoded from its
    /// path-compressed `Name` blob. The string is the document path as the
    /// compiler recorded it (often an absolute or SourceLink-mapped path).
    pub fn document_name(&self, rid: u32) -> Result<String, PdbError> {
        if rid == 0 || rid > self.rows[TABLE_DOCUMENT] {
            return Err(PdbError::TableIndexOutOfRange);
        }
        // `Name` is column 0 (a `#Blob` index).
        let name_idx = self.col_value(TABLE_DOCUMENT, rid - 1, 0)?;
        let name_blob = blob_at(self.blobs, name_idx)?;
        decode_document_name(self.blobs, name_blob)
    }

    /// The checksum `Document` row `rid` (1-based) records for its source file.
    /// `Ok(None)` when the row records no algorithm (a document the compiler
    /// could not hash, such as the `unknown` file fsc names for code with no
    /// source). Fails (`MalformedDocumentChecksum`) on an algorithm other than
    /// SHA-1 and SHA-256, a hash whose length is not that algorithm's, or a
    /// hash with no algorithm.
    pub fn document_checksum(&self, rid: u32) -> Result<Option<SourceChecksum>, PdbError> {
        if rid == 0 || rid > self.rows[TABLE_DOCUMENT] {
            return Err(PdbError::TableIndexOutOfRange);
        }
        // `HashAlgorithm` is column 1 (a `#GUID` index), `Hash` column 2 (a
        // `#Blob` index).
        let algorithm_idx = self.col_value(TABLE_DOCUMENT, rid - 1, 1)?;
        let hash_idx = self.col_value(TABLE_DOCUMENT, rid - 1, 2)?;
        let hash = blob_at(self.blobs, hash_idx)?;
        if algorithm_idx == 0 {
            return if hash.is_empty() {
                Ok(None)
            } else {
                Err(PdbError::MalformedDocumentChecksum)
            };
        }
        let algorithm = guid_at(self.guids, algorithm_idx)?;
        let checksum = if algorithm == SHA1_GUID {
            hash.try_into().map(SourceChecksum::Sha1).ok()
        } else if algorithm == SHA256_GUID {
            hash.try_into().map(SourceChecksum::Sha256).ok()
        } else {
            None
        };
        checksum
            .map(Some)
            .ok_or(PdbError::MalformedDocumentChecksum)
    }

    /// Number of rows in the `MethodDebugInformation` table — equal to the
    /// partner assembly's `MethodDef` count, since the tables are parallel.
    /// A method's `MethodDef` row id is its row id here.
    pub fn method_debug_info_count(&self) -> u32 {
        self.rows[TABLE_METHOD_DEBUG_INFO]
    }

    /// The first non-hidden sequence point of the method whose `MethodDef` row
    /// id is `method_rid` (1-based) — the source location go-to-definition jumps
    /// to. `Ok(None)` when the method carries no sequence points (no source
    /// mapping: compiler-generated, abstract, or all-hidden).
    pub fn method_first_sequence_point(
        &self,
        method_rid: u32,
    ) -> Result<Option<SequencePoint>, PdbError> {
        if method_rid == 0 || method_rid > self.rows[TABLE_METHOD_DEBUG_INFO] {
            return Err(PdbError::TableIndexOutOfRange);
        }
        // Column 0: Document (simple index). Column 1: SequencePoints (#Blob).
        let document_column = self.col_value(TABLE_METHOD_DEBUG_INFO, method_rid - 1, 0)?;
        let sp_index = self.col_value(TABLE_METHOD_DEBUG_INFO, method_rid - 1, 1)?;
        if sp_index == 0 {
            return Ok(None); // No sequence points for this method.
        }
        let blob = blob_at(self.blobs, sp_index).map_err(|_| PdbError::MalformedSequencePoints)?;
        decode_first_sequence_point(blob, document_column, self.rows[TABLE_DOCUMENT])
    }

    /// The *embedded source text* of `Document` row `rid` (1-based), if the PDB
    /// embeds it (an `Embedded Source` `CustomDebugInformation` whose parent is
    /// that document). `Ok(None)` when the document carries no embedded source —
    /// then the source must come from SourceLink / the filesystem instead.
    ///
    /// This is what lets go-to-definition into a referenced assembly work fully
    /// offline: the source bytes travel inside the PDB inside the DLL.
    pub fn document_embedded_source(&self, rid: u32) -> Result<Option<String>, PdbError> {
        if rid == 0 || rid > self.rows[TABLE_DOCUMENT] {
            return Err(PdbError::TableIndexOutOfRange);
        }
        for row in 0..self.rows[TABLE_CUSTOM_DEBUG_INFO] {
            // Parent is a `HasCustomDebugInformation` coded index: low tag bits
            // select the table, the rest is the 1-based row id.
            let parent = self.col_value(TABLE_CUSTOM_DEBUG_INFO, row, 0)?;
            if parent & ((1 << HCDI_TAG_BITS) - 1) != HCDI_TAG_DOCUMENT
                || parent >> HCDI_TAG_BITS != rid
            {
                continue;
            }
            let kind_idx = self.col_value(TABLE_CUSTOM_DEBUG_INFO, row, 1)?;
            if guid_at(self.guids, kind_idx)? != EMBEDDED_SOURCE_GUID {
                continue;
            }
            let value_idx = self.col_value(TABLE_CUSTOM_DEBUG_INFO, row, 2)?;
            let value =
                blob_at(self.blobs, value_idx).map_err(|_| PdbError::MalformedEmbeddedSource)?;
            return Ok(Some(decode_embedded_source(value)?));
        }
        Ok(None)
    }

    /// The module's **SourceLink** JSON document, if present — a
    /// `{ "documents": { "<path-prefix>*": "<url-prefix>*" } }` map from build
    /// source paths to fetchable URLs. Returned verbatim (UTF-8); parsing the map
    /// and resolving a document name to a URL is left to the caller (so this
    /// crate stays free of a JSON dependency).
    ///
    /// This is how a SourceLink-only document (one with no embedded source —
    /// most of FSharp.Core, including `printf.fs`) is turned into a fetchable
    /// URL for go-to-definition.
    pub fn sourcelink_json(&self) -> Result<Option<String>, PdbError> {
        for row in 0..self.rows[TABLE_CUSTOM_DEBUG_INFO] {
            let kind_idx = self.col_value(TABLE_CUSTOM_DEBUG_INFO, row, 1)?;
            if guid_at(self.guids, kind_idx)? != SOURCE_LINK_GUID {
                continue;
            }
            let value_idx = self.col_value(TABLE_CUSTOM_DEBUG_INFO, row, 2)?;
            let value =
                blob_at(self.blobs, value_idx).map_err(|_| PdbError::MalformedSourceLink)?;
            return Ok(Some(
                String::from_utf8(value.to_vec()).map_err(|_| PdbError::MalformedSourceLink)?,
            ));
        }
        Ok(None)
    }
}

/// Read a stream-header name: ASCII, NUL-terminated, padded with NULs to a
/// 4-byte boundary. Mirrors `reader::metadata::read_stream_name` (kept local so
/// the PDB reader doesn't reach into the PE-coupled reader's internals).
fn read_stream_name(c: &mut Cursor) -> Option<Vec<u8>> {
    let mut name = Vec::new();
    loop {
        let chunk = c.read_bytes(4)?;
        if let Some(nul) = chunk.iter().position(|&b| b == 0) {
            name.extend_from_slice(&chunk[..nul]);
            return Some(name);
        }
        name.extend_from_slice(chunk);
        if name.len() > 32 {
            return None;
        }
    }
}

/// A little-endian heap index from its 2 or 4 on-disk bytes.
fn read_heap_index(bytes: &[u8]) -> u32 {
    let mut value = 0u32;
    for (i, &b) in bytes.iter().enumerate() {
        value |= u32::from(b) << (8 * i);
    }
    value
}

/// The length-prefixed blob at `index` in `#Blob` (II.24.2.4). Index 0 is
/// read like any other: it is the empty blob on a heap whose first byte is 0,
/// as II.24.2.4 requires.
fn blob_at(blobs: &[u8], index: u32) -> Result<&[u8], PdbError> {
    let rest = blobs
        .get(index as usize..)
        .ok_or(PdbError::TableIndexOutOfRange)?;
    let mut c = Cursor::new(rest);
    let len = c
        .read_compressed_u32()
        .ok_or(PdbError::TableIndexOutOfRange)? as usize;
    let start = c.position();
    let end = start
        .checked_add(len)
        .ok_or(PdbError::TableIndexOutOfRange)?;
    rest.get(start..end).ok_or(PdbError::TableIndexOutOfRange)
}

/// The 16-byte GUID at 1-based `index` in `#GUID` (II.24.2.5). Index 0 means
/// "no GUID" and is refused here.
fn guid_at(guids: &[u8], index: u32) -> Result<[u8; 16], PdbError> {
    if index == 0 {
        return Err(PdbError::TableIndexOutOfRange);
    }
    let start = (index as usize - 1)
        .checked_mul(16)
        .ok_or(PdbError::TableIndexOutOfRange)?;
    let end = start
        .checked_add(16)
        .ok_or(PdbError::TableIndexOutOfRange)?;
    let bytes = guids
        .get(start..end)
        .ok_or(PdbError::TableIndexOutOfRange)?;
    let mut g = [0u8; 16];
    g.copy_from_slice(bytes);
    Ok(g)
}

/// Decode a portable-PDB *document-name blob*: a single separator byte followed
/// by a sequence of compressed `#Blob` heap indices ("parts"). The name is the
/// parts' blobs joined by the separator char, and a 0 separator joins them
/// with nothing between. Every part, index 0 included, is read from the heap
/// as `System.Reflection.Metadata` reads it, so part 0 is the empty string
/// only on a heap whose first byte is 0 (II.24.2.4 requires it, but neither
/// this reader nor the reference checks it).
///
/// Refused where `System.Reflection.Metadata`'s `BlobHeap.GetDocumentName`
/// refuses — an empty blob (no separator), a separator past 0x7F, a part that
/// is no compressed integer, a part whose blob overruns the heap — and
/// beyond it: a part whose blob length is cut short, has a reserved lead
/// byte or sits at the heap's end (the reference reads those parts as
/// empty), and a part that is not UTF-8 on its own (the reference answers
/// with replacement characters).
fn decode_document_name(blobs: &[u8], name_blob: &[u8]) -> Result<String, PdbError> {
    let err = || PdbError::MalformedDocumentName;
    let (&separator, parts) = name_blob.split_first().ok_or_else(err)?;
    if separator > 0x7F {
        return Err(err());
    }
    let mut out = String::new();
    let mut c = Cursor::new(parts);
    let mut first = true;
    while c.position() < parts.len() {
        let idx = c.read_compressed_u32().ok_or_else(err)?;
        if !first && separator != 0 {
            out.push(char::from(separator));
        }
        first = false;
        let part = blob_at(blobs, idx).map_err(|_| err())?;
        out.push_str(std::str::from_utf8(part).map_err(|_| err())?);
    }
    Ok(out)
}

/// The largest line `System.Reflection.Metadata` (as .NET 10 ships it)
/// accepts as a point's end: `AddLines` refuses from `0xFEEFEE`, the hidden
/// line, up.
const MAX_END_LINE: u32 = 0xFE_EFED;

/// The largest row id a document handle can carry (`TokenTypeIds.RIDMask`).
const MAX_ROW_ID: u32 = 0xFF_FFFF;

/// Decode a method's sequence-points blob far enough to return its **first
/// non-hidden** sequence point — the method's first mapped source location —
/// or `None` if every point is hidden.
///
/// `document_column` is the `MethodDebugInformation.Document` value: nonzero
/// names the method's single document; 0 means the document comes from the
/// blob header's `InitialDocument` and may change mid-stream via document
/// records. Only the records up to the first non-hidden point are decoded.
///
/// Up to that point the blob is refused wherever `System.Reflection.Metadata`'s
/// `SequencePointCollection` enumerator refuses it (in .NET 10, which refuses
/// everything the later releases do): an integer cut short or with a reserved
/// lead byte; a blob ending after its header or after a document record (the
/// reader then expects a record); a document row id read from the blob that
/// is 0 or past [`MAX_ROW_ID`]; an IL offset, accumulated over every record,
/// past `i32::MAX`; and on the first visible point, a start column past
/// `0xFFFF`, an end line past [`MAX_END_LINE`] or an end column outside
/// `0..0xFFFF`. An empty blob is refused too, where the reference reads no
/// points.
///
/// `document_count` is the `Document` table's row count. The document RID that
/// ends up on the returned point is a 1-based row id into that table, so any
/// value outside `1..=document_count` is refused as a malformed reference
/// (rather than surfacing later as an apparently-valid point whose name
/// happens not to resolve) — every returned [`SequencePoint`] names a real
/// document by construction.
fn decode_first_sequence_point(
    blob: &[u8],
    document_column: u32,
    document_count: u32,
) -> Result<Option<SequencePoint>, PdbError> {
    let err = || PdbError::MalformedSequencePoints;
    let mut c = Cursor::new(blob);
    let read_document = |c: &mut Cursor| -> Result<u32, PdbError> {
        let row = c.read_compressed_u32().ok_or_else(err)?;
        if row == 0 || row > MAX_ROW_ID {
            return Err(err());
        }
        Ok(row)
    };

    // Header: LocalSignature (always), then InitialDocument iff Document == 0.
    let _local_signature = c.read_compressed_u32().ok_or_else(err)?;
    let mut current_document = if document_column == 0 {
        read_document(&mut c)?
    } else {
        document_column
    };

    // The IL offset so far; the first record's δILOffset is absolute.
    let mut offset: Option<i32> = None;
    loop {
        let delta_il = c.read_compressed_u32().ok_or_else(err)?;
        // A δILOffset of 0 on a *non-first* record is a document record (a
        // document switch), not a sequence point. The first record's δIL is the
        // absolute IL offset and may legitimately be 0.
        if delta_il == 0 && offset.is_some() {
            current_document = read_document(&mut c)?;
            continue;
        }
        let delta_il = i32::try_from(delta_il).map_err(|_| err())?;
        offset = Some(match offset {
            None => delta_il,
            Some(o) => o.checked_add(delta_il).ok_or_else(err)?,
        });

        // ΔColumns is unsigned when ΔLines == 0, signed otherwise. A point is
        // hidden iff ΔLines == 0 and ΔColumns == 0 (and then carries no start
        // line/column); a ΔLines > 0 point is never hidden.
        let delta_lines = c.read_compressed_u32().ok_or_else(err)?;
        let delta_columns = if delta_lines == 0 {
            i64::from(c.read_compressed_u32().ok_or_else(err)?)
        } else {
            i64::from(c.read_compressed_i32().ok_or_else(err)?)
        };
        if delta_lines == 0 && delta_columns == 0 {
            if c.position() == blob.len() {
                return Ok(None);
            }
            continue;
        }

        // First non-hidden point: StartLine/StartColumn are absolute (unsigned).
        let start_line = c.read_compressed_u32().ok_or_else(err)?;
        let start_column = c.read_compressed_u32().ok_or_else(err)?;
        if start_column > 0xFFFF {
            return Err(err());
        }
        let end_line = u64::from(start_line) + u64::from(delta_lines);
        let end_column = i64::from(start_column) + delta_columns;
        if end_line > u64::from(MAX_END_LINE) || !(0..0xFFFF).contains(&end_column) {
            return Err(err());
        }
        // The document RID is 1-based into the `Document` table; a value of 0 or
        // past the last row is a malformed reference, not a usable location.
        if current_document == 0 || current_document > document_count {
            return Err(err());
        }
        return Ok(Some(SequencePoint {
            document: current_document,
            start_line,
            start_column,
        }));
    }
}

/// Decode an `Embedded Source` `CustomDebugInformation` value blob: a 4-byte
/// little-endian `format` followed by content. `format == 0` means the content
/// is the raw UTF-8 source; `format > 0` means it is raw-deflate-compressed and
/// `format` is the decompressed byte length. A leading UTF-8 BOM is stripped.
fn decode_embedded_source(value: &[u8]) -> Result<String, PdbError> {
    let err = || PdbError::MalformedEmbeddedSource;
    let format_bytes: [u8; 4] = value.get(0..4).ok_or_else(err)?.try_into().unwrap();
    let format = i32::from_le_bytes(format_bytes);
    let content = &value[4..];
    let bytes = if format == 0 {
        content.to_vec()
    } else if format > 0 {
        decompress_deflate_exact(content, format as usize)
            .map_err(|_| PdbError::MalformedEmbeddedSource)?
    } else {
        return Err(err());
    };
    let text = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    String::from_utf8(text.to_vec()).map_err(|_| PdbError::MalformedEmbeddedSource)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Range;

    #[test]
    fn a_checksum_is_of_exactly_the_bytes_it_hashes() {
        // FIPS 180-2's test vectors for "abc".
        let sha1 = SourceChecksum::Sha1([
            0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50,
            0xc2, 0x6c, 0x9c, 0xd0, 0xd8, 0x9d,
        ]);
        let sha256 = SourceChecksum::Sha256([
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ]);
        for checksum in [sha1, sha256] {
            assert!(checksum.is_checksum_of(b"abc"), "{checksum:?}");
            assert!(!checksum.is_checksum_of(b"abd"), "{checksum:?}");
            assert!(!checksum.is_checksum_of(b"\xEF\xBB\xBFabc"), "{checksum:?}");
        }
    }

    /// A `#Blob` heap with the empty blob at index 0 and `"src"` / `"FSharp.Core"`
    /// / `"printf.fs"` at indices 1 / 5 / 17 (each blob is a 1-byte length prefix
    /// — all parts are < 128 bytes — followed by its UTF-8 bytes).
    fn blob_heap() -> Vec<u8> {
        let mut h = vec![0u8]; // index 0 = the empty blob
        for s in ["src", "FSharp.Core", "printf.fs"] {
            h.push(s.len() as u8);
            h.extend_from_slice(s.as_bytes());
        }
        h
    }

    /// A document-name blob: a separator byte followed by the compressed part
    /// indices (all < 128, so each is one byte).
    fn name_blob(separator: u8, parts: &[u8]) -> Vec<u8> {
        let mut v = vec![separator];
        v.extend_from_slice(parts);
        v
    }

    #[test]
    fn document_name_joins_parts_with_separator() {
        let heap = blob_heap();
        let name = decode_document_name(&heap, &name_blob(b'\\', &[1, 5, 17])).unwrap();
        assert_eq!(name, r"src\FSharp.Core\printf.fs");
    }

    #[test]
    fn empty_leading_part_yields_leading_separator() {
        let mut heap = blob_heap();
        // Part 0 (the empty blob), then "src" → "/src" (the empty first part
        // gives the leading separator).
        let name = decode_document_name(&heap, &name_blob(b'/', &[0, 1])).unwrap();
        assert_eq!(name, "/src");
        // Part 0 is read from the heap: where its first byte is no blob
        // length at all, the part is refused.
        heap[0] = 0xE0;
        assert!(matches!(
            decode_document_name(&heap, &name_blob(b'/', &[0, 1])),
            Err(PdbError::MalformedDocumentName)
        ));
    }

    /// Part 0 is read from the heap like any other part: on a heap whose
    /// first byte is not 0 (malformed, but neither the reader nor the
    /// reference checks it) it is the blob there, as the reference reads it.
    #[test]
    fn part_zero_reads_the_blob_at_offset_zero() {
        let heap = [3, b's', b'r', b'c', 2, b'/', 0];
        let name_blob = blob_at(&heap, 4).unwrap();
        assert_eq!(name_blob, [b'/', 0]);
        assert_eq!(decode_document_name(&heap, name_blob).unwrap(), "src");
    }

    #[test]
    fn zero_separator_concatenates_parts() {
        let heap = blob_heap();
        // "src" then "FSharp.Core", joined by nothing.
        let name = decode_document_name(&heap, &name_blob(0, &[1, 5])).unwrap();
        assert_eq!(name, "srcFSharp.Core");
    }

    #[test]
    fn empty_name_blob_is_refused_and_a_lone_separator_is_empty() {
        // No separator byte: `System.Reflection.Metadata` fails to read one.
        assert!(matches!(
            decode_document_name(&[0u8], &[]),
            Err(PdbError::MalformedDocumentName)
        ));
        // A lone separator with no parts is the empty name.
        assert_eq!(
            decode_document_name(&[0u8], &name_blob(b'/', &[])).unwrap(),
            ""
        );
    }

    #[test]
    fn part_index_past_the_heap_is_malformed() {
        let heap = blob_heap();
        // Index 99 isn't a blob in this heap.
        assert!(matches!(
            decode_document_name(&heap, &name_blob(b'/', &[99])),
            Err(PdbError::MalformedDocumentName)
        ));
    }

    /// `System.Reflection.Metadata` refuses a separator past 0x7F
    /// (`BlobHeap.GetDocumentName`: `Invalid document name.`).
    #[test]
    fn separator_past_ascii_is_refused() {
        assert!(matches!(
            decode_document_name(&blob_heap(), &name_blob(0xFF, &[1])),
            Err(PdbError::MalformedDocumentName)
        ));
    }

    // --- Sequence-points codec ---------------------------------------------
    //
    // Every field in these synthetic blobs is < 128, so each compressed integer
    // is a single byte and the blob can be written as a plain byte slice.
    // Records used here keep ΔLines == 0, so ΔColumns is the unsigned form
    // throughout (a ΔLines > 0 record would encode ΔColumns as a signed value).

    #[test]
    fn first_non_hidden_point_after_a_hidden_one() {
        // Document column = 5 (nonzero ⇒ no InitialDocument in the header).
        // Header: LocalSig=0.
        // Record 1 (first, hidden): δIL=0, ΔLines=0, ΔColumns=0.
        // Record 2 (non-hidden): δIL=5, ΔLines=0, ΔColumns=10, StartLine=42, StartColumn=7.
        // Record 3 (non-hidden, after the first): δIL=1, ΔLines=0, ΔColumns=1,
        // then signed deltas +1 (encoded 2) and 0, so it starts at (43, 7).
        let blob = [
            0, /*hidden*/ 0, 0, 0, /*point*/ 5, 0, 10, 42, 7, /*point*/ 1, 0, 1, 2,
            0,
        ];
        let sp = decode_first_sequence_point(&blob, 5, 8).unwrap().unwrap();
        assert_eq!(
            sp,
            SequencePoint {
                document: 5,
                start_line: 42,
                start_column: 7
            }
        );
    }

    #[test]
    fn document_record_switches_the_current_document() {
        // Document column = 0 ⇒ header carries InitialDocument=3.
        // Record 1 (first, hidden): δIL=0, ΔLines=0, ΔColumns=0.
        // Record 2 (document record): δIL=0 (non-first), Document=8.
        // Record 3 (non-hidden): δIL=5, ΔLines=0, ΔColumns=10, StartLine=42, StartColumn=7.
        let blob = [
            0, 3, /*hidden*/ 0, 0, 0, /*doc-record*/ 0, 8, /*point*/ 5, 0, 10, 42, 7,
        ];
        let sp = decode_first_sequence_point(&blob, 0, 8).unwrap().unwrap();
        assert_eq!(
            sp,
            SequencePoint {
                document: 8, // the document-record's document, not InitialDocument
                start_line: 42,
                start_column: 7
            }
        );
        // Without the document record, the point is in InitialDocument.
        let blob = [
            0, 3, /*hidden*/ 0, 0, 0, /*point*/ 5, 0, 10, 42, 7,
        ];
        let sp = decode_first_sequence_point(&blob, 0, 8).unwrap().unwrap();
        assert_eq!(sp.document, 3);
    }

    #[test]
    fn first_record_non_hidden_is_absolute() {
        // The very first record being non-hidden: its δIL (0 here, then 3) is
        // the absolute IL offset (not a document record), and
        // Start{Line,Column} are absolute.
        // So is a point whose ΔLines is 1 and whose signed ΔColumns is 0, and
        // one whose StartLine (128) takes two bytes.
        for (blob, start_line) in [
            (&[0, /*point*/ 0, 0, 4, 100, 12][..], 100),
            (&[0, /*point*/ 3, 1, 0, 100, 12], 100),
            (&[0, /*point*/ 3, 0, 4, 0x80, 0x80, 12], 128),
        ] {
            let sp = decode_first_sequence_point(blob, 9, 9).unwrap().unwrap();
            assert_eq!(
                sp,
                SequencePoint {
                    document: 9,
                    start_line,
                    start_column: 12
                },
                "{blob:?}"
            );
        }
    }

    #[test]
    fn no_records_is_refused_and_all_hidden_is_none() {
        // Header only (LocalSig=0), no records: the reference reads a record
        // after the header and finds none.
        assert!(matches!(
            decode_first_sequence_point(&[0], 5, 8),
            Err(PdbError::MalformedSequencePoints)
        ));
        // Header + a single hidden record → no source location.
        assert_eq!(
            decode_first_sequence_point(&[0, 0, 0, 0], 5, 8).unwrap(),
            None
        );
        // Two hidden records, the second at δIL=1.
        assert_eq!(
            decode_first_sequence_point(&[0, 0, 0, 0, 1, 0, 0], 5, 8).unwrap(),
            None
        );
    }

    #[test]
    fn truncated_blob_is_malformed() {
        // Claims a point (δIL=5, ΔLines=0, ΔColumns=10) but stops before
        // StartLine/StartColumn, or before StartColumn alone.
        for blob in [&[0, 5, 0, 10][..], &[0, 5, 0, 10, 42]] {
            assert!(
                matches!(
                    decode_first_sequence_point(blob, 5, 8),
                    Err(PdbError::MalformedSequencePoints)
                ),
                "{blob:?}"
            );
        }
    }

    #[test]
    fn document_rid_zero_is_malformed() {
        // A point whose document RID is 0 (no valid 1-based row) must fail
        // loudly rather than return an apparently-valid point. Column = 0 with
        // an InitialDocument of 0 in the header.
        let blob = [0, 0, /*point*/ 3, 0, 4, 100, 12];
        assert!(matches!(
            decode_first_sequence_point(&blob, 0, 8),
            Err(PdbError::MalformedSequencePoints)
        ));
        // Row 1 is the first valid one.
        let blob = [0, 1, /*point*/ 3, 0, 4, 100, 12];
        let sp = decode_first_sequence_point(&blob, 0, 8).unwrap().unwrap();
        assert_eq!(sp.document, 1);
    }

    #[test]
    fn document_rid_past_the_table_is_malformed() {
        // Document column = 9, but the Document table has only 8 rows: an
        // out-of-range reference, so no usable location.
        let blob = [0, /*point*/ 3, 0, 4, 100, 12];
        assert!(matches!(
            decode_first_sequence_point(&blob, 9, 8),
            Err(PdbError::MalformedSequencePoints)
        ));
    }

    #[test]
    fn document_switch_to_out_of_range_rid_is_malformed() {
        // Header InitialDocument=3 (valid), then a document-switch record moves
        // to RID 6, the first past the 5-row table, before the first real
        // point.
        let blob = [
            0, 3, /*hidden*/ 0, 0, 0, /*doc-record*/ 0, 6, /*point*/ 5, 0, 10, 42, 7,
        ];
        assert!(matches!(
            decode_first_sequence_point(&blob, 0, 5),
            Err(PdbError::MalformedSequencePoints)
        ));
    }

    /// An `InitialDocument` of row 0 is refused when it is read, even when a
    /// document record moves to a valid row before the first point
    /// (`System.Reflection.Metadata`'s `ReadDocumentHandle`: `Invalid
    /// handle.`).
    #[test]
    fn initial_document_row_zero_is_refused() {
        let blob = [
            0, 0, /*hidden*/ 0, 0, 0, /*doc-record*/ 0, 1, /*point*/ 3, 0, 10, 42, 7,
        ];
        assert!(matches!(
            decode_first_sequence_point(&blob, 0, 8),
            Err(PdbError::MalformedSequencePoints)
        ));
    }

    // --- Embedded-source value codec ---------------------------------------

    /// `format` (4-byte LE) followed by `content`.
    fn embedded_value(format: i32, content: &[u8]) -> Vec<u8> {
        let mut v = format.to_le_bytes().to_vec();
        v.extend_from_slice(content);
        v
    }

    fn deflate(bytes: &[u8]) -> Vec<u8> {
        use flate2::{Compression, write::DeflateEncoder};
        use std::io::Write;
        let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn uncompressed_embedded_source_is_returned_verbatim() {
        let src = "let printfn fmt = ...\n";
        let value = embedded_value(0, src.as_bytes());
        assert_eq!(decode_embedded_source(&value).unwrap(), src);
        assert_eq!(decode_embedded_source(&embedded_value(0, b"")).unwrap(), "");
    }

    #[test]
    fn compressed_embedded_source_inflates() {
        let src = "module Microsoft.FSharp.Core.Printf\nlet printfn = ...\n";
        let value = embedded_value(src.len() as i32, &deflate(src.as_bytes()));
        assert_eq!(decode_embedded_source(&value).unwrap(), src);
        // The smallest positive format, 1, is a compressed length too.
        let value = embedded_value(1, &deflate(b"x"));
        assert_eq!(decode_embedded_source(&value).unwrap(), "x");
    }

    #[test]
    fn utf8_bom_is_stripped() {
        let mut content = vec![0xEF, 0xBB, 0xBF];
        content.extend_from_slice(b"namespace N\n");
        let value = embedded_value(0, &content);
        assert_eq!(decode_embedded_source(&value).unwrap(), "namespace N\n");
        // The BOM is stripped from the inflated text, not the stored bytes.
        let value = embedded_value(content.len() as i32, &deflate(&content));
        assert_eq!(decode_embedded_source(&value).unwrap(), "namespace N\n");
    }

    #[test]
    fn embedded_source_too_short_or_negative_is_malformed() {
        // Fewer than 4 bytes for the format field.
        assert!(matches!(
            decode_embedded_source(&[0, 0]),
            Err(PdbError::MalformedEmbeddedSource)
        ));
        // A negative format is invalid.
        for format in [-1, i32::MIN] {
            let value = embedded_value(format, b"junk");
            assert!(
                matches!(
                    decode_embedded_source(&value),
                    Err(PdbError::MalformedEmbeddedSource)
                ),
                "{format}"
            );
        }
    }

    #[test]
    fn compressed_embedded_source_size_mismatch_is_malformed() {
        let src = b"hello";
        // Declare the wrong decompressed length, short or long.
        for format in [4, 999] {
            let value = embedded_value(format, &deflate(src));
            assert!(
                matches!(
                    decode_embedded_source(&value),
                    Err(PdbError::MalformedEmbeddedSource)
                ),
                "{format}"
            );
        }
    }

    // --- A model of the blob codecs ------------------------------------------
    //
    // The cases lay heaps and blobs from a description (an integer's value and
    // the width it takes, a sequence-point record, a format and its content)
    // and hold each decoder to what the description says the bytes mean, on
    // the bytes whole, with a byte after them, and cut at every length.

    /// An ECMA-335 II.23.2 unsigned compressed integer in `width` bytes (1, 2
    /// or 4), which need not be the shortest that holds it.
    fn enc_u32(value: u32, width: usize) -> Vec<u8> {
        match width {
            1 if value < 0x80 => vec![value as u8],
            2 if value < 0x4000 => vec![0x80 | (value >> 8) as u8, value as u8],
            4 if value < 0x2000_0000 => {
                let mut b = value.to_be_bytes();
                b[0] |= 0xC0;
                b.to_vec()
            }
            _ => panic!("{value:#x} does not fit {width} bytes"),
        }
    }

    /// The widths a compressed `value` fits.
    fn widths(value: u32) -> Vec<usize> {
        [(1, 0x80), (2, 0x4000), (4, 0x2000_0000)]
            .into_iter()
            .filter(|&(_, limit)| value < limit)
            .map(|(w, _)| w)
            .collect()
    }

    /// An ECMA-335 II.23.2 signed compressed integer: the value rotated so
    /// its sign is the low bit, in the shortest of 7, 14 and 29 bits.
    fn enc_i32(value: i32) -> Vec<u8> {
        for (bits, width) in [(7, 1), (14, 2), (29, 4)] {
            let half = 1i32 << (bits - 1);
            if (-half..half).contains(&value) {
                let mask = (1u32 << bits) - 1;
                let rotated = (((value as u32) << 1) & mask) | (value as u32 >> 31);
                return enc_u32(rotated, width);
            }
        }
        panic!("{value} does not fit 29 bits")
    }

    /// The compressed integer at the head of `bytes`, and its width:
    /// ECMA-335 II.23.2's lead-byte ranges, read with literal masks.
    fn model_u32(bytes: &[u8]) -> Option<(u32, usize)> {
        let (width, mask) = match *bytes.first()? {
            0x00..=0x7F => (1, 0x7F),
            0x80..=0xBF => (2, 0x3F),
            0xC0..=0xDF => (4, 0x1F),
            _ => return None,
        };
        let b = bytes.get(..width)?;
        let value = b[1..]
            .iter()
            .fold(u32::from(b[0] & mask), |v, &x| (v << 8) | u32::from(x));
        Some((value, width))
    }

    /// The blob at `index` of `heap`: a compressed length, then that many
    /// bytes, all inside the heap.
    fn model_blob(heap: &[u8], index: u32) -> Option<Range<usize>> {
        let start = usize::try_from(index).ok()?;
        let (len, width) = model_u32(heap.get(start..)?)?;
        let from = start + width;
        let to = from + len as usize;
        (to <= heap.len()).then_some(from..to)
    }

    /// Where `slice` lies in `heap`.
    fn offsets(heap: &[u8], slice: &[u8]) -> Range<usize> {
        let start = (slice.as_ptr() as usize)
            .checked_sub(heap.as_ptr() as usize)
            .expect("a slice of the heap");
        assert!(start + slice.len() <= heap.len(), "a slice of the heap");
        start..start + slice.len()
    }

    /// The model's `#Blob` heap and where its blobs start: the empty blob at
    /// index 0, blobs whose length takes one, two (`0x81` bytes) and four
    /// bytes, an empty blob, the first half of a two-byte UTF-8 character, a
    /// byte that is no UTF-8 anywhere, and the second half of that character
    /// (so two parts that are not UTF-8 alone join to UTF-8), a length with a reserved lead byte whose
    /// four bytes would read as 0, and last a blob whose length runs one past
    /// the heap's end.
    fn model_heap() -> (Vec<u8>, Vec<u32>) {
        let blobs: [(Vec<u8>, Vec<u8>); 11] = [
            (enc_u32(0, 1), vec![]),
            (enc_u32(3, 1), b"src".to_vec()),
            (enc_u32(4, 2), b"F.fs".to_vec()),
            (enc_u32(0x81, 2), vec![b'a'; 0x81]),
            (enc_u32(2, 4), "é".as_bytes().to_vec()),
            (enc_u32(0, 1), vec![]),
            (enc_u32(1, 1), vec![0xC3]),
            (enc_u32(1, 1), vec![0xFF]),
            (enc_u32(1, 1), vec![0xA9]),
            (vec![0xE0, 0, 0, 0], vec![]),
            (enc_u32(3, 1), b"zz".to_vec()),
        ];
        let mut heap = vec![];
        let mut starts = vec![];
        for (len, content) in blobs {
            starts.push(heap.len() as u32);
            heap.extend(len);
            heap.extend(content);
        }
        (heap, starts)
    }

    /// `blob_at` at every index of every cut of the model's heap, and at
    /// indices past it: the blob the model reads there, or a refusal.
    #[test]
    fn every_blob_index_matches_the_model() {
        let (full, _) = model_heap();
        for cut in 0..=full.len() {
            let heap = &full[..cut];
            // Past the heap, and 2^16 past an index inside it.
            let far = [cut as u32 + 1, 0x1_0000, 0x1_0001, 0x1FFF_FFFF, u32::MAX];
            for index in (0..=cut as u32).chain(far) {
                let got = match blob_at(heap, index) {
                    Ok(blob) => Some(offsets(heap, blob)),
                    Err(e) => {
                        assert!(matches!(e, PdbError::TableIndexOutOfRange), "{e:?}");
                        None
                    }
                };
                assert_eq!(got, model_blob(heap, index), "cut {cut}, index {index}");
            }
        }
    }

    /// One part of a document-name blob as a case lays it: a heap index in a
    /// width, or bytes that are no compressed integer.
    #[derive(Clone, Debug)]
    enum Part {
        Index(u32, usize),
        Bad(&'static [u8]),
    }

    /// The document name a separator and parts describe, as
    /// `System.Reflection.Metadata` reads it: the parts' blobs (index 0 read
    /// from the heap like any other), each UTF-8 alone, joined by the separator, or by nothing
    /// when it is 0. Refused for a separator past 0x7F, and at a part that is
    /// no integer, as the reference refuses them. Declined at a part that is
    /// no blob of the heap (the reference reads one whose length prefix is
    /// cut short, reserved or at the heap's end as empty), and at a part that
    /// is not UTF-8 alone (which the reference decodes with replacement
    /// characters), even where the joined bytes are UTF-8.
    fn model_name(heap: &[u8], separator: u8, parts: &[Part]) -> Result<String, ()> {
        if separator > 0x7F {
            return Err(());
        }
        let mut name = String::new();
        for (i, part) in parts.iter().enumerate() {
            let Part::Index(index, _) = *part else {
                return Err(());
            };
            if i > 0 && separator != 0 {
                name.push(char::from(separator));
            }
            let bytes = &heap[model_blob(heap, index).ok_or(())?];
            name.push_str(std::str::from_utf8(bytes).map_err(|_| ())?);
        }
        Ok(name)
    }

    /// `decode_document_name` on the empty blob, and on every blob of a
    /// separator (none, `/`, `\`, `:`, the last ASCII byte, and two past it)
    /// and up to three parts, each an index (every blob's start, inside
    /// a blob, at, one past and far past the heap's end, 2^16 and 2^16 + 1)
    /// in each width it fits, or a compressed integer cut short or with a
    /// reserved lead byte;
    /// over the model's heap, the same heap with a reserved lead at offset 0
    /// (so part 0 is no blob), and the same heap with a length of 3 at
    /// offset 0 (so part 0 is a non-empty blob);
    /// and, under `/`, on each blob cut inside each of its parts.
    #[test]
    fn every_document_name_matches_the_model() {
        let (heap, starts) = model_heap();
        let len = heap.len() as u32;
        let mut indices = starts.clone();
        indices.extend([
            starts[1] + 1,
            len - 1,
            len,
            len + 1,
            0x1_0000,
            0x1_0000 + starts[1],
            0x1FFF_FFFF,
        ]);
        let mut parts: Vec<Part> = indices
            .iter()
            .flat_map(|&i| widths(i).into_iter().map(move |w| Part::Index(i, w)))
            .collect();
        // A reserved lead whose four bytes would read as index 1.
        for bad in [
            &[0x80][..],
            &[0xC0, 0, 0],
            &[0xE0],
            &[0xE0, 0, 0, 1],
            &[0xFF, 1, 2, 3],
        ] {
            parts.push(Part::Bad(bad));
        }
        let wire = |part: &Part| -> Vec<u8> {
            match *part {
                Part::Index(i, w) => enc_u32(i, w),
                Part::Bad(b) => b.to_vec(),
            }
        };
        let decode = |heap: &[u8], blob: &[u8]| {
            decode_document_name(heap, blob).map_err(|e| {
                assert!(matches!(e, PdbError::MalformedDocumentName), "{e:?}");
            })
        };
        assert_eq!(decode(&heap, &[]), Err(()));
        let mut reserved = heap.clone();
        reserved[0] = 0xE0;
        let mut nonempty = heap.clone();
        nonempty[0] = 3;
        assert_eq!(
            model_name(&nonempty, b'/', &[Part::Index(0, 1)])
                .unwrap()
                .len(),
            3
        );
        let mut seqs: Vec<Vec<Part>> = vec![vec![]];
        for _ in 0..3 {
            let longer: Vec<Vec<Part>> = seqs
                .iter()
                // A part that is no integer comes last: the bytes after it
                // could complete it.
                .filter(|s| s.len() == seqs.last().unwrap().len())
                .filter(|s| !matches!(s.last(), Some(Part::Bad(_))))
                .flat_map(|s| {
                    parts.iter().map(move |p| {
                        let mut s = s.clone();
                        s.push(p.clone());
                        s
                    })
                })
                .collect();
            seqs.extend(longer);
        }
        for heap in [&heap, &reserved, &nonempty] {
            for separator in [0, b'/', b'\\', b':', 0x7F, 0x80, 0xFF] {
                for seq in &seqs {
                    let mut blob = vec![separator];
                    let mut inside = vec![];
                    for part in seq {
                        let bytes = wire(part);
                        inside.extend(blob.len() + 1..blob.len() + bytes.len());
                        blob.extend(bytes);
                    }
                    let want = model_name(heap, separator, seq);
                    let what = format!("{:#x} {separator:#x} {seq:?}", heap[0]);
                    assert_eq!(decode(heap, &blob), want, "{what}");
                    if separator != b'/' {
                        continue;
                    }
                    // A blob cut inside a part ends in a compressed integer
                    // cut short.
                    for cut in inside {
                        assert_eq!(decode(heap, &blob[..cut]), Err(()), "{what} cut {cut}");
                    }
                }
            }
        }
    }

    /// A sequence-points record as a case lays it.
    #[derive(Clone, Copy, Debug)]
    enum Rec {
        /// A hidden point: δILOffset, then ΔLines 0 and ΔColumns 0.
        Hidden(u32),
        /// A point: δILOffset, ΔLines, ΔColumns (unsigned and nonzero when
        /// ΔLines is 0, else signed), StartLine, StartColumn. The blob holds
        /// the first point's start as it is and each later point's as a
        /// signed delta from the point before.
        Point {
            il: u32,
            lines: u32,
            cols: i32,
            line: u32,
            column: u32,
        },
        /// A document record: δILOffset 0, then the document's row id.
        Doc(u32),
    }

    /// The last end line System.Reflection.Metadata takes (`AddLines` refuses
    /// one from `0xFEEFEE`), and the last row id of a document handle
    /// (`ReadDocumentHandle`). Written out here, not read from the decoder's
    /// own limits: the model and the inputs must not move with those.
    const SRM_LAST_END_LINE: u32 = 0xFE_EFED;
    const SRM_LAST_ROW_ID: u32 = 0xFF_FFFF;

    /// A sequence-points blob, what it decodes to, and where: its bytes;
    /// where each point record ends; where each integer starts; and the
    /// answer with where it was decided (the end of the integer that is
    /// refused, or of the first point that is not hidden), or none when the
    /// blob is read to its end.
    struct SpWire {
        bytes: Vec<u8>,
        ends: Vec<usize>,
        ints: Vec<usize>,
        answer: Result<Option<SequencePoint>, ()>,
        decided: Option<usize>,
    }

    impl SpWire {
        fn int(&mut self, bytes: Vec<u8>) {
            self.ints.push(self.bytes.len());
            self.bytes.extend(bytes);
        }

        fn u(&mut self, value: u32) {
            let width = widths(value)[0];
            self.int(enc_u32(value, width));
        }

        /// Decide the answer here, unless it is decided already.
        fn decide(&mut self, answer: Result<Option<SequencePoint>, ()>) {
            if self.decided.is_none() {
                self.decided = Some(self.bytes.len());
                self.answer = answer;
            }
        }

        /// Refuse a document row id `System.Reflection.Metadata` refuses
        /// when it reads one from the blob.
        fn document(&mut self, row: u32, document: &mut u32) {
            if row == 0 || row > SRM_LAST_ROW_ID {
                self.decide(Err(()));
            } else if self.decided.is_none() {
                *document = row;
            }
        }

        /// The blob of a header (`LocalSignature`, and `InitialDocument` when
        /// the method's `Document` column is 0) and `recs`, for a `Document`
        /// table of `count` rows, and what `System.Reflection.Metadata` reads
        /// of it up to its first visible point: refused at a document row id
        /// 0 or past [`SRM_LAST_ROW_ID`], at an IL offset past `i32::MAX`, and at
        /// a first visible point whose start column is past `0xFFFF`, whose
        /// end line is past [`SRM_LAST_END_LINE`] or whose end column is outside
        /// `0..0xFFFF`; and else that point, which the decoder refuses when
        /// its document is past the table.
        fn new(column: u32, count: u32, local: (u32, usize), initial: u32, recs: &[Rec]) -> Self {
            let mut w = SpWire {
                bytes: vec![],
                ends: vec![],
                ints: vec![],
                answer: Ok(None),
                decided: None,
            };
            w.int(enc_u32(local.0, local.1));
            let mut document = column;
            if column == 0 {
                w.u(initial);
                w.document(initial, &mut document);
            }
            let mut offset: Option<i64> = None;
            let mut previous: Option<(u32, u32)> = None;
            let mut il_offset = |w: &mut SpWire, il: u32| {
                w.u(il);
                let next = offset.unwrap_or(0) + i64::from(il);
                offset = Some(next);
                if next > i64::from(i32::MAX) {
                    w.decide(Err(()));
                }
            };
            for &rec in recs {
                match rec {
                    Rec::Hidden(il) => {
                        il_offset(&mut w, il);
                        w.u(0);
                        w.u(0);
                    }
                    Rec::Doc(d) => {
                        w.u(0);
                        w.u(d);
                        w.document(d, &mut document);
                        continue;
                    }
                    Rec::Point {
                        il,
                        lines,
                        cols,
                        line,
                        column,
                    } => {
                        il_offset(&mut w, il);
                        w.u(lines);
                        if lines == 0 {
                            assert!(cols > 0, "an unsigned ΔColumns of 0 is a hidden point");
                            w.u(cols as u32);
                        } else {
                            w.int(enc_i32(cols));
                        }
                        // The first point's start is absolute; each later
                        // one's is a signed delta from the point before.
                        match previous {
                            None => {
                                w.u(line);
                                w.u(column);
                            }
                            Some((l, c)) => {
                                w.int(enc_i32(line as i32 - l as i32));
                                w.int(enc_i32(column as i32 - c as i32));
                            }
                        }
                        previous = Some((line, column));
                        let end_line = u64::from(line) + u64::from(lines);
                        let end_column = i64::from(column) + i64::from(cols);
                        let answer = if column > 0xFFFF
                            || end_line > u64::from(SRM_LAST_END_LINE)
                            || !(0..0xFFFF).contains(&end_column)
                            || document > count
                        {
                            Err(())
                        } else {
                            Ok(Some(SequencePoint {
                                document,
                                start_line: line,
                                start_column: column,
                            }))
                        };
                        w.decide(answer);
                    }
                }
                w.ends.push(w.bytes.len());
            }
            w
        }

        /// What the decoder owes on the blob cut to `len` bytes: the whole
        /// blob's answer once it is decided; before that, none at the end of
        /// a hidden point, and else a refusal (the reference reads a record
        /// after the header and after a document record).
        fn cut(&self, len: usize) -> Result<Option<SequencePoint>, ()> {
            match self.decided {
                Some(end) if len >= end => self.answer,
                _ if self.ends.contains(&len) => Ok(None),
                _ => Err(()),
            }
        }
    }

    /// The IL offset accumulates over every record, hidden points included,
    /// and the reference refuses it past `i32::MAX` (`AddOffsets`), which
    /// takes more records than the grid below lays.
    #[test]
    fn il_offset_past_i32_is_refused() {
        let max = 0x1FFF_FFFF;
        for (last, want) in [(3, true), (4, false)] {
            let mut recs = vec![Rec::Hidden(max); 4];
            recs.push(Rec::Point {
                il: last,
                lines: 0,
                cols: 1,
                line: 1,
                column: 1,
            });
            let w = SpWire::new(1, 1, (0, 1), 0, &recs);
            let got = decode_first_sequence_point(&w.bytes, 1, 1).map_err(|_| ());
            assert_eq!(got, w.answer, "{last}");
            assert_eq!(got.is_ok(), want, "{last}");
        }
    }

    /// `decode_first_sequence_point` on every blob of up to three records
    /// over a palette (a first record whose δILOffset is 0, which is a point
    /// and not a document record; hidden points; document records naming
    /// row 0, rows inside, at and past the table's end, 2^16 past a row
    /// inside it, and the last row id and the one past it; points whose
    /// ΔLines is 0 or not, whose signed ΔColumns takes each width, whose
    /// start takes each width, and one whose δILOffset and unsigned ΔColumns
    /// are past 14 and 8 bits; and first points on each side of each range
    /// the reference checks: start column `0xFFFF`, end column `0xFFFF` and
    /// -1, end line [`SRM_LAST_END_LINE`]), over methods whose `Document` column
    /// names a row inside, at the end of and past the table, or is 0 (so the
    /// header carries `InitialDocument`, from the same domain, at the end of
    /// a 2^16-row table too, row 0, and the last row id and the one past it
    /// in a table that long), with a one- or two-byte `LocalSignature`; on
    /// each blob whole, with a byte after it, cut at every length, and with a
    /// reserved lead byte at each integer.
    #[test]
    fn every_sequence_point_blob_matches_the_model() {
        let point = |il, lines, cols, line, column| Rec::Point {
            il,
            lines,
            cols,
            line,
            column,
        };
        let points = [
            point(3, 0, 10, 42, 7),
            point(0x3FFF, 1, -1, 0x4000, 0x80),
            point(2, 0x80, 0, 0x1FFFF, 0),
            point(1, 0x4000, -8193, 1, 0x3FFF),
            point(1, 1, 0, 5, 6),
            point(2, 1, -65, 0x3FFF, 0x4000),
            point(0x4000, 0, 0x100, 7, 8),
        ];
        // Points at the edges of the ranges the reference accepts.
        let edges = [
            point(1, 1, -1, 1, 0xFFFF),
            point(1, 0, 1, 1, 0xFFFF),
            point(1, 1, 0, 1, 0x1_0000),
            point(1, 1, -2, 1, 0x1_0000),
            point(1, 0, 1, 1, 0xFFFE),
            point(1, 0, 1, 1, 0xFFFD),
            point(1, 1, -2, 1, 1),
            point(1, 1, 0, SRM_LAST_END_LINE - 1, 0),
            point(1, 1, 0, SRM_LAST_END_LINE, 0),
            point(1, 0, 1, SRM_LAST_END_LINE + 1, 0),
            point(1, 0x0FFF_FFFF, 1, 0x0FFF_FFFF, 0),
        ];
        let mut first = vec![Rec::Hidden(0), Rec::Hidden(5), point(0, 0, 1, 9, 9)];
        first.extend(points);
        first.extend(edges);
        let mut rest = vec![Rec::Hidden(5), Rec::Hidden(0x80)];
        rest.extend(
            [
                0,
                1,
                7,
                8,
                0x4000,
                0x1_0001,
                SRM_LAST_ROW_ID,
                SRM_LAST_ROW_ID + 1,
            ]
            .map(Rec::Doc),
        );
        rest.extend(points);
        let mut lists: Vec<Vec<Rec>> = vec![vec![]];
        lists.extend(first.iter().map(|&r| vec![r]));
        for _ in 0..2 {
            let longer: Vec<Vec<Rec>> = lists
                .iter()
                .filter(|l| l.len() == lists.last().unwrap().len())
                .flat_map(|l| {
                    rest.iter().map(move |&r| {
                        let mut l = l.clone();
                        l.push(r);
                        l
                    })
                })
                .collect();
            lists.extend(longer);
        }
        let methods = [
            (5, 8, 0),
            (8, 8, 0),
            (9, 8, 0),
            (0x10000, 0x10000, 0),
            (0, 8, 1),
            (0, 8, 8),
            (0, 8, 9),
            (0, 0, 1),
            (0, 0x1_0000, 0x1_0000),
            (0, 8, 0x1_0001),
            (0, 8, 0),
            (0, SRM_LAST_ROW_ID + 1, SRM_LAST_ROW_ID),
            (0, SRM_LAST_ROW_ID + 1, SRM_LAST_ROW_ID + 1),
        ];
        let decode = |blob: &[u8], column, count| {
            decode_first_sequence_point(blob, column, count).map_err(|e| {
                assert!(matches!(e, PdbError::MalformedSequencePoints), "{e:?}");
            })
        };
        let mut cases = 0;
        for recs in &lists {
            for (column, count, initial) in methods {
                for local in [(0, 1), (0x80, 2)] {
                    let w = SpWire::new(column, count, local, initial, recs);
                    let what = (column, count, initial, local, recs);
                    for len in 0..=w.bytes.len() {
                        let got = decode(&w.bytes[..len], column, count);
                        assert_eq!(got, w.cut(len), "{what:?} cut {len}");
                    }
                    // A byte after the blob is not read once it is decided,
                    // and is else a record cut after its δILOffset.
                    let mut longer = w.bytes.clone();
                    longer.push(5);
                    let want = if w.decided.is_some() {
                        w.answer
                    } else {
                        Err(())
                    };
                    assert_eq!(decode(&longer, column, count), want, "{what:?} +1");
                    for &at in &w.ints {
                        let mut bytes = w.bytes.clone();
                        bytes[at] = 0xE0;
                        let want = match w.decided {
                            Some(end) if at >= end => w.answer,
                            _ => Err(()),
                        };
                        assert_eq!(decode(&bytes, column, count), want, "{what:?} 0xE0 at {at}");
                    }
                    cases += 1;
                }
            }
        }
        assert!(cases > 10_000, "{cases}");
    }

    /// The text an `Embedded Source` value of `format` and `content`
    /// decodes to: the content as it stands for format 0; for a positive
    /// format, the content inflated as one raw-deflate stream, which must
    /// give exactly `format` bytes, refused past 64 MiB; refused for a
    /// negative format; then less one leading UTF-8 BOM, refused unless
    /// UTF-8.
    fn model_source(format: i32, content: &[u8]) -> Result<String, ()> {
        use std::io::Read as _;
        let bytes = match format {
            0 => content.to_vec(),
            0x400_0001.. => return Err(()),
            1.. => {
                let mut out = vec![];
                flate2::read::DeflateDecoder::new(content)
                    .read_to_end(&mut out)
                    .map_err(|_| ())?;
                if out.len() != format as usize {
                    return Err(());
                }
                out
            }
            _ => return Err(()),
        };
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        String::from_utf8(text.to_vec()).map_err(|_| ())
    }

    /// `decode_embedded_source` on every value from a grid of texts (empty,
    /// one byte, ASCII, a two-byte character, a BOM, two BOMs, a BOM cut
    /// short, a BOM then text, a byte that is no UTF-8, and texts whose
    /// lengths take 16 and 17 bits): each raw under format 0; each
    /// deflated under its length, one less and one more, cut at every
    /// length, and with a byte after the stream; under negative formats;
    /// and every value cut inside its format field.
    #[test]
    fn every_embedded_source_matches_the_model() {
        let mut texts: Vec<Vec<u8>> = [
            &b""[..],
            b"x",
            b"let x = 1\n",
            "é".as_bytes(),
            b"\xEF\xBB\xBF",
            b"\xEF\xBB\xBF\xEF\xBB\xBFa",
            b"\xEF\xBB",
            b"\xEF\xBB\xBFnamespace N\n",
            b"a\xFF",
        ]
        .map(<[u8]>::to_vec)
        .to_vec();
        // Lengths past 15 and 16 bits.
        texts.push(vec![b'a'; 0x8000]);
        texts.push(vec![b'b'; 0x1_0001]);
        let decode = |value: &[u8]| {
            decode_embedded_source(value).map_err(|e| {
                assert!(matches!(e, PdbError::MalformedEmbeddedSource), "{e:?}");
            })
        };
        let mut values: Vec<(i32, Vec<u8>)> = vec![];
        for text in &texts {
            values.push((0, text.to_vec()));
            let deflated = deflate(text);
            let n = text.len() as i32;
            for format in [n, n - 1, n + 1] {
                values.push((format, deflated.clone()));
            }
            for cut in 0..deflated.len() {
                values.push((n, deflated[..cut].to_vec()));
            }
            let mut trailing = deflated.clone();
            trailing.push(0);
            values.push((n, trailing));
            for format in [-1, i32::MIN] {
                values.push((format, text.to_vec()));
                values.push((format, deflated.clone()));
            }
        }
        for (format, content) in values {
            let value = embedded_value(format, &content);
            let want = model_source(format, &content);
            let head = &content[..content.len().min(32)];
            let what = format!("{format} {} bytes {head:02x?}", content.len());
            assert_eq!(decode(&value), want, "{what}");
            for cut in 0..4 {
                assert_eq!(decode(&value[..cut]), Err(()), "{format} cut {cut}");
            }
        }
    }
}
