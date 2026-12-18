//! Phase-1 measure-expression decoder.
//!
//! Mirrors `u_measure_expr` (`TypedTreePickle.fs:2257-2278`) and the
//! `u_rational` helper (`:2253-2255`). Both `range0` arguments at each
//! `Measure` constructor are dropped — F# source locations are not part
//! of the cross-CCU view.
//!
//! ### Tag-value pin (re-verified against FCS source)
//!
//! | Tag | FCS variant            | Reads in order                             |
//! |-----|------------------------|--------------------------------------------|
//! | 0   | `Measure.Const`        | `u_tcref`                                  |
//! | 1   | `Measure.Inv`          | `u_measure_expr`                           |
//! | 2   | `Measure.Prod`         | `u_measure_expr`, `u_measure_expr`         |
//! | 3   | `Measure.Var`          | `u_tpref`                                  |
//! | 4   | `Measure.One`          | —                                          |
//! | 5   | `Measure.RationalPower`| `u_measure_expr`, `u_rational`             |

use crate::error::ImportError;
use crate::fsharp_pickle::model::Measure;
use crate::fsharp_pickle::osgn::PhaseOneState;
use crate::fsharp_pickle::reader::PickleReader;
use crate::fsharp_pickle::types::{read_tcref, read_tpref};

/// `u_rational = u_tup2 u_int32 u_int32` (`:2253-2255`). The first
/// component is the numerator, the second is the denominator. Both are
/// compressed signed integers via `u_int32`.
pub(crate) fn read_rational(reader: &mut PickleReader<'_>) -> Result<(i32, i32), ImportError> {
    let num = reader.read_int32("u_rational numerator")?;
    let den = reader.read_int32("u_rational denominator")?;
    Ok((num, den))
}

/// `u_measure_expr` — `:2257-2278`. See module doc for the per-tag
/// breakdown. Threads `PhaseOneState` because `Const`/`Var` recurse
/// through `u_tcref` / `u_tpref`, both of which validate their stamps
/// against the entity / typar OSGN tables (`:596-602`).
///
/// Depth-guarded: tag 1 (`Inv`) self-recurses after consuming a single
/// byte, so a malformed run of tag bytes drives one stack frame per
/// byte without the guard.
pub(crate) fn read_measure_expr(state: &mut PhaseOneState<'_>) -> Result<Measure, ImportError> {
    state.reader.enter_recursion("u_measure_expr")?;
    let result = read_measure_expr_body(state);
    state.reader.exit_recursion();
    result
}

