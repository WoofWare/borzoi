//! The unwind tables of a Mach-O image, read for one fault: an entry that
//! sends the unwinder to the wrong place in the DWARF table.
//!
//! A Mach-O image carries two unwind tables. `__TEXT,__unwind_info` (compact
//! unwind) gives each function 32 bits, and `__TEXT,__eh_frame` holds a DWARF
//! FDE for each function those bits cannot describe. The compact entry of
//! such a function is in DWARF mode, and its low 24 bits are the offset of
//! the function's FDE in `__eh_frame`: libunwind starts reading there. An
//! offset of zero names no place, and libunwind then scans the section from
//! its start.
//!
//! So an FDE more than 16 MiB into `__eh_frame` has no offset that fits. A
//! linker has to write zero for it: LLVM's lld does, and Apple's own linker
//! does with a warning. ld64 through 956.6, the linker of nixpkgs' Darwin
//! toolchain, writes the offset's low 24 bits instead, with no range check.
//! libunwind then reads from the wrong place. Mostly that is the middle of a
//! record, which reads as nonsense, and libunwind falls back to the scan from
//! the start. Sometimes the nonsense passes for an FDE that covers the
//! function, and libunwind runs the unwind program it finds there: a panic
//! that unwinds through the function dies of `SIGSEGV` inside libunwind, or
//! unwinds by rules that are not the function's. Which functions those are
//! moves with every change to the image's layout.
//!
//! rustc makes this reachable on `aarch64-apple-darwin`. It asks for
//! asynchronous unwind tables, whose epilogue rules compact unwind cannot
//! hold, so nearly every function of an unoptimised build has an FDE, and the
//! `__eh_frame` of a large test binary passes 16 MiB.
//!
//! [`dwarf_entries`] reads the two tables and returns every DWARF-mode entry
//! whose offset is neither zero nor the start of its own function's FDE.
//! [`assert_this_binary_unwinds`] is the check a test binary runs on itself:
//! on the image it is running, as dyld mapped it, so no file is read that a
//! build could have replaced since the process started.
//!
//! Not claimed:
//!
//! - That the check speaks before the fault does. It is a test among the
//!   binary's tests, and one of the others can catch a panic and die first,
//!   leaving a bare `SIGSEGV`. Run alone
//!   (`cargo test -p <crate> --test all this_binary_unwinds`) it is the only
//!   test, and names the cause.
//! - That an entry with no offset has an FDE for the scan to find. Linkers
//!   merge neighbouring entries of one encoding, so such an entry may stand
//!   for several functions, which the compact table no longer tells apart.
//! - Anything of a binary that does not run the check: a crate's unit-test
//!   binary, or a test target outside `tests/all`.

use std::collections::HashMap;
use std::fmt;
use std::io::Write;

/// The most a compact unwind entry's offset field holds.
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

/// Why an image's unwind tables were not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// Not a 64-bit little-endian Mach-O file.
    NotMachO64 { magic: u32 },
    /// A Mach-O file for a processor whose compact encodings this does not
    /// know.
    NotArm64 { cputype: u32 },
    /// The image ends before something it says it holds.
    CutShort { what: &'static str, at: u64 },
    /// It has no `__TEXT` segment.
    NoTextSegment,
    /// Its `__TEXT` segment does not start the file, so the header and the
    /// load commands are not the segment's first bytes.
    TextNotFirst { file_offset: u64 },
    /// It has no `__TEXT,__unwind_info` section.
    NoCompactUnwind,
    /// `__unwind_info` is not version 1.
    CompactUnwindVersion(u32),
    /// A second-level page of a kind that is neither regular nor compressed.
    PageKind(u32),
    /// A compressed entry names an encoding its page does not list.
    NoSuchEncoding { index: u32 },
    /// An FDE names, as its CIE, a place where no CIE starts.
    NoSuchCie { fde: u64 },
    /// A CIE gives its FDEs' addresses an encoding this does not read.
    PointerEncoding { cie: u64, encoding: u8 },
    /// A CIE this cannot read as far as its FDEs' address encoding.
    Cie { cie: u64, what: &'static str },
    /// A record of `__eh_frame` in the 64-bit form, which no section under
    /// 4 GiB needs.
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
                "a Mach-O file for processor type {cputype:#x}, and only arm64's unwind \
                 encodings are known here"
            ),
            Unreadable::CutShort { what, at } => {
                write!(f, "{what} ends before what it holds at {at:#x}")
            }
            Unreadable::NoTextSegment => write!(f, "no __TEXT segment"),
            Unreadable::TextNotFirst { file_offset } => write!(
                f,
                "a __TEXT segment at {file_offset:#x} of its file, not at its start"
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
                "a compressed entry of __unwind_info names encoding {index}, which its page \
                 does not list"
            ),
            Unreadable::NoSuchCie { fde } => write!(
                f,
                "the FDE at {fde:#x} of __eh_frame names a CIE that is not there"
            ),
            Unreadable::PointerEncoding { cie, encoding } => write!(
                f,
                "the CIE at {cie:#x} of __eh_frame encodes addresses as {encoding:#x}"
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

/// A DWARF-mode entry whose offset is not where its function's FDE starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Misdirected {
    /// The function's address.
    pub function: u64,
    /// The offset in `__eh_frame` the entry names.
    pub named: u32,
    /// The offset in `__eh_frame` of the FDE that starts at the function, if
    /// there is one.
    pub fde: Option<u64>,
}

/// What an image's compact unwind table says of the functions it leaves to
/// the DWARF table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DwarfEntries {
    /// The compact unwind table's entries, of every mode.
    pub entries: usize,
    /// The DWARF-mode entries that name the start of their function's FDE.
    pub by_offset: usize,
    /// The DWARF-mode entries that name no place: offset zero, from which
    /// the unwinder scans the whole table.
    pub by_scan: usize,
    /// The DWARF-mode entries that name any other place, by address.
    pub misdirected: Vec<Misdirected>,
    /// The size of `__eh_frame`, zero when the image has none.
    pub eh_frame_len: u64,
}

