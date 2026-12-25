//! Byte offset → LSP `Position` translation shared by every diagnostic
//! producer in the server. Lives in its own module so the lexer
//! diagnostics ([`crate::diagnostics`]) and the fsproj diagnostics
//! ([`crate::fsproj_diagnostics`]) agree on UTF-16 column counting and
//! newline handling — divergence would mean two diagnostic sources
//! pointing at different lines for the same byte offset.

use lsp_types::Position;

/// Byte offset → LSP `Position` (line, UTF-16 column).
///
/// All three forms LSP accepts as line breaks — `\n`, `\r`, and `\r\n` —
/// bump the line counter (and a `\r\n` pair counts as one break, not
/// two). This must agree with the F# lexer's own newline regex
/// (`\r\n|\n|\r`), otherwise diagnostics in CR-terminated files would
/// point at the wrong line. The same definition applies to the fsproj
/// parser's spans, since they index into the same source string.
///
/// If `offset` falls inside a multi-byte UTF-8 sequence, it's rounded
/// *up* to the next char boundary. Spans from the F# lexer and from
/// roxmltree are produced over `&str` and should already be
/// char-aligned, but we don't rely on it. The same snap-up applies if
/// `offset` falls between the `\r` and `\n` of a `\r\n` pair — we treat
/// the pair as one atomic line break, so a mid-pair offset is "inside"
/// a multi-byte structure in the same sense.
///
/// `offset` is clamped to `text.len()` if it exceeds it; callers that
/// would otherwise panic on an out-of-range span get the end-of-file
/// position instead.
pub fn offset_to_position(text: &str, offset: usize) -> Position {
    LineIndex::new(text).position(offset)
}

/// `offset` clamped to `text.len()`, then moved up to the next char boundary
/// and out of the middle of a `\r\n` pair: the snapping
/// [`offset_to_position`] documents.
fn snap(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset < text.len() && !text.is_char_boundary(offset) {
        offset += 1;
    }
    // Treat `\r\n` as one atomic line break: an offset that splits the pair
    // is also "inside" a multi-byte structure, just like mid-UTF-8. Snap up,
    // mirroring the boundary loop above. Keeps `position_to_offset` an exact
    // inverse for all char-boundary offsets.
    if offset > 0
        && offset < text.len()
        && text.as_bytes()[offset - 1] == b'\r'
        && text.as_bytes()[offset] == b'\n'
    {
        offset += 1;
    }
    offset
}

/// Whether a request's cursor can be at byte `offset` of `text`: whether some
/// LSP `Position` names it ([`position_to_offset`]). Those are the offsets
/// at most `text.len()`, on a char boundary and not between the `\r` and `\n`
/// of a pair: the ones [`offset_to_position`]'s snapping leaves where they
/// are.
pub fn is_cursor_offset(text: &str, offset: usize) -> bool {
    offset <= text.len() && snap(text, offset) == offset
}

/// [`offset_to_position`] for many offsets into one text.
///
/// Finding an offset's line means counting the line breaks before it, which
/// [`offset_to_position`] does by scanning the text from its start, so a
/// caller converting every occurrence in a file pays for the file once per
/// occurrence. The index records once where each line starts and how many
/// UTF-16 units precede every `STRIDE`th byte. It finds an offset's line by
/// binary search and its column by scanning under two strides, however long
/// the line. It answers exactly what [`offset_to_position`] does, snapping
/// included.
pub struct LineIndex<'a> {
    text: &'a str,
    /// The UTF-16 units of the characters that start before each multiple of
    /// [`STRIDE`] bytes, from `0` up to at most the text's length.
    units_before_stride: Vec<usize>,
    /// The byte offset each line starts at, ascending: `0`, then the offset
    /// just past every line break (`\n`, a lone `\r`, or a `\r\n` pair).
    line_starts: Vec<usize>,
}

/// How many bytes apart [`LineIndex`] records its UTF-16 counts.
const STRIDE: usize = 64;

