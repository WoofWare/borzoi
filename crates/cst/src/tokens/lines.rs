//! Convert between UTF-8 byte offsets and F# line and column numbers.

/// A position in the source as the F# compiler counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinePos {
    /// One-based line number.
    pub line: u32,
    /// Zero-based column in UTF-16 code units. For example, `é` occupies
    /// one column and `𝔸` occupies two.
    pub col: u32,
}

/// Convert between byte offsets and [`LinePos`] values for one file.
/// Use [`Self::byte_offset`] to look up any position and [`Self::cursor`]
/// to convert a sequence of offsets in ascending order.
///
/// ```
/// use borzoi_cst::tokens::{LinePos, LineStarts};
///
/// let lines = LineStarts::new("é𝔸\nend");
/// let after_letters = LinePos { line: 1, col: 3 };
/// assert_eq!(lines.byte_offset(after_letters), 6);
/// let mut cursor = lines.cursor();
/// assert_eq!(cursor.advance_to(6), after_letters);
/// assert_eq!(cursor.advance_to(7), LinePos { line: 2, col: 0 });
/// ```
///
/// Each `\n` starts a new line, even in a comment, string or inactive
/// branch. A lone `\r` doesn't. Columns on the first line start after
/// any UTF-8 byte order mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineStarts<'s> {
    /// The source, read for [`Self::byte_offset`].
    source: &'s str,
    /// `starts[i]` is line `i + 1`'s first byte: past a file-start BOM for
    /// line 1, else one past a `\n`. Strictly ascending, and never empty.
    starts: Vec<u32>,
    /// Every non-ASCII character, in source order: its first byte, and the
    /// bytes its UTF-8 spends beyond its UTF-16 code units, summed over it and
    /// every non-ASCII character before it. A column is then the bytes from
    /// the line's start less the excess between there and the offset, and an
    /// ASCII source, the common case, leaves this empty.
    wide: Vec<(u32, u32)>,
}

/// [`LineStarts::wide`] of the UTF-8 `bytes`. A non-ASCII character starts at
/// a lead byte (`0xC0` and up); a two-byte one spends one byte beyond its one
/// UTF-16 unit, a three-byte one two, and a four-byte one, two units, two.
/// Found as [`LineStarts::new`] finds `\n`s: a chunk's lead bytes as a bit
/// mask, then one push per set bit.
fn wide_chars(bytes: &[u8]) -> Vec<(u32, u32)> {
    const CHUNK: usize = 32;
    let mut wide = Vec::new();
    let mut excess = 0u32;
    let mut push = |at: u32, lead: u8| {
        excess += if lead < 0xE0 { 1 } else { 2 };
        wide.push((at, excess));
    };
    let (chunks, tail) = bytes.as_chunks::<CHUNK>();
    let mut base = 0u32;
    for chunk in chunks {
        let mut mask = 0u32;
        for (j, &b) in chunk.iter().enumerate() {
            mask |= u32::from(b >= 0xC0) << j;
        }
        while mask != 0 {
            let j = mask.trailing_zeros();
            push(base + j, chunk[j as usize]);
            mask &= mask - 1;
        }
        base += CHUNK as u32;
    }
    for (j, &b) in tail.iter().enumerate() {
        if b >= 0xC0 {
            push(base + j as u32, b);
        }
    }
    wide
}

impl<'s> LineStarts<'s> {
    /// Index the lines of `source`.
    ///
    /// # Panics
    ///
    /// Panics if the source is 4 GiB or larger.
    pub fn new(source: &'s str) -> Self {
        assert!(
            u32::try_from(source.len()).is_ok(),
            "a source is shorter than 4 GiB"
        );
        let first = if source.starts_with('\u{FEFF}') {
            '\u{FEFF}'.len_utf8() as u32
        } else {
            0
        };
        let mut starts = vec![first];
        // A chunk's `\n`s as a bit mask, which the compiler vectorises, then
        // one push per set bit: most chunks hold no `\n`, and those cost a
        // compare of the whole chunk. In range: every index is below the
        // source's length.
        const CHUNK: usize = 32;
        let (chunks, tail) = source.as_bytes().as_chunks::<CHUNK>();
        let mut base = 0u32;
        for chunk in chunks {
            let mut mask = 0u32;
            for (j, &b) in chunk.iter().enumerate() {
                mask |= u32::from(b == b'\n') << j;
            }
            while mask != 0 {
                starts.push(base + mask.trailing_zeros() + 1);
                mask &= mask - 1;
            }
            base += CHUNK as u32;
        }
        for (j, &b) in tail.iter().enumerate() {
            if b == b'\n' {
                starts.push(base + j as u32 + 1);
            }
        }
        let wide = if source.is_ascii() {
            Vec::new()
        } else {
            wide_chars(source.as_bytes())
        };
        LineStarts {
            source,
            starts,
            wide,
        }
    }

