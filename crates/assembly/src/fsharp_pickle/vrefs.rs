//! `u_vref` and `u_nonlocal_val_ref` — pickled value references.
//!
//! ### FCS source map
//!
//! - `u_vref`             — `TypedTreePickle.fs:2032-2038`. Tag byte
//!   dispatches `VRefLocal` (tag 0, osgn lookup) vs `VRefNonLocal`
//!   (tag 1).
//! - `u_nonlocal_val_ref` — `:2010-2030`. Six wire reads in order:
//!   `u_tcref`, `u_option u_string`, `u_bool`, `u_string`, `u_int`,
//!   `u_option u_ty`.
//!
//! Phase 6b4 supports both branches. Tag 0 (`VRefLocal`) reads a
//! compressed-int stamp index into the val OSGN table; we validate the
//! index against the pre-sized table and stash the raw stamp on
//! `PickledVRef::Local`. Resolution defers until projection time —
//! matching FCS's lazy `ValRef` cell semantics.
//!
//! Note we do not eagerly clone the linked `PickledVal` body into the
//! `Local` variant. The body sits in `PhaseOneState.ivals[stamp]`, and
//! callers either look it up post-walk or chase the index themselves.

use crate::error::ImportError;
use crate::fsharp_pickle::model::{PickledNonLocalValRef, PickledVRef};
use crate::fsharp_pickle::osgn::PhaseOneState;
use crate::fsharp_pickle::types::{read_tcref, read_ty};

/// `u_nonlocal_val_ref` (`TypedTreePickle.fs:2010-2030`). Six wire
/// reads make up the `NonLocalValOrMemberRef`:
/// 1. `u_tcref` — the enclosing entity.
/// 2. `u_option u_string` — `MemberParentMangledName`.
/// 3. `u_bool` — `MemberIsOverride`.
/// 4. `u_string` — `LogicalName`.
/// 5. `u_int` — `TotalArgCount`.
/// 6. `u_option u_ty` — disambiguating partial type.
///
/// Takes `&mut PhaseOneState` because `u_tcref` and `u_ty` are
/// state-aware (the former may resolve a Local tcref index against
/// the entity OSGN table; the latter recurses through `TType_forall`
/// which writes to the typar OSGN table).
pub(crate) fn read_nonlocal_val_ref(
    state: &mut PhaseOneState<'_>,
) -> Result<PickledNonLocalValRef, ImportError> {
    let enclosing_entity = read_tcref(state)?;
    let member_parent_mangled_name =
        state.read_option("u_nonlocal_val_ref MemberParentMangledName", |s| {
            s.reader
                .read_string("u_nonlocal_val_ref MemberParentMangledName body")
        })?;
    let member_is_override = state
        .reader
        .read_bool("u_nonlocal_val_ref MemberIsOverride")?;
    let logical_name = state.reader.read_string("u_nonlocal_val_ref LogicalName")?;
    let total_arg_count = state
        .reader
        .read_uint32("u_nonlocal_val_ref TotalArgCount")?;
    let partial_type = state.read_option("u_nonlocal_val_ref partialType", read_ty)?;
    Ok(PickledNonLocalValRef {
        enclosing_entity,
        member_parent_mangled_name,
        member_is_override,
        logical_name,
        total_arg_count,
        partial_type,
    })
}

/// `u_vref` (`:2032-2038`). Tag 0 reads a `u_local_item_ref st.ivals`
/// — a compressed-int stamp index into the val OSGN table. Tag 1
/// reads a `u_nonlocal_val_ref`. We don't dereference the local stamp
/// here; the table entry may not be linked yet (the val body
/// containing this `VRefLocal` could be earlier in walk order than
/// the val it points at).
///
/// A local stamp read here must end up linked
/// ([`PhaseOneState::val_must_link`]); only
/// [`read_unfollowed_vref`] reads one that need not.
pub(crate) fn read_vref(state: &mut PhaseOneState<'_>) -> Result<PickledVRef, ImportError> {
    let vref = read_unfollowed_vref(state)?;
    if let PickledVRef::Local(idx) = vref {
        state.val_must_link[idx as usize] = true;
    }
    Ok(vref)
}

