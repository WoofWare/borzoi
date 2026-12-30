//! Diagnose a linker error that can crash a test while it handles a panic.
//!
//! On macOS, a large arm64 test binary can crash with `SIGSEGV` inside
//! `libunwind`. Which test crashes can change when you rebuild. Run
//! `cargo test -p <crate> --test all this_binary_unwinds` on its own to
//! check the binary, especially if another test crashes before this one runs.
//! [`assert_this_binary_unwinds`] checks the running executable. To check
//! an image you already have in memory, use [`dwarf_entries`].
//!
//! # What the check detects
//!
//! The unwinder needs rules for restoring the caller's stack frame. For
//! some functions, the compact unwind table points to a frame description
//! entry (FDE) in the DWARF section `__eh_frame`. An FDE can share settings
//! with other functions through a common information entry (CIE).
//!
//! The pointer is a 24-bit offset. A large debug build can put an FDE
//! 16 MiB or more into the section, beyond that range. The linker should
//! write zero so the unwinder searches the section. Versions of ld64 through
//! 956.6 write the low 24 bits instead. If those bits point into an unrelated
//! record, the unwinder can apply the wrong rules.
//!
//! This check reports nonzero offsets that don't point to the expected
//! FDE. It doesn't establish that a search from offset zero will succeed.
//! It covers only the binary that runs it.

use std::collections::HashMap;
use std::fmt;
use std::io::Write;

/// Largest byte offset the compact unwind table can store.
pub const LARGEST_OFFSET: u32 = 0x00FF_FFFF;

const MH_MAGIC_64: u32 = 0xFEED_FACF;
const CPU_TYPE_ARM64: u32 = 0x0100_000C;
const LC_SEGMENT_64: u32 = 0x19;
/// `UNWIND_ARM64_MODE_MASK`.
const MODE_MASK: u32 = 0x0F00_0000;
/// `UNWIND_ARM64_MODE_DWARF`.
const MODE_DWARF: u32 = 0x0300_0000;
const SECOND_LEVEL_REGULAR: u32 = 2;
const SECOND_LEVEL_COMPRESSED: u32 = 3;

/// Why [`dwarf_entries`] could not read the unwind tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// Not a 64-bit little-endian Mach-O file.
    NotMachO64 { magic: u32 },
    /// The reader only supports arm64 unwind encodings.
    NotArm64 { cputype: u32 },
    /// The image ends before the requested data.
    CutShort { what: &'static str, at: u64 },
    /// It has no `__TEXT` segment.
    NoTextSegment,
    /// The `__TEXT` segment starts after the beginning of the file.
    TextNotFirst { file_offset: u64 },
    /// It has no `__TEXT,__unwind_info` section.
    NoCompactUnwind,
    /// `__unwind_info` is not version 1.
    CompactUnwindVersion(u32),
    /// The second-level page has an unsupported format.
    PageKind(u32),
    /// A compressed entry names an encoding its page does not list.
    NoSuchEncoding { index: u32 },
    /// The FDE refers to a location where no CIE starts.
    NoSuchCie { fde: u64 },
    /// The CIE specifies an unsupported address encoding.
    PointerEncoding { cie: u64, encoding: u8 },
    /// The reader could not determine the address encoding from the CIE.
    Cie { cie: u64, what: &'static str },
    /// The reader does not support 64-bit record lengths in `__eh_frame`.
    LongRecord { at: u64 },
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unreadable::NotMachO64 { magic } => {
                write!(f, "not a 64-bit Mach-O file (magic {magic:#x})")
            }
            Unreadable::NotArm64 { cputype } => write!(
                f,
                "unsupported Mach-O processor type {cputype:#x}. Expected arm64"
            ),
            Unreadable::CutShort { what, at } => {
                write!(
                    f,
                    "{what} ends before the data at offset {at:#x} is complete"
                )
            }
            Unreadable::NoTextSegment => write!(f, "no __TEXT segment"),
            Unreadable::TextNotFirst { file_offset } => write!(
                f,
                "expected __TEXT at the start of the file, found it at {file_offset:#x}"
            ),
            Unreadable::NoCompactUnwind => write!(f, "no __TEXT,__unwind_info section"),
            Unreadable::CompactUnwindVersion(version) => {
                write!(f, "__unwind_info version {version}, not 1")
            }
            Unreadable::PageKind(kind) => {
                write!(f, "a second-level page of kind {kind} in __unwind_info")
            }
            Unreadable::NoSuchEncoding { index } => write!(
                f,
                "encoding {index} is missing from the compressed page in __unwind_info"
            ),
            Unreadable::NoSuchCie { fde } => write!(
                f,
                "the FDE at offset {fde:#x} in __eh_frame refers to a missing CIE"
            ),
            Unreadable::PointerEncoding { cie, encoding } => write!(
                f,
                "the CIE at offset {cie:#x} in __eh_frame uses unsupported address encoding {encoding:#x}"
            ),
            Unreadable::Cie { cie, what } => {
                write!(f, "the CIE at {cie:#x} of __eh_frame has {what}")
            }
            Unreadable::LongRecord { at } => {
                write!(f, "the record at {at:#x} of __eh_frame has a 64-bit length")
            }
        }
    }
}

