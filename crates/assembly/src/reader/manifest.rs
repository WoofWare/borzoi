//! Reads the assembly manifest, including the assembly's identity,
//! its references to other assemblies and its embedded resources.
//!
//! [`read_type_forwarders`] also finds types that this assembly redirects
//! to other assemblies. For example, a reference to a type in `netstandard`
//! can lead to its definition in another DLL.

use super::Error;
use super::metadata::MetadataFile;
use super::tables::{Coded, Tables, table};

/// ECMA-335 `assemblyFlags` bit 0 (`afPublicKey`): the `PublicKey`/
/// `PublicKeyOrToken` blob is the full (unhashed) public key rather than an
/// 8-byte `PublicKeyToken`.
const FLAG_PUBLIC_KEY: u32 = 0x0001;

/// The `AssemblyFlags` bits no binder compares: `PublicKey` (how the key is
/// spelled, not which), the processor architecture (`0x00F0`), and the two
/// JIT hints (`0x4000`, `0x8000`). Anything else — a content type
/// (`0x0E00`), `Retargetable` (`0x0100`), or a bit no edition assigns —
/// may change what a reference binds to.
const FLAGS_IDENTITY_NEUTRAL: u32 = FLAG_PUBLIC_KEY | 0x00F0 | 0x4000 | 0x8000;

/// `Major.Minor.Build.Revision` — the .NET assembly version quadruple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Version {
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub revision: u16,
}

/// Identity of an assembly as recorded in an `Assembly` or `AssemblyRef` row.
///
/// An unsigned assembly has an empty `public_key`. Otherwise, `has_full_key`
/// tells you whether `public_key` contains the full public key (`true`) or
/// the eight-byte public key token (`false`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssemblyIdentity {
    pub name: String,
    pub version: Version,
    pub public_key: Vec<u8>,
    pub has_full_key: bool,
    /// The row's `Culture`, empty for a culture-neutral assembly.
    pub culture: String,
    /// Whether the row's `Flags` hold a bit outside
    /// [`FLAGS_IDENTITY_NEUTRAL`]: a content type, `Retargetable`, or a bit
    /// no edition of ECMA-335 assigns.
    pub flagged: bool,
}

/// A manifest resource embedded in this file (`CurrentFile` implementation).
/// Resources implemented in another file or assembly are refused, never
/// represented (see [`read_resources`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManifestResource {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Read the first `Assembly` row (II.22.2). Return `None` if the file is a
/// module without an assembly manifest. Ignore any extra rows.
pub(crate) fn read_assembly(tables: &Tables) -> Result<Option<AssemblyIdentity>, Error> {
    if tables.row_count(table::ASSEMBLY) == 0 {
        return Ok(None);
    }
    // Columns: HashAlgId(0), Major(1), Minor(2), Build(3), Revision(4),
    // Flags(5), PublicKey(6), Name(7), Culture(8).
    let row = tables.row(table::ASSEMBLY, 0)?;
    let version = Version {
        major: row.int(1) as u16,
        minor: row.int(2) as u16,
        build: row.int(3) as u16,
        revision: row.int(4) as u16,
    };
    let flags = row.int(5);
    let public_key = row.blob(6)?.to_vec();
    let name = row.string(7)?;
    let culture = row.string(8)?;
    Ok(Some(AssemblyIdentity {
        name,
        version,
        public_key,
        has_full_key: flags & FLAG_PUBLIC_KEY != 0,
        culture,
        flagged: flags & !FLAGS_IDENTITY_NEUTRAL != 0,
    }))
}

/// Project every `AssemblyRef` row (II.22.5), in table order.
pub(crate) fn read_assembly_refs(tables: &Tables) -> Result<Vec<AssemblyIdentity>, Error> {
    let count = tables.row_count(table::ASSEMBLY_REF);
    (0..count).map(|r| read_assembly_ref(tables, r)).collect()
}

/// Project the `AssemblyRef` row at 0-based index `r` (II.22.5).
fn read_assembly_ref(tables: &Tables, r: u32) -> Result<AssemblyIdentity, Error> {
    // Columns: Major(0), Minor(1), Build(2), Revision(3), Flags(4),
    // PublicKeyOrToken(5), Name(6), Culture(7), HashValue(8).
    let row = tables.row(table::ASSEMBLY_REF, r)?;
    let version = Version {
        major: row.int(0) as u16,
        minor: row.int(1) as u16,
        build: row.int(2) as u16,
        revision: row.int(3) as u16,
    };
    let flags = row.int(4);
    let public_key = row.blob(5)?.to_vec();
    let name = row.string(6)?;
    let culture = row.string(7)?;
    Ok(AssemblyIdentity {
        name,
        version,
        public_key,
        has_full_key: flags & FLAG_PUBLIC_KEY != 0,
        culture,
        flagged: flags & !FLAGS_IDENTITY_NEUTRAL != 0,
    })
}