impl DwarfEntries {
    /// What is wrong with these entries for an unwinder, if anything, in
    /// words that name the cause.
    pub fn fault(&self) -> Option<String> {
        let example = self.misdirected.first()?;
        let own = match example.fde {
            Some(fde) => format!("its FDE is at {fde:#x}"),
            None => "no FDE starts at it".to_owned(),
        };
        Some(format!(
            "{} of the {} functions whose unwind information is in __eh_frame have a compact \
             unwind entry that names the wrong place in it (the function at {:#x}: the entry \
             names {:#x}, and {own}). __eh_frame is {:#x} bytes and an entry's offset holds 24 \
             bits ({LARGEST_OFFSET:#x}): a linker has to leave out an offset past that, and ld64 \
             through 956.6 writes its low 24 bits instead. A panic that unwinds through such a \
             function can die of SIGSEGV inside libunwind, so a test that catches a panic \
             passes or dies with the binary's layout. Link with a linker that leaves the offset \
             out: LLVM's lld, which the devshell links with, or Apple's own.",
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

/// How many bytes of its file the image's `__TEXT` segment is. The segment
/// starts the file, so those bytes begin with the header and the load
/// commands, and hold every `__TEXT` section at the offset its header gives.
/// Only a loaded image is measured so, and only macOS loads one.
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

/// The image's first `__TEXT` section of each of the two names, where it has
/// one.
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

/// The size of a pointer in the DWARF encoding (`DW_EH_PE_*`) `encoding`,
/// whose low four bits are the format: an absolute pointer, or four or eight
/// bytes signed or not.
fn encoded_len(encoding: u8) -> Option<u64> {
    match encoding & 0x0F {
        0x00 | 0x04 | 0x0C => Some(8),
        0x03 | 0x0B => Some(4),
        _ => None,
    }
}

/// The address encoded at `at`, a field whose own address is
/// `address_of_field`: absolute, or relative to the field.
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

/// The encoding the CIE at `cie`, whose fields after its id start at `body`,
/// gives the addresses of its FDEs.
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

/// Every FDE of `__eh_frame`: the address its function starts at, to the
/// FDE's offset in the section. Of two FDEs for one address, the first.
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

/// What the compact unwind table of the Mach-O `image` says of the functions
/// it leaves to the DWARF table. `image` is a Mach-O file, or as much of one
/// as its `__TEXT` segment: the tables are that segment's.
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

/// What is wrong for an unwinder with the unwind tables of the Mach-O
/// `image`, if anything. Panics on an image it cannot read, or one whose
/// compact unwind table is empty, which no test binary's is.
fn fault_of(image: &[u8]) -> Option<String> {
    let read = dwarf_entries(image).unwrap_or_else(|e| panic!("the unwind tables: {e}"));
    assert!(read.entries > 0, "an empty compact unwind table");
    read.fault()
}

/// The `__TEXT` segment of the executable this process runs, as dyld mapped
/// it: the first bytes of the file the process was started from, as they
/// were then.
#[cfg(target_os = "macos")]
fn loaded_text() -> Option<&'static [u8]> {
    unsafe extern "C" {
        /// The Mach-O header of the executable: a symbol the linker defines
        /// in each executable it writes (`<mach-o/ldsyms.h>`).
        static _mh_execute_header: u8;
    }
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

/// Panics unless the binary this process runs is one a panic can unwind
/// through: on macOS, unless no entry of its compact unwind table sends the
/// unwinder to the wrong place in `__eh_frame` (the module says how one comes
/// to). Elsewhere it checks nothing: the fault is Mach-O's.
pub fn assert_this_binary_unwinds() {
    let Some(fault) = loaded_text().and_then(fault_of) else {
        return;
    };
    // The panic below unwinds through the binary just found wanting, and may
    // be the one that dies. So the cause goes first to the process's own
    // stderr, which the test harness does not capture and so cannot lose
    // with the process.
    let _ = writeln!(std::io::stderr().lock(), "this test binary: {fault}");
    panic!("{fault}");
}

#[cfg(test)]
mod tests;
