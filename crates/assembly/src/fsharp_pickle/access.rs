//! Access-path leaves: ranges, public paths, composition paths, access
//! lists.
//!
//! All of these are tiny FCS helpers that string `u_int` / `u_string` /
//! `u_byte` together with a fixed shape. Grouping them here keeps the
//! per-decoder modules small and gives the test file a single home for
//! the table-attachment fixtures.
//!
//! ### FCS source map
//!
//! - `u_pos`         — `TypedTreePickle.fs:1899-1902` (two `u_int`s).
//! - `u_range`       — `:1904-1908` (`u_string` + two `u_pos`).
//! - `u_dummy_range` — `:1911` (reads no bytes).
//! - `u_istype`      — `:2643-2650` (single byte → enum).
//! - `u_pubpath`     — `:861` (compressed-int index into pubpaths
//!   table).
//! - `u_cpath`       — `:2652-2654` (`u_ILScopeRef` + list of
//!   `(u_string, u_istype)` pairs).
//! - `u_access`      — `:3088-3091` (`u_list u_cpath`; empty list ≡
//!   `taccessPublic`).

use crate::error::ImportError;
use crate::fsharp_pickle::il::read_il_scope_ref;
use crate::fsharp_pickle::model::{IsType, PickledAccess, PickledCPath, PickledPos, PickledRange};
use crate::fsharp_pickle::reader::PickleReader;

/// `u_pos` (`TypedTreePickle.fs:1899-1902`): two compressed ints =
/// (line, column). FCS uses 1-based positions; we pass them through
/// untouched.
pub(crate) fn read_pos(reader: &mut PickleReader<'_>) -> Result<PickledPos, ImportError> {
    let line = reader.read_uint32("u_pos line")?;
    let column = reader.read_uint32("u_pos column")?;
    Ok(PickledPos { line, column })
}

/// `u_range` (`:1904-1908`): `u_string` (file name → string-index)
/// followed by two `u_pos` values.
pub(crate) fn read_range(reader: &mut PickleReader<'_>) -> Result<PickledRange, ImportError> {
    let file = reader.read_string_index("u_range file")?;
    let start = read_pos(reader)?;
    let end = read_pos(reader)?;
    Ok(PickledRange { file, start, end })
}

/// `u_dummy_range` (`:1911`): reads zero bytes. Provided as a function
/// so call sites can document where the FCS source would have written
/// `range0` even though we ignore the value.
pub(crate) fn read_dummy_range(_reader: &mut PickleReader<'_>) -> Result<(), ImportError> {
    Ok(())
}

/// `u_istype` (`:2643-2650`): single byte tag.
///
/// FCS's tag 2 carries a `true` payload (`Namespace true`) but the
/// boolean is invariant — the pickler always writes `Namespace true`,
/// and the unpickler unconditionally reconstructs it. We collapse the
/// representation to a payload-free `Namespace`.
pub(crate) fn read_istype(reader: &mut PickleReader<'_>) -> Result<IsType, ImportError> {
    let tag = reader.read_byte("u_istype tag")?;
    match tag {
        0 => Ok(IsType::FSharpModuleWithSuffix),
        1 => Ok(IsType::ModuleOrType),
        2 => Ok(IsType::Namespace),
        other => Err(ImportError::UnsupportedPickleTag {
            context: "u_istype tag",
            tag: u32::from(other),
        }),
    }
}

/// `u_pubpath` (`:861`): compressed-int index into the phase-2
/// pubpaths table, returning the pre-resolved path of string indices.
/// Thin wrapper over `PickleReader::read_pubpath` to keep the FCS-side
/// naming visible in the call graph.
pub(crate) fn read_pubpath(reader: &mut PickleReader<'_>) -> Result<Vec<u32>, ImportError> {
    reader.read_pubpath("u_pubpath")
}

/// `u_cpath` (`:2652-2654`): `u_ILScopeRef` + `u_list (u_string,
/// u_istype)`.
pub(crate) fn read_cpath(reader: &mut PickleReader<'_>) -> Result<PickledCPath, ImportError> {
    let scope = read_il_scope_ref(reader)?;
    let path = reader.read_list("u_cpath path entry", |r| {
        let name = r.read_string("u_cpath segment name")?;
        let kind = read_istype(r)?;
        Ok((name, kind))
    })?;
    Ok(PickledCPath { scope, path })
}

