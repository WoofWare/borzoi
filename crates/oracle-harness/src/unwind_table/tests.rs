use super::*;

use std::ops::Range;

use proptest::prelude::*;

/// The address a built image is linked at.
const IMAGE_BASE: u64 = 0x1_0000_0000;
/// `UNWIND_ARM64_MODE_FRAME`: compact unwind describes the function whole.
const MODE_FRAME: u32 = 0x0400_0000;
/// Where a built image's `__eh_frame` starts: after the Mach-O header and
/// the three load commands [`Spec::image`] writes.
const EH_FRAME_AT: u64 = 32 + 24 + (72 + 80) + (72 + 3 * 80);
/// Where a built image's `__TEXT` segment command starts: after the header,
/// `LC_UUID` and the `__DATA` segment's.
const TEXT_SEGMENT_AT: usize = 32 + 24 + (72 + 80);

/// How a CIE encodes the addresses of its FDEs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CieKind {
    /// `zR`, eight bytes from the field's own address, in a version 1 CIE:
    /// what LLVM writes for arm64 Mach-O.
    Relative8,
    /// `zPLR`, four signed bytes from the field's own address after a
    /// personality pointer, in a version 3 CIE whose numbers are two-byte
    /// LEB128.
    Relative4,
    /// No augmentation: absolute pointers.
    Absolute,
}

const CIE_KINDS: [CieKind; 3] = [CieKind::Relative8, CieKind::Relative4, CieKind::Absolute];

/// What a DWARF-mode entry names.
#[derive(Debug, Clone, Copy)]
enum Names {
    /// The offset of its function's FDE, as far as 24 bits hold it: the
    /// whole offset in a small image, and its low 24 bits past 16 MiB, which
    /// is what ld64 writes.
    FdeLow24,
    /// No place.
    Nothing,
    /// This offset.
    Offset(u32),
}

/// A function's unwind information.
#[derive(Debug, Clone, Copy)]
enum Unwind {
    /// A frame-mode entry, and no FDE.
    Compact,
    /// A DWARF-mode entry, and an FDE under a CIE of this kind.
    Dwarf { cie: CieKind, names: Names },
    /// A DWARF-mode entry that names this offset, and no FDE.
    NoFde { named: u32 },
}

/// A function of a built image.
#[derive(Debug, Clone, Copy)]
struct Function {
    /// How far it starts after the function before it.
    gap: u32,
    /// The top four bits of its encoding: the start, LSDA and personality
    /// marks, which no mode reads as an offset.
    marks: u32,
    unwind: Unwind,
}

/// An image to build.
#[derive(Debug, Clone)]
struct Spec {
    functions: Vec<Function>,
    /// Zero bytes of instructions in the first CIE, which every FDE follows.
    padding: u32,
    /// Whether `__eh_frame` ends with a terminator and bytes after it.
    terminated: bool,
    /// How many functions a second-level page of `__unwind_info` holds.
    page_len: usize,
    /// Whether each page in turn is compressed, cycled.
    compressed: Vec<bool>,
    /// How many of the image's encodings, the first it uses, are in the
    /// common table.
    common: usize,
    /// Whether the index has an entry with no page before its sentinel.
    empty_index_entry: bool,
}

/// A built image, and where its two tables lie in it. The whole image is
/// its `__TEXT` segment.
struct Image {
    bytes: Vec<u8>,
    eh_frame: Range<usize>,
    unwind_info: Range<usize>,
    /// What [`dwarf_entries`] is to read of it.
    expected: DwarfEntries,
}

/// A record of `__eh_frame`: `body` behind its length, padded with
/// `DW_CFA_nop` to a multiple of eight bytes.
fn record(mut body: Vec<u8>) -> Vec<u8> {
    while !(body.len() + 4).is_multiple_of(8) {
        body.push(0);
    }
    let mut record = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
    record.append(&mut body);
    record
}

