//! `u_ident`, `u_tyar_spec_data`, and the osgn-decl wrappers
//! `u_tyar_spec` / `u_tyar_specs`.
//!
//! ### FCS source map
//!
//! - `u_ident`          — `TypedTreePickle.fs:1913-1916`: `u_string`
//!   + `u_range`.
//! - `u_tyar_spec_data` — `:2389-2411`: `u_tup5 u_ident u_attribs
//!   u_int64 u_tyar_constraints u_xmldoc`.
//! - `u_tyar_spec`      — `:2413-2414`: `u_osgn_decl itypars
//!   u_tyar_spec_data`.
//! - `u_tyar_specs`     — `:2416`: `u_list u_tyar_spec`.
//!
//! The osgn-decl wrapper reads a compressed-int stamp index, decodes
//! the body, and writes it into the typar OSGN table. FCS re-links a
//! stamp idempotently (the same generalised typar is pickled inline in
//! several `TType_forall`s), so an identical re-link is a no-op; only a
//! *conflicting* re-link is a hard error
//! (`ImportError::OsgnConflictingRelink`).

use crate::error::ImportError;
use crate::fsharp_pickle::access::read_range;
use crate::fsharp_pickle::attribs::read_attribs;
use crate::fsharp_pickle::constraints::read_tyar_constraints;
use crate::fsharp_pickle::leaves::read_xmldoc;
use crate::fsharp_pickle::model::{PickledIdent, PickledTyparSpecData};
use crate::fsharp_pickle::osgn::PhaseOneState;
use crate::fsharp_pickle::reader::PickleReader;

/// `u_ident` (`TypedTreePickle.fs:1913-1916`). A `u_string` (resolved
/// through the strings table) plus a `u_range`.
pub(crate) fn read_ident(reader: &mut PickleReader<'_>) -> Result<PickledIdent, ImportError> {
    let name = reader.read_string("u_ident name")?;
    let range = read_range(reader)?;
    Ok(PickledIdent { name, range })
}

/// `u_tyar_spec_data` (`:2389-2411`). 5-tuple in order:
/// 1. `u_ident` — source identifier.
/// 2. `u_attribs` — attributes (e.g. `[<Measure>]`).
/// 3. `u_int64` — `TyparFlags` packed bitfield.
/// 4. `u_tyar_constraints` — F# constraints (primary stream tail
///    concatenated with the B-stream tail; see 6b1's `read_tyar_constraints`).
/// 5. `u_xmldoc` — documentation lines.
///
/// Takes `&mut PhaseOneState` because `u_attribs` recurses through
/// `u_attrib_expr` → `u_expr` → `u_ty`, which can hit `TType_forall`
/// and write to the typar OSGN table.
pub(crate) fn read_tyar_spec_data(
    state: &mut PhaseOneState<'_>,
) -> Result<PickledTyparSpecData, ImportError> {
    let ident = read_ident(&mut state.reader)?;
    let attribs = read_attribs(state)?;
    let flags = state.reader.read_int64("u_tyar_spec_data flags")?;
    let constraints = read_tyar_constraints(state)?;
    let xmldoc = read_xmldoc(&mut state.reader)?;
    Ok(PickledTyparSpecData {
        ident,
        attribs,
        flags,
        constraints,
        xmldoc,
    })
}

/// `u_tyar_spec` (`:2413-2414`). Reads the osgn-decl prefix (compressed
/// int into `itypars`), decodes the body, and links it into the table.
/// Returns the freshly-linked stamp index so callers can record stable
/// handles into the typar table.
pub(crate) fn read_tyar_spec(state: &mut PhaseOneState<'_>) -> Result<u32, ImportError> {
    let idx = state.reader.read_uint32("u_tyar_spec osgn index")?;
    state.itypars.check_index_in_range(idx)?;
    let body = read_tyar_spec_data(state)?;
    state.itypars.link(idx, body)
}