/// A compact unwind entry with an incorrect nonzero offset into `__eh_frame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Misdirected {
    /// The function's address.
    pub function: u64,
    /// The offset stored in the compact entry.
    pub named: u32,
    /// The actual offset of the function's FDE, if the reader found one.
    pub fde: Option<u64>,
}

/// Results of checking the compact unwind table against `__eh_frame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DwarfEntries {
    /// Total number of compact unwind entries, including all encoding modes.
    pub entries: usize,
    /// Number of DWARF entries that point to the correct FDE.
    pub by_offset: usize,
    /// Number with a zero offset, which tells the unwinder to search.
    pub by_scan: usize,
    /// Entries with incorrect offsets, sorted by function address.
    pub misdirected: Vec<Misdirected>,
    /// The size of `__eh_frame`, zero when the image has none.
    pub eh_frame_len: u64,
}

impl DwarfEntries {
    /// Return a diagnostic with the first incorrect offset and advice on
    /// relinking the binary. Returns `None` if all nonzero offsets match.
    pub fn fault(&self) -> Option<String> {
        let example = self.misdirected.first()?;
        let own = match example.fde {
            Some(fde) => format!("its FDE is at {fde:#x}"),
            None => "the function has no matching FDE".to_owned(),
        };
        Some(format!(
            "Incorrect offsets affect {} of {} DWARF entries in the compact unwind table. \
             For the function at {:#x}, the entry points to {:#x}, and {own}. \
             This can cause a SIGSEGV inside libunwind during a panic. \
             __eh_frame is {:#x} bytes. Offsets larger than {LARGEST_OFFSET:#x} \
             need more than 24 bits. ld64 through 956.6 truncates them. \
             Relink with LLVM's lld (used in the dev shell) or Apple's linker.",
            self.misdirected.len(),
            self.misdirected.len() + self.by_offset + self.by_scan,
            example.function,
            example.named,
            self.eh_frame_len,
        ))
    }
}

/// A section's address, size and place in the file.
#[derive(Debug, Clone, Copy)]
struct Section {
    address: u64,
    len: u64,
    file_offset: u64,
}

/// Bounds-checked little-endian reads of a byte slice.
#[derive(Clone, Copy)]
struct Bytes<'a> {
    bytes: &'a [u8],
    /// What a read past the end is reported as the end of.
    what: &'static str,
}

