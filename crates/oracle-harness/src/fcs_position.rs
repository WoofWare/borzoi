//! FCS source positions to byte offsets in the text we hold.
//!
//! FCS reports a position as a 1-based line and a 0-based column counted in
//! **UTF-16 code units**, over the text as .NET decoded it: a leading UTF-8
//! byte-order mark (`EF BB BF`) is consumed by the decoder, so line 1, column 0
//! is the byte *after* the mark. The text we parse and resolve keeps the mark
//! (the lexer reads it as whitespace), so a mapping that walks line 1 from byte
//! 0 counts the mark as one column and lands every line-1 position one
//! character early.
//!
//! Lines end at `\n` (a `\r\n` pair ends at its `\n`); a lone `\r` does not end
//! one, which is FCS's lexer's own rule (`newline = ('\n' | '\r' '\n')`).
//!
//! Every differential that reads FCS's ranges maps them through [`LineIndex`],
//! so the rule is stated once.

/// The UTF-8 byte-order mark FCS strips before it counts columns.
const BOM: char = '\u{feff}';

/// Byte offsets for FCS `(line, col)` positions over one source text.
pub struct LineIndex<'a> {
    source: &'a str,
    /// Byte offset of the start of each line, 1-indexed (`starts[0]` is
    /// unused): `starts[1]` is past a leading byte-order mark.
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(source: &'a str) -> Self {
        let line_one = if source.starts_with(BOM) {
            BOM.len_utf8()
        } else {
            0
        };
        let mut starts = vec![0, line_one];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Self { source, starts }
    }

    /// The byte offset of FCS position `(line, col)`.
    ///
    /// Out of range clamps rather than panics, since FCS reports some end
    /// positions past the text: a line past the last is the end of the text
    /// (FCS ends a range at `lastLine + 1, 0`), line 0 is its start, and a
    /// column past the line's end walks no further than the start of the next
    /// line. A column inside a
    /// surrogate pair stops at the boundary before it; FCS itself only reports
    /// columns at character boundaries.
    pub fn offset(&self, line: u32, col: u32) -> usize {
        let line = line as usize;
        let col = col as usize;
        if line == 0 {
            return 0;
        }
        if line >= self.starts.len() {
            return self.source.len();
        }
        let base = self.starts[line];
        let line_end = self
            .starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.source.len());
        let mut units = 0usize;
        let mut byte = base;
        for ch in self.source[base..line_end].chars() {
            let next = units + ch.len_utf16();
            if next > col {
                break;
            }
            units = next;
            byte += ch.len_utf8();
        }
        byte
    }

    /// The FCS position `(line, col)` of byte offset `byte`: the inverse of
    /// [`Self::offset`] at every character boundary. An offset inside a leading
    /// byte-order mark is line 1, column 0.
    pub fn position(&self, byte: usize) -> (u32, u32) {
        // `starts[1]` is the end of a leading mark, or 0 where there is none.
        if byte <= self.starts[1] {
            return (1, 0);
        }
        let line = self.starts.partition_point(|&start| start <= byte) - 1;
        let base = self.starts[line];
        let col = self.source[base..byte].encode_utf16().count();
        (
            u32::try_from(line).expect("a line number fits a u32"),
            u32::try_from(col).expect("a column fits a u32"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// The mark, spelt here rather than read from [`BOM`], so the models
    /// below do not share the subject's constant.
    const MARK: char = '\u{feff}';

    /// Every character boundary of `text` with the FCS position that names it,
    /// computed the slow way: strip the mark, split the lines FCS splits, and
    /// count each line's prefix in UTF-16.
    fn positions(text: &str) -> Vec<(u32, u32, usize)> {
        let skipped = if text.starts_with(MARK) { 3 } else { 0 };
        let body = &text[skipped..];
        let mut out = Vec::new();
        let mut line_start = 0;
        for (n, line) in body.split('\n').enumerate() {
            let line_number = u32::try_from(n + 1).unwrap();
            // The UTF-16 length of the line's prefix before each character,
            // summed as the walk goes, so a long line costs its length.
            let mut col = 0;
            for (i, c) in line.char_indices() {
                out.push((line_number, col, skipped + line_start + i));
                col += u32::try_from(c.len_utf16()).unwrap();
            }
            out.push((line_number, col, skipped + line_start + line.len()));
            line_start += line.len() + 1;
        }
        out
    }

    /// The byte each line of `text` starts at, line 1 first: past a leading
    /// mark, and after each line feed.
    fn model_line_starts(text: &str) -> Vec<usize> {
        let skipped = if text.starts_with(MARK) { 3 } else { 0 };
        let mut starts = vec![skipped];
        starts.extend(
            text.char_indices()
                .filter(|&(_, c)| c == '\n')
                .map(|(i, _)| i + 1),
        );
        starts
    }

    /// The byte FCS position `(line, col)` names in `text` by the clamping
    /// rules, computed the slow way: line 0 is the start, a line past the
    /// last is the end, and otherwise the answer is the last character
    /// boundary between the line's start and the next line's start (or the
    /// end of the text) whose prefix of the line is at most `col` UTF-16
    /// units long. `starts` is [`model_line_starts`] of `text`.
    fn clamped(text: &str, starts: &[usize], line: u32, col: u32) -> usize {
        if line == 0 {
            return 0;
        }
        let line = usize::try_from(line).unwrap() - 1;
        let Some(&start) = starts.get(line) else {
            return text.len();
        };
        let end = starts.get(line + 1).copied().unwrap_or(text.len());
        // Every boundary of the line with its prefix's UTF-16 length, the
        // prefix summed as the walk goes; the last whose prefix fits.
        let mut units = 0;
        let mut last_fitting = start;
        for (i, c) in text[start..end].char_indices() {
            units += c.len_utf16();
            if units <= usize::try_from(col).unwrap() {
                last_fitting = start + i + c.len_utf8();
            }
        }
        last_fitting
    }

    /// The longest line of `text`, in UTF-16 units.
    fn widest_line(text: &str) -> u32 {
        let widest = text.split('\n').map(|l| l.encode_utf16().count()).max();
        u32::try_from(widest.unwrap_or(0)).unwrap()
    }

    fn text() -> impl Strategy<Value = String> {
        (
            any::<bool>(),
            proptest::collection::vec(
                proptest::sample::select(vec![
                    "a", "é", "中", "🦀", "\n", "\r", "\r\n", "\u{feff}",
                ]),
                0..24,
            ),
        )
            .prop_map(|(bom, pieces)| {
                let body: String = pieces.concat();
                if bom { format!("{MARK}{body}") } else { body }
            })
    }

    #[test]
    fn line_one_starts_after_a_byte_order_mark() {
        let idx = LineIndex::new("\u{feff}module A\nlet x = 1\n");
        assert_eq!(idx.offset(1, 0), 3);
        assert_eq!(idx.offset(1, 7), 10);
        assert_eq!(idx.offset(2, 4), 16);
        // Only a leading mark is stripped.
        let idx = LineIndex::new("a\n\u{feff}b");
        assert_eq!(idx.offset(1, 0), 0);
        assert_eq!(idx.offset(2, 1), 5);
    }

    #[test]
    fn an_offset_inside_the_mark_is_line_one_column_zero() {
        for text in ["\u{feff}a", "\u{feff}", "\u{feff}\nb"] {
            let idx = LineIndex::new(text);
            for byte in 0..MARK.len_utf8() {
                assert_eq!(idx.position(byte), (1, 0), "byte {byte} of {text:?}");
            }
        }
    }

    #[test]
    fn out_of_range_positions_clamp() {
        let text = "ab\ncd";
        let idx = LineIndex::new(text);
        assert_eq!(idx.offset(3, 0), text.len());
        assert_eq!(idx.offset(4, 0), text.len());
        assert_eq!(idx.offset(u32::MAX, 0), text.len());
        assert_eq!(idx.offset(0, 5), 0);
        // Past a line's end: the start of the next line, or the end of the
        // text on the last.
        assert_eq!(idx.offset(1, 9), 3);
        assert_eq!(idx.offset(2, 9), text.len());
        assert_eq!(idx.offset(1, u32::MAX), 3);
        assert_eq!(idx.offset(2, u32::MAX), text.len());
        // Inside the surrogate pair of `🦀`: the boundary before it, at the
        // start of the line and past it.
        assert_eq!(LineIndex::new("🦀x").offset(1, 1), 0);
        assert_eq!(LineIndex::new("a🦀x").offset(1, 2), 1);
    }

    proptest! {
        /// The index agrees with the slow model at every position that names a
        /// character boundary.
        #[test]
        fn every_position_names_its_byte(text in text()) {
            let idx = LineIndex::new(&text);
            for (line, col, byte) in positions(&text) {
                prop_assert_eq!(idx.offset(line, col), byte, "{:?} at {}:{}", text, line, col);
            }
        }

        /// The index agrees with the clamping model at every position, in
        /// range or not: lines from 0 to two past the last, and columns from
        /// 0 to two past the widest line.
        #[test]
        fn every_position_clamps_as_documented(text in text()) {
            let idx = LineIndex::new(&text);
            let starts = model_line_starts(&text);
            let lines = u32::try_from(text.matches('\n').count()).unwrap() + 3;
            for line in 0..=lines {
                for col in 0..=widest_line(&text) + 2 {
                    prop_assert_eq!(
                        idx.offset(line, col),
                        clamped(&text, &starts, line, col),
                        "{:?} at {}:{}", text, line, col
                    );
                }
            }
        }

        /// Every character boundary maps back to the position that names it,
        /// and the start of a marked text, before its mark, is line 1, column 0.
        /// Bytes 1 and 2 of a leading mark panic (#1652), so are not checked.
        #[test]
        fn every_byte_names_its_position(text in text()) {
            let idx = LineIndex::new(&text);
            for (line, col, byte) in positions(&text) {
                prop_assert_eq!(idx.position(byte), (line, col), "{:?} at byte {}", text, byte);
            }
            prop_assert_eq!(idx.position(0), (1, 0), "{:?} at byte 0", text);
        }

        /// A leading byte-order mark moves the byte of every position on a
        /// line from 1 on three bytes and changes nothing else, out-of-range
        /// lines and columns included; line 0 is the text's start in both.
        #[test]
        fn a_byte_order_mark_moves_every_position_three_bytes(
            text in text().prop_filter("no leading mark", |t| !t.starts_with(MARK)),
        ) {
            let marked = format!("{MARK}{text}");
            let (plain, marked) = (LineIndex::new(&text), LineIndex::new(&marked));
            // Two lines past the last.
            let lines = u32::try_from(text.matches('\n').count()).unwrap() + 3;
            for col in 0..=widest_line(&text) + 2 {
                prop_assert_eq!(plain.offset(0, col), 0);
                prop_assert_eq!(marked.offset(0, col), 0);
                for line in 1..=lines {
                    prop_assert_eq!(marked.offset(line, col), plain.offset(line, col) + 3);
                }
            }
        }
    }

    /// The command that regenerates the `fcs_position_source` census's
    /// manifest.
    const REGENERATE: &str =
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-oracle-harness --lib fcs_position::";

    /// The texts each hostile source mutation is applied to: an empty one,
    /// one line with no end, Windows line ends, and a marked text of
    /// characters of every width with a lone carriage return.
    const HOSTILE_BASES: &[&str] = &["", "a", "a\r\nb\r\n", "\u{feff}é中\n🦀\rx"];

    /// How many columns from either end of a line are checked on every line.
    /// The index walks a line from its start for each position, so every
    /// column of the long-run dimension's line of tens of thousands of blanks
    /// would cost the square of its length.
    const EDGE: u32 = 64;

    /// The index against the models over `text`: every character boundary
    /// within [`EDGE`] columns of either end of its line maps to its position
    /// and back (bytes 1 and 2 of a leading mark aside, #1652), byte 0 is
    /// line 1, column 0, and line 0, the first two lines, the last two and
    /// the three past them clamp as documented at columns 0 to 2, two either
    /// side of the widest line's end, and `u32::MAX`.
    fn agrees_at_every_edge(text: &str) {
        let idx = LineIndex::new(text);
        let all = positions(text);
        let mut line_width = std::collections::HashMap::new();
        for &(line, col, _) in &all {
            line_width.insert(line, col);
        }
        for &(line, col, byte) in &all {
            if col < EDGE || col + EDGE > line_width[&line] {
                assert_eq!(idx.offset(line, col), byte, "{text:?} at {line}:{col}");
                assert_eq!(idx.position(byte), (line, col), "{text:?} at byte {byte}");
            }
        }
        assert_eq!(idx.position(0), (1, 0), "{text:?} at byte 0");
        let last = u32::try_from(text.matches('\n').count()).unwrap() + 1;
        let lines = std::collections::BTreeSet::from([
            0,
            1,
            2,
            last - 1,
            last,
            last + 1,
            last + 2,
            last + 3,
        ]);
        let widest = widest_line(text);
        let cols = std::collections::BTreeSet::from([
            0,
            1,
            2,
            widest.saturating_sub(2),
            widest.saturating_sub(1),
            widest,
            widest + 1,
            widest + 2,
            u32::MAX,
        ]);
        let starts = model_line_starts(text);
        for &line in &lines {
            for &col in &cols {
                assert_eq!(
                    idx.offset(line, col),
                    clamped(text, &starts, line, col),
                    "{text:?} at {line}:{col}"
                );
            }
        }
    }

    /// How many texts of [`text`]'s the generated pass of
    /// [`every_hostile_source_maps_as_the_models_do`] draws.
    const GENERATED_CASES: usize = 256;

    /// `base` with `mutation` applied, checked at every edge and recorded in
    /// `census` as a draw of `mutation`'s dimension, which is returned; or,
    /// when the mutation changes nothing or leaves no UTF-8 text, nothing.
    fn check_mutated(
        census: &crate::hostile::census::Census,
        base: &str,
        mutation: &crate::hostile::Entry<crate::hostile::source::Mutation>,
    ) -> Option<crate::hostile::Dimension> {
        if !mutation.value.varies(base) {
            return None;
        }
        let text = String::from_utf8(mutation.value.apply(base)).ok()?;
        agrees_at_every_edge(&text);
        census.reached(
            &std::collections::BTreeSet::from([mutation.dimension]),
            "agrees",
        );
        Some(mutation.dimension)
    }

    /// Every hostile source mutation of each base that changes it, and each
    /// base as it is, maps as the models say at every edge; and so do
    /// [`text`]'s texts, a hostile mutation applied to one in
    /// [`crate::hostile::RATE`]. `LineIndex` takes a `&str`, so a mutation
    /// that leaves no UTF-8 text has no value to hand it and is no draw; the
    /// not-text dimension reaches it through its NUL.
    #[test]
    fn every_hostile_source_maps_as_the_models_do() {
        use crate::hostile::{coverage, source};
        use proptest::strategy::ValueTree;
        use proptest::test_runner::TestRunner;
        let census = coverage::open(file!(), "fcs_position_source", &[]);
        for base in HOSTILE_BASES {
            agrees_at_every_edge(base);
            census.reached(&std::collections::BTreeSet::new(), "agrees");
            for entry in source::alphabet().entries() {
                check_mutated(&census, base, entry);
            }
        }
        let mut runner = TestRunner::deterministic();
        let mut mixed = std::collections::BTreeSet::new();
        for _ in 0..GENERATED_CASES {
            let base = text().new_tree(&mut runner).expect("a text").current();
            let entropy = runner.rng().next_u64();
            if let Some(entry) = source::alphabet().sample(entropy) {
                mixed.extend(check_mutated(&census, &base, entry));
            } else {
                agrees_at_every_edge(&base);
                census.reached(&std::collections::BTreeSet::new(), "agrees");
            }
        }
        // Not vacuous: the generated pass, not only the sweep over the fixed
        // texts, checked a mutation of every source dimension.
        let every: std::collections::BTreeSet<_> =
            crate::hostile::Kind::SourceText.dimensions().collect();
        assert_eq!(mixed, every, "the generated pass checked these dimensions");
        census.finish(REGENERATE);
    }
}