/// `u_tyar_specs` (`:2416`). A list of `u_tyar_spec`s, each one
/// declaring a fresh typar in the OSGN table.
pub(crate) fn read_tyar_specs(state: &mut PhaseOneState<'_>) -> Result<Vec<u32>, ImportError> {
    state.read_array("u_tyar_specs element", read_tyar_spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsharp_pickle::model::{
        FSharpTyparConstraint, Nullness, PickledAttribKind, PickledAttribute, PickledPos,
        PickledRange, PickledTcRef, PickledType, PickledVRef, PickledXmlDoc,
    };

    fn make_state<'a>(bytes: &'a [u8], strings: &'a [String]) -> PhaseOneState<'a> {
        let mut r = PickleReader::new(bytes);
        let pubpaths: &'a [Vec<u32>] = &[];
        r.attach_tables(strings, pubpaths);
        PhaseOneState::with_capacities(r, 0, 0, 0)
    }

    fn make_state_typars<'a>(
        bytes: &'a [u8],
        strings: &'a [String],
        ntypars: usize,
    ) -> PhaseOneState<'a> {
        let mut r = PickleReader::new(bytes);
        let pubpaths: &'a [Vec<u32>] = &[];
        r.attach_tables(strings, pubpaths);
        PhaseOneState::with_capacities(r, 0, ntypars, 0)
    }

    /// The fixtures' body: `T`, at `src.fs` (1, 3) to (2, 4), with the
    /// given flags and constraints and no attributes or doc lines. The
    /// strings table is [`fixture_strings`].
    fn fixture_body(flags: i64, constraints: Vec<FSharpTyparConstraint>) -> PickledTyparSpecData {
        PickledTyparSpecData {
            ident: PickledIdent {
                name: "T".to_string(),
                range: PickledRange {
                    file: 0,
                    start: PickledPos { line: 1, column: 3 },
                    end: PickledPos { line: 2, column: 4 },
                },
            },
            attribs: vec![],
            flags,
            constraints,
            xmldoc: PickledXmlDoc { lines: vec![] },
        }
    }

    /// `src.fs` at index 0 and `T` at index 1, so a name read from the
    /// wrong index is seen.
    fn fixture_strings() -> Vec<String> {
        vec!["src.fs".to_string(), "T".to_string()]
    }

    #[test]
    fn ident_round_trip() {
        // u_string idx 1 = "T", u_range with file idx 0 = "src.fs",
        // start = (1, 3), end = (2, 4).
        let strings = fixture_strings();
        let bytes = vec![
            1u8, // name idx 1 = "T"
            0u8, // file idx 0 = "src.fs"
            1u8, // start_line
            3u8, // start_col
            2u8, // end_line
            4u8, // end_col
        ];
        let mut r = PickleReader::new(&bytes);
        let pubpaths: &[Vec<u32>] = &[];
        r.attach_tables(&strings, pubpaths);
        let id = read_ident(&mut r).unwrap();
        assert_eq!(id, fixture_body(0, vec![]).ident);
        assert!(r.is_eof());
    }

    /// The fixtures' identifier: name index 1, file index 0, (1, 3) to
    /// (2, 4).
    const FIXTURE_IDENT: [u8; 6] = [1, 0, 1, 3, 2, 4];

    #[test]
    fn tyar_spec_data_minimal_round_trip() {
        let strings = fixture_strings();
        let mut bytes = FIXTURE_IDENT.to_vec(); // u_ident: name + range
        bytes.extend([
            0u8, // u_attribs list len 0
            0u8, 0u8, // u_int64 flags = 0 (two compressed-int zeros: lo, hi)
            0u8, // u_tyar_constraints primary list len 0
            0u8, // u_xmldoc array len 0
        ]);
        let mut s = make_state(&bytes, &strings);
        let data = read_tyar_spec_data(&mut s).unwrap();
        assert_eq!(data, fixture_body(0, vec![]));
        assert!(s.reader.is_eof());
    }

    #[test]
    fn tyar_spec_data_with_constraint() {
        let strings = fixture_strings();
        let mut bytes = FIXTURE_IDENT.to_vec(); // u_ident: name + range
        bytes.extend([
            0u8, // u_attribs list len 0
            1u8, 2u8, // u_int64 flags: low word 1, high word 2
            1u8, // u_tyar_constraints primary list len 1
            0u8, // constraint tag = CoercesTo
            1u8, // u_ty tag = AppSimple
            2u8, // simpletyp idx 2, which differs from the u_ty tag
            0u8, // u_xmldoc array len 0
        ]);
        let mut s = make_state(&bytes, &strings);
        let data = read_tyar_spec_data(&mut s).unwrap();
        let coerces_to = FSharpTyparConstraint::CoercesTo(PickledType::AppSimple {
            simpletyp_index: 2,
            nullness: Nullness::Ambivalent,
        });
        assert_eq!(data, fixture_body(0x0000_0002_0000_0001, vec![coerces_to]));
        assert!(s.reader.is_eof());
    }

    /// A body's constraints are the primary stream's, then the B stream's
    /// tail, each in the order it is written.
    #[test]
    fn tyar_spec_data_appends_the_b_stream_constraints() {
        let strings = fixture_strings();
        let mut bytes = FIXTURE_IDENT.to_vec(); // u_ident: name + range
        bytes.extend([
            0u8, // u_attribs list len 0
            0u8, 0u8,  // flags = 0
            2u8,  // u_tyar_constraints primary list len 2
            10u8, // constraint tag = SupportsComparison
            3u8,  // constraint tag = SupportsNull
            0u8,  // u_xmldoc array len 0
        ]);
        let b = [
            2u8, // u_tyar_constraints B list len 2
            1u8, // B constraint tag = NotSupportsNull
            2u8, // B constraint tag = AllowsRefStruct
        ];
        let mut r = PickleReader::new_dual(&bytes, Some(&b));
        r.attach_tables(&strings, &[]);
        let mut s = PhaseOneState::with_capacities(r, 0, 0, 0);
        let data = read_tyar_spec_data(&mut s).unwrap();
        let constraints = vec![
            FSharpTyparConstraint::SupportsComparison,
            FSharpTyparConstraint::SupportsNull,
            FSharpTyparConstraint::NotSupportsNull,
            FSharpTyparConstraint::AllowsRefStruct,
        ];
        assert_eq!(data, fixture_body(0, constraints));
        assert!(s.reader.is_eof());
        assert_eq!(s.reader.b_remaining(), 0);
    }

    #[test]
    fn tyar_spec_osgn_decl_round_trip() {
        // u_tyar_spec: osgn idx 129, in the compressed integer's two-byte
        // form, then a minimal tyar_spec_data body.
        let strings = fixture_strings();
        let mut bytes = vec![0x80, 0x81]; // osgn idx 129
        bytes.extend(FIXTURE_IDENT); // u_ident
        bytes.extend([
            0u8, // u_attribs len 0
            3u8, 0u8, // flags = 3 (compressed lo, hi)
            0u8, // constraints len 0
            0u8, // xmldoc len 0
        ]);
        let mut s = make_state_typars(&bytes, &strings, 130);
        let idx = read_tyar_spec(&mut s).unwrap();
        assert_eq!(idx, 129);
        assert!(s.reader.is_eof());
        // The slot holds the body read, and no other slot is linked.
        assert_eq!(s.itypars.get(129), Ok(&fixture_body(3, vec![])));
        for i in 0..129 {
            assert!(s.itypars.get(i).is_err(), "slot {i}");
        }
    }

    #[test]
    fn tyar_specs_list_round_trip() {
        // Two tyar specs at indices 1, 0, with different flags.
        let strings = fixture_strings();
        let one_spec_at = |idx: u8, flags: u8| {
            let mut spec = vec![idx]; // osgn idx
            spec.extend(FIXTURE_IDENT); // u_ident
            spec.extend([
                0u8, // attribs
                flags, 0u8, // flags (compressed lo, hi)
                0u8, // constraints
                0u8, // xmldoc
            ]);
            spec
        };
        let mut bytes = vec![2u8]; // list length 2
        bytes.extend(one_spec_at(1, 5));
        bytes.extend(one_spec_at(0, 6));
        let mut s = make_state_typars(&bytes, &strings, 2);
        let idxs = read_tyar_specs(&mut s).unwrap();
        assert_eq!(idxs, vec![1, 0]);
        assert!(s.reader.is_eof());
        assert_eq!(s.itypars.get(1), Ok(&fixture_body(5, vec![])));
        assert_eq!(s.itypars.get(0), Ok(&fixture_body(6, vec![])));
    }

    #[test]
    fn tyar_specs_empty_list() {
        let strings = fixture_strings();
        let bytes = [0u8]; // list length 0
        let mut s = make_state_typars(&bytes, &strings, 1);
        assert_eq!(read_tyar_specs(&mut s), Ok(vec![]));
        assert!(s.reader.is_eof());
        assert!(s.itypars.get(0).is_err());
    }

    #[test]
    fn tyar_spec_out_of_range_errors() {
        let strings = fixture_strings();
        let bytes = vec![2u8]; // osgn idx 2, the first past the table's 2 slots
        let mut s = make_state_typars(&bytes, &strings, 2);
        match read_tyar_spec(&mut s) {
            Err(ImportError::OsgnIndexOutOfRange {
                kind: "typars",
                index: 2,
                max: 2,
            }) => {}
            other => panic!("unexpected: {other:?}"),
        }
        // Refused at the stamp, before its (absent) body.
        assert!(s.reader.is_eof());
    }

    /// The strings and typar tables' lengths in the model's states,
    /// different from each other so a read bounded by the wrong one is
    /// seen: the last index in each, `0x80` or `0x81`, takes the compressed
    /// integer's two-byte form.
    const STRINGS: u32 = 0x81;
    const TYPARS: u32 = 0x82;

    /// The entity and val tables' lengths, which only an attribute's class
    /// and constructor stamps index; different, so a stamp checked against
    /// the wrong table is seen.
    const TYCONS: u32 = 3;
    const VALS: u32 = 2;

    /// A compressed integer as the pickle writes it, or a first byte from
    /// the reserved range `0xC0..=0xFE`, which no integer starts with.
    #[derive(Clone, Copy, Debug)]
    enum Int {
        Of(u32),
        Reserved(u8),
    }

    /// Integers from each side of both tables' ends and of the compressed
    /// integer's one-, two- and five-byte forms, a five-byte one whose four
    /// bytes differ, and the two ends of the reserved first bytes.
    fn ints() -> Vec<Int> {
        [
            0,
            0x7F,
            0x80,
            STRINGS,
            TYPARS,
            0x3FFF,
            0x4000,
            0x1234_5678,
            u32::MAX,
        ]
        .map(Int::Of)
        .into_iter()
        .chain([Int::Reserved(0xC0), Int::Reserved(0xFE)])
        .collect()
    }

    /// A list's length prefix: the count of the items that follow, or a
    /// count past the bytes left, which the list reader refuses before
    /// reading an item.
    #[derive(Clone, Copy, Debug)]
    enum Count {
        Exact,
        Over(u32),
    }

    /// A `u_attrib`: a local class stamp, an F# constructor's local val
    /// stamp (each refused past its table's end), no arguments, and the
    /// `appliedToGetterOrSetter` byte; or a `u_tcref` tag past 1, which the
    /// attribute's first read refuses.
    #[derive(Clone, Copy, Debug)]
    enum Attrib {
        Of { class: u8, ctor: u8, applied: bool },
        Tag(u8),
    }

    /// A `u_tyar_spec_data` as the pickle writes it: the identifier's name
    /// and its range's five reads, the attributes, the flags' two words
    /// (low, then high), the constraints' tag bytes, and the doc lines'
    /// strings-table indices, each list with its length prefix.
    #[derive(Clone, Debug)]
    struct DataWire {
        name: Int,
        range: [Int; 5],
        attribs: (Count, Vec<Attrib>),
        flags: [Int; 2],
        constraints: (Count, Vec<u8>),
        xmldoc: (Count, Vec<Int>),
    }

    /// A `u_tyar_spec`: the typar table's stamp, then the body.
    #[derive(Clone, Debug)]
    struct SpecWire {
        index: Int,
        data: DataWire,
    }

    /// Where a reader stops and what it answers, before the stream's
    /// length is known: a list refused for a count past the bytes left
    /// names how many are left, which depends on what follows the list.
    #[derive(Clone, Debug)]
    enum Refusal {
        Error(ImportError),
        CountPastEnd {
            context: &'static str,
            noun: &'static str,
            count: u32,
        },
    }

    /// The bytes of a wire, the context of the read each byte belongs to
    /// and where that read starts (a run of raw bytes is one read, refused
    /// whole by a stream that ends inside it), and what a reader owes on
    /// them: the first refusal in reading order with where the read stops,
    /// each list's count with where its items start, from which a
    /// cut-short stream's answer follows, and the typar table: its slots
    /// before the read, and each body the read links with where the read
    /// of that declaration ends.
    struct Enc {
        bytes: Vec<u8>,
        contexts: Vec<&'static str>,
        read_starts: Vec<usize>,
        first_refusal: Option<(usize, Refusal)>,
        lists: Vec<(usize, u32, &'static str, &'static str)>,
        before: Vec<Option<PickledTyparSpecData>>,
        table: Vec<Option<PickledTyparSpecData>>,
        links: Vec<(usize, u32, PickledTyparSpecData)>,
    }

    impl Enc {
        /// An encoder whose typar table holds `linked` before the read.
        fn new(linked: &[(u32, PickledTyparSpecData)]) -> Self {
            let mut table = vec![None; TYPARS as usize];
            for (i, body) in linked {
                table[*i as usize] = Some(body.clone());
            }
            Enc {
                bytes: Vec::new(),
                contexts: Vec::new(),
                read_starts: Vec::new(),
                first_refusal: None,
                lists: Vec::new(),
                before: table.clone(),
                table,
                links: Vec::new(),
            }
        }

        fn byte(&mut self, b: u8, context: &'static str) {
            self.raw(&[b], context);
        }

        /// Bytes taken by one read of exactly their number.
        fn raw(&mut self, bytes: &[u8], context: &'static str) {
            let start = self.bytes.len();
            for &b in bytes {
                self.bytes.push(b);
                self.contexts.push(context);
                self.read_starts.push(start);
            }
        }

        /// Records `refusal` as the reader's answer unless an earlier read
        /// was refused. Returns `None`, as the refused read does.
        fn refuse<T>(&mut self, refusal: Refusal) -> Option<T> {
            if self.first_refusal.is_none() {
                self.first_refusal = Some((self.bytes.len(), refusal));
            }
            None
        }

        fn error<T>(&mut self, error: ImportError) -> Option<T> {
            self.refuse(Refusal::Error(error))
        }

        /// The pickle's compressed unsigned integer, as `p_int32` writes it:
        /// one byte up to `0x7F`, two (`0x80 | hi`, `lo`) up to `0x3FFF`,
        /// else `0xFF` and four little-endian bytes. A reserved first byte
        /// is refused as a tag of the integer's read.
        fn int(&mut self, n: Int, context: &'static str) -> Option<u32> {
            match n {
                Int::Of(n) if n <= 0x7F => self.byte(n as u8, context),
                Int::Of(n) if n <= 0x3FFF => {
                    self.byte(0x80 | (n >> 8) as u8, context);
                    self.byte(n as u8, context);
                }
                Int::Of(n) => {
                    self.byte(0xFF, context);
                    self.raw(&n.to_le_bytes(), context);
                }
                Int::Reserved(b) => {
                    self.byte(b, context);
                    return self.error(ImportError::UnsupportedPickleTag {
                        context,
                        tag: u32::from(b),
                    });
                }
            }
            match n {
                Int::Of(n) => Some(n),
                Int::Reserved(_) => None,
            }
        }

        /// A strings-table index, refused past the table's end.
        fn string_index(&mut self, n: Int, context: &'static str) -> Option<u32> {
            let n = self.int(n, context)?;
            if n >= STRINGS {
                return self.error(ImportError::DanglingPickleRef {
                    kind: "string",
                    index: n,
                });
            }
            Some(n)
        }

        /// The strings table's entry at `n`, which is `s{n}`.
        fn string(&mut self, n: Int, context: &'static str) -> Option<String> {
            Some(format!("s{}", self.string_index(n, context)?))
        }

        fn pos(&mut self, line: Int, column: Int) -> Option<PickledPos> {
            let line = self.int(line, "u_pos line");
            let column = self.int(column, "u_pos column");
            Some(PickledPos {
                line: line?,
                column: column?,
            })
        }

        fn ident(&mut self, name: Int, range: [Int; 5]) -> Option<PickledIdent> {
            let name = self.string(name, "u_ident name");
            let file = self.string_index(range[0], "u_range file");
            let start = self.pos(range[1], range[2]);
            let end = self.pos(range[3], range[4]);
            Some(PickledIdent {
                name: name?,
                range: PickledRange {
                    file: file?,
                    start: start?,
                    end: end?,
                },
            })
        }

        /// A list's length prefix and its items, each written by `item`.
        /// `noun` is the word the reader's refusal of a count past the
        /// bytes left uses for it.
        fn list<W, T>(
            &mut self,
            (count, items): &(Count, Vec<W>),
            context: &'static str,
            noun: &'static str,
            mut item: impl FnMut(&mut Self, &W) -> Option<T>,
        ) -> Option<Vec<T>> {
            let n = match *count {
                Count::Exact => u32::try_from(items.len()).unwrap(),
                Count::Over(n) => n,
            };
            self.int(Int::Of(n), context);
            self.lists.push((self.bytes.len(), n, context, noun));
            if let Count::Over(count) = *count {
                self.refuse::<()>(Refusal::CountPastEnd {
                    context,
                    noun,
                    count,
                });
            }
            let out: Vec<Option<T>> = items.iter().map(|w| item(self, w)).collect();
            match count {
                Count::Exact => out.into_iter().collect(),
                Count::Over(_) => None,
            }
        }

        /// Whether a stamp just read is in a table of `len` slots, refusing
        /// it as out of that table's range if not.
        fn stamp_in(&mut self, stamp: u32, kind: &'static str, len: u32) -> bool {
            if stamp >= len {
                self.error::<()>(ImportError::OsgnIndexOutOfRange {
                    kind,
                    index: stamp,
                    max: len as usize,
                });
            }
            stamp < len
        }

        fn attrib(&mut self, a: Attrib) -> Option<PickledAttribute> {
            match a {
                Attrib::Of {
                    class,
                    ctor,
                    applied,
                } => {
                    assert!(class < 0x80 && ctor < 0x80, "one-byte stamps");
                    self.byte(0, "u_tcref tag");
                    self.byte(class, "u_tcref entity-osgn index");
                    let class_in_range = self.stamp_in(u32::from(class), "tycons", TYCONS);
                    self.byte(1, "u_attribkind tag");
                    self.byte(0, "u_vref tag");
                    self.byte(ctor, "u_vref Local stamp");
                    let ctor_in_range = self.stamp_in(u32::from(ctor), "vals", VALS);
                    self.byte(0, "u_attrib args_unnamed element");
                    self.byte(0, "u_attrib args_named element");
                    self.byte(u8::from(applied), "u_attrib appliedToGetterOrSetter");
                    if !(class_in_range && ctor_in_range) {
                        return None;
                    }
                    Some(PickledAttribute {
                        tcref: PickledTcRef::Local(u32::from(class)),
                        kind: PickledAttribKind::FSAttrib(PickledVRef::Local(u32::from(ctor))),
                        args_unnamed: vec![],
                        args_named: vec![],
                        applied_to_getter_or_setter: applied,
                    })
                }
                Attrib::Tag(tag) => {
                    assert!(tag > 1, "a tcref tag past the two kinds");
                    self.byte(tag, "u_tcref tag");
                    self.error(ImportError::UnsupportedPickleTag {
                        context: "u_tcref tag",
                        tag: u32::from(tag),
                    })
                }
            }
        }

        /// A `u_tyar_constraint` of a tag with no payload, or a tag past
        /// the thirteen kinds.
        fn constraint(&mut self, tag: u8) -> Option<FSharpTyparConstraint> {
            self.byte(tag, "u_tyar_constraint tag");
            match tag {
                3 => Some(FSharpTyparConstraint::SupportsNull),
                4 => Some(FSharpTyparConstraint::IsNonNullableStruct),
                5 => Some(FSharpTyparConstraint::IsReferenceType),
                6 => Some(FSharpTyparConstraint::RequiresDefaultConstructor),
                10 => Some(FSharpTyparConstraint::SupportsComparison),
                11 => Some(FSharpTyparConstraint::SupportsEquality),
                12 => Some(FSharpTyparConstraint::IsUnmanaged),
                13.. => self.error(ImportError::UnsupportedPickleTag {
                    context: "u_tyar_constraint tag",
                    tag: u32::from(tag),
                }),
                _ => panic!("constraint tag {tag} carries a payload"),
            }
        }

        fn data(&mut self, w: &DataWire) -> Option<PickledTyparSpecData> {
            let ident = self.ident(w.name, w.range);
            let attribs = self.list(&w.attribs, "u_attribs element", "array", |e, &a| {
                e.attrib(a)
            });
            let lo = self.int(w.flags[0], "u_tyar_spec_data flags");
            let hi = self.int(w.flags[1], "u_tyar_spec_data flags");
            let constraints = self.list(
                &w.constraints,
                "u_tyar_constraints primary",
                "list",
                |e, &tag| e.constraint(tag),
            );
            let lines = self.list(&w.xmldoc, "u_xmldoc lines", "array", |e, &n| {
                e.string_index(n, "u_xmldoc line index")
            });
            Some(PickledTyparSpecData {
                ident: ident?,
                attribs: attribs?,
                flags: (u64::from(hi?) << 32 | u64::from(lo?)) as i64,
                constraints: constraints?,
                xmldoc: PickledXmlDoc { lines: lines? },
            })
        }

        /// A declaration: its stamp, refused past the typar table's end
        /// before the body is read; then the body, linked into the slot,
        /// which a slot already holding a different body refuses after it.
        fn spec(&mut self, w: &SpecWire) -> Option<u32> {
            let index = self.int(w.index, "u_tyar_spec osgn index");
            if let Some(i) = index
                && i >= TYPARS
            {
                self.error::<()>(ImportError::OsgnIndexOutOfRange {
                    kind: "typars",
                    index: i,
                    max: TYPARS as usize,
                });
            }
            let data = self.data(&w.data);
            if self.first_refusal.is_some() {
                return None;
            }
            let (index, data) = (index?, data?);
            match &self.table[index as usize] {
                Some(linked) if *linked != data => self.error(ImportError::OsgnConflictingRelink {
                    kind: "typars",
                    index,
                }),
                _ => {
                    self.table[index as usize] = Some(data.clone());
                    self.links.push((self.bytes.len(), index, data));
                    Some(index)
                }
            }
        }

        /// What a reader owes on these bytes followed by `extra` more, and
        /// where it stops.
        fn expected<T>(&self, value: Option<T>, extra: usize) -> (usize, Result<T, ImportError>) {
            let total = self.bytes.len() + extra;
            match self.first_refusal.clone() {
                Some((stop, Refusal::Error(error))) => (stop, Err(error)),
                Some((
                    stop,
                    Refusal::CountPastEnd {
                        context,
                        noun,
                        count,
                    },
                )) => (stop, Err(past_end(context, noun, count, total - stop))),
                None => (self.bytes.len(), Ok(value.expect("no refusal"))),
            }
        }

        /// What a reader owes on the first `k` bytes, `k` short of where
        /// the whole wire's read stops, and where it stops: the first list
        /// whose count is past the bytes left in the cut stream, after that
        /// count, or else the end of the stream in the context of the read
        /// that runs into it, at that read's start.
        fn expected_cut(&self, k: usize) -> (usize, ImportError) {
            for &(start, count, context, noun) in &self.lists {
                if start <= k && count as usize > k - start {
                    return (start, past_end(context, noun, count, k - start));
                }
            }
            let eos = ImportError::UnexpectedEndOfStream {
                context: self.contexts[k],
            };
            (self.read_starts[k], eos)
        }

        /// The typar table after a read that stops at `stop`: the slots
        /// before it, and each declaration it read whole by then linked.
        fn table_at(&self, stop: usize) -> Vec<Option<PickledTyparSpecData>> {
            let mut table = self.before.clone();
            for (end, i, body) in &self.links {
                if *end <= stop {
                    table[*i as usize] = Some(body.clone());
                }
            }
            table
        }
    }

    fn past_end(context: &str, noun: &str, count: u32, remaining: usize) -> ImportError {
        ImportError::MalformedPickleHeader {
            detail: format!("{context}: {noun} length {count} exceeds remaining bytes {remaining}"),
        }
    }

    fn model_strings() -> &'static [String] {
        static STRINGS_TABLE: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        STRINGS_TABLE.get_or_init(|| (0..STRINGS).map(|i| format!("s{i}")).collect())
    }

    /// A state over `bytes` with the model's tables, its typar table
    /// holding `linked`.
    fn model_state<'a>(
        bytes: &'a [u8],
        strings: &'a [String],
        linked: &[(u32, PickledTyparSpecData)],
    ) -> PhaseOneState<'a> {
        let mut r = PickleReader::new(bytes);
        r.attach_tables(strings, &[]);
        let mut s =
            PhaseOneState::with_capacities(r, TYCONS as usize, TYPARS as usize, VALS as usize);
        for (i, body) in linked {
            s.itypars.link(*i, body.clone()).unwrap();
        }
        s
    }

    fn assert_table(s: &PhaseOneState<'_>, want: &[Option<PickledTyparSpecData>], what: &str) {
        assert_eq!(s.itypars.len(), want.len(), "{what}");
        for (i, want) in (0u32..).zip(want) {
            let got = s.itypars.get(i);
            match want {
                Some(body) => assert_eq!(got, Ok(body), "{what}: slot {i}"),
                None => assert_eq!(
                    got,
                    Err(ImportError::OsgnSlotNotLinked {
                        kind: "typars",
                        index: i,
                    }),
                    "{what}: slot {i}"
                ),
            }
        }
    }

    /// Holds `read` to the model on `enc`'s bytes followed by one more
    /// byte, from a typar table holding `linked`: the result, where the
    /// read stops (after the whole item, or after what it refuses), and
    /// the table after it. Then on every proper prefix of those bytes that
    /// ends before that stop, as [`Enc::expected_cut`] says, with where the
    /// read stops there and the table it leaves.
    fn check<T: PartialEq + std::fmt::Debug>(
        what: &dyn std::fmt::Debug,
        linked: &[(u32, PickledTyparSpecData)],
        enc: &Enc,
        value: Option<T>,
        read: impl Fn(&mut PhaseOneState<'_>) -> Result<T, ImportError>,
    ) {
        let strings = model_strings();
        let (stop, expected) = enc.expected(value, 1);
        let mut bytes = enc.bytes.clone();
        bytes.push(0x2A);
        let mut s = model_state(&bytes, strings, linked);
        let what = format!("{what:?}");
        assert_eq!(read(&mut s), expected, "{what}");
        assert_eq!(s.reader.pos(), stop, "{what}");
        assert_table(&s, &enc.table_at(stop), &what);
        for k in 0..stop {
            let (cut_stop, cut_error) = enc.expected_cut(k);
            let mut s = model_state(&enc.bytes[..k], strings, linked);
            let what = format!("{what} cut to {k} bytes");
            assert_eq!(read(&mut s), Err(cut_error), "{what}");
            assert_eq!(s.reader.pos(), cut_stop, "{what}");
            assert_table(&s, &enc.table_at(cut_stop), &what);
        }
    }

    /// `u_ident` on every pair of its six reads over [`ints`], the others
    /// distinct valid values, so a read taken from the wrong place is seen.
    #[test]
    fn every_pair_of_ident_reads_matches_the_model() {
        let base = [1, 2, 3, 4, 5, 6].map(Int::Of);
        let mut idents = vec![base];
        for i in 0..6 {
            for j in i + 1..6 {
                for a in ints() {
                    for b in ints() {
                        let mut w = base;
                        w[i] = a;
                        w[j] = b;
                        idents.push(w);
                    }
                }
            }
        }
        for w in idents {
            let mut enc = Enc::new(&[]);
            let [name, range @ ..] = w;
            let ident = enc.ident(name, range);
            check(&w, &[], &enc, ident, |s| read_ident(&mut s.reader));
        }
    }

    /// A body whose every read holds a distinct valid value: one attribute,
    /// flags whose two words differ, one constraint and one doc line.
    fn base_data() -> DataWire {
        DataWire {
            name: Int::Of(1),
            range: [2, 3, 4, 5, 6].map(Int::Of),
            attribs: (
                Count::Exact,
                vec![Attrib::Of {
                    class: 2,
                    ctor: 1,
                    applied: true,
                }],
            ),
            flags: [Int::Of(7), Int::Of(8)],
            constraints: (Count::Exact, vec![10]),
            xmldoc: (Count::Exact, vec![Int::Of(9)]),
        }
    }

    /// One read of a body set to a value from its domain.
    #[derive(Clone, Debug)]
    enum Field {
        Name(Int),
        Range(usize, Int),
        Attribs(Count, Vec<Attrib>),
        Flags(usize, Int),
        Constraints(Count, Vec<u8>),
        XmlDoc(Count, Vec<Int>),
    }

    impl Field {
        fn set(&self, w: &mut DataWire) {
            match self {
                Field::Name(n) => w.name = *n,
                Field::Range(i, n) => w.range[*i] = *n,
                Field::Attribs(c, a) => w.attribs = (*c, a.clone()),
                Field::Flags(i, n) => w.flags[*i] = *n,
                Field::Constraints(c, t) => w.constraints = (*c, t.clone()),
                Field::XmlDoc(c, l) => w.xmldoc = (*c, l.clone()),
            }
        }

        /// Which read the field sets; two fields of one read are not paired.
        /// The identifier's six reads count as one here, as
        /// [`every_pair_of_ident_reads_matches_the_model`] pairs them.
        fn read(&self) -> (u8, usize) {
            match self {
                Field::Name(_) | Field::Range(..) => (0, 0),
                Field::Attribs(..) => (2, 0),
                Field::Flags(i, _) => (3, *i),
                Field::Constraints(..) => (4, 0),
                Field::XmlDoc(..) => (5, 0),
            }
        }
    }

    /// Each read's domain: the name, each range read and each flags word
    /// over [`ints`]; attribute lists of none, one, two, a refused one
    /// after a valid one, and one whose class stamp is the first past the
    /// entity table's end or whose constructor stamp, valid there, is the
    /// first past the val table's; constraint lists of none, one, several and an
    /// unknown tag alone and after a known one; doc lines of none, one, two
    /// across the compressed integer's widths, past the strings table's
    /// end and reserved; and for each list, counts past the bytes left.
    fn fields() -> Vec<Field> {
        let mut out: Vec<Field> = ints().into_iter().map(Field::Name).collect();
        for i in 0..5 {
            out.extend(ints().into_iter().map(|n| Field::Range(i, n)));
        }
        for i in 0..2 {
            out.extend(ints().into_iter().map(|n| Field::Flags(i, n)));
        }
        let attrib = |class, ctor, applied| Attrib::Of {
            class,
            ctor,
            applied,
        };
        for attribs in [
            vec![],
            vec![attrib(0, 1, false)],
            vec![attrib(1, 0, true), attrib(0, 0, false)],
            vec![Attrib::Tag(2)],
            vec![attrib(0, 1, true), Attrib::Tag(0xFF)],
            vec![attrib(TYCONS as u8, 0, false)],
            vec![attrib(TYCONS as u8 - 1, VALS as u8, true)],
        ] {
            out.push(Field::Attribs(Count::Exact, attribs));
        }
        for tags in [
            vec![],
            vec![3],
            vec![12, 4],
            vec![5, 6, 11],
            vec![13],
            vec![3, 0xFF],
        ] {
            out.push(Field::Constraints(Count::Exact, tags));
        }
        for lines in [
            vec![],
            vec![Int::Of(0)],
            vec![Int::Of(0x80), Int::Of(1)],
            vec![Int::Of(STRINGS)],
            vec![Int::Of(1), Int::Reserved(0xC0)],
            vec![Int::Of(u32::MAX)],
        ] {
            out.push(Field::XmlDoc(Count::Exact, lines));
        }
        for n in [0x4000, u32::MAX] {
            out.push(Field::Attribs(Count::Over(n), vec![]));
            out.push(Field::Constraints(Count::Over(n), vec![]));
            out.push(Field::XmlDoc(Count::Over(n), vec![]));
        }
        out
    }

    /// `u_tyar_spec_data` on [`base_data`] with every field of [`fields`]
    /// set alone and every pair of fields of different reads set together,
    /// so each read is seen at its place and the first refusal in reading
    /// order is the one answered. The typar table, which holds a body in
    /// one slot, is left as it was.
    #[test]
    fn every_pair_of_body_reads_matches_the_model() {
        let linked = [(0x80, decoded(&variants()[0]))];
        let fields = fields();
        let mut wires = vec![base_data()];
        for (i, a) in fields.iter().enumerate() {
            let mut w = base_data();
            a.set(&mut w);
            wires.push(w);
            for b in &fields[i + 1..] {
                if a.read() != b.read() {
                    let mut w = base_data();
                    a.set(&mut w);
                    b.set(&mut w);
                    wires.push(w);
                }
            }
        }
        for w in wires {
            let mut enc = Enc::new(&linked);
            let data = enc.data(&w);
            check(&w, &linked, &enc, data, read_tyar_spec_data);
        }
    }

    /// The decoded body of [`base_data`], and two other bodies: one that
    /// differs from it in its flags alone, and one whose doc line is past
    /// the strings table's end, which the body refuses.
    fn bodies() -> [DataWire; 3] {
        let other = DataWire {
            flags: [Int::Of(8), Int::Of(7)],
            ..base_data()
        };
        let refused = DataWire {
            xmldoc: (Count::Exact, vec![Int::Of(STRINGS)]),
            ..base_data()
        };
        [base_data(), other, refused]
    }

    fn decoded(w: &DataWire) -> PickledTyparSpecData {
        Enc::new(&[]).data(w).expect("a valid body")
    }

    /// [`base_data`] with one read set to another valid value: the name,
    /// each range read, the attribute, each flags word, the constraint and
    /// the doc line. Each decodes to a body that differs from the base's in
    /// that read alone.
    fn variants() -> Vec<DataWire> {
        let mut out = vec![DataWire {
            name: Int::Of(0),
            ..base_data()
        }];
        for i in 0..5 {
            let mut w = base_data();
            w.range[i] = Int::Of(0x7F);
            out.push(w);
        }
        let attrib = Attrib::Of {
            class: 2,
            ctor: 1,
            applied: false,
        };
        out.extend([
            DataWire {
                attribs: (Count::Exact, vec![attrib]),
                ..base_data()
            },
            DataWire {
                flags: [Int::Of(9), Int::Of(8)],
                ..base_data()
            },
            DataWire {
                flags: [Int::Of(7), Int::Of(9)],
                ..base_data()
            },
            DataWire {
                constraints: (Count::Exact, vec![11]),
                ..base_data()
            },
            DataWire {
                xmldoc: (Count::Exact, vec![Int::Of(0)]),
                ..base_data()
            },
        ]);
        let base = decoded(&base_data());
        for w in &out {
            assert_ne!(decoded(w), base, "{w:?} differs from the base body");
        }
        out
    }

    /// `u_tyar_spec` on every stamp of [`ints`] with [`base_data`], the
    /// refused body of [`bodies`] and each of [`variants`], from a typar
    /// table that is empty, that holds a body in its first or last slot,
    /// or that already holds the stamp's slot with the base body or any
    /// variant, so a re-declaration that differs in any one read is a
    /// conflict.
    #[test]
    fn every_declaration_matches_the_model() {
        let [base, _, refused] = bodies();
        let held: Vec<PickledTyparSpecData> = std::iter::once(base.clone())
            .chain(variants())
            .map(|w| decoded(&w))
            .collect();
        let wires: Vec<DataWire> = [base, refused].into_iter().chain(variants()).collect();
        for index in ints() {
            for data in &wires {
                let mut tables = vec![
                    vec![],
                    vec![(0, held[0].clone())],
                    vec![(TYPARS - 1, held[1].clone())],
                ];
                if let Int::Of(i) = index
                    && i < TYPARS
                {
                    tables.extend(held.iter().map(|h| vec![(i, h.clone())]));
                }
                for linked in tables {
                    let w = SpecWire {
                        index,
                        data: data.clone(),
                    };
                    let mut enc = Enc::new(&linked);
                    let idx = enc.spec(&w);
                    check(&(&w, &linked), &linked, &enc, idx, read_tyar_spec);
                }
            }
        }
    }

    /// `u_tyar_specs`: no declarations; one of every stamp from each side
    /// of the typar table's end and of the compressed integer's widths,
    /// and a reserved one, with each body of [`bodies`]; every ordered
    /// pair of those stamps (a stamp twice included) with pairs of bodies
    /// that are the same, differ, or refuse either one; three, whose third
    /// re-declares the first; and counts past the bytes left. Each from an
    /// empty table, and from one whose slot `0x80` holds the other body.
    #[test]
    fn every_declaration_list_matches_the_model() {
        let [base, other, refused] = bodies();
        let stamps = [0, 0x7F, 0x80, TYPARS - 1, TYPARS, 0x3FFF, 0x4000]
            .map(Int::Of)
            .into_iter()
            .chain([Int::Reserved(0xC0)])
            .collect::<Vec<_>>();
        let spec = |index, data: &DataWire| SpecWire {
            index,
            data: data.clone(),
        };
        let mut lists: Vec<(Count, Vec<SpecWire>)> = vec![(Count::Exact, vec![])];
        for &i in &stamps {
            for data in [&base, &other, &refused] {
                lists.push((Count::Exact, vec![spec(i, data)]));
            }
        }
        for &i in &stamps {
            for &j in &stamps {
                for (a, b) in [
                    (&base, &base),
                    (&base, &other),
                    (&refused, &base),
                    (&base, &refused),
                ] {
                    lists.push((Count::Exact, vec![spec(i, a), spec(j, b)]));
                }
            }
        }
        for third in [&base, &other] {
            lists.push((
                Count::Exact,
                vec![
                    spec(Int::Of(0), &base),
                    spec(Int::Of(1), &other),
                    spec(Int::Of(0), third),
                ],
            ));
        }
        for n in [0x4000, u32::MAX] {
            lists.push((Count::Over(n), vec![]));
        }
        let held = decoded(&other);
        for linked in [vec![], vec![(0x80, held)]] {
            for list in &lists {
                let mut enc = Enc::new(&linked);
                let idxs = enc.list(list, "u_tyar_specs element", "array", |e, w| e.spec(w));
                check(&(list, &linked), &linked, &enc, idxs, read_tyar_specs);
            }
        }
    }
}