/// `u_access` (`:3088-3091`): `u_list u_cpath`. An empty list maps to
/// `taccessPublic` in FCS; we preserve the same convention (an empty
/// `Vec` ≡ public access).
pub(crate) fn read_access(reader: &mut PickleReader<'_>) -> Result<PickledAccess, ImportError> {
    reader.read_list("u_access cpath", read_cpath)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsharp_pickle::model::{
        PickledILAssemblyRef, PickledILModuleRef, PickledILScopeRef,
    };

    fn enc_str_idx(idx: u32) -> Vec<u8> {
        assert!(idx < 0x80, "test fixture string-index out of literal range");
        vec![idx as u8]
    }

    #[test]
    fn pos_reads_two_compressed_ints() {
        let bytes = [3u8, 5];
        let mut r = PickleReader::new(&bytes);
        assert_eq!(read_pos(&mut r).unwrap(), PickledPos { line: 3, column: 5 });
        assert!(r.is_eof());
    }

    #[test]
    fn range_reads_file_index_then_two_positions() {
        let strings = vec!["src/Foo.fs".to_string()];
        let bytes = [0u8, 1, 2, 3, 4];
        let mut r = PickleReader::new(&bytes);
        let pubpaths: Vec<Vec<u32>> = vec![];
        r.attach_tables(&strings, &pubpaths);
        assert_eq!(
            read_range(&mut r).unwrap(),
            PickledRange {
                file: 0,
                start: PickledPos { line: 1, column: 2 },
                end: PickledPos { line: 3, column: 4 },
            }
        );
        assert!(r.is_eof());
    }

    #[test]
    fn dummy_range_reads_zero_bytes() {
        let bytes = [0xAAu8];
        let mut r = PickleReader::new(&bytes);
        read_dummy_range(&mut r).unwrap();
        // Cursor untouched.
        assert_eq!(r.read_byte("t").unwrap(), 0xAA);
    }

    #[test]
    fn istype_covers_each_tag() {
        for (tag, want) in [
            (0u8, IsType::FSharpModuleWithSuffix),
            (1, IsType::ModuleOrType),
            (2, IsType::Namespace),
        ] {
            let bytes = [tag];
            let mut r = PickleReader::new(&bytes);
            assert_eq!(read_istype(&mut r).unwrap(), want);
        }
    }

    #[test]
    fn istype_rejects_unknown_tag() {
        let bytes = [9u8];
        let mut r = PickleReader::new(&bytes);
        match read_istype(&mut r) {
            Err(ImportError::UnsupportedPickleTag {
                context: "u_istype tag",
                tag: 9,
            }) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn pubpath_resolves_through_attached_table() {
        let strings: Vec<String> = (0..6).map(|i| format!("s{i}")).collect();
        let pubpaths = vec![vec![1u32, 2], vec![5u32]];
        let bytes = [1u8]; // index 1
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        assert_eq!(read_pubpath(&mut r).unwrap(), vec![5]);
    }

    #[test]
    fn cpath_local_scope_empty_path() {
        let strings: Vec<String> = vec![];
        let pubpaths: Vec<Vec<u32>> = vec![];
        // scope = Local (tag 0), then list-length 0.
        let bytes = [0u8, 0u8];
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        assert_eq!(
            read_cpath(&mut r).unwrap(),
            PickledCPath {
                scope: PickledILScopeRef::Local,
                path: vec![],
            }
        );
    }

    #[test]
    fn cpath_local_scope_with_path() {
        let strings = vec![
            "Microsoft".to_string(),
            "FSharp".to_string(),
            "Core".to_string(),
        ];
        let pubpaths: Vec<Vec<u32>> = vec![];
        // scope = Local, then list of 3: (str0, Namespace), (str1, Namespace), (str2, ModuleOrType)
        let mut bytes = vec![0u8, 3u8];
        bytes.extend(enc_str_idx(0));
        bytes.push(2u8); // Namespace
        bytes.extend(enc_str_idx(1));
        bytes.push(2u8); // Namespace
        bytes.extend(enc_str_idx(2));
        bytes.push(1u8); // ModuleOrType
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        let cp = read_cpath(&mut r).unwrap();
        assert_eq!(
            cp,
            PickledCPath {
                scope: PickledILScopeRef::Local,
                path: vec![
                    ("Microsoft".to_string(), IsType::Namespace),
                    ("FSharp".to_string(), IsType::Namespace),
                    ("Core".to_string(), IsType::ModuleOrType),
                ],
            }
        );
        assert!(r.is_eof());
    }

    #[test]
    fn access_empty_list_is_public() {
        let strings: Vec<String> = vec![];
        let pubpaths: Vec<Vec<u32>> = vec![];
        let bytes = [0u8];
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        let a = read_access(&mut r).unwrap();
        assert!(a.is_empty());
    }

    #[test]
    fn access_carries_one_cpath() {
        let strings: Vec<String> = vec![];
        let pubpaths: Vec<Vec<u32>> = vec![];
        // list-length 1, scope = Local, empty path.
        let bytes = [1u8, 0u8, 0u8];
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        let a = read_access(&mut r).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].scope, PickledILScopeRef::Local);
    }

    /// The strings and pubpaths tables' lengths in the model's readers,
    /// different from each other so a read bounded by the wrong one is
    /// seen: the last index in each, `0x80` or `0x81`, takes the compressed
    /// integer's two-byte form.
    const STRINGS: u32 = 0x81;
    const PUBPATHS: u32 = 0x82;

    /// A compressed integer as the pickle writes it, or a first byte from
    /// the reserved range `0xC0..=0xFE`, which no integer starts with.
    #[derive(Clone, Copy, Debug)]
    enum Int {
        Of(u32),
        Reserved(u8),
    }

    /// Integers from each side of both tables' ends and of the compressed
    /// integer's one-, two- and five-byte forms, and the two ends of its
    /// reserved first bytes.
    fn ints() -> Vec<Int> {
        [0, 0x7F, 0x80, STRINGS, PUBPATHS, 0x3FFF, 0x4000, u32::MAX]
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

    /// A `u_ILScopeRef`: local (tag 0), a module (tag 1: a strings-table
    /// name, a `u_bool` byte and an optional hash), an assembly (tag 2: a
    /// `u_ILAssemblyRef` of tag 0 and a strings-table name, no hash, public
    /// key or version, a `u_bool` byte and an optional strings-table
    /// locale), or a tag past 2.
    #[derive(Clone, Debug)]
    enum Scope {
        Local,
        Module {
            name: u32,
            has_metadata: bool,
            hash: Option<Vec<u8>>,
        },
        Assembly {
            name: u32,
            retargetable: bool,
            locale: Option<u32>,
        },
        Tag(u8),
    }

    /// A `u_cpath` as the pickle writes it: its scope, then a list of a
    /// strings-table index and a `u_istype` tag byte.
    #[derive(Clone, Debug)]
    struct CPathWire {
        scope: Scope,
        count: Count,
        path: Vec<(Int, u8)>,
    }

    /// Where a reader stops and what it answers, before the stream's
    /// length is known: a list refused for a count past the bytes left
    /// names how many are left, which depends on what follows the list.
    #[derive(Clone, Debug)]
    enum Refusal {
        Error(ImportError),
        CountPastEnd { context: &'static str, count: u32 },
    }

    /// The bytes of a wire, the context of the read each byte belongs to
    /// and where that read starts (a run of raw bytes is one read, refused
    /// whole by a stream that ends inside it), and what a reader owes on
    /// them: the first refusal in reading order with where the read stops,
    /// and each list's count with where its items start, from which a
    /// cut-short stream's answer follows.
    #[derive(Default)]
    struct Enc {
        bytes: Vec<u8>,
        contexts: Vec<&'static str>,
        read_starts: Vec<usize>,
        first_refusal: Option<(usize, Refusal)>,
        lists: Vec<(usize, u32, &'static str)>,
    }

    impl Enc {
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
                    return self.refuse(Refusal::Error(ImportError::UnsupportedPickleTag {
                        context,
                        tag: u32::from(b),
                    }));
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
                return self.refuse(Refusal::Error(ImportError::DanglingPickleRef {
                    kind: "string",
                    index: n,
                }));
            }
            Some(n)
        }

        fn pos(&mut self, line: Int, column: Int) -> Option<PickledPos> {
            let line = self.int(line, "u_pos line");
            let column = self.int(column, "u_pos column");
            Some(PickledPos {
                line: line?,
                column: column?,
            })
        }

        fn range(&mut self, w: [Int; 5]) -> Option<PickledRange> {
            let file = self.string_index(w[0], "u_range file");
            let start = self.pos(w[1], w[2]);
            let end = self.pos(w[3], w[4]);
            Some(PickledRange {
                file: file?,
                start: start?,
                end: end?,
            })
        }

        fn istype(&mut self, tag: u8) -> Option<IsType> {
            self.byte(tag, "u_istype tag");
            match tag {
                0 => Some(IsType::FSharpModuleWithSuffix),
                1 => Some(IsType::ModuleOrType),
                2 => Some(IsType::Namespace),
                _ => self.refuse(Refusal::Error(ImportError::UnsupportedPickleTag {
                    context: "u_istype tag",
                    tag: u32::from(tag),
                })),
            }
        }

        /// A list's length prefix and its items, each written by `item`.
        fn list<W, T>(
            &mut self,
            count: Count,
            items: &[W],
            context: &'static str,
            mut item: impl FnMut(&mut Self, &W) -> Option<T>,
        ) -> Option<Vec<T>> {
            let n = match count {
                Count::Exact => u32::try_from(items.len()).unwrap(),
                Count::Over(n) => n,
            };
            self.int(Int::Of(n), context);
            self.lists.push((self.bytes.len(), n, context));
            if let Count::Over(count) = count {
                self.refuse::<()>(Refusal::CountPastEnd { context, count });
            }
            let out: Vec<Option<T>> = items.iter().map(|w| item(self, w)).collect();
            match count {
                Count::Exact => out.into_iter().collect(),
                Count::Over(_) => None,
            }
        }

        fn scope(&mut self, scope: &Scope) -> Option<PickledILScopeRef> {
            match scope {
                Scope::Local => {
                    self.byte(0, "u_ILScopeRef tag");
                    Some(PickledILScopeRef::Local)
                }
                Scope::Module {
                    name,
                    has_metadata,
                    hash,
                } => {
                    self.byte(1, "u_ILScopeRef tag");
                    self.int(Int::Of(*name), "u_ILModuleRef name");
                    self.byte(u8::from(*has_metadata), "u_ILModuleRef hasMetadata");
                    match hash {
                        None => self.byte(0, "u_ILModuleRef hash option-tag"),
                        Some(hash) => {
                            self.byte(1, "u_ILModuleRef hash option-tag");
                            let len = u32::try_from(hash.len()).unwrap();
                            self.int(Int::Of(len), "u_ILModuleRef hash bytes");
                            self.raw(hash, "u_ILModuleRef hash bytes");
                        }
                    }
                    assert!(*name < STRINGS, "the module's name is a valid index");
                    Some(PickledILScopeRef::Module(PickledILModuleRef {
                        name: format!("s{name}"),
                        has_metadata: *has_metadata,
                        hash: hash.clone(),
                    }))
                }
                Scope::Assembly {
                    name,
                    retargetable,
                    locale,
                } => {
                    self.byte(2, "u_ILScopeRef tag");
                    self.byte(0, "u_ILAssemblyRef tag");
                    self.int(Int::Of(*name), "u_ILAssemblyRef name");
                    self.byte(0, "u_ILAssemblyRef hash option-tag");
                    self.byte(0, "u_ILAssemblyRef publicKey option-tag");
                    self.byte(u8::from(*retargetable), "u_ILAssemblyRef retargetable");
                    self.byte(0, "u_ILAssemblyRef version option-tag");
                    match locale {
                        None => self.byte(0, "u_ILAssemblyRef locale option-tag"),
                        Some(locale) => {
                            self.byte(1, "u_ILAssemblyRef locale option-tag");
                            self.int(Int::Of(*locale), "u_ILAssemblyRef locale");
                        }
                    }
                    assert!(*name < STRINGS, "the assembly's name is a valid index");
                    assert!(
                        locale.is_none_or(|l| l < STRINGS),
                        "the assembly's locale is a valid index"
                    );
                    Some(PickledILScopeRef::Assembly(PickledILAssemblyRef {
                        name: format!("s{name}"),
                        hash: None,
                        public_key: None,
                        retargetable: *retargetable,
                        version: None,
                        locale: locale.map(|l| format!("s{l}")),
                    }))
                }
                Scope::Tag(tag) => {
                    self.byte(*tag, "u_ILScopeRef tag");
                    self.refuse(Refusal::Error(ImportError::UnsupportedPickleTag {
                        context: "u_ILScopeRef tag",
                        tag: u32::from(*tag),
                    }))
                }
            }
        }

        fn cpath(&mut self, w: &CPathWire) -> Option<PickledCPath> {
            let scope = self.scope(&w.scope);
            let path = self.list(
                w.count,
                &w.path,
                "u_cpath path entry",
                |e, &(name, kind)| {
                    let name = e.string_index(name, "u_cpath segment name");
                    let kind = e.istype(kind);
                    Some((format!("s{}", name?), kind?))
                },
            );
            Some(PickledCPath {
                scope: scope?,
                path: path?,
            })
        }

        /// What a reader owes on these bytes followed by `extra` more, and
        /// where it stops.
        fn expected<T>(&self, value: Option<T>, extra: usize) -> (usize, Result<T, ImportError>) {
            let total = self.bytes.len() + extra;
            match self.first_refusal.clone() {
                Some((stop, Refusal::Error(error))) => (stop, Err(error)),
                Some((stop, Refusal::CountPastEnd { context, count })) => {
                    (stop, Err(past_end(context, count, total - stop)))
                }
                None => (self.bytes.len(), Ok(value.expect("no refusal"))),
            }
        }

        /// What a reader owes on the first `k` bytes, `k` short of where
        /// the whole wire's read stops, and where it stops: the first list
        /// whose count is past the bytes left in the cut stream, after that
        /// count, or else the end of the stream in the context of the read
        /// that runs into it, at that read's start.
        fn expected_cut(&self, k: usize) -> (usize, ImportError) {
            for &(start, count, context) in &self.lists {
                if start <= k && count as usize > k - start {
                    return (start, past_end(context, count, k - start));
                }
            }
            let eos = ImportError::UnexpectedEndOfStream {
                context: self.contexts[k],
            };
            (self.read_starts[k], eos)
        }
    }

    fn past_end(context: &str, count: u32, remaining: usize) -> ImportError {
        ImportError::MalformedPickleHeader {
            detail: format!("{context}: array length {count} exceeds remaining bytes {remaining}"),
        }
    }

    /// The pubpaths table's entry at `i`: a path of strings-table indices,
    /// each valid, and distinct for each `i` below [`PUBPATHS`]; the first
    /// is the empty path.
    fn pubpath_entry(i: u32) -> Vec<u32> {
        match i {
            0 => vec![],
            _ => vec![i % STRINGS, i / STRINGS],
        }
    }

    fn tables() -> (Vec<String>, Vec<Vec<u32>>) {
        let strings = (0..STRINGS).map(|i| format!("s{i}")).collect();
        let pubpaths = (0..PUBPATHS).map(pubpath_entry).collect();
        (strings, pubpaths)
    }

    /// Holds `read` to the model on `enc`'s bytes followed by one more
    /// byte: the result, and where the read stops (after the whole item,
    /// or after what it refuses). Then on every proper prefix of those
    /// bytes that ends before that stop, as [`Enc::expected_cut`] says, with
    /// where the read stops there too.
    fn check<T: PartialEq + std::fmt::Debug>(
        what: &dyn std::fmt::Debug,
        enc: &Enc,
        value: Option<T>,
        read: impl Fn(&mut PickleReader<'_>) -> Result<T, ImportError>,
    ) {
        let (strings, pubpaths) = tables();
        let (stop, expected) = enc.expected(value, 1);
        let mut bytes = enc.bytes.clone();
        bytes.push(0x2A);
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        assert_eq!(read(&mut r), expected, "{what:?}");
        assert_eq!(r.pos(), stop, "{what:?}");
        for k in 0..stop {
            let (cut_stop, cut_error) = enc.expected_cut(k);
            let mut r = PickleReader::new(&enc.bytes[..k]);
            r.attach_tables(&strings, &pubpaths);
            assert_eq!(read(&mut r), Err(cut_error), "{what:?} cut to {k} bytes");
            assert_eq!(r.pos(), cut_stop, "{what:?} cut to {k} bytes");
        }
    }

    /// `u_pos` on every pair of a line and a column from [`ints`].
    #[test]
    fn every_pos_matches_the_model() {
        for line in ints() {
            for column in ints() {
                let mut enc = Enc::default();
                let pos = enc.pos(line, column);
                check(&(line, column), &enc, pos, read_pos);
            }
        }
    }

    /// `u_range` on every pair of its five reads over [`ints`], the others
    /// distinct valid values, so a read taken from the wrong place is seen.
    #[test]
    fn every_pair_of_range_reads_matches_the_model() {
        let base = [1, 2, 3, 4, 5].map(Int::Of);
        let mut ranges = vec![base];
        for i in 0..5 {
            for j in i + 1..5 {
                for a in ints() {
                    for b in ints() {
                        let mut w = base;
                        w[i] = a;
                        w[j] = b;
                        ranges.push(w);
                    }
                }
            }
        }
        for w in ranges {
            let mut enc = Enc::default();
            let range = enc.range(w);
            check(&w, &enc, range, read_range);
        }
    }

    /// `u_dummy_range` reads nothing, from an empty stream too.
    #[test]
    fn dummy_range_reads_nothing_from_any_stream() {
        for bytes in [&[][..], &[0x00], &[0xAA, 0xFF]] {
            let mut r = PickleReader::new(bytes);
            assert_eq!(read_dummy_range(&mut r), Ok(()), "{bytes:?}");
            assert_eq!(r.pos(), 0, "{bytes:?}");
        }
    }

    /// `u_istype` on every byte: three kinds, and every other byte refused
    /// as itself.
    #[test]
    fn every_istype_byte_matches_the_model() {
        for tag in 0..=0xFFu8 {
            let mut enc = Enc::default();
            let kind = enc.istype(tag);
            check(&tag, &enc, kind, read_istype);
        }
    }

    /// `u_pubpath` on every index from [`ints`]: the table's entry, which is
    /// distinct for each index, or a dangling reference past its end.
    #[test]
    fn every_pubpath_index_matches_the_model() {
        for n in ints() {
            let mut enc = Enc::default();
            let path = enc.int(n, "u_pubpath").and_then(|i| {
                if i < PUBPATHS {
                    Some(pubpath_entry(i))
                } else {
                    enc.refuse(Refusal::Error(ImportError::DanglingPickleRef {
                        kind: "pubpath",
                        index: i,
                    }))
                }
            });
            check(&n, &enc, path, read_pubpath);
        }
    }

    /// Every `u_cpath` from a grid: each scope (local, a module with and
    /// without metadata and hash, a module whose hash is present and empty,
    /// assemblies with and without retargeting and locale, two tags past 2)
    /// with an empty path; a
    /// local scope with one entry of every name index from [`ints`] and
    /// every kind byte from each side of the three kinds; with two entries;
    /// and with counts past the bytes left.
    fn cpaths() -> Vec<CPathWire> {
        let local = |count, path| CPathWire {
            scope: Scope::Local,
            count,
            path,
        };
        let mut out = Vec::new();
        for scope in [
            Scope::Local,
            Scope::Module {
                name: 1,
                has_metadata: false,
                hash: None,
            },
            Scope::Module {
                name: STRINGS - 1,
                has_metadata: true,
                hash: Some(vec![7, 8, 9]),
            },
            Scope::Module {
                name: 0,
                has_metadata: true,
                hash: Some(vec![]),
            },
            Scope::Assembly {
                name: 2,
                retargetable: false,
                locale: None,
            },
            Scope::Assembly {
                name: STRINGS - 1,
                retargetable: true,
                locale: Some(0x80),
            },
            Scope::Tag(3),
            Scope::Tag(0xFF),
        ] {
            out.push(CPathWire {
                scope,
                count: Count::Exact,
                path: vec![],
            });
        }
        for name in ints() {
            for kind in [0, 1, 2, 3, 0xFF] {
                out.push(local(Count::Exact, vec![(name, kind)]));
            }
        }
        for a in [(Int::Of(1), 2), (Int::Of(STRINGS), 0)] {
            for b in [(Int::Of(2), 1), (Int::Of(0x80), 0), (Int::Of(3), 9)] {
                out.push(local(Count::Exact, vec![a, b]));
            }
        }
        for n in [0x4000, u32::MAX] {
            out.push(local(Count::Over(n), vec![]));
        }
        out
    }

    #[test]
    fn every_cpath_matches_the_model() {
        for w in cpaths() {
            let mut enc = Enc::default();
            let cpath = enc.cpath(&w);
            check(&w, &enc, cpath, read_cpath);
        }
    }

    /// `u_access`: no paths (public), each path of [`cpaths`] alone, every
    /// pair from a few of them (valid and refused), and counts past the
    /// bytes left.
    #[test]
    fn every_access_matches_the_model() {
        let all = cpaths();
        let few: Vec<CPathWire> = all.iter().step_by(7).cloned().collect();
        let mut accesses: Vec<(Count, Vec<CPathWire>)> = vec![(Count::Exact, vec![])];
        accesses.extend(all.iter().map(|w| (Count::Exact, vec![w.clone()])));
        for a in &few {
            for b in &few {
                accesses.push((Count::Exact, vec![a.clone(), b.clone()]));
            }
        }
        for n in [0x4000, u32::MAX] {
            accesses.push((Count::Over(n), vec![]));
        }
        for (count, paths) in accesses {
            let mut enc = Enc::default();
            let access = enc.list(count, &paths, "u_access cpath", Enc::cpath);
            check(&(count, &paths), &enc, access, read_access);
        }
    }
}