/// [`read_vref`] for a reference no reader follows: a `u_tcaug` equality or
/// comparison field (`tcaug_compare`, `tcaug_compare_withc`,
/// `tcaug_hash_and_equals_withc`, `tcaug_equals`), or an F# attribute's
/// constructor (`u_attribkind`'s `FSAttrib`). A local stamp read here may stay
/// unlinked, as FCS's writer leaves it for #1081's shape and for an attribute
/// whose class the same assembly declares
/// ([`crate::fsharp_pickle::model::PickledVals`]).
pub(crate) fn read_unfollowed_vref(
    state: &mut PhaseOneState<'_>,
) -> Result<PickledVRef, ImportError> {
    let tag = state.reader.read_byte("u_vref tag")?;
    match tag {
        0 => {
            let idx = state.reader.read_uint32("u_vref Local stamp")?;
            state.ivals.check_index_in_range(idx)?;
            Ok(PickledVRef::Local(idx))
        }
        1 => Ok(PickledVRef::NonLocal(read_nonlocal_val_ref(state)?)),
        other => Err(ImportError::UnsupportedPickleTag {
            context: "u_vref tag",
            tag: u32::from(other),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsharp_pickle::model::{Nullness, PickledTcRef, PickledType};
    use crate::fsharp_pickle::reader::PickleReader;

    fn make_state<'a>(bytes: &'a [u8], strings: &'a [String]) -> PhaseOneState<'a> {
        let mut r = PickleReader::new(bytes);
        let pubpaths: &'a [Vec<u32>] = &[];
        r.attach_tables(strings, pubpaths);
        PhaseOneState::with_capacities(r, 0, 0, 0)
    }

    fn make_state_vals<'a>(
        bytes: &'a [u8],
        strings: &'a [String],
        nvals: usize,
    ) -> PhaseOneState<'a> {
        let mut r = PickleReader::new(bytes);
        let pubpaths: &'a [Vec<u32>] = &[];
        r.attach_tables(strings, pubpaths);
        PhaseOneState::with_capacities(r, 0, 0, nvals)
    }

    #[test]
    fn vref_nonlocal_minimal() {
        // tag 1, then NonLocalValRef:
        //   tcref = NonLocal(2)
        //   member_parent_mangled_name = None
        //   member_is_override = false
        //   logical_name = "foo"
        //   total_arg_count = 0
        //   partial_type = None
        let strings = vec!["foo".to_string()];
        let bytes = vec![
            1u8, // u_vref tag = NonLocal
            1u8, 2u8, // u_tcref NonLocal nleref idx 2
            0u8, // option None (mangled-parent-name)
            0u8, // bool false (is_override)
            0u8, // u_string idx 0 = "foo"
            0u8, // total_arg_count = 0
            0u8, // option None (partial_type)
        ];
        let mut s = make_state(&bytes, &strings);
        let v = read_vref(&mut s).unwrap();
        let PickledVRef::NonLocal(nl) = v else {
            panic!("expected NonLocal")
        };
        assert_eq!(nl.enclosing_entity, PickledTcRef::NonLocal(2));
        assert!(nl.member_parent_mangled_name.is_none());
        assert!(!nl.member_is_override);
        assert_eq!(nl.logical_name, "foo");
        assert_eq!(nl.total_arg_count, 0);
        assert!(nl.partial_type.is_none());
        assert!(s.reader.is_eof());
    }

    #[test]
    fn vref_nonlocal_with_member_parent_and_partial_type() {
        // tag 1, NonLocalValRef:
        //   tcref = Local(0)
        //   member_parent_mangled_name = Some("MyClass")
        //   member_is_override = true
        //   logical_name = "Foo"
        //   total_arg_count = 2
        //   partial_type = Some(AppSimple(simpletyp_idx=1, ambivalent))
        //
        // The Local(0) tcref needs ntycons >= 1 in the state, since
        // `read_tcref` bounds-checks against the tycons table.
        let strings = vec!["MyClass".to_string(), "Foo".to_string()];
        let bytes = vec![
            1u8, // u_vref tag
            0u8, 0u8, // u_tcref Local stamp 0
            1u8, 0u8,  // option Some, string idx 0 = "MyClass"
            0x01, // bool true
            1u8,  // string idx 1 = "Foo"
            2u8,  // total_arg_count = 2
            1u8,  // option Some
            1u8,  // u_ty tag = AppSimple
            1u8,  // simpletyp idx 1 (B-stream absent ⇒ nullness=Ambivalent)
        ];
        let mut r = PickleReader::new(&bytes);
        let pubpaths: &[Vec<u32>] = &[];
        r.attach_tables(&strings, pubpaths);
        let mut s = PhaseOneState::with_capacities(r, 1, 0, 0);
        let PickledVRef::NonLocal(nl) = read_vref(&mut s).unwrap() else {
            panic!("expected NonLocal")
        };
        assert_eq!(nl.enclosing_entity, PickledTcRef::Local(0));
        assert_eq!(nl.member_parent_mangled_name.as_deref(), Some("MyClass"));
        assert!(nl.member_is_override);
        assert_eq!(nl.logical_name, "Foo");
        assert_eq!(nl.total_arg_count, 2);
        assert_eq!(
            nl.partial_type,
            Some(PickledType::AppSimple {
                simpletyp_index: 1,
                nullness: Nullness::Ambivalent,
            }),
        );
        assert!(s.reader.is_eof());
    }

    #[test]
    fn vref_local_returns_index() {
        // tag 0, then compressed-int stamp = 5. ivals table sized 8.
        let strings: Vec<String> = vec![];
        let bytes = vec![0u8, 5u8];
        let mut s = make_state_vals(&bytes, &strings, 8);
        let v = read_vref(&mut s).unwrap();
        assert_eq!(v, PickledVRef::Local(5));
        assert!(s.reader.is_eof());
    }

    #[test]
    fn vref_local_out_of_range_errors() {
        // tag 0, stamp = 9, table sized 4.
        let strings: Vec<String> = vec![];
        let bytes = vec![0u8, 9u8];
        let mut s = make_state_vals(&bytes, &strings, 4);
        match read_vref(&mut s) {
            Err(ImportError::OsgnIndexOutOfRange {
                kind: "vals",
                index: 9,
                max: 4,
            }) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn vref_unknown_tag_errors() {
        let strings: Vec<String> = vec![];
        let bytes = vec![9u8];
        let mut s = make_state(&bytes, &strings);
        match read_vref(&mut s) {
            Err(ImportError::UnsupportedPickleTag {
                context: "u_vref tag",
                tag: 9,
            }) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    /// The tables' sizes in the model's states, each different, so a read
    /// bounded by the wrong one is seen.
    const VALS: u32 = 0x81;
    const TYCONS: u32 = 0x82;
    const STRINGS: u32 = 0x83;
    const SIMPLETYS: u32 = 0x84;
    const CCU_REFS: u32 = 0x100;
    const NLEREFS: u32 = 0x101;

    /// The sizes of the tables a value reference's reads are bounded by.
    #[derive(Clone, Copy, Debug)]
    struct Sizes {
        vals: u32,
        tycons: u32,
        strings: u32,
        simpletys: u32,
        nlerefs: u32,
    }

    /// The tables as above.
    const FULL: Sizes = Sizes {
        vals: VALS,
        tycons: TYCONS,
        strings: STRINGS,
        simpletys: SIMPLETYS,
        nlerefs: NLEREFS,
    };

    /// Every table empty, so no index is in range.
    const EMPTY: Sizes = Sizes {
        vals: 0,
        tycons: 0,
        strings: 0,
        simpletys: 0,
        nlerefs: 0,
    };

    /// A compressed integer as the pickle writes it, or a first byte from
    /// the reserved range `0xC0..=0xFE`, which no integer starts with.
    #[derive(Clone, Copy, Debug)]
    enum Int {
        Of(u32),
        Reserved(u8),
    }

    /// Indices from each side of every table's end and of the compressed
    /// integer's one-, two- and five-byte forms, and the two ends of its
    /// reserved first bytes.
    fn indices() -> Vec<Int> {
        [
            0,
            0x7F,
            0x80,
            VALS,
            TYCONS,
            STRINGS,
            SIMPLETYS,
            CCU_REFS,
            NLEREFS,
            0x3FFF,
            0x4000,
            u32::MAX,
        ]
        .map(Int::Of)
        .into_iter()
        .chain([Int::Reserved(0xC0), Int::Reserved(0xFE)])
        .collect()
    }

    /// An option as the pickle writes it, or a tag byte no option has.
    #[derive(Clone, Copy, Debug)]
    enum Opt {
        None,
        Some(Int),
        Tag(u8),
    }

    /// A `u_tcref`: local (its tag 0, an entity-table index), non-local
    /// (its tag 1, an nleref index), or a tag byte past 1.
    #[derive(Clone, Copy, Debug)]
    enum TcRef {
        Local(Int),
        NonLocal(Int),
        Tag(u8),
    }

    /// The six reads of a `u_nonlocal_val_ref`, as the pickle writes them.
    #[derive(Clone, Copy, Debug)]
    struct NonLocalWire {
        tcref: TcRef,
        /// A strings-table index.
        parent: Opt,
        /// The `u_bool` byte.
        is_override: u8,
        /// A strings-table index.
        name: Int,
        args: Int,
        /// `u_ty` tag 1 with a simple-type index.
        partial: Opt,
    }

    /// A value reference as the pickle writes it, including what a reader
    /// refuses: an index past its table, a reserved integer, or a tag byte
    /// past the ones each read knows.
    #[derive(Clone, Copy, Debug)]
    enum Wire {
        /// Tag 0 with a val-table index.
        Local(Int),
        /// Tag 1 with its six reads.
        NonLocal(NonLocalWire),
        /// A `u_vref` tag byte past 1.
        Tag(u8),
    }

    /// The bytes of a [`Wire`], the context of the read each byte belongs
    /// to, and what a reader owes on them: the first refusal in reading
    /// order with where the read stops, and the entity and val slots named
    /// by a local reference read before that refusal.
    struct Enc {
        sizes: Sizes,
        bytes: Vec<u8>,
        contexts: Vec<&'static str>,
        first_error: Option<(usize, ImportError)>,
        tycon_must_link: Vec<bool>,
        val_must_link: Vec<bool>,
    }

    impl Enc {
        fn new(sizes: Sizes) -> Self {
            Enc {
                sizes,
                bytes: Vec::new(),
                contexts: Vec::new(),
                first_error: None,
                tycon_must_link: vec![false; sizes.tycons as usize],
                val_must_link: vec![false; sizes.vals as usize],
            }
        }

        fn byte(&mut self, b: u8, context: &'static str) {
            self.bytes.push(b);
            self.contexts.push(context);
        }

        /// Records `error` as the reader's answer unless an earlier read
        /// was refused. Returns `None`, as the refused read does.
        fn refuse<T>(&mut self, error: ImportError) -> Option<T> {
            if self.first_error.is_none() {
                self.first_error = Some((self.bytes.len(), error));
            }
            None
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
                    for b in n.to_le_bytes() {
                        self.byte(b, context);
                    }
                }
                Int::Reserved(b) => {
                    self.byte(b, context);
                    return self.refuse(ImportError::UnsupportedPickleTag {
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

        /// An index into a table of `len` slots, refused past its end with
        /// `past`.
        fn index(
            &mut self,
            n: Int,
            context: &'static str,
            len: u32,
            past: impl FnOnce(u32) -> ImportError,
        ) -> Option<u32> {
            let n = self.int(n, context)?;
            if n >= len {
                return self.refuse(past(n));
            }
            Some(n)
        }

        fn string(&mut self, n: Int, context: &'static str) -> Option<String> {
            let n = self.index(n, context, self.sizes.strings, |index| {
                ImportError::DanglingPickleRef {
                    kind: "string",
                    index,
                }
            })?;
            Some(format!("s{n}"))
        }

        fn option<T>(
            &mut self,
            opt: Opt,
            context: &'static str,
            body: impl FnOnce(&mut Self, Int) -> Option<T>,
        ) -> Option<Option<T>> {
            match opt {
                Opt::None => {
                    self.byte(0, context);
                    Some(None)
                }
                Opt::Some(n) => {
                    self.byte(1, context);
                    body(self, n).map(Some)
                }
                Opt::Tag(tag) => {
                    self.byte(tag, context);
                    self.refuse(ImportError::UnsupportedPickleTag {
                        context,
                        tag: u32::from(tag),
                    })
                }
            }
        }

        fn tcref(&mut self, tcref: TcRef) -> Option<PickledTcRef> {
            match tcref {
                TcRef::Local(n) => {
                    self.byte(0, "u_tcref tag");
                    let max = self.sizes.tycons;
                    let n = self.index(n, "u_tcref entity-osgn index", max, |index| {
                        ImportError::OsgnIndexOutOfRange {
                            kind: "tycons",
                            index,
                            max: max as usize,
                        }
                    })?;
                    if self.first_error.is_none() {
                        self.tycon_must_link[n as usize] = true;
                    }
                    Some(PickledTcRef::Local(n))
                }
                TcRef::NonLocal(n) => {
                    self.byte(1, "u_tcref tag");
                    let n = self.index(n, "u_tcref nleref-index", self.sizes.nlerefs, |index| {
                        ImportError::DanglingPickleRef {
                            kind: "nleref",
                            index,
                        }
                    })?;
                    Some(PickledTcRef::NonLocal(n))
                }
                TcRef::Tag(tag) => {
                    self.byte(tag, "u_tcref tag");
                    self.refuse(ImportError::UnsupportedPickleTag {
                        context: "u_tcref tag",
                        tag: u32::from(tag),
                    })
                }
            }
        }

        /// Writes `w`, and returns what it decodes to when nothing in it is
        /// refused. Every part is written even after a refusal; only the
        /// first refusal is the reader's answer. `follows` says whether the
        /// reader marks a local stamp as needing a link.
        fn write(&mut self, w: Wire, follows: bool) -> Option<PickledVRef> {
            match w {
                Wire::Local(n) => {
                    self.byte(0, "u_vref tag");
                    let max = self.sizes.vals;
                    let n = self.index(n, "u_vref Local stamp", max, |index| {
                        ImportError::OsgnIndexOutOfRange {
                            kind: "vals",
                            index,
                            max: max as usize,
                        }
                    })?;
                    if follows && self.first_error.is_none() {
                        self.val_must_link[n as usize] = true;
                    }
                    Some(PickledVRef::Local(n))
                }
                Wire::NonLocal(n) => {
                    self.byte(1, "u_vref tag");
                    let tcref = self.tcref(n.tcref);
                    let parent = self.option(
                        n.parent,
                        "u_nonlocal_val_ref MemberParentMangledName",
                        |e, i| e.string(i, "u_nonlocal_val_ref MemberParentMangledName body"),
                    );
                    self.byte(n.is_override, "u_nonlocal_val_ref MemberIsOverride");
                    let is_override = match n.is_override {
                        0 => Some(false),
                        1 => Some(true),
                        tag => self.refuse(ImportError::UnsupportedPickleTag {
                            context: "u_nonlocal_val_ref MemberIsOverride",
                            tag: u32::from(tag),
                        }),
                    };
                    let name = self.string(n.name, "u_nonlocal_val_ref LogicalName");
                    let args = self.int(n.args, "u_nonlocal_val_ref TotalArgCount");
                    let partial =
                        self.option(n.partial, "u_nonlocal_val_ref partialType", |e, i| {
                            e.byte(1, "u_ty tag");
                            let i =
                                e.index(i, "u_simpletyp index", e.sizes.simpletys, |index| {
                                    ImportError::DanglingPickleRef {
                                        kind: "simpletyp",
                                        index,
                                    }
                                })?;
                            // No B stream: the nullness reads as ambivalent.
                            Some(PickledType::AppSimple {
                                simpletyp_index: i,
                                nullness: Nullness::Ambivalent,
                            })
                        });
                    Some(PickledVRef::NonLocal(PickledNonLocalValRef {
                        enclosing_entity: tcref?,
                        member_parent_mangled_name: parent?,
                        member_is_override: is_override?,
                        logical_name: name?,
                        total_arg_count: args?,
                        partial_type: partial?,
                    }))
                }
                Wire::Tag(tag) => {
                    self.byte(tag, "u_vref tag");
                    self.refuse(ImportError::UnsupportedPickleTag {
                        context: "u_vref tag",
                        tag: u32::from(tag),
                    })
                }
            }
        }
    }

    fn strings(sizes: Sizes) -> Vec<String> {
        (0..sizes.strings).map(|i| format!("s{i}")).collect()
    }

    fn model_state<'a>(bytes: &'a [u8], strings: &'a [String], sizes: Sizes) -> PhaseOneState<'a> {
        let mut r = PickleReader::new(bytes);
        r.attach_tables(strings, &[]);
        let mut s =
            PhaseOneState::with_capacities(r, sizes.tycons as usize, 0, sizes.vals as usize);
        s.nlerefs_len = sizes.nlerefs as usize;
        s.ccu_refs_len = CCU_REFS as usize;
        s.simpletys_len = sizes.simpletys as usize;
        s
    }

    /// The two readers: [`read_vref`], which marks a local stamp as needing
    /// a link, and [`read_unfollowed_vref`], which does not.
    type Reader = fn(&mut PhaseOneState<'_>) -> Result<PickledVRef, ImportError>;
    const READERS: [(&str, Reader, bool); 2] = [
        ("read_vref", read_vref, true),
        ("read_unfollowed_vref", read_unfollowed_vref, false),
    ];

    /// Holds each reader to the model on `w`'s bytes followed by one more
    /// byte: the result, where the read stops (after the whole reference,
    /// or after the item it refuses), and which entity and val slots it
    /// marks as needing a link. Then on every proper prefix of those bytes
    /// that ends before the refusal: the end of the stream, reported in the
    /// context of the read that runs into it. The tables are [`FULL`].
    fn check(w: Wire) {
        check_in(FULL, w);
    }

    /// [`check`] with tables of `sizes`.
    fn check_in(sizes: Sizes, w: Wire) {
        let strings = strings(sizes);
        for (name, read, follows) in READERS {
            let mut enc = Enc::new(sizes);
            let vref = enc.write(w, follows);
            let (stop, expected) = match enc.first_error.clone() {
                Some((stop, error)) => (stop, Err(error)),
                None => (enc.bytes.len(), Ok(vref.expect("no refusal"))),
            };
            let mut bytes = enc.bytes.clone();
            bytes.push(0x2A);
            let mut s = model_state(&bytes, &strings, sizes);
            assert_eq!(read(&mut s), expected, "{name} {w:?}");
            assert_eq!(s.reader.pos(), stop, "{name} {w:?}");
            assert_eq!(s.tycon_must_link, enc.tycon_must_link, "{name} {w:?}");
            assert_eq!(s.val_must_link, enc.val_must_link, "{name} {w:?}");
            for k in 0..stop {
                let mut s = model_state(&enc.bytes[..k], &strings, sizes);
                assert_eq!(
                    read(&mut s),
                    Err(ImportError::UnexpectedEndOfStream {
                        context: enc.contexts[k],
                    }),
                    "{name} {w:?} cut to {k} bytes"
                );
            }
        }
    }

    /// A local reference with every index, and every `u_vref` tag past 1.
    #[test]
    fn every_local_stamp_and_tag_matches_the_model() {
        for n in indices() {
            check(Wire::Local(n));
        }
        for tag in 2..=0xFFu8 {
            check(Wire::Tag(tag));
        }
    }

    /// With every table empty no index is in range: a local stamp over its
    /// domain, and a non-local reference's entity over its domain (the
    /// others as in [`BASE`]), whose index is the first such reference it
    /// reads.
    #[test]
    fn every_reference_against_empty_tables_matches_the_model() {
        for n in indices() {
            check_in(EMPTY, Wire::Local(n));
        }
        let [tcrefs, ..] = &domains()[..] else {
            unreachable!()
        };
        for field in tcrefs {
            let mut n = BASE;
            field.set(&mut n);
            check_in(EMPTY, Wire::NonLocal(n));
        }
    }

    /// Valid references, one after another from one state: every ordered
    /// pair (a reference twice included) of local stamps from each side of
    /// the val table's compressed-integer forms, and of non-local ones whose
    /// entity is local, read by every ordered pair of the two readers. Each
    /// read answers as alone, and the slots marked for linking are those
    /// any read marks.
    #[test]
    fn a_reference_read_again_keeps_its_slots_marked() {
        let mut refs: Vec<Wire> = [0, 0x7F, 0x80].map(|n| Wire::Local(Int::Of(n))).to_vec();
        for n in [0, 0x81] {
            refs.push(Wire::NonLocal(NonLocalWire {
                tcref: TcRef::Local(Int::Of(n)),
                ..BASE
            }));
        }
        let strings = strings(FULL);
        for first in READERS {
            for second in READERS {
                for &a in &refs {
                    for &b in &refs {
                        let reads = [(a, first), (b, second)];
                        let mut enc = Enc::new(FULL);
                        let expected =
                            reads.map(|(w, (_, _, follows))| enc.write(w, follows).expect("valid"));
                        assert!(enc.first_error.is_none());
                        let mut s = model_state(&enc.bytes, &strings, FULL);
                        for ((w, (name, read, _)), expected) in reads.into_iter().zip(expected) {
                            assert_eq!(read(&mut s), Ok(expected), "{name} {w:?}");
                        }
                        let what = (a, first.0, b, second.0);
                        assert!(s.reader.is_eof(), "{what:?}");
                        assert_eq!(s.tycon_must_link, enc.tycon_must_link, "{what:?}");
                        assert_eq!(s.val_must_link, enc.val_must_link, "{what:?}");
                    }
                }
            }
        }
    }

    /// One of a non-local reference's six reads, set to one value of its
    /// domain.
    #[derive(Clone, Copy, Debug)]
    enum Field {
        TcRef(TcRef),
        Parent(Opt),
        IsOverride(u8),
        Name(Int),
        Args(Int),
        Partial(Opt),
    }

    impl Field {
        fn set(self, n: &mut NonLocalWire) {
            match self {
                Field::TcRef(v) => n.tcref = v,
                Field::Parent(v) => n.parent = v,
                Field::IsOverride(v) => n.is_override = v,
                Field::Name(v) => n.name = v,
                Field::Args(v) => n.args = v,
                Field::Partial(v) => n.partial = v,
            }
        }
    }

    /// Each read's domain: every index, both tags of a `u_tcref` and an
    /// option and two past them, and the `u_bool`'s two bytes and three
    /// past them.
    fn domains() -> Vec<Vec<Field>> {
        let opts = || {
            let mut out = vec![Opt::None, Opt::Tag(2), Opt::Tag(0xFF)];
            out.extend(indices().into_iter().map(Opt::Some));
            out
        };
        let mut tcrefs = vec![TcRef::Tag(2), TcRef::Tag(0xFF)];
        for n in indices() {
            tcrefs.extend([TcRef::Local(n), TcRef::NonLocal(n)]);
        }
        vec![
            tcrefs.into_iter().map(Field::TcRef).collect(),
            opts().into_iter().map(Field::Parent).collect(),
            [0, 1, 2, 0x80, 0xFF].map(Field::IsOverride).to_vec(),
            indices().into_iter().map(Field::Name).collect(),
            indices().into_iter().map(Field::Args).collect(),
            opts().into_iter().map(Field::Partial).collect(),
        ]
    }

    /// A non-local reference whose six reads each hold a distinct valid
    /// value, so a read taken from the wrong place is seen.
    const BASE: NonLocalWire = NonLocalWire {
        tcref: TcRef::NonLocal(Int::Of(3)),
        parent: Opt::Some(Int::Of(1)),
        is_override: 1,
        name: Int::Of(2),
        args: Int::Of(4),
        partial: Opt::Some(Int::Of(5)),
    };

    /// Every pair of a non-local reference's reads over every pair of
    /// values from their domains, the others as in [`BASE`]: each value
    /// in each read, and which of two refusals is reported.
    #[test]
    fn every_pair_of_nonlocal_reads_matches_the_model() {
        check(Wire::NonLocal(BASE));
        let domains = domains();
        for (i, a_domain) in domains.iter().enumerate() {
            for b_domain in &domains[i + 1..] {
                for a in a_domain {
                    for b in b_domain {
                        let mut n = BASE;
                        a.set(&mut n);
                        b.set(&mut n);
                        check(Wire::NonLocal(n));
                    }
                }
            }
        }
    }
}