/// A type that this assembly forwards to another assembly. Look up
/// `namespace.name` in `assembly` to find its definition (II.22.14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawTypeForwarder {
    /// Dotted namespace, empty for the global namespace.
    pub(crate) namespace: String,
    /// The metadata type name — mangled for generics (`IEnumerable`1`).
    pub(crate) name: String,
    /// The `AssemblyRef` the type forwards to — its whole identity, which a
    /// binder matches, not only its simple name.
    pub(crate) assembly: AssemblyIdentity,
}

/// `tdForwarder` (II.23.1.15).
const TD_FORWARDER: u32 = 0x0020_0000;

/// Whether this assembly has types that another of its files defines. The table
/// of exported types has those as well as the types that the assembly forwards
/// to another one (II.22.14).
pub(crate) fn has_types_in_other_files(tables: &Tables) -> Result<bool, Error> {
    for r in 0..tables.row_count(table::EXPORTED_TYPE) {
        let row = tables.row(table::EXPORTED_TYPE, r)?;
        // A nested type's row names that of the type around it, which says where both are.
        let is_nested = matches!(
            tables.decode_coded(Coded::Implementation, row.coded(4)),
            Ok(Some(token)) if token.table == table::EXPORTED_TYPE
        );
        if !is_nested && row.int(0) & TD_FORWARDER == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Read the top-level types this assembly forwards to other assemblies.
/// Skip nested types and types exported from other modules of this assembly.
pub(crate) fn read_type_forwarders(tables: &Tables) -> Result<Vec<RawTypeForwarder>, Error> {
    let count = tables.row_count(table::EXPORTED_TYPE);
    let mut out = Vec::new();
    for r in 0..count {
        // Columns: Flags(0), TypeDefId(1), TypeName(2), TypeNamespace(3),
        // Implementation(4).
        let row = tables.row(table::EXPORTED_TYPE, r)?;
        if row.int(0) & TD_FORWARDER == 0 {
            continue;
        }
        let Some(token) = tables.decode_coded(Coded::Implementation, row.coded(4))? else {
            continue;
        };
        if token.table != table::ASSEMBLY_REF {
            continue;
        }
        // rids are 1-based.
        let target = read_assembly_ref(
            tables,
            token
                .rid
                .checked_sub(1)
                .ok_or(Error::TableIndexOutOfRange)?,
        )?;
        out.push(RawTypeForwarder {
            namespace: row.string(3)?,
            name: row.string(2)?,
            assembly: target,
        });
    }
    Ok(out)
}

/// Read the contents of every embedded resource (II.22.24). If any
/// resource lives in another file or assembly, return
/// [`Error::UnsupportedResourceImplementation`].
pub(crate) fn read_resources(
    tables: &Tables,
    md: &MetadataFile,
) -> Result<Vec<ManifestResource>, Error> {
    let count = tables.row_count(table::MANIFEST_RESOURCE);
    let mut out = Vec::with_capacity(count as usize);
    for r in 0..count {
        // Columns: Offset(0), Flags(1), Name(2), Implementation(3).
        let row = tables.row(table::MANIFEST_RESOURCE, r)?;
        let offset = row.int(0);
        let name = row.string(2)?;
        let implementation = row.coded(3);
        // A zero Implementation means Offset points into this file's CLI
        // Resources section. Any other value refers to another file.
        if implementation != 0 {
            return Err(Error::UnsupportedResourceImplementation);
        }
        let bytes = extract_embedded_resource(md, offset)?;
        md.charge(bytes.len())?;
        let bytes = bytes.to_vec();
        out.push(ManifestResource { name, bytes });
    }
    Ok(out)
}

/// The bytes of a file-embedded resource at `offset` within the CLI `Resources`
/// blob (II.25.3.3): the directory is `[resources_rva, +resources_size)`, each
/// entry is a 4-byte little-endian length followed by that many bytes, and the
/// `Offset` is relative to the directory start. Any escape from the declared
/// region — an unbacked RVA, a short section, or a length/offset past the
/// region — is a structural inconsistency, refused with
/// [`Error::ResourceDataOutOfRange`].
fn extract_embedded_resource<'a>(md: &MetadataFile<'a>, offset: u32) -> Result<&'a [u8], Error> {
    let oor = Error::ResourceDataOutOfRange;
    let region = md.rva_to_slice(md.resources_rva).ok_or(oor)?;
    let region = region.get(..md.resources_size as usize).ok_or(oor)?;
    let entry = region.get(offset as usize..).ok_or(oor)?;
    let len_bytes: [u8; 4] = entry.get(0..4).ok_or(oor)?.try_into().unwrap();
    let len = u32::from_le_bytes(len_bytes) as usize;
    let end = len.checked_add(4).ok_or(oor)?;
    entry.get(4..end).ok_or(oor)
}