/// The UTF-16 units of the characters whose first byte is in `bytes`, a piece
/// of UTF-8 text cut anywhere: none for a continuation byte (`10xxxxxx`), two
/// for the first byte of a four-byte character (`11110xxx`), else one.
fn utf16_units(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .map(|&byte| usize::from(byte & 0xC0 != 0x80) + usize::from(byte >= 0xF0))
        .sum()
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> LineIndex<'a> {
        #[cfg(test)]
        BUILT.set(BUILT.get() + 1);
        let bytes = text.as_bytes();
        let mut line_starts = vec![0];
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                    i += 2;
                    line_starts.push(i);
                }
                b'\r' | b'\n' => {
                    i += 1;
                    line_starts.push(i);
                }
                _ => i += 1,
            }
        }
        let mut units = 0;
        let mut units_before_stride = vec![0];
        for stride in bytes.as_chunks::<STRIDE>().0 {
            units += utf16_units(stride);
            units_before_stride.push(units);
        }
        LineIndex {
            text,
            units_before_stride,
            line_starts,
        }
    }

    /// The UTF-16 units of the text before byte `offset`, a char boundary.
    fn units_before(&self, offset: usize) -> usize {
        debug_assert!(self.text.is_char_boundary(offset));
        let stride = offset / STRIDE;
        let rest = &self.text.as_bytes()[stride * STRIDE..offset];
        #[cfg(test)]
        crate::work::Search::Column.add(rest.len());
        self.units_before_stride[stride] + utf16_units(rest)
    }

    /// Byte `offset` of the indexed text as an LSP `Position`, as
    /// [`offset_to_position`] computes it.
    pub fn position(&self, offset: usize) -> Position {
        let offset = snap(self.text, offset);
        // `line_starts[0] == 0 <= offset`, so the count is at least 1.
        let line = self.line_starts.partition_point(|&start| start <= offset) - 1;
        let start = self.line_starts[line];
        // `offset` is short of the next line's start and not inside a `\r\n`
        // pair, so no line break lies between the two.
        let character = self.units_before(offset) - self.units_before(start);
        Position {
            line: u32::try_from(line).expect("more than u32::MAX lines"),
            character: u32::try_from(character).expect("a line of more than u32::MAX units"),
        }
    }
}

#[cfg(test)]
std::thread_local! {
    /// How many [`LineIndex`]es this thread has built.
    static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
impl LineIndex<'_> {
    /// How many indexes `run` builds on this thread, and its answer. Each
    /// costs a scan of its whole text.
    pub(crate) fn built_by<T>(run: impl FnOnce() -> T) -> (usize, T) {
        let before = BUILT.get();
        let answer = run();
        (BUILT.get() - before, answer)
    }
}