fn read_measure_expr_body(state: &mut PhaseOneState<'_>) -> Result<Measure, ImportError> {
    let tag = state.reader.read_byte("u_measure_expr tag")?;
    match tag {
        0 => {
            let tcref = read_tcref(state)?;
            Ok(Measure::Const { tcref })
        }
        1 => {
            let inner = read_measure_expr(state)?;
            Ok(Measure::Inv(Box::new(inner)))
        }
        2 => {
            let a = read_measure_expr(state)?;
            let b = read_measure_expr(state)?;
            Ok(Measure::Prod(Box::new(a), Box::new(b)))
        }
        3 => {
            let typar_index = read_tpref(state)?;
            Ok(Measure::Var { typar_index })
        }
        4 => Ok(Measure::One),
        5 => {
            let base = read_measure_expr(state)?;
            let (num, den) = read_rational(&mut state.reader)?;
            Ok(Measure::RationalPower {
                base: Box::new(base),
                num,
                den,
            })
        }
        other => Err(ImportError::UnsupportedPickleTag {
            context: "u_measure_expr tag",
            tag: u32::from(other),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsharp_pickle::model::PickledTcRef;

    /// Build a phase-1 state with capacities large enough that every
    /// fixture's `u_tcref Local` and `u_tpref` indices land inside the
    /// preallocated typar / entity OSGN tables.
    fn make_state(bytes: &[u8]) -> PhaseOneState<'_> {
        PhaseOneState::with_capacities(PickleReader::new(bytes), 16, 16, 0)
    }

    fn read_one(bytes: &[u8]) -> Result<Measure, ImportError> {
        let mut s = make_state(bytes);
        let m = read_measure_expr(&mut s)?;
        assert!(
            s.reader.is_eof(),
            "decoder should consume the whole fixture; {} bytes left",
            s.reader.remaining()
        );
        Ok(m)
    }

    #[test]
    fn tag_0_const() {
        // tag 0, then non-local tcref index 3 (tcref tag 1 + idx 3).
        let bytes = [0, 1, 3];
        let m = read_one(&bytes).unwrap();
        assert_eq!(
            m,
            Measure::Const {
                tcref: PickledTcRef::NonLocal(3),
            }
        );
    }

    #[test]
    fn tag_1_inv_recurses() {
        // tag 1, then Measure.One (tag 4).
        let bytes = [1, 4];
        let m = read_one(&bytes).unwrap();
        assert_eq!(m, Measure::Inv(Box::new(Measure::One)));
    }

    #[test]
    fn tag_2_prod_two_children() {
        // tag 2, then Var{0} (tag 3 + tpref idx 0), then One (tag 4)
        let bytes = [2, 3, 0, 4];
        let m = read_one(&bytes).unwrap();
        assert_eq!(
            m,
            Measure::Prod(
                Box::new(Measure::Var { typar_index: 0 }),
                Box::new(Measure::One),
            ),
        );
    }

    #[test]
    fn tag_3_var() {
        // tag 3, then tpref idx 7.
        let bytes = [3, 7];
        let m = read_one(&bytes).unwrap();
        assert_eq!(m, Measure::Var { typar_index: 7 });
    }

    #[test]
    fn tag_4_one() {
        let bytes = [4];
        let m = read_one(&bytes).unwrap();
        assert_eq!(m, Measure::One);
    }

    #[test]
    fn tag_5_rational_power_positive() {
        // tag 5, base = One, num = 3 (literal), den = 4 (literal)
        let bytes = [5, 4, 3, 4];
        let m = read_one(&bytes).unwrap();
        assert_eq!(
            m,
            Measure::RationalPower {
                base: Box::new(Measure::One),
                num: 3,
                den: 4,
            },
        );
    }

    #[test]
    fn tag_5_rational_power_negative_numerator() {
        // -1 as a compressed i32 takes the marker form: 0xFF followed by
        // 4 little-endian bytes for 0xFFFFFFFF.
        let mut bytes = vec![5, 4, 0xFF];
        bytes.extend_from_slice(&(-1i32).to_le_bytes());
        bytes.push(1); // den = 1
        let m = read_one(&bytes).unwrap();
        assert_eq!(
            m,
            Measure::RationalPower {
                base: Box::new(Measure::One),
                num: -1,
                den: 1,
            },
        );
    }

    #[test]
    fn unknown_tag_errors() {
        let bytes = [6];
        let mut s = make_state(&bytes);
        match read_measure_expr(&mut s) {
            Err(ImportError::UnsupportedPickleTag {
                context: "u_measure_expr tag",
                tag: 6,
            }) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn tag_3_var_validates_against_typar_table() {
        // tag 3, then tpref idx 200 — exceeds the 16-slot typar table.
        let bytes = [3, 0x80, 200];
        let mut s = make_state(&bytes);
        match read_measure_expr(&mut s) {
            Err(ImportError::OsgnIndexOutOfRange {
                kind: "typars",
                index: 200,
                max: 16,
            }) => {}
            other => panic!("expected OsgnIndexOutOfRange for typars, got {other:?}"),
        }
    }

    /// The entity and typar tables' slot count in the model's states: the
    /// last index in range, `0x80`, takes the compressed integer's two-byte
    /// form, and the first past it, `0x81`, is two bytes too.
    const SLOTS: u32 = 0x81;
    /// The non-local entity references' count in the model's states. The
    /// CCU references' and simple types' counts are one fewer, so a read
    /// bounded by either of those in its place is seen.
    const NLEREFS: u32 = 0x101;

    /// A compressed integer as the pickle writes it, or a first byte from
    /// the reserved range `0xC0..=0xFE`, which no integer starts with.
    #[derive(Clone, Copy, Debug)]
    enum Int {
        Of(u32),
        Reserved(u8),
    }

    /// A `u_tcref`: local (its tag 0, an entity-table index), non-local
    /// (its tag 1, an nleref index), or a tag byte past 1.
    #[derive(Clone, Copy, Debug)]
    enum TcRef {
        Local(Int),
        NonLocal(Int),
        Tag(u8),
    }

    /// A measure as the pickle writes it, including what a reader refuses:
    /// an index past its table, a reserved integer, or a tag byte past the
    /// ones each read knows.
    #[derive(Clone, Debug)]
    enum Wire {
        /// Tag 0 with a `u_tcref`.
        Const(TcRef),
        Inv(Box<Wire>),
        Prod(Box<Wire>, Box<Wire>),
        /// Tag 3 with a typar-table index.
        Var(Int),
        One,
        /// Tag 5 with its base, then the numerator and denominator as
        /// written (`p_int32` of the `i32`'s bits).
        RationalPower(Box<Wire>, Int, Int),
        /// A measure tag byte past 5.
        Tag(u8),
    }

    /// The bytes of a [`Wire`], the context of the read each byte belongs
    /// to, and what a reader owes on them: the first refusal in reading
    /// order with where the read stops, and the entity slots a local
    /// constant read before that refusal names.
    struct Enc {
        bytes: Vec<u8>,
        contexts: Vec<&'static str>,
        first_error: Option<(usize, ImportError)>,
        must_link: Vec<bool>,
    }

    impl Enc {
        fn new() -> Self {
            Enc {
                bytes: Vec::new(),
                contexts: Vec::new(),
                first_error: None,
                must_link: vec![false; SLOTS as usize],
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

        fn tcref(&mut self, tcref: TcRef) -> Option<PickledTcRef> {
            match tcref {
                TcRef::Local(index) => {
                    self.byte(0, "u_tcref tag");
                    let index = self.int(index, "u_tcref entity-osgn index")?;
                    if index >= SLOTS {
                        return self.refuse(ImportError::OsgnIndexOutOfRange {
                            kind: "tycons",
                            index,
                            max: SLOTS as usize,
                        });
                    }
                    if self.first_error.is_none() {
                        self.must_link[index as usize] = true;
                    }
                    Some(PickledTcRef::Local(index))
                }
                TcRef::NonLocal(index) => {
                    self.byte(1, "u_tcref tag");
                    let index = self.int(index, "u_tcref nleref-index")?;
                    if index >= NLEREFS {
                        return self.refuse(ImportError::DanglingPickleRef {
                            kind: "nleref",
                            index,
                        });
                    }
                    Some(PickledTcRef::NonLocal(index))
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

        /// Writes `w`, and returns the measure it decodes to when nothing
        /// in it is refused. Every part is written even after a refusal;
        /// only the first refusal is the reader's answer.
        fn write(&mut self, w: &Wire) -> Option<Measure> {
            match w {
                Wire::Const(tcref) => {
                    self.byte(0, "u_measure_expr tag");
                    let tcref = self.tcref(*tcref)?;
                    Some(Measure::Const { tcref })
                }
                Wire::Inv(inner) => {
                    self.byte(1, "u_measure_expr tag");
                    let inner = self.write(inner);
                    Some(Measure::Inv(Box::new(inner?)))
                }
                Wire::Prod(a, b) => {
                    self.byte(2, "u_measure_expr tag");
                    let a = self.write(a);
                    let b = self.write(b);
                    Some(Measure::Prod(Box::new(a?), Box::new(b?)))
                }
                Wire::Var(index) => {
                    self.byte(3, "u_measure_expr tag");
                    let index = self.int(*index, "u_tpref typar-osgn index")?;
                    if index >= SLOTS {
                        return self.refuse(ImportError::OsgnIndexOutOfRange {
                            kind: "typars",
                            index,
                            max: SLOTS as usize,
                        });
                    }
                    Some(Measure::Var { typar_index: index })
                }
                Wire::One => {
                    self.byte(4, "u_measure_expr tag");
                    Some(Measure::One)
                }
                Wire::RationalPower(base, num, den) => {
                    self.byte(5, "u_measure_expr tag");
                    let base = self.write(base);
                    let num = self.int(*num, "u_rational numerator");
                    let den = self.int(*den, "u_rational denominator");
                    Some(Measure::RationalPower {
                        base: Box::new(base?),
                        num: num? as i32,
                        den: den? as i32,
                    })
                }
                Wire::Tag(tag) => {
                    self.byte(*tag, "u_measure_expr tag");
                    self.refuse(ImportError::UnsupportedPickleTag {
                        context: "u_measure_expr tag",
                        tag: u32::from(*tag),
                    })
                }
            }
        }

        /// What the reader owes on these bytes, and where it stops.
        fn expected(&self, measure: Option<Measure>) -> (usize, Result<Measure, ImportError>) {
            match self.first_error.clone() {
                Some((stop, error)) => (stop, Err(error)),
                None => (self.bytes.len(), Ok(measure.expect("no refusal"))),
            }
        }
    }

    fn model_state(bytes: &[u8]) -> PhaseOneState<'_> {
        let mut s = PhaseOneState::with_capacities(
            PickleReader::new(bytes),
            SLOTS as usize,
            SLOTS as usize,
            0,
        );
        s.nlerefs_len = NLEREFS as usize;
        s.ccu_refs_len = NLEREFS as usize - 1;
        s.simpletys_len = NLEREFS as usize - 1;
        s
    }

    /// Holds `read_measure_expr` to the model on `w`'s bytes followed by
    /// one more byte: the result, where the read stops (after the whole
    /// measure, or after the item it refuses), and which entity slots it
    /// marks as needing a link. Then on every proper prefix of those
    /// bytes that ends before the refusal: the end of the stream, reported
    /// in the context of the read that runs into it.
    fn check(w: &Wire) {
        let mut enc = Enc::new();
        let measure = enc.write(w);
        let (stop, expected) = enc.expected(measure);
        let mut bytes = enc.bytes.clone();
        bytes.push(0x2A);
        let mut s = model_state(&bytes);
        assert_eq!(read_measure_expr(&mut s), expected, "{w:?}");
        assert_eq!(s.reader.pos(), stop, "{w:?}");
        assert_eq!(s.tycon_must_link, enc.must_link, "{w:?}");
        for k in 0..stop {
            let mut s = model_state(&enc.bytes[..k]);
            assert_eq!(
                read_measure_expr(&mut s),
                Err(ImportError::UnexpectedEndOfStream {
                    context: enc.contexts[k],
                }),
                "{w:?} cut to {k} bytes"
            );
        }
    }

    /// Indices from each side of the tables' end and of the compressed
    /// integer's one-, two- and five-byte forms, and the two ends of its
    /// reserved first bytes.
    fn indices() -> Vec<Int> {
        [0, 0x7F, 0x80, 0x81, 0x3FFF, 0x4000, u32::MAX]
            .map(Int::Of)
            .into_iter()
            .chain([Int::Reserved(0xC0), Int::Reserved(0xFE)])
            .collect()
    }

    /// Every leaf: each index above as a variable, a local constant and a
    /// non-local one (with the nleref count's two sides too), a constant
    /// whose `u_tcref` tag is unknown, `One`, and unknown measure tags from
    /// each side of the compressed integer's forms.
    fn leaves() -> Vec<Wire> {
        let mut out = vec![Wire::One];
        for index in indices() {
            out.push(Wire::Var(index));
            out.push(Wire::Const(TcRef::Local(index)));
            out.push(Wire::Const(TcRef::NonLocal(index)));
        }
        for index in [NLEREFS - 1, NLEREFS] {
            out.push(Wire::Const(TcRef::NonLocal(Int::Of(index))));
        }
        for tag in [2, 0x7F, 0x80, 0xFF] {
            out.push(Wire::Const(TcRef::Tag(tag)));
        }
        out.extend([6, 0x7F, 0x80, 0xBF, 0xC0, 0xFF].map(Wire::Tag));
        out
    }

    /// Exponent parts from each side of the compressed integer's forms,
    /// negative ones (which take the five-byte form) included, and the two
    /// ends of its reserved first bytes.
    fn exponents() -> Vec<Int> {
        [0, 1, -1, -2, 0x7F, 0x80, 0x3FFF, 0x4000, i32::MAX, i32::MIN]
            .map(|e| Int::Of(e as u32))
            .into_iter()
            .chain([Int::Reserved(0xC0), Int::Reserved(0xFE)])
            .collect()
    }

    /// Every leaf alone, inverted, as either factor of a product with every
    /// leaf, and as the base of a power whose numerator and denominator
    /// each range over [`exponents`] with the other part `1`.
    #[test]
    fn every_leaf_in_every_position_matches_the_model() {
        let leaves = leaves();
        let one = Int::Of(1);
        for a in &leaves {
            check(a);
            check(&Wire::Inv(Box::new(a.clone())));
            for b in &leaves {
                check(&Wire::Prod(Box::new(a.clone()), Box::new(b.clone())));
            }
            for e in exponents() {
                check(&Wire::RationalPower(Box::new(a.clone()), e, one));
                check(&Wire::RationalPower(Box::new(a.clone()), one, e));
            }
        }
    }

    /// Every measure of depth up to two over a few leaves (one valid leaf
    /// of each reference kind, `One`, and a refused tag), so each
    /// constructor's children are themselves every constructor.
    #[test]
    fn every_measure_of_depth_two_matches_the_model() {
        let base = [
            Wire::One,
            Wire::Var(Int::Of(5)),
            Wire::Const(TcRef::Local(Int::Of(2))),
            Wire::Const(TcRef::NonLocal(Int::Of(3))),
            Wire::Tag(0x80),
        ];
        let grow = |level: &[Wire]| {
            let mut out: Vec<Wire> = base.to_vec();
            for a in level {
                out.push(Wire::Inv(Box::new(a.clone())));
                out.push(Wire::RationalPower(
                    Box::new(a.clone()),
                    Int::Of(-2i32 as u32),
                    Int::Of(0x80),
                ));
                for b in level {
                    out.push(Wire::Prod(Box::new(a.clone()), Box::new(b.clone())));
                }
            }
            out
        };
        let depth_two = grow(&grow(&base));
        for w in &depth_two {
            check(w);
        }
    }

    /// Every byte past 5 is an unknown measure tag, reported as itself,
    /// with only the tag read.
    #[test]
    fn every_tag_past_five_is_refused_as_itself() {
        for tag in 6..=0xFFu8 {
            check(&Wire::Tag(tag));
        }
    }

    /// A chain of `n` constructors, each wrapping the next through one
    /// recursive position, around `inner`.
    fn chain(n: usize, wrap: fn(Wire) -> Wire, inner: Wire) -> Wire {
        (0..n).fold(inner, |inner, _| wrap(inner))
    }

    fn inv(w: Wire) -> Wire {
        Wire::Inv(Box::new(w))
    }

    /// Runs `f` on a thread with the stack the pickle walk runs on, which
    /// the guard's 1,024 levels are measured against.
    fn on_walk_stack(f: impl FnOnce() + Send) {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(crate::fsharp_pickle::PICKLE_WALK_STACK_BYTES)
                .spawn_scoped(scope, f)
                .expect("spawn")
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        });
    }

    const LIMIT_EXCEEDED: ImportError = ImportError::PickleRecursionLimitExceeded {
        context: "u_measure_expr",
        limit: 1024,
    };

    /// Each recursive position goes through the depth guard: a chain of
    /// 1,023 constructors around `One` (1,024 nested reads) decodes, and one
    /// more is refused at the limit. A success leaves the guard where it
    /// found it: a second 1,023-chain from the same reader decodes too.
    #[test]
    fn every_recursive_position_is_depth_guarded() {
        let wraps: [(&str, fn(Wire) -> Wire); 4] = [
            ("Inv", inv),
            ("Prod left", |w| {
                Wire::Prod(Box::new(w), Box::new(Wire::One))
            }),
            ("Prod right", |w| {
                Wire::Prod(Box::new(Wire::One), Box::new(w))
            }),
            ("power base", |w| {
                Wire::RationalPower(Box::new(w), Int::Of(1), Int::Of(2))
            }),
        ];
        on_walk_stack(|| {
            for (name, wrap) in wraps {
                let mut ok = Enc::new();
                let expected = ok.write(&chain(1023, wrap, Wire::One)).expect("valid");
                let twice = [ok.bytes.clone(), ok.bytes.clone()].concat();
                let mut s = model_state(&twice);
                for _ in 0..2 {
                    assert_eq!(read_measure_expr(&mut s).as_ref(), Ok(&expected), "{name}");
                }
                assert!(s.reader.is_eof(), "{name}");
                let mut deep = Enc::new();
                deep.write(&chain(1024, wrap, Wire::One));
                let mut s = model_state(&deep.bytes);
                assert_eq!(read_measure_expr(&mut s), Err(LIMIT_EXCEEDED), "{name}");
            }
        });
    }

    /// A refusal leaves the guard where it found it too. After each refused
    /// leaf, alone and under three `Inv`s, and after the 1,024-`Inv` chain
    /// (refused with its `One` unread, which is then read), the same reader
    /// reads a whole 1,023-chain.
    #[test]
    fn the_depth_guard_unwinds_after_every_refusal() {
        on_walk_stack(|| {
            let mut ok = Enc::new();
            let expected = ok.write(&chain(1023, inv, Wire::One)).expect("valid");
            // Each refusal, where the read stops, and how many `One`s it
            // leaves unread before the chain.
            let mut refused: Vec<(Wire, ImportError, usize, usize)> = Vec::new();
            for leaf in leaves() {
                for depth in [0, 3] {
                    let w = chain(depth, inv, leaf.clone());
                    let mut enc = Enc::new();
                    let measure = enc.write(&w);
                    if let (stop, Err(error)) = enc.expected(measure) {
                        assert_eq!(stop, enc.bytes.len(), "{w:?}");
                        refused.push((w, error, stop, 0));
                    }
                }
            }
            // Every refused leaf at both depths.
            assert_eq!(refused.len(), 2 * 28);
            refused.push((chain(1024, inv, Wire::One), LIMIT_EXCEEDED, 1024, 1));
            for (w, error, stop, ones) in refused {
                let mut enc = Enc::new();
                enc.write(&w);
                let bytes = [&enc.bytes[..], &ok.bytes[..]].concat();
                let mut s = model_state(&bytes);
                assert_eq!(read_measure_expr(&mut s), Err(error), "{w:?}");
                assert_eq!(s.reader.pos(), stop, "{w:?}");
                for _ in 0..ones {
                    assert_eq!(read_measure_expr(&mut s), Ok(Measure::One), "{w:?}");
                }
                assert_eq!(read_measure_expr(&mut s).as_ref(), Ok(&expected), "{w:?}");
                assert!(s.reader.is_eof(), "{w:?}");
            }
        });
    }
}
