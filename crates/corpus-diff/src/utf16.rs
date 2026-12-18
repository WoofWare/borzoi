//! LSP positions (line, UTF-16 code unit) computed **independently** of the
//! LSP's own conversion (`borzoi::position`).
//!
//! The handler differential ([`crate::handler_diff`]) asks the real request
//! handlers questions at positions computed here and reads their answers back
//! through here. If it used the LSP's helpers instead, a bug in them would move
//! both sides of the comparison together and pass. So this is written to be
//! obviously correct rather than fast: a line is found by scanning for its
//! breaks, and a column is `str::encode_utf16` over the line's prefix.
//!
//! Line breaks are `\r\n`, `\n` and `\r`, the three the LSP specification
//! names.

/// The byte offset at which each line starts, the first always `0`.
pub fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                starts.push(i + 2);
                i += 2;
            }
            b'\r' | b'\n' => {
                starts.push(i + 1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    starts
}

/// The byte range of line `line`'s content, its break excluded.
fn line_content(text: &str, starts: &[usize], line: usize) -> Option<(usize, usize)> {
    let start = *starts.get(line)?;
    let end = match starts.get(line + 1) {
        Some(&next) => {
            let bytes = text.as_bytes();
            if next >= 2 && bytes[next - 2] == b'\r' && bytes[next - 1] == b'\n' {
                next - 2
            } else {
                next - 1
            }
        }
        None => text.len(),
    };
    Some((start, end))
}

/// The LSP position of byte `offset`, or `None` if `offset` is not a position
/// at all: past the end, inside a UTF-8 sequence, or inside a line break.
pub fn position_of(text: &str, starts: &[usize], offset: usize) -> Option<(u32, u32)> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    let line = starts.partition_point(|&start| start <= offset) - 1;
    let (start, end) = line_content(text, starts, line)?;
    if offset > end {
        return None;
    }
    let column = text[start..offset].encode_utf16().count();
    Some((u32::try_from(line).ok()?, u32::try_from(column).ok()?))
}

