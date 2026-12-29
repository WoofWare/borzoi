//! Convert between UTF-8 byte offsets and LSP positions.
//!
//! Both lines and columns start at zero. A column counts UTF-16 code units.
//! For example, the crab in `"a🦀b"` takes four bytes and two UTF-16 units.
//!
//! ```
//! use borzoi_corpus_diff::utf16::{line_starts, offset_of, position_of};
//!
//! let text = "a🦀b";
//! let starts = line_starts(text);
//! assert_eq!(position_of(text, &starts, 5), Some((0, 3))); // the b
//! assert_eq!(offset_of(text, &starts, 0, 3), Some(5));
//! assert_eq!(offset_of(text, &starts, 0, 2), None); // inside the crab
//! ```
//!
//! [Handler tests](crate::handler_diff) use these conversions independently
//! of the server. Otherwise the same bug could affect the request and the
//! expected reply, and the test would pass.

/// Return the byte offset where each line starts. Even an empty file
/// has a line starting at byte zero. Each `\r\n`, `\r` or `\n` starts another line.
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

/// Return the byte range of the line, excluding its line break.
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

/// Convert a byte offset to a zero-based `(line, column)` in UTF-16.
/// Pass the result of [`line_starts`] for this text as `starts`.
///
/// The end of a line is a valid position, as is the end of the text.
/// Returns `None` for an offset beyond the text, inside a UTF-8 character
/// or between `\r` and `\n`. Both coordinates must fit in `u32`.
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

/// Convert a zero-based LSP position to a UTF-8 byte offset.
/// Pass the result of [`line_starts`] for this text as `starts`.
///
/// Returns `None` if the line is missing, the column falls past the end
/// of the line or the column splits a UTF-16 surrogate pair.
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

    /// Walk the text one character at a time to find each line start and
    /// every valid position, including the end of the text. Treat `\r\n`
    /// as one break, so there is no position between its two characters.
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

    /// Check both conversions and the line starts against [`reference`].
    /// Include two extra bytes, lines and columns to check out-of-range inputs.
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

    /// Check adjacent line breaks and breaks at either end of the text.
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
        /// Converting a valid offset to a position and back recovers the offset.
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

        /// Check both valid and invalid positions against a character-by-character
        /// walk through the text.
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