    /// Number of lines, including an empty last line if the text ends in `\n`.
    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Byte offset of the start of `line`, counting from line 1.
    ///
    /// # Panics
    ///
    /// Panics for line 0 or a line past the end of the file.
    pub fn line_start(&self, line: u32) -> usize {
        match (line as usize)
            .checked_sub(1)
            .and_then(|i| self.starts.get(i))
        {
            Some(&start) => start as usize,
            None => panic!("a {}-line source has no line {line}", self.starts.len()),
        }
    }

    /// Return the UTF-8 byte offset of a position in this file. If the file
    /// starts with a byte order mark, line 1 column 0 maps to the byte after it.
    ///
    /// # Panics
    ///
    /// Panics if the line doesn't exist, the column falls past its end
    /// or the column falls inside a UTF-16 surrogate pair.
    pub fn byte_offset(&self, pos: LinePos) -> usize {
        let start = self.line_start(pos.line);
        let line_end = self
            .starts
            .get(pos.line as usize)
            .map_or(self.source.len(), |&next| next as usize - 1);
        // Each non-ASCII character before the position contributes
        // extra UTF-8 bytes. Moving past one can bring another into range.
        let mut wide = self.wide.partition_point(|&(at, _)| (at as usize) < start);
        let base = wide.checked_sub(1).map_or(0, |i| self.wide[i].1);
        let mut offset = start + pos.col as usize;
        while let Some(&(at, excess)) = self.wide.get(wide)
            && (at as usize) < offset
        {
            offset = start + pos.col as usize + (excess - base) as usize;
            wide += 1;
        }
        assert!(offset <= line_end, "{pos:?} is past the end of its line");
        assert!(
            self.source.is_char_boundary(offset),
            "{pos:?} ends inside a surrogate pair"
        );
        offset
    }

    /// A cursor at the start of the source.
    pub fn cursor(&self) -> LineCursor<'_> {
        // Line 1 starts past a file-start BOM, whose excess is then the only
        // one before it.
        let line_excess = match self.wide.first() {
            Some(&(at, excess)) if at < self.starts[0] => excess,
            _ => 0,
        };
        LineCursor {
            table: self,
            line: 0,
            last: 0,
            wide: 0,
            excess: 0,
            line_excess,
        }
    }
}

/// Convert byte offsets to [`LinePos`] in ascending order. Start a new
/// cursor with [`LineStarts::cursor`] to revisit an earlier offset.
#[derive(Debug, Clone)]
pub struct LineCursor<'a> {
    table: &'a LineStarts<'a>,
    /// The 0-based index of the line holding `last`.
    line: usize,
    /// The offset of the last [`Self::advance_to`].
    last: u32,
    /// How many non-ASCII characters start before `last`.
    wide: usize,
    /// The excess (see [`LineStarts::wide`]) of those characters.
    excess: u32,
    /// The excess of the non-ASCII characters before `line`'s start.
    line_excess: u32,
}

impl<'a> LineCursor<'a> {
    /// Move to a UTF-8 character boundary and return its position. The
    /// offsets before and after an initial byte order mark both give column 0.
    ///
    /// # Panics
    ///
    /// Panics if the offset goes backwards or past the end of the file.
    /// Debug builds also check that it lies on a character boundary.
    pub fn advance_to(&mut self, offset: usize) -> LinePos {
        let source = self.table.source;
        assert!(
            offset <= source.len(),
            "byte {offset} is past the end of a {}-byte source",
            source.len()
        );
        debug_assert!(
            source.is_char_boundary(offset),
            "byte {offset} is inside a character"
        );
        // In range: checked above.
        let offset = offset as u32;
        assert!(
            offset >= self.last,
            "the cursor only moves forward: byte {offset} after byte {}",
            self.last
        );
        let starts = &self.table.starts;
        while starts
            .get(self.line + 1)
            .is_some_and(|&next| next <= offset)
        {
            self.line += 1;
            self.advance_past_non_ascii(starts[self.line]);
            self.line_excess = self.excess;
        }
        self.advance_past_non_ascii(offset);
        self.last = offset;
        // Only line 1 of a source with a file-start BOM starts past an
        // offset the cursor can reach (offset 0), whose column is 0.
        let start = starts[self.line];
        let col = if offset <= start {
            0
        } else {
            offset - start - (self.excess - self.line_excess)
        };
        LinePos {
            // In range: there are at most one more lines than the source has
            // bytes.
            line: self.line as u32 + 1,
            col,
        }
    }

    /// Account for non-ASCII characters that start before `offset`.
    fn advance_past_non_ascii(&mut self, offset: u32) {
        while let Some(&(at, excess)) = self.table.wide.get(self.wide)
            && at < offset
        {
            self.excess = excess;
            self.wide += 1;
        }
    }

    /// The table the cursor walks.
    pub fn table(&self) -> &'a LineStarts<'a> {
        self.table
    }
}