/// A CIE of `kind` with `padding` bytes of `DW_CFA_nop`.
fn cie(kind: CieKind, padding: u32) -> Vec<u8> {
    // The id, then a version, the augmentation string, the code and data
    // alignment factors (1 and -8) and the return address register (30).
    let mut body = vec![0, 0, 0, 0];
    match kind {
        CieKind::Relative8 => {
            body.extend(b"\x01zR\0\x01\x78\x1E");
            // One byte of augmentation data: addresses are pcrel absptr.
            body.extend([1, 0x10]);
        }
        CieKind::Relative4 => {
            body.extend(b"\x03zPLR\0\x81\x00\x78\x9E\x00");
            // Seven bytes: an indirect pcrel sdata4 personality pointer, the
            // LSDA encoding, and pcrel sdata4 addresses.
            body.extend([7, 0x9B, 0x11, 0x22, 0x33, 0x44, 0x10, 0x1B]);
        }
        CieKind::Absolute => body.extend(b"\x01\0\x01\x78\x1E"),
    }
    // DW_CFA_def_cfa: sp, 0.
    body.extend([0x0C, 31, 0]);
    body.resize(body.len() + padding as usize, 0);
    record(body)
}

/// An FDE at `own` in a section at `section_address`, for the `len` bytes of
/// `function`, under the CIE of `kind` at `cie`.
fn fde(
    kind: CieKind,
    cie: u64,
    own: u64,
    section_address: u64,
    function: u64,
    len: u64,
) -> Vec<u8> {
    let mut body = u32::try_from(own + 4 - cie).unwrap().to_le_bytes().to_vec();
    let from_field = function.wrapping_sub(section_address + own + 8);
    match kind {
        CieKind::Relative8 => {
            body.extend(from_field.to_le_bytes());
            body.extend(len.to_le_bytes());
            // No augmentation data.
            body.push(0);
        }
        CieKind::Relative4 => {
            let from_field = i32::try_from(from_field.cast_signed()).unwrap();
            body.extend(from_field.to_le_bytes());
            body.extend(u32::try_from(len).unwrap().to_le_bytes());
            // Eight bytes of augmentation data: an LSDA pointer.
            body.push(8);
            body.extend([0; 8]);
        }
        CieKind::Absolute => {
            body.extend(function.to_le_bytes());
            body.extend(len.to_le_bytes());
        }
    }
    record(body)
}

/// A sixteen-byte section or segment name.
fn name(text: &str) -> [u8; 16] {
    let mut field = [0; 16];
    field[..text.len()].copy_from_slice(text.as_bytes());
    field
}

/// A section header of a 64-bit Mach-O segment.
fn section(sectname: &str, segname: &str, address: u64, len: u64, file_offset: u64) -> Vec<u8> {
    let mut header = Vec::new();
    header.extend(name(sectname));
    header.extend(name(segname));
    header.extend(address.to_le_bytes());
    header.extend(len.to_le_bytes());
    header.extend(u32::try_from(file_offset).unwrap().to_le_bytes());
    // Alignment, relocations, flags and three reserved words.
    header.extend([0; 28]);
    assert_eq!(header.len(), 80);
    header
}

/// An `LC_SEGMENT_64` command of these sections, for the `file_len` bytes
/// at `file_offset` of the file.
fn segment(segname: &str, file_offset: u64, file_len: u64, sections: &[Vec<u8>]) -> Vec<u8> {
    let mut command = Vec::new();
    command.extend(LC_SEGMENT_64.to_le_bytes());
    command.extend(
        u32::try_from(72 + 80 * sections.len())
            .unwrap()
            .to_le_bytes(),
    );
    command.extend(name(segname));
    // The segment's address and size, where it lies in the file, and its
    // protections.
    command.extend([0; 16]);
    command.extend(file_offset.to_le_bytes());
    command.extend(file_len.to_le_bytes());
    command.extend([0; 8]);
    command.extend(u32::try_from(sections.len()).unwrap().to_le_bytes());
    command.extend([0; 4]);
    assert_eq!(command.len(), 72);
    for section in sections {
        command.extend(section);
    }
    command
}