/// LSP [`Position`] (line, UTF-16 column) → byte offset.
///
/// The exact inverse of [`offset_to_position`] for any in-range position: same
/// `\n` / `\r` / `\r\n` line-break convention (a `\r\n` pair counts as one
/// break, not two), same UTF-16 surrogate handling for characters above the
/// BMP.
///
/// Clamping rules — both required by the LSP spec, where clients are free to
/// send positions past EOL/EOF and the server must not panic:
///
/// - `line` beyond the last line clamps to the end of the input.
/// - `character` beyond the line's UTF-16 length clamps to the line's EOL
///   byte (the position of the line break, or the end of the input on the
///   last line). It does NOT wrap to the next line.
///
/// If a character lands mid-surrogate (a `character` value that bisects a
/// supplementary-plane character's surrogate pair), the offset rounds *up*
/// to the next char boundary so the returned offset is always char-aligned.
pub fn position_to_offset(text: &str, pos: Position) -> usize {
    let mut line: u32 = 0;
    let mut byte: usize = 0;
    let bytes = text.as_bytes();

    // Walk to the start of the target line, treating `\n`, `\r`, and `\r\n`
    // as line terminators (mirroring `offset_to_position`).
    while line < pos.line && byte < bytes.len() {
        match bytes[byte] {
            b'\r' => {
                byte += 1;
                if byte < bytes.len() && bytes[byte] == b'\n' {
                    byte += 1;
                }
                line += 1;
            }
            b'\n' => {
                byte += 1;
                line += 1;
            }
            _ => byte += 1,
        }
    }
    // `line` past the last line: clamp to EOF.
    if line < pos.line {
        return bytes.len();
    }

    // Consume `pos.character` UTF-16 code units, stopping at the line's EOL
    // (the `\r` or `\n` that terminates it) — never wrapping onto the next
    // line, per LSP convention.
    let mut remaining = pos.character;
    while remaining > 0 && byte < bytes.len() {
        let b = bytes[byte];
        if b == b'\r' || b == b'\n' {
            break;
        }
        // Decode one UTF-8 code point starting at `byte`. `text[byte..]` is
        // guaranteed char-aligned because we only ever advance by whole code
        // points or whole line breaks.
        let ch = text[byte..]
            .chars()
            .next()
            .expect("non-empty slice yields a char");
        let units = ch.len_utf16() as u32;
        if remaining < units {
            // Mid-surrogate: round up to the next char boundary.
            byte += ch.len_utf8();
            return byte;
        }
        remaining -= units;
        byte += ch.len_utf8();
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_code_units() {
        // `À` is 1 char / 2 UTF-8 bytes / 1 UTF-16 unit.
        // `🦀` is 1 char / 4 UTF-8 bytes / 2 UTF-16 units (surrogate pair).
        // Byte 6 ('X') sits after `À🦀`, i.e. at UTF-16 column 3.
        let src = "À🦀X";
        assert_eq!(
            offset_to_position(src, 6),
            Position {
                line: 0,
                character: 3,
            }
        );
    }

    #[test]
    fn newline_counting() {
        // `\r\n` is one newline for line-counting purposes too.
        assert_eq!(
            offset_to_position("a\nb\nc", 4),
            Position {
                line: 2,
                character: 0
            }
        );
        assert_eq!(
            offset_to_position("a\r\nb", 3),
            Position {
                line: 1,
                character: 0
            }
        );
        assert_eq!(
            offset_to_position("a\nbc", 4),
            Position {
                line: 1,
                character: 2
            }
        );
    }

    #[test]
    fn lone_carriage_return_breaks_line() {
        // Lex.fsl accepts `\r` alone as a line terminator; LSP positions
        // must agree, or diagnostics in CR-terminated files land on the
        // previous line with an inflated UTF-16 column.
        assert_eq!(
            offset_to_position("a\rb", 2),
            Position {
                line: 1,
                character: 0
            }
        );
        assert_eq!(
            offset_to_position("a\rb", 3),
            Position {
                line: 1,
                character: 1
            }
        );
        // Two lone CRs, then a body.
        assert_eq!(
            offset_to_position("a\r\rxy", 4),
            Position {
                line: 2,
                character: 1
            }
        );
    }

    #[test]
    fn clamps_past_eof() {
        let p = offset_to_position("abc", 100);
        assert_eq!(
            p,
            Position {
                line: 0,
                character: 3
            }
        );
    }

    #[test]
    fn rounds_inside_crlf() {
        // A byte offset between `\r` and `\n` is treated as the same atomic
        // position as the end of the line break — it snaps up to byte 2 so
        // `position_to_offset` is a true inverse.
        assert_eq!(
            offset_to_position("\r\n", 1),
            Position {
                line: 1,
                character: 0
            }
        );
        assert_eq!(
            offset_to_position("a\r\nbc", 2),
            Position {
                line: 1,
                character: 0
            }
        );
    }

    #[test]
    fn rounds_inside_multibyte() {
        // 'À' = bytes [0xC3, 0x80]; offset 1 is mid-sequence and should snap up to 2.
        let src = "Àb";
        assert_eq!(
            offset_to_position(src, 1),
            Position {
                line: 0,
                character: 1
            }
        );
    }

    // ---- position_to_offset ----

    #[test]
    fn position_to_offset_basics() {
        assert_eq!(
            position_to_offset(
                "abc",
                Position {
                    line: 0,
                    character: 2
                }
            ),
            2
        );
        assert_eq!(
            position_to_offset(
                "a\nbc",
                Position {
                    line: 1,
                    character: 2
                }
            ),
            4
        );
        // `\r\n` is one break.
        assert_eq!(
            position_to_offset(
                "a\r\nbc",
                Position {
                    line: 1,
                    character: 1
                }
            ),
            4
        );
        // Lone `\r` is a break too (mirrors `offset_to_position`).
        assert_eq!(
            position_to_offset(
                "a\rbc",
                Position {
                    line: 1,
                    character: 1
                }
            ),
            3
        );
    }

    #[test]
    fn position_to_offset_clamps_line_past_eof() {
        assert_eq!(
            position_to_offset(
                "abc",
                Position {
                    line: 5,
                    character: 0
                }
            ),
            3
        );
    }

    #[test]
    fn position_to_offset_clamps_character_to_eol_no_wrap() {
        // Past end of line 0, but does NOT wrap onto line 1: clamps at the
        // `\n` byte (offset 3), not at `b` (offset 4).
        assert_eq!(
            position_to_offset(
                "abc\nde",
                Position {
                    line: 0,
                    character: 50
                }
            ),
            3
        );
        // Last line has no trailing break: clamp to EOF.
        assert_eq!(
            position_to_offset(
                "abc",
                Position {
                    line: 0,
                    character: 50
                }
            ),
            3
        );
    }

    #[test]
    fn position_to_offset_utf16_surrogate_pair() {
        // `🦀` is 1 char / 4 UTF-8 bytes / 2 UTF-16 units. A `character` of 2
        // (the position *after* the crab) sits at byte 4.
        let src = "🦀X";
        assert_eq!(
            position_to_offset(
                src,
                Position {
                    line: 0,
                    character: 2
                }
            ),
            4
        );
        // `character: 1` lands mid-surrogate; round up to the next char
        // boundary (the start of `X`).
        assert_eq!(
            position_to_offset(
                src,
                Position {
                    line: 0,
                    character: 1
                }
            ),
            4
        );
    }

    /// The reference [`LineIndex::position`] is held to: walk the text from its
    /// start, counting line breaks and the UTF-16 width of every character
    /// since the last one, after the same snapping of `offset`.
    fn scanned_position(text: &str, offset: usize) -> Position {
        let offset = snap(text, offset);
        let mut line: u32 = 0;
        let mut character: u32 = 0;
        let mut chars = text[..offset].chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    line += 1;
                    character = 0;
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                }
                '\n' => {
                    line += 1;
                    character = 0;
                }
                _ => character += c.len_utf16() as u32,
            }
        }
        Position { line, character }
    }

    /// Strings over the characters that move a position differently: ASCII,
    /// both line-break bytes (so `\r\n` pairs, lone `\r`s and runs of breaks
    /// all occur), and characters of two, three and four UTF-8 bytes, the last
    /// two UTF-16 units wide.
    fn position_text() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        proptest::collection::vec(
            prop_oneof![
                Just('a'),
                Just('\n'),
                Just('\r'),
                Just('À'),
                Just('€'),
                Just('🦀')
            ],
            0..48,
        )
        .prop_map(|chars| chars.into_iter().collect())
    }

    /// Lines longer than [`position_text`]'s, so that an offset's column is
    /// counted across many characters of every width.
    fn long_line_text() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        proptest::collection::vec(
            prop_oneof![
                8 => Just("a"),
                8 => Just("À"),
                8 => Just("€"),
                8 => Just("🦀"),
                1 => Just("\r\n"),
                1 => Just("\n"),
                1 => Just("\r"),
            ],
            0..200,
        )
        .prop_map(|tokens| tokens.concat())
    }

    /// Finding a column takes a bounded number of steps, however far along its
    /// line the offset is.
    #[test]
    fn a_column_costs_the_same_anywhere_on_its_line() {
        let text = "aÀ€🦀".repeat(10_000);
        let index = LineIndex::new(&text);
        for offset in [text.len() / 2, text.len()] {
            let (steps, _) = crate::work::Search::Column.steps_of(|| index.position(offset));
            assert!(
                (1..=256).contains(&steps),
                "{steps} steps for offset {offset}"
            );
        }
    }

    #[test]
    fn line_index_of_empty_text() {
        let index = LineIndex::new("");
        assert_eq!(index.position(0), Position::new(0, 0));
        assert_eq!(index.position(7), Position::new(0, 0));
    }

    proptest::proptest! {
        /// Every byte offset, including those inside a multi-byte character or
        /// a `\r\n` pair and those past the end, lands where a scan of the text
        /// from its start puts it.
        #[test]
        fn line_index_agrees_with_a_scan_from_the_start(text in position_text()) {
            let index = LineIndex::new(&text);
            for offset in 0..=text.len() + 2 {
                proptest::prop_assert_eq!(
                    index.position(offset),
                    scanned_position(&text, offset),
                    "offset {} of {:?}", offset, text
                );
            }
        }

        /// The same on long lines.
        #[test]
        fn line_index_agrees_with_a_scan_on_long_lines(text in long_line_text()) {
            let index = LineIndex::new(&text);
            for offset in 0..=text.len() + 2 {
                proptest::prop_assert_eq!(
                    index.position(offset),
                    scanned_position(&text, offset),
                    "offset {} of {:?}", offset, text
                );
            }
        }

        /// A cursor offset is exactly one a `Position` round-trips to: every
        /// byte some `Position` names is one, and no other byte (inside a
        /// multi-byte character or a `\r\n` pair, or past the end) is.
        #[test]
        fn cursor_offsets_are_the_offsets_a_position_names(text in position_text()) {
            for offset in 0..=text.len() + 2 {
                proptest::prop_assert_eq!(
                    is_cursor_offset(&text, offset),
                    position_to_offset(&text, offset_to_position(&text, offset)) == offset,
                    "offset {} of {:?}", offset, text
                );
            }
        }

        /// Round-trip: for any in-range byte offset, going to a Position and
        /// back lands on the same offset. The interesting case (covered by
        /// the generator's mix of newline styles and multibyte chars) is that
        /// the offset and Position encodings agree under `\r\n`, lone `\r`,
        /// and `\n` line breaks plus UTF-16 surrogate pairs.
        #[test]
        fn offset_round_trips_through_position(
            (text, offset) in text_and_offset(),
        ) {
            let pos = offset_to_position(&text, offset);
            let back = position_to_offset(&text, pos);
            proptest::prop_assert_eq!(back, offset);
        }

        /// The other direction: a `Position` obtained from a valid offset
        /// round-trips to that offset. We don't claim this for arbitrary
        /// `Position`s (out-of-range ones get clamped), only for ones we
        /// know correspond to a real byte boundary.
        #[test]
        fn position_round_trips_through_offset(
            (text, offset) in text_and_offset(),
        ) {
            let pos = offset_to_position(&text, offset);
            let off2 = position_to_offset(&text, pos);
            proptest::prop_assert_eq!(offset_to_position(&text, off2), pos);
        }
    }

    /// A generator pairing a small string (mixing line breaks and multi-byte
    /// chars) with a char-boundary byte offset into it.
    fn text_and_offset() -> impl proptest::strategy::Strategy<Value = (String, usize)> {
        use proptest::prelude::*;
        // Pick from a varied alphabet: ASCII, lone-CR, LF, CRLF as a unit,
        // 2-byte (`À`) and 4-byte (`🦀`) characters. The CRLF is generated
        // as one token so the proptest doesn't have to find it by chance.
        let token = prop_oneof![
            Just("a".to_string()),
            Just("À".to_string()),
            Just("🦀".to_string()),
            Just("\n".to_string()),
            Just("\r".to_string()),
            Just("\r\n".to_string()),
        ];
        proptest::collection::vec(token, 0..16).prop_flat_map(|tokens| {
            let text: String = tokens.concat();
            // Compute char-boundary offsets, also skipping offsets that bisect
            // a `\r\n` pair (we treat the pair as one atomic unit, like a
            // multi-byte UTF-8 sequence, so it has no addressable interior).
            let bytes = text.as_bytes().to_vec();
            let boundaries: Vec<usize> = (0..=text.len())
                .filter(|&i| text.is_char_boundary(i))
                .filter(|&i| {
                    !(i > 0 && i < bytes.len() && bytes[i - 1] == b'\r' && bytes[i] == b'\n')
                })
                .collect();
            let bidx = 0usize..boundaries.len();
            (Just(text), bidx.prop_map(move |i| boundaries[i]))
        })
    }
}
