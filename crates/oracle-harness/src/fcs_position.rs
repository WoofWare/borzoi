//! Convert between F# Compiler Service (FCS) positions and byte offsets
//! in a UTF-8 file.
//!
//! FCS numbers lines from 1 and counts UTF-16 code units from column 0.
//! If a file starts with a byte-order mark, FCS counts columns from the
//! first character after it. For example, in the following text the mark
//! takes three bytes and the crab takes four. The `x` starts at byte 7,
//! but FCS reports it at column 2.
//!
//! ```
//! use borzoi_oracle_harness::fcs_position::LineIndex;
//!
//! let index = LineIndex::new("\u{feff}🦀x\n");
//! assert_eq!(index.offset(1, 2), 7);
//! assert_eq!(index.position(7), (1, 2));
//! ```

/// The UTF-8 byte-order mark FCS strips before it counts columns.
const BOM: char = '\u{feff}';

/// Maps FCS positions to byte offsets in one source file and back.
pub struct LineIndex<'a> {
    source: &'a str,
    /// Byte offset of the start of each line, indexed from 1. The first
    /// line starts after any leading byte-order mark.
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    /// Index the original UTF-8 text, including any byte-order mark.
    /// Both `\n` and `\r\n` end a line. A lone `\r` does not.
    pub fn new(source: &'a str) -> Self {
        // The .NET decoder consumes a leading byte-order mark. Our lexer
        // keeps it as whitespace, so counting from byte 0 would shift
        // every position on the first line by one column.
        let line_one = if source.starts_with(BOM) {
            BOM.len_utf8()
        } else {
            0
        };
        let mut starts = vec![0, line_one];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Self { source, starts }
    }

    /// Returns the byte offset of an FCS position.
    ///
    /// Some FCS ranges end one line past the file. This function accepts
    /// out-of-range positions and returns a valid byte offset.
    ///
    /// * Line 0 maps to byte 0. Any line beyond the file maps to its end.
    /// * A column beyond a line maps to the start of the next line, or
    ///   to the end of the file if there is no next line.
    /// * A column between UTF-16 surrogates maps to the start of that
    ///   character.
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

    /// Returns the FCS line and column at a UTF-8 character boundary.
    /// Every byte of a leading byte-order mark maps to `(1, 0)`.
    ///
    /// # Panics
    ///
    /// Panics if `byte` is past the end of the text, falls inside any
    /// other character or yields a line or column that won't fit in `u32`.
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

    /// Compute the expected line, column and byte offset at each character
    /// boundary after any leading byte-order mark.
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

    /// Find the last character boundary that fits in `col` UTF-16 units,
    /// stopping at the next line. Use the line starts from [`model_line_starts`].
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
        fn fcs_positions_map_to_the_expected_byte_offsets(text in text()) {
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

        /// Check every character boundary, including byte zero. A separate
        /// test checks the interior bytes of a leading byte-order mark.
        #[test]
        fn character_boundaries_map_to_the_expected_positions(text in text()) {
            let idx = LineIndex::new(&text);
            for (line, col, byte) in positions(&text) {
                prop_assert_eq!(idx.position(byte), (line, col), "{:?} at byte {}", text, byte);
            }
            prop_assert_eq!(idx.position(0), (1, 0), "{:?} at byte 0", text);
        }

        /// A leading mark adds three bytes to every offset except those for
        /// line zero, including positions past the end of the text.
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

    /// Try each mutation on empty text, a line without a terminator, CRLF
    /// lines and a sample with a byte-order mark, mixed character widths
    /// and an isolated carriage return.
    const HOSTILE_BASES: &[&str] = &["", "a", "a\r\nb\r\n", "\u{feff}é中\n🦀\rx"];

    /// Number of columns to check at each end of a line.
    const EDGE: u32 = 64;

    /// Check both conversions near each line boundary. Also check that
    /// out-of-range lines and columns clamp as documented.
    fn check_line_boundaries(text: &str) {
        // LineIndex scans from the start of a line on every lookup.
        // Checking every column would make the long lines in this test
        // quadratic in their length.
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

    /// Number of random texts to check in addition to the fixed examples.
    const GENERATED_CASES: usize = 256;

    /// Check a mutation and record its dimension in the census. Return
    /// `None` if the text is unchanged or no longer valid UTF-8.
    fn check_mutated(
        census: &crate::hostile::census::Census,
        base: &str,
        mutation: &crate::hostile::Entry<crate::hostile::source::Mutation>,
    ) -> Option<crate::hostile::Dimension> {
        if !mutation.value.varies(base) {
            return None;
        }
        let text = String::from_utf8(mutation.value.apply(base)).ok()?;
        check_line_boundaries(&text);
        census.reached(
            &std::collections::BTreeSet::from([mutation.dimension]),
            "agrees",
        );
        Some(mutation.dimension)
    }

    /// Apply every source mutation to the fixed examples, then mix
    /// mutations into randomly generated texts. Invalid UTF-8 can't
    /// reach [`LineIndex`], but a NUL is valid and exercises the same
    /// category of test cases.
    #[test]
    fn line_index_matches_the_reference_on_hostile_source_text() {
        use crate::hostile::{coverage, source};
        use proptest::strategy::ValueTree;
        use proptest::test_runner::TestRunner;
        let census = coverage::open(file!(), "fcs_position_source", &[]);
        for base in HOSTILE_BASES {
            check_line_boundaries(base);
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
            if let Some(entry) = source::draw(entropy) {
                mixed.extend(check_mutated(&census, &base, entry));
            } else {
                check_line_boundaries(&base);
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