/// `__unwind_info` for `entries`, each a function's offset from the image's
/// base and its encoding, in address order.
fn unwind_info(spec: &Spec, entries: &[(u32, u32)]) -> Vec<u8> {
    let mut common: Vec<u32> = Vec::new();
    for &(_, encoding) in entries {
        if common.len() < spec.common && !common.contains(&encoding) {
            common.push(encoding);
        }
    }
    let pages: Vec<&[(u32, u32)]> = entries.chunks(spec.page_len).collect();
    let index_len = pages.len() + usize::from(spec.empty_index_entry) + 1;
    let common_at = 28;
    let index_at = common_at + 4 * common.len();
    let mut page_at = index_at + 12 * index_len;
    let mut index = Vec::new();
    let mut second_level = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        let first = page[0].0;
        let count = u16::try_from(page.len()).unwrap();
        let mut bytes = Vec::new();
        if spec.compressed[i % spec.compressed.len()] {
            let mut own: Vec<u32> = Vec::new();
            let mut words = Vec::new();
            for &(function, encoding) in *page {
                let index = match common.iter().position(|&c| c == encoding) {
                    Some(index) => index,
                    None => {
                        if !own.contains(&encoding) {
                            own.push(encoding);
                        }
                        common.len() + own.iter().position(|&o| o == encoding).unwrap()
                    }
                };
                let from_first = function - first;
                assert!(from_first <= LARGEST_OFFSET && index < 256);
                words.push(u32::try_from(index).unwrap() << 24 | from_first);
            }
            bytes.extend(SECOND_LEVEL_COMPRESSED.to_le_bytes());
            bytes.extend(12u16.to_le_bytes());
            bytes.extend(count.to_le_bytes());
            bytes.extend((12 + 4 * count).to_le_bytes());
            bytes.extend(u16::try_from(own.len()).unwrap().to_le_bytes());
            for word in words.into_iter().chain(own) {
                bytes.extend(word.to_le_bytes());
            }
        } else {
            bytes.extend(SECOND_LEVEL_REGULAR.to_le_bytes());
            bytes.extend(8u16.to_le_bytes());
            bytes.extend(count.to_le_bytes());
            for &(function, encoding) in *page {
                bytes.extend(function.to_le_bytes());
                bytes.extend(encoding.to_le_bytes());
            }
        }
        index.extend(first.to_le_bytes());
        index.extend(u32::try_from(page_at).unwrap().to_le_bytes());
        index.extend([0; 4]);
        page_at += bytes.len();
        second_level.extend(bytes);
    }
    // The entries with no page: one the walk skips, and the sentinel.
    let end = entries.last().map_or(0, |&(function, _)| function + 4);
    for _ in pages.len()..index_len {
        index.extend(end.to_le_bytes());
        index.extend([0; 8]);
    }
    let mut table = Vec::new();
    for word in [1, common_at, common.len(), index_at, 0, index_at, index_len] {
        table.extend(u32::try_from(word).unwrap().to_le_bytes());
    }
    for encoding in common {
        table.extend(encoding.to_le_bytes());
    }
    table.extend(index);
    table.extend(second_level);
    table
}