impl<'a> Bytes<'a> {
    fn slice(&self, at: u64, len: u64) -> Result<&'a [u8], Unreadable> {
        let cut = Unreadable::CutShort {
            what: self.what,
            at,
        };
        let (Ok(start), Ok(len)) = (usize::try_from(at), usize::try_from(len)) else {
            return Err(cut);
        };
        match start
            .checked_add(len)
            .and_then(|end| self.bytes.get(start..end))
        {
            Some(slice) => Ok(slice),
            None => Err(cut),
        }
    }

    fn u8(&self, at: u64) -> Result<u8, Unreadable> {
        Ok(self.slice(at, 1)?[0])
    }

    fn u16(&self, at: u64) -> Result<u16, Unreadable> {
        let b = self.slice(at, 2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&self, at: u64) -> Result<u32, Unreadable> {
        let b = self.slice(at, 4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&self, at: u64) -> Result<u64, Unreadable> {
        let b = self.slice(at, 8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    /// The position after the LEB128 number that starts at `at`.
    fn after_leb128(&self, mut at: u64) -> Result<u64, Unreadable> {
        while self.u8(at)? & 0x80 != 0 {
            at += 1;
        }
        Ok(at + 1)
    }

    fn section(&self, section: Section, what: &'static str) -> Result<Bytes<'a>, Unreadable> {
        Ok(Bytes {
            bytes: self.slice(section.file_offset, section.len)?,
            what,
        })
    }
}

/// A section's or segment's name: sixteen bytes, NUL-padded.
fn name16(field: &[u8]) -> &[u8] {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    &field[..end]
}

/// Where each `LC_SEGMENT_64` command of the image starts.
fn segments(image: Bytes<'_>) -> Result<Vec<u64>, Unreadable> {
    let magic = image.u32(0)?;
    if magic != MH_MAGIC_64 {
        return Err(Unreadable::NotMachO64 { magic });
    }
    let cputype = image.u32(4)?;
    if cputype != CPU_TYPE_ARM64 {
        return Err(Unreadable::NotArm64 { cputype });
    }
    let commands = image.u32(16)?;
    let mut segments = Vec::new();
    // The load commands follow the 32-byte header. Each starts with its kind
    // and its size.
    let mut at = 32u64;
    for _ in 0..commands {
        if image.u32(at)? == LC_SEGMENT_64 {
            segments.push(at);
        }
        // A command is at least its kind and size, so a size under that
        // cannot hold the walk in place.
        at += u64::from(image.u32(at + 4)?).max(8);
    }
    Ok(segments)
}

/// Read the size of the loaded image's `__TEXT` segment. The file must
/// start with this segment so we can read its header and load commands.
#[cfg(any(target_os = "macos", test))]
fn text_segment_len(image: Bytes<'_>) -> Result<u64, Unreadable> {
    for segment in segments(image)? {
        // A segment's name, address, size, offset in the file and size there.
        if name16(image.slice(segment + 8, 16)?) != b"__TEXT" {
            continue;
        }
        let file_offset = image.u64(segment + 40)?;
        if file_offset != 0 {
            return Err(Unreadable::TextNotFirst { file_offset });
        }
        return image.u64(segment + 48);
    }
    Err(Unreadable::NoTextSegment)
}

/// Find the first `__TEXT` section matching each requested name.
fn text_sections(image: Bytes<'_>, names: [&[u8]; 2]) -> Result<[Option<Section>; 2], Unreadable> {
    let mut found = [None, None];
    for segment in segments(image)? {
        // A segment's sections follow its 72-byte header, 80 bytes each.
        let sections = u64::from(image.u32(segment + 64)?);
        for i in 0..sections {
            let section = segment + 72 + 80 * i;
            if name16(image.slice(section + 16, 16)?) != b"__TEXT" {
                continue;
            }
            let name = name16(image.slice(section, 16)?);
            let read = Section {
                address: image.u64(section + 32)?,
                len: image.u64(section + 40)?,
                file_offset: u64::from(image.u32(section + 48)?),
            };
            for (slot, wanted) in found.iter_mut().zip(names) {
                if name == wanted && slot.is_none() {
                    *slot = Some(read);
                }
            }
        }
    }
    Ok(found)
}

/// Every entry of `__unwind_info`: a function's address and its encoding.
fn compact_entries(table: Bytes<'_>, image_base: u64) -> Result<Vec<(u64, u32)>, Unreadable> {
    let version = table.u32(0)?;
    if version != 1 {
        return Err(Unreadable::CompactUnwindVersion(version));
    }
    let common_at = u64::from(table.u32(4)?);
    let common_count = table.u32(8)?;
    let index_at = u64::from(table.u32(20)?);
    let index_count = u64::from(table.u32(24)?);
    let mut entries = Vec::new();
    // The last index entry is a sentinel: it ends the last page's range and
    // has no page of its own.
    for i in 0..index_count.saturating_sub(1) {
        let first_function = u64::from(table.u32(index_at + 12 * i)?);
        let page = u64::from(table.u32(index_at + 12 * i + 4)?);
        if page == 0 {
            continue;
        }
        let entries_at = page + u64::from(table.u16(page + 4)?);
        let count = u64::from(table.u16(page + 6)?);
        match table.u32(page)? {
            SECOND_LEVEL_REGULAR => {
                for j in 0..count {
                    let function = u64::from(table.u32(entries_at + 8 * j)?);
                    let encoding = table.u32(entries_at + 8 * j + 4)?;
                    entries.push((image_base.wrapping_add(function), encoding));
                }
            }
            SECOND_LEVEL_COMPRESSED => {
                // An entry is an index into the encodings (the table's
                // common ones, then the page's own) above 24 bits of the
                // function's offset from the page's first.
                let own_at = page + u64::from(table.u16(page + 8)?);
                let own_count = u32::from(table.u16(page + 10)?);
                for j in 0..count {
                    let word = table.u32(entries_at + 4 * j)?;
                    let index = word >> 24;
                    let encoding = if index < common_count {
                        table.u32(common_at + 4 * u64::from(index))?
                    } else if index - common_count < own_count {
                        table.u32(own_at + 4 * u64::from(index - common_count))?
                    } else {
                        return Err(Unreadable::NoSuchEncoding { index });
                    };
                    let function = first_function + u64::from(word & 0x00FF_FFFF);
                    entries.push((image_base.wrapping_add(function), encoding));
                }
            }
            kind => return Err(Unreadable::PageKind(kind)),
        }
    }
    Ok(entries)
}

/// Size in bytes of a pointer with this DWARF encoding, if supported.
fn encoded_len(encoding: u8) -> Option<u64> {
    match encoding & 0x0F {
        0x00 | 0x04 | 0x0C => Some(8),
        0x03 | 0x0B => Some(4),
        _ => None,
    }
}

/// Read an absolute address or one relative to `address_of_field`.
fn encoded_address(
    section: Bytes<'_>,
    at: u64,
    address_of_field: u64,
    cie: u64,
    encoding: u8,
) -> Result<u64, Unreadable> {
    let unread = Unreadable::PointerEncoding { cie, encoding };
    let value = match (encoded_len(encoding), encoding & 0x0F) {
        (Some(8), _) => section.u64(at)?,
        // sdata4: sign-extended.
        (Some(_), 0x0B) => i64::from(section.u32(at)?.cast_signed()).cast_unsigned(),
        (Some(_), _) => u64::from(section.u32(at)?),
        (None, _) => return Err(unread),
    };
    match encoding & 0xF0 {
        0x00 => Ok(value),
        0x10 => Ok(value.wrapping_add(address_of_field)),
        _ => Err(unread),
    }
}

/// Read the address encoding that the CIE at `cie` specifies for its
/// FDEs. Pass the offset after the CIE identifier as `body`.
fn fde_address_encoding(section: Bytes<'_>, cie: u64, body: u64) -> Result<u8, Unreadable> {
    // A version, the augmentation string, the code and data alignment
    // factors, and the return address register (a byte in version 1, a
    // LEB128 number after it).
    let version = section.u8(body)?;
    let augmentation_at = body + 1;
    let mut at = augmentation_at;
    while section.u8(at)? != 0 {
        at += 1;
    }
    let augmentation = section.slice(augmentation_at, at - augmentation_at)?;
    at = section.after_leb128(at + 1)?;
    at = section.after_leb128(at)?;
    at = if version == 1 {
        at + 1
    } else {
        section.after_leb128(at)?
    };
    let letters = match augmentation.split_first() {
        // No augmentation: addresses are absolute pointers.
        None => return Ok(0x00),
        Some((b'z', letters)) => letters,
        Some(_) => {
            return Err(Unreadable::Cie {
                cie,
                what: "an augmentation that does not start with z",
            });
        }
    };
    // The augmentation data's length, then a field for each letter.
    at = section.after_leb128(at)?;
    for letter in letters {
        match letter {
            b'R' => return section.u8(at),
            // A personality routine: an encoding, then a pointer in it.
            b'P' => {
                let Some(len) = encoded_len(section.u8(at)?) else {
                    return Err(Unreadable::Cie {
                        cie,
                        what: "a personality pointer of an unknown size",
                    });
                };
                at += 1 + len;
            }
            // The encoding of its FDEs' LSDA pointers.
            b'L' => at += 1,
            // Marks with no field: a signal frame, and arm64's two.
            b'S' | b'B' | b'G' => {}
            _ => {
                return Err(Unreadable::Cie {
                    cie,
                    what: "an augmentation letter this does not know",
                });
            }
        }
    }
    Ok(0x00)
}

/// Map each function's starting address to the offset of its first
/// FDE in `__eh_frame`.
fn fde_offsets(section: Bytes<'_>, section_address: u64) -> Result<HashMap<u64, u64>, Unreadable> {
    let len = section.bytes.len() as u64;
    let mut encodings: HashMap<u64, u8> = HashMap::new();
    let mut by_function = HashMap::new();
    let mut at = 0u64;
    // A record is its length, then that many bytes, which start with an id:
    // zero in a CIE, and in an FDE the distance back from the id to its CIE.
    while at + 4 <= len {
        let length = match section.u32(at)? {
            // A terminator.
            0 => break,
            0xFFFF_FFFF => return Err(Unreadable::LongRecord { at }),
            length => u64::from(length),
        };
        let id_at = at + 4;
        let id = section.u32(id_at)?;
        if id == 0 {
            encodings.insert(at, fde_address_encoding(section, at, id_at + 4)?);
        } else {
            let no_cie = Unreadable::NoSuchCie { fde: at };
            let cie = id_at.checked_sub(u64::from(id)).ok_or(no_cie.clone())?;
            let encoding = *encodings.get(&cie).ok_or(no_cie)?;
            let field = id_at + 4;
            let address_of_field = section_address.wrapping_add(field);
            let function = encoded_address(section, field, address_of_field, cie, encoding)?;
            by_function.entry(function).or_insert(at);
        }
        at = id_at + length;
    }
    Ok(by_function)
}

/// Check nonzero DWARF offsets in the compact unwind table of a 64-bit
/// little-endian arm64 Mach-O image. Pass the whole file or just the
/// initial `__TEXT` segment, including the Mach-O header.
///
/// # Errors
///
/// Returns [`Unreadable`] if the reader can't interpret the image or its
/// tables. If it can read them, check [`DwarfEntries::fault`] for incorrect
/// offsets.
pub fn dwarf_entries(image: &[u8]) -> Result<DwarfEntries, Unreadable> {
    let image = Bytes {
        bytes: image,
        what: "the Mach-O image",
    };
    let [compact, eh_frame] = text_sections(image, [b"__unwind_info", b"__eh_frame"])?;
    let compact = compact.ok_or(Unreadable::NoCompactUnwind)?;
    // `__unwind_info` gives a function as its offset from the image's base,
    // the address of the Mach-O header, which is where the file starts.
    let image_base = compact.address.wrapping_sub(compact.file_offset);
    let entries = compact_entries(image.section(compact, "__unwind_info")?, image_base)?;
    let fdes = match eh_frame {
        Some(section) => fde_offsets(image.section(section, "__eh_frame")?, section.address)?,
        None => HashMap::new(),
    };
    let mut read = DwarfEntries {
        entries: entries.len(),
        by_offset: 0,
        by_scan: 0,
        misdirected: Vec::new(),
        eh_frame_len: eh_frame.map_or(0, |section| section.len),
    };
    for (function, encoding) in entries {
        if encoding & MODE_MASK != MODE_DWARF {
            continue;
        }
        let named = encoding & LARGEST_OFFSET;
        let fde = fdes.get(&function).copied();
        // Linkers can merge adjacent entries with identical encodings.
        // With a zero offset we can't tell which individual functions
        // would need to find their FDE by scanning.
        if named == 0 {
            read.by_scan += 1;
        } else if fde == Some(u64::from(named)) {
            read.by_offset += 1;
        } else {
            read.misdirected.push(Misdirected {
                function,
                named,
                fde,
            });
        }
    }
    read.misdirected.sort();
    Ok(read)
}

/// Diagnose incorrect offsets in a test binary. Panic if the tables
/// are unreadable or the compact table is empty.
fn diagnose_test_image(image: &[u8]) -> Option<String> {
    let read = dwarf_entries(image).unwrap_or_else(|e| panic!("the unwind tables: {e}"));
    assert!(read.entries > 0, "an empty compact unwind table");
    read.fault()
}

/// Return the running executable's `__TEXT` segment as mapped by dyld.
#[cfg(target_os = "macos")]
fn loaded_text() -> Option<&'static [u8]> {
    unsafe extern "C" {
        /// The Mach-O header of the executable: a symbol the linker defines
        /// in each executable it writes (`<mach-o/ldsyms.h>`).
        static _mh_execute_header: u8;
    }
    // Another build can replace the executable on disk after this
    // test starts. Inspect the image actually running in this process.
    let header = &raw const _mh_execute_header;
    let loaded = |len: u64| {
        let len = usize::try_from(len).expect("a segment's length fits a usize");
        Bytes {
            // SAFETY: dyld maps an executable's `__TEXT` segment whole and
            // read-only at its header, for as long as the process lives, and
            // the header and load commands are that segment's first bytes.
            // The three lengths asked for below are the header's 32 bytes,
            // those and the load commands, whose size the header gives, and
            // the segment, whose size its load command gives.
            bytes: unsafe { std::slice::from_raw_parts(header, len) },
            what: "the loaded image",
        }
    };
    let unreadable = |e: Unreadable| -> u64 { panic!("the image this process runs: {e}") };
    let commands_len = loaded(32).u32(20).map_or_else(unreadable, u64::from);
    let len = text_segment_len(loaded(32 + commands_len)).unwrap_or_else(unreadable);
    Some(loaded(len).bytes)
}

/// Off macOS a process runs no Mach-O image.
#[cfg(not(target_os = "macos"))]
fn loaded_text() -> Option<&'static [u8]> {
    None
}

/// Check the running test binary for incorrect DWARF offsets on macOS.
/// Does nothing on other platforms.
///
/// # Panics
///
/// Panics if the reader finds an incorrect offset, can't read the
/// tables, or finds an empty compact table.
pub fn assert_this_binary_unwinds() {
    let Some(fault) = loaded_text().and_then(diagnose_test_image) else {
        return;
    };
    // This panic could itself crash while unwinding. Write directly to
    // stderr first so the message survives a crash during test capture.
    let _ = writeln!(std::io::stderr().lock(), "this test binary: {fault}");
    panic!("{fault}");
}

#[cfg(test)]
mod tests;