/// The byte offset of LSP position `(line, column)`, or `None` if it names no
/// byte: a line past the end, a column past the line's end, or a column that
/// splits a surrogate pair.
pub fn offset_of(text: &str, starts: &[usize], line: u32, column: u32) -> Option<usize> {
    let (start, end) = line_content(text, starts, usize::try_from(line).ok()?)?;
    let column = usize::try_from(column).ok()?;
    let mut units = 0;
    for (index, ch) in text[start..end].char_indices() {
        if units == column {
            return Some(start + index);
        }
        units += ch.len_utf16();
        if units > column {
            return None;
        }
    }
    (units == column).then_some(end)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// The reference: the text walked one character at a time, a line and a
    /// column kept as it goes. Its line starts, and the position of every byte
    /// offset that has one: each character's start, and the end of the text.
    /// A `\r\n` is one break, so the byte between its two characters has none.
    fn reference(text: &str) -> (Vec<usize>, BTreeMap<usize, (u32, u32)>) {
        let mut starts = vec![0];
        let mut positions = BTreeMap::new();
        let (mut line, mut column) = (0u32, 0u32);
        let mut chars = text.char_indices().peekable();
        while let Some((at, ch)) = chars.next() {
            positions.insert(at, (line, column));
            match ch {
                '\r' if chars.peek().map(|&(_, next)| next) == Some('\n') => {
                    chars.next();
                    starts.push(at + 2);
                    (line, column) = (line + 1, 0);
                }
                '\r' | '\n' => {
                    starts.push(at + 1);
                    (line, column) = (line + 1, 0);
                }
                _ => column += u32::try_from(ch.len_utf16()).expect("one or two units"),
            }
        }
        positions.insert(text.len(), (line, column));
        (starts, positions)
    }

    /// `line_starts`, `position_of` and `offset_of` agree with [`reference`]
    /// on `text`: at every byte offset up to two past the end, and at every
    /// position up to two lines past the last and two columns past the
    /// longest line.
    fn agrees_with_reference(text: &str) -> Result<(), String> {
        let (want_starts, positions) = reference(text);
        let starts = line_starts(text);
        if starts != want_starts {
            return Err(format!(
                "{text:?}: line starts {starts:?}, want {want_starts:?}"
            ));
        }
        for offset in 0..=text.len() + 2 {
            let got = position_of(text, &starts, offset);
            let want = positions.get(&offset).copied();
            if got != want {
                return Err(format!(
                    "{text:?}: position_of({offset}) = {got:?}, want {want:?}"
                ));
            }
        }
        let offsets: BTreeMap<(u32, u32), usize> = positions
            .iter()
            .map(|(&offset, &position)| (position, offset))
            .collect();
        assert_eq!(
            offsets.len(),
            positions.len(),
            "{text:?}: two offsets share a position"
        );
        let lines = u32::try_from(want_starts.len()).expect("few lines");
        let columns = positions
            .values()
            .map(|&(_, column)| column)
            .max()
            .unwrap_or(0);
        for line in 0..lines + 2 {
            for column in 0..columns + 3 {
                let got = offset_of(text, &starts, line, column);
                let want = offsets.get(&(line, column)).copied();
                if got != want {
                    return Err(format!(
                        "{text:?}: offset_of({line}, {column}) = {got:?}, want {want:?}"
                    ));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn columns_count_utf16_code_units() {
        // `é` is 2 bytes and 1 unit; `🦀` is 4 bytes and 2 units.
        let text = "aé🦀b\r\nx\ry\nz";
        let starts = line_starts(text);
        assert_eq!(starts, vec![0, 10, 12, 14]);
        assert_eq!(position_of(text, &starts, 0), Some((0, 0)));
        assert_eq!(position_of(text, &starts, 1), Some((0, 1)));
        assert_eq!(position_of(text, &starts, 3), Some((0, 2)));
        assert_eq!(position_of(text, &starts, 7), Some((0, 4)));
        assert_eq!(position_of(text, &starts, 8), Some((0, 5)));
        // Inside `é`, inside `🦀`, and between `\r` and `\n`.
        assert_eq!(position_of(text, &starts, 2), None);
        assert_eq!(position_of(text, &starts, 5), None);
        assert_eq!(position_of(text, &starts, 9), None);
        assert_eq!(position_of(text, &starts, 10), Some((1, 0)));
        assert_eq!(position_of(text, &starts, 12), Some((2, 0)));
        assert_eq!(position_of(text, &starts, 15), Some((3, 1)));

        assert_eq!(offset_of(text, &starts, 0, 2), Some(3));
        assert_eq!(offset_of(text, &starts, 0, 4), Some(7));
        assert_eq!(offset_of(text, &starts, 0, 5), Some(8));
        // Splitting the surrogate pair, and past the line's end.
        assert_eq!(offset_of(text, &starts, 0, 3), None);
        assert_eq!(offset_of(text, &starts, 0, 6), None);
        assert_eq!(offset_of(text, &starts, 1, 1), Some(11));
        assert_eq!(offset_of(text, &starts, 4, 0), None);
    }

    /// The texts where a break's bytes sit at the edges of the text or next to
    /// another break: the cases the generated texts reach only by chance.
    #[test]
    fn breaks_at_the_edges_agree_with_the_reference() {
        for text in [
            "", "\r", "\n", "\r\n", "\n\r", "\r\r", "\n\n", "\r\n\r\n", "\r\r\n", "\n\r\n", "a\r",
            "a\r\n", "\r\na", "\ra", "🦀\r\n", "\r\n🦀",
        ] {
            agrees_with_reference(text).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    proptest::proptest! {
        /// Every byte that is a position comes back from its position.
        #[test]
        fn a_position_names_the_byte_it_came_from(
            pieces in proptest::collection::vec(
                proptest::sample::select(vec!["a", "é", "中", "🦀", "\n", "\r", "\r\n"]),
                0..24,
            ),
        ) {
            let text: String = pieces.concat();
            let starts = line_starts(&text);
            for offset in 0..=text.len() {
                if let Some((line, column)) = position_of(&text, &starts, offset) {
                    proptest::prop_assert_eq!(
                        offset_of(&text, &starts, line, column),
                        Some(offset)
                    );
                }
            }
        }

        /// Every byte offset has the position the reference walk gives it, or
        /// none where the walk gives none; every position names the byte the
        /// walk put there, or none; and the line starts are the walk's.
        #[test]
        fn positions_agree_with_a_character_walk(
            pieces in proptest::collection::vec(
                proptest::sample::select(vec!["a", "é", "中", "🦀", "\n", "\r", "\r\n"]),
                0..24,
            ),
        ) {
            let text: String = pieces.concat();
            if let Err(e) = agrees_with_reference(&text) {
                return Err(proptest::test_runner::TestCaseError::fail(e));
            }
        }
    }
}