impl Spec {
    /// The image: a Mach-O header, a command that is not a segment, a
    /// `__DATA` segment with a section named as the compact table is, and a
    /// `__TEXT` segment of `__text`, `__eh_frame` and `__unwind_info`, the
    /// two tables' bytes following in that order.
    fn image(&self) -> Image {
        // `__eh_frame`: a CIE of each kind, the first padded, then the FDEs.
        let eh_frame_address = IMAGE_BASE + EH_FRAME_AT;
        let mut eh_frame = Vec::new();
        let mut cies = Vec::new();
        for (i, kind) in CIE_KINDS.into_iter().enumerate() {
            cies.push(eh_frame.len() as u64);
            eh_frame.extend(cie(kind, if i == 0 { self.padding } else { 0 }));
        }
        let mut expected = DwarfEntries {
            entries: self.functions.len(),
            by_offset: 0,
            by_scan: 0,
            misdirected: Vec::new(),
            eh_frame_len: 0,
        };
        let mut entries = Vec::new();
        let mut address = IMAGE_BASE + 0x1000;
        for function in &self.functions {
            address += u64::from(function.gap);
            let (mode, named, own) = match function.unwind {
                Unwind::Compact => (MODE_FRAME, 0, None),
                Unwind::NoFde { named } => (MODE_DWARF, named, None),
                Unwind::Dwarf { cie, names } => {
                    let own = eh_frame.len() as u64;
                    let at = cies[CIE_KINDS.iter().position(|&k| k == cie).unwrap()];
                    eh_frame.extend(fde(cie, at, own, eh_frame_address, address, 4));
                    let named = match names {
                        Names::FdeLow24 => u32::try_from(own & u64::from(LARGEST_OFFSET)).unwrap(),
                        Names::Nothing => 0,
                        Names::Offset(offset) => offset,
                    };
                    (MODE_DWARF, named, Some(own))
                }
            };
            assert!(named <= LARGEST_OFFSET && function.marks < 16);
            let offset = u32::try_from(address - IMAGE_BASE).unwrap();
            entries.push((offset, function.marks << 28 | mode | named));
            if mode == MODE_DWARF {
                if named == 0 {
                    expected.by_scan += 1;
                } else if own == Some(u64::from(named)) {
                    expected.by_offset += 1;
                } else {
                    expected.misdirected.push(Misdirected {
                        function: address,
                        named,
                        fde: own,
                    });
                }
            }
        }
        if self.terminated {
            // After a terminator nothing is a record.
            eh_frame.extend([0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        }
        expected.eh_frame_len = eh_frame.len() as u64;
        let unwind_info = unwind_info(self, &entries);

        let unwind_info_at = EH_FRAME_AT + eh_frame.len() as u64;
        let image_len = unwind_info_at + unwind_info.len() as u64;
        // `LC_UUID`: its kind, its size, and sixteen bytes.
        let mut uuid = 0x1Bu32.to_le_bytes().to_vec();
        uuid.extend(24u32.to_le_bytes());
        uuid.extend([0u8; 16]);
        let commands = [
            uuid,
            segment(
                "__DATA",
                image_len,
                0,
                &[section("__unwind_info", "__DATA", IMAGE_BASE, 4, 0)],
            ),
            segment(
                "__TEXT",
                0,
                image_len,
                &[
                    section("__text", "__TEXT", IMAGE_BASE + 0x1000, 0, 0),
                    section(
                        "__eh_frame",
                        "__TEXT",
                        eh_frame_address,
                        eh_frame.len() as u64,
                        EH_FRAME_AT,
                    ),
                    section(
                        "__unwind_info",
                        "__TEXT",
                        IMAGE_BASE + unwind_info_at,
                        unwind_info.len() as u64,
                        unwind_info_at,
                    ),
                ],
            ),
        ]
        .concat();
        let mut bytes = Vec::new();
        // The magic number, the processor and its subtype, the file's kind,
        // the commands' count and size, flags and a reserved word.
        let commands_len = u32::try_from(commands.len()).unwrap();
        for word in [MH_MAGIC_64, CPU_TYPE_ARM64, 0, 2, 3, commands_len, 0, 0] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(commands);
        assert_eq!(bytes.len() as u64, EH_FRAME_AT);
        let eh_frame_range = bytes.len()..bytes.len() + eh_frame.len();
        bytes.extend(eh_frame);
        let unwind_info_range = bytes.len()..bytes.len() + unwind_info.len();
        bytes.extend(unwind_info);
        assert_eq!(bytes.len() as u64, image_len);
        Image {
            bytes,
            eh_frame: eh_frame_range,
            unwind_info: unwind_info_range,
            expected,
        }
    }
}

fn names() -> impl Strategy<Value = Names> {
    prop_oneof![
        3 => Just(Names::FdeLow24),
        1 => Just(Names::Nothing),
        // Offsets near the records a small image has, and any at all.
        1 => (1u32..0x400).prop_map(Names::Offset),
        1 => (1..=LARGEST_OFFSET).prop_map(Names::Offset),
    ]
}

fn unwind() -> impl Strategy<Value = Unwind> {
    prop_oneof![
        2 => Just(Unwind::Compact),
        6 => (prop::sample::select(CIE_KINDS.to_vec()), names())
            .prop_map(|(cie, names)| Unwind::Dwarf { cie, names }),
        1 => prop_oneof![Just(0u32), 1..=LARGEST_OFFSET].prop_map(|named| Unwind::NoFde { named }),
    ]
}

fn function() -> impl Strategy<Value = Function> {
    (4u32..0x200, 0u32..16, unwind()).prop_map(|(gap, marks, unwind)| Function {
        gap,
        marks,
        unwind,
    })
}

fn spec() -> impl Strategy<Value = Spec> {
    (
        prop::collection::vec(function(), 0..24),
        0u32..64,
        any::<bool>(),
        1usize..6,
        prop::collection::vec(any::<bool>(), 1..4),
        0usize..4,
        any::<bool>(),
    )
        .prop_map(
            |(functions, padding, terminated, page_len, compressed, common, empty_index_entry)| {
                Spec {
                    functions,
                    padding,
                    terminated,
                    page_len,
                    compressed,
                    common,
                    empty_index_entry,
                }
            },
        )
}

/// One DWARF function whose entry names its FDE, in an image of one regular
/// page: the image the refusals below are patched into.
fn plain() -> Spec {
    Spec {
        functions: vec![Function {
            gap: 4,
            marks: 0,
            unwind: Unwind::Dwarf {
                cie: CieKind::Relative8,
                names: Names::FdeLow24,
            },
        }],
        padding: 0,
        terminated: false,
        page_len: 1,
        compressed: vec![false],
        common: 0,
        empty_index_entry: false,
    }
}

proptest! {
    /// The reader takes an image of any functions, under CIEs of each
    /// encoding and pages of both kinds, for what it was built from: which
    /// DWARF-mode entries name their FDE, which name nothing, and which name
    /// another place.
    #[test]
    fn an_image_reads_as_it_was_built(spec in spec()) {
        let image = spec.image();
        prop_assert_eq!(dwarf_entries(&image.bytes), Ok(image.expected));
    }

    /// The `__TEXT` segment's length is read from the header and the load
    /// commands alone, which is all of an image that is mapped for certain
    /// before the length is known. Cut before the end of the segment
    /// command's own length, the last thing read, it is refused.
    #[test]
    fn the_text_segment_is_measured_from_the_load_commands(
        spec in spec(),
        cut in 0..TEXT_SEGMENT_AT + 56,
    ) {
        let image = spec.image();
        let commands = usize::try_from(EH_FRAME_AT).unwrap();
        let measured = |bytes| text_segment_len(Bytes { bytes, what: "the image" });
        prop_assert_eq!(measured(&image.bytes[..commands]), Ok(image.bytes.len() as u64));
        let cut = measured(&image.bytes[..cut]);
        prop_assert!(matches!(cut, Err(Unreadable::CutShort { .. })), "{:?}", cut);
    }

    /// An image cut anywhere is refused as cut short, not read as a smaller
    /// one: the compact table is the last thing in a built image.
    #[test]
    fn a_cut_image_is_refused(spec in spec(), cut in any::<prop::sample::Index>()) {
        let image = spec.image();
        let cut = cut.index(image.bytes.len());
        let read = dwarf_entries(&image.bytes[..cut]);
        prop_assert!(matches!(read, Err(Unreadable::CutShort { .. })), "{:?}", read);
    }
}

/// The fault itself: an FDE more than 16 MiB into `__eh_frame`, whose entry
/// ld64 writes with the offset's low 24 bits. That entry is misdirected; the
/// same function's entry with no offset, which lld and Apple's linker write,
/// is not. An FDE exactly 16 MiB in truncates to no offset.
#[test]
fn an_offset_past_24_bits_is_misdirected_when_truncated() {
    let function = |names| Function {
        gap: 0x40,
        marks: 1,
        unwind: Unwind::Dwarf {
            cie: CieKind::Relative8,
            names,
        },
    };
    // The first CIE is 24 bytes and padding, the two after it 32 and 16.
    let exactly = (1 << 24) - 24 - 32 - 16;
    let mut spec = Spec {
        functions: vec![function(Names::FdeLow24), function(Names::FdeLow24)],
        padding: exactly,
        ..plain()
    };
    let image = spec.image();
    assert_eq!(image.expected.by_scan, 1);
    assert_eq!(
        image.expected.misdirected,
        [Misdirected {
            function: IMAGE_BASE + 0x1080,
            named: 0x20,
            fde: Some(0x100_0020),
        }]
    );
    assert_eq!(dwarf_entries(&image.bytes), Ok(image.expected));

    spec.functions = vec![function(Names::Nothing), function(Names::Nothing)];
    let image = spec.image();
    assert_eq!(image.expected.by_scan, 2);
    assert_eq!(image.expected.misdirected, []);
    assert_eq!(dwarf_entries(&image.bytes), Ok(image.expected));
}

/// What the reader does not read, it says so of: each by the least change to
/// a sound image that makes it.
#[test]
fn an_image_it_cannot_read_is_refused_by_name() {
    let sound = plain().image();
    assert_eq!(dwarf_entries(&sound.bytes), Ok(sound.expected.clone()));
    assert_eq!(sound.expected.by_offset, 1);
    let eh_frame = sound.eh_frame.start;
    let unwind_info = sound.unwind_info.start;
    // In `__eh_frame`: the first CIE is 24 bytes, the next two 32 and 16,
    // and the FDE follows at 72.
    let fde = eh_frame + 72;
    // In `__unwind_info`: a 28-byte header, an index of two 12-byte entries,
    // and the one page.
    let page = unwind_info + 28 + 24;
    let patched = |at: usize, bytes: &[u8]| {
        let mut image = sound.bytes.clone();
        image[at..at + bytes.len()].copy_from_slice(bytes);
        dwarf_entries(&image)
    };
    let cases: [(usize, &[u8], Unreadable); 13] = [
        (0, &[0xCE], Unreadable::NotMachO64 { magic: 0xFEED_FACE }),
        (
            4,
            &[0x07],
            Unreadable::NotArm64 {
                cputype: 0x0100_0007,
            },
        ),
        // The `__TEXT` segment's third section, renamed.
        (
            32 + 24 + 152 + 72 + 160,
            b"__unwind_inf0",
            Unreadable::NoCompactUnwind,
        ),
        (unwind_info, &[2], Unreadable::CompactUnwindVersion(2)),
        (page, &[4], Unreadable::PageKind(4)),
        // The page made a compressed one, with no encodings of its own: its
        // entry is read as naming encoding 3.
        (
            page,
            &[3, 0, 0, 0, 12, 0, 1, 0, 12, 0, 0, 0, 0, 0, 0, 3],
            Unreadable::NoSuchEncoding { index: 3 },
        ),
        (
            fde,
            &[0xFF, 0xFF, 0xFF, 0xFF],
            Unreadable::LongRecord { at: 72 },
        ),
        // The FDE's CIE pointer: into the middle of a CIE, and before the
        // section.
        (fde + 4, &[72], Unreadable::NoSuchCie { fde: 72 }),
        (fde + 4, &[80], Unreadable::NoSuchCie { fde: 72 }),
        // The first CIE: its address encoding's format, and its application.
        (
            eh_frame + 16,
            &[0x01],
            Unreadable::PointerEncoding {
                cie: 0,
                encoding: 0x01,
            },
        ),
        (
            eh_frame + 16,
            &[0x20],
            Unreadable::PointerEncoding {
                cie: 0,
                encoding: 0x20,
            },
        ),
        // Its augmentation string, `zR`.
        (
            eh_frame + 9,
            b"e",
            Unreadable::Cie {
                cie: 0,
                what: "an augmentation that does not start with z",
            },
        ),
        (
            eh_frame + 10,
            b"Q",
            Unreadable::Cie {
                cie: 0,
                what: "an augmentation letter this does not know",
            },
        ),
    ];
    for (at, bytes, refusal) in cases {
        assert_eq!(patched(at, bytes), Err(refusal.clone()), "{refusal}");
    }
    // The second CIE's personality pointer, in an encoding of no known size.
    assert_eq!(
        patched(eh_frame + 24 + 20, &[0x02]),
        Err(Unreadable::Cie {
            cie: 24,
            what: "a personality pointer of an unknown size",
        })
    );
}

/// The `__TEXT` segment is measured only where it starts the file, and is
/// missed by name where there is none.
#[test]
fn a_text_segment_that_is_not_first_or_not_there_is_refused() {
    let sound = plain().image();
    let text = TEXT_SEGMENT_AT;
    let patched = |at: usize, bytes: &[u8]| {
        let mut image = sound.bytes.clone();
        image[at..at + bytes.len()].copy_from_slice(bytes);
        text_segment_len(Bytes {
            bytes: &image,
            what: "the image",
        })
    };
    assert_eq!(patched(0, &[0xCF]), Ok(sound.bytes.len() as u64));
    assert_eq!(patched(text + 8, b"__TEXt"), Err(Unreadable::NoTextSegment));
    assert_eq!(
        patched(text + 40, &[0, 0x40]),
        Err(Unreadable::TextNotFirst {
            file_offset: 0x4000
        })
    );
    assert_eq!(
        patched(0, &[0xCE]),
        Err(Unreadable::NotMachO64 { magic: 0xFEED_FACE })
    );
}

/// The marks a CIE's augmentation may carry beside `R` are passed over: a
/// signal frame's `S`, and arm64's `B` and `G`.
#[test]
fn a_cie_with_marks_before_its_address_encoding_is_read() {
    let sound = plain().image();
    for mark in *b"SBG" {
        // The second CIE's `zPLR`, its `L` made the mark: the mark has no
        // field, so the LSDA encoding's byte, 0x10, is read as `R`'s, and
        // the CIE has no FDE to read by it.
        let mut image = sound.bytes.clone();
        image[sound.eh_frame.start + 24 + 11] = mark;
        assert_eq!(dwarf_entries(&image), Ok(sound.expected.clone()));
    }
}

/// The message names the cause and the entry it found; sound entries have
/// none.
#[test]
fn a_fault_names_the_linker_and_the_entry() {
    let mut read = plain().image().expected;
    assert_eq!(read.fault(), None);
    read.eh_frame_len = 0x148_0804;
    read.misdirected = vec![Misdirected {
        function: 0x1_02EA_004C,
        named: 0x264,
        fde: Some(0x100_0264),
    }];
    let fault = read.fault().unwrap();
    for part in [
        "1 of the 2 functions",
        "the function at 0x102ea004c: the entry names 0x264, and its FDE is at 0x1000264",
        "__eh_frame is 0x1480804 bytes",
        "ld64 through 956.6",
        "SIGSEGV inside libunwind",
    ] {
        assert!(fault.contains(part), "{part:?} is not in {fault:?}");
    }
    read.misdirected[0].fde = None;
    assert!(read.fault().unwrap().contains("and no FDE starts at it"));
}

/// What [`fault_of`] makes of an image: the fault it finds, or the message
/// it panics with.
fn fault_or_panic(image: &[u8]) -> Result<Option<String>, String> {
    let _silence = crate::panic_silence::silence_panics_here();
    std::panic::catch_unwind(|| fault_of(image)).map_err(|panic| {
        match (panic.downcast_ref::<String>(), panic.downcast_ref::<&str>()) {
            (Some(message), _) => message.clone(),
            (None, Some(message)) => (*message).to_owned(),
            (None, None) => panic!("a panic with no message"),
        }
    })
}

/// A sound image has no fault. One with a misdirected entry has one; one
/// that cannot be read, and one with no entries, are refused by name.
#[test]
fn an_image_is_sound_or_faulted_or_refused() {
    let mut spec = plain();
    let sound = spec.image();
    assert_eq!(fault_or_panic(&sound.bytes), Ok(None));

    let cut = fault_or_panic(&sound.bytes[..sound.unwind_info.start]).unwrap_err();
    assert!(cut.contains("the Mach-O image ends before"), "{cut}");

    spec.functions[0].unwind = Unwind::Dwarf {
        cie: CieKind::Relative8,
        names: Names::Offset(0x40),
    };
    let misdirected = fault_or_panic(&spec.image().bytes).unwrap().unwrap();
    assert!(
        misdirected.starts_with("1 of the 1 functions")
            && misdirected.contains("names the wrong place"),
        "{misdirected}"
    );

    spec.functions.clear();
    let empty = fault_or_panic(&spec.image().bytes).unwrap_err();
    assert!(empty.contains("an empty compact unwind table"), "{empty}");
}

/// What the check reads is the image this process runs: a Mach-O header at
/// the start of a `__TEXT` segment that holds this very function.
#[cfg(target_os = "macos")]
#[test]
fn the_loaded_image_is_this_binary() {
    let text = loaded_text().expect("macOS runs a Mach-O image");
    assert_eq!(text[..4], MH_MAGIC_64.to_le_bytes());
    let here = the_loaded_image_is_this_binary as fn() as usize;
    let range = text.as_ptr_range();
    assert!(
        (range.start as usize..range.end as usize).contains(&here),
        "{here:#x} is not in {range:?}"
    );
}

/// This crate's own unit-test binary unwinds.
#[test]
fn this_binary_unwinds() {
    assert_this_binary_unwinds();
}
