//! Keep MSBuild escapes intact until you need the value.
//!
//! For example, `A%3bB;C` contains two items. First split at the literal
//! semicolon, then decode each part to get `A;B` and `C`. Decoding first
//! would give three items. Check for wildcards and item references before
//! decoding for the same reason.
//!
//! [`Escaped`] distinguishes text copied from a project from text computed
//! by the evaluator. [`unescape`] undoes [`escape`], but decoding and then
//! re-escaping an existing value can change its spelling. For example,
//! `%41` decodes to `A`, which needs no escaping.

/// `EscapingUtilities.cs:310` — `s_charsToEscape`. Nine characters, not one:
/// a `;` or `*` reaching an item spec unescaped splits a list or globs a
/// directory that MSBuild treats as literal text.
const CHARS_TO_ESCAPE: &[u8] = b"%*?@$();'";

/// Quote literal text for use in an MSBuild value. For example, if your
/// application computes a path and supplies it as a property, escape the
/// path first. Otherwise MSBuild could treat a semicolon as a separator or
/// interpret a percent sign as the start of an escape.
///
/// ```
/// use borzoi_msbuild::escape;
///
/// assert_eq!(escape("src/A;B.fs"), "src/A%3bB.fs");
/// assert_eq!(escape("100%"), "100%25");
/// ```
///
/// Project XML and global properties already use MSBuild's escape syntax.
/// Pass those values through unchanged. XML escaping is a separate step.
pub fn escape(unescaped: &str) -> String {
    if !unescaped.bytes().any(|b| CHARS_TO_ESCAPE.contains(&b)) {
        return unescaped.to_string();
    }
    let mut out = String::with_capacity(unescaped.len() * 2);
    for ch in unescaped.chars() {
        // Every reserved character is ASCII, so a `char`-wise walk classifies
        // multi-byte characters correctly (their UTF-8 bytes are all >= 0x80).
        if ch.is_ascii() && CHARS_TO_ESCAPE.contains(&(ch as u8)) {
            out.push('%');
            out.push(hex_digit(ch as u8 / 0x10));
            out.push(hex_digit(ch as u8 & 0x0f));
        } else {
            out.push(ch);
        }
    }
    out
}

/// Lowercase, matching `EscapingUtilities.HexDigitChar` (line 260). The case is
/// observable — an escaped `;` is `%3b` — so it is pinned, not incidental.
fn hex_digit(x: u8) -> char {
    debug_assert!(x < 16);
    char::from(if x < 10 { b'0' + x } else { b'a' - 10 + x })
}

fn decode_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// Decode each `%` followed by two hexadecimal digits once. The digits
/// represent a character, so `%e2` gives `â`. A malformed escape leaves
/// its percent sign intact.
///
/// ```
/// use borzoi_msbuild::test_support::unescape;
///
/// assert_eq!(unescape("A%3bB"), "A;B");
/// assert_eq!(unescape("%2525"), "%25");
/// assert_eq!(unescape("%%41"), "%A");
/// ```
pub fn unescape(escaped: &str) -> String {
    let bytes = escaped.as_bytes();
    let Some(first) = bytes.iter().position(|b| *b == b'%') else {
        return escaped.to_string();
    };

    let mut out = String::with_capacity(escaped.len());
    // Byte offset up to which `out` is up to date with `escaped`.
    let mut copied = 0usize;
    let mut at = first;
    loop {
        if let (Some(hi), Some(lo)) = (
            bytes.get(at + 1).copied().and_then(decode_hex_digit),
            bytes.get(at + 2).copied().and_then(decode_hex_digit),
        ) {
            // The two consumed bytes are hex digits, never `%`, so the next `%`
            // the scan finds is at or after `at + 3` — the slice below cannot
            // run backwards.
            debug_assert!(copied <= at);
            out.push_str(&escaped[copied..at]);
            // A single UTF-16 char in MSBuild; the value is in 0..=0xFF, which
            // is a Unicode scalar, so there is no surrogate to worry about.
            out.push(char::from(hi * 0x10 + lo));
            copied = at + 3;
        }
        match bytes[at + 1..].iter().position(|b| *b == b'%') {
            Some(next) => at += 1 + next,
            None => break,
        }
    }
    out.push_str(&escaped[copied..]);
    out
}

/// Does the text contain a literal `*` or `?` before decoding? To decide
/// whether to expand a pattern, use [`filespec_has_wildcards`].
pub fn has_live_wildcard(escaped: &str) -> bool {
    escaped.contains(['*', '?'])
}

/// Does the text contain `%2a` or `%3f`, in either case?
pub fn contains_escaped_wildcards(escaped: &str) -> bool {
    escaped.as_bytes().windows(3).any(|w| {
        w[0] == b'%'
            && ((w[1] == b'2' && w[2].eq_ignore_ascii_case(&b'a'))
                || (w[1] == b'3' && w[2].eq_ignore_ascii_case(&b'f')))
    })
}

/// Would MSBuild expand this item or import path as a glob? A pattern
/// with both a plain and an escaped wildcard is a literal path. For example,
/// `Include="a%2a*.fs"` names one item, `a**.fs`.
pub fn filespec_has_wildcards(escaped: &str) -> bool {
    has_live_wildcard(escaped) && !contains_escaped_wildcards(escaped)
}

/// An MSBuild value with its escapes intact. Use [`Self::as_escaped`]
/// when scanning or combining values. Use [`Self::unescape`] when you
/// need the literal value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Escaped(String);

impl Escaped {
    /// Keep the spelling of a property body, attribute or global property.
    /// For example, `<P>a%20b</P>` stores `a%20b` and evaluates to `a b`.
    pub fn from_xml(text: impl Into<String>) -> Self {
        Escaped(text.into())
    }

    /// Escape a literal value, such as a filesystem path or a string
    /// returned by a property function.
    pub fn from_computed(text: &str) -> Self {
        Escaped(escape(text))
    }

    /// Decode the value once for use as literal text.
    pub fn unescape(&self) -> String {
        unescape(&self.0)
    }

    /// Borrow the spelling used to scan for list separators, wildcards and
    /// item or metadata references. Decode it before use as a filesystem path.
    pub fn as_escaped(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Append an escaped value, as in `$(A)$(B)`.
    pub fn push(&mut self, other: &Escaped) {
        self.0.push_str(&other.0);
    }

    /// Split at semicolons, trim each entry and discard empty entries.
    /// The results still contain escapes. For example, `A%3bB` remains
    /// a single entry whose decoded value is `A;B`.
    pub fn split_list(&self) -> impl Iterator<Item = Escaped> + '_ {
        self.0
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Escaped(s.to_string()))
    }

    /// Trim surrounding whitespace, then decode. For example, a trailing
    /// `%20` contributes a space to the filename `Custom.targets%20`.
    pub fn trimmed_unescaped(&self) -> String {
        unescape(self.0.trim())
    }

    /// Would MSBuild expand this item or import path as a glob?
    /// See [`filespec_has_wildcards`].
    pub fn is_filespec_wildcard(&self) -> bool {
        filespec_has_wildcards(&self.0)
    }

    /// Append the character returned by a string indexer without escaping
    /// it. This lets a percent sign combine with the following digits.
    /// For example, with `<Pct>100%</Pct>`, `$(Pct[3])20b` expands to `" b"`.
    /// For ordinary string results, use [`Self::from_computed`] and [`Self::push`].
    pub fn push_unescaped_raw(&mut self, text: &str) {
        self.0.push_str(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// `EscapingUtilities.cs:310` — the nine, and the lowercase hex of
    /// `HexDigitChar` (line 260).
    #[test]
    fn escapes_exactly_the_nine_reserved_characters_in_lowercase_hex() {
        assert_eq!(escape("%"), "%25");
        assert_eq!(escape("*"), "%2a");
        assert_eq!(escape("?"), "%3f");
        assert_eq!(escape("@"), "%40");
        assert_eq!(escape("$"), "%24");
        assert_eq!(escape("("), "%28");
        assert_eq!(escape(")"), "%29");
        assert_eq!(escape(";"), "%3b");
        assert_eq!(escape("'"), "%27");
        // Everything else rides through, including characters a URL encoder
        // would touch (space, `#`, `&`, non-ASCII).
        assert_eq!(escape("a b#&é/\\"), "a b#&é/\\");
    }

    /// The character set is the whole point of the sixth finding: a project
    /// directory named `a;b` seeds `a%3bb`, so the `;` never splits an item
    /// list (oracle-pinned 2026-07-12: `dotnet msbuild -getItem:Compile` on a
    /// project in such a directory returns *one* item with a literal `;`).
    #[test]
    fn a_semicolon_in_computed_text_survives_as_one_value() {
        let dir = Escaped::from_computed("/repo/a;b");
        assert_eq!(dir.as_escaped(), "/repo/a%3bb");
        assert_eq!(dir.unescape(), "/repo/a;b");
        // …and it does not split when the escaped text is scanned for `;`.
        assert_eq!(dir.as_escaped().split(';').count(), 1);
    }

    #[test]
    fn unescape_decodes_percent_hex_pairs_in_either_case() {
        assert_eq!(unescape("a%20b"), "a b");
        assert_eq!(unescape("%3B"), ";");
        assert_eq!(unescape("%3b"), ";");
        assert_eq!(unescape("B%65ta"), "Beta");
    }

    /// `%XX` is one **UTF-16 char**, not a UTF-8 byte (`EscapingUtilities.cs:112`).
    /// This settles the compile-item plan's "multi-byte escapes" open question.
    #[test]
    fn unescape_decodes_a_pair_as_one_utf16_char_not_a_utf8_byte() {
        assert_eq!(unescape("%e2"), "â");
        assert_eq!(unescape("%E2"), "â");
        // A UTF-8 encoder would have produced the two bytes of `â` from `%c3%a2`;
        // MSBuild produces two *characters*.
        assert_eq!(unescape("%c3%a2"), "Ã¢");
    }

    /// Decoded output is never re-scanned (the `UnescapeAll` loop appends the
    /// decoded char and advances past it).
    #[test]
    fn unescape_does_not_rescan_decoded_output() {
        assert_eq!(unescape("%2525"), "%25");
        assert_eq!(unescape("%252520"), "%2520");
    }

    /// The next-`%` scan resumes at `indexOfPercent + 1`, so a `%` whose decode
    /// failed stays literal *and* the character after it can start an escape.
    #[test]
    fn a_failed_decode_leaves_its_percent_literal() {
        assert_eq!(unescape("%%41"), "%A");
        assert_eq!(unescape("%zz"), "%zz");
        assert_eq!(unescape("%2"), "%2");
        assert_eq!(unescape("%"), "%");
        assert_eq!(unescape("100%"), "100%");
    }

    /// The composed-escape case the walker differential caught: neither `100%`
    /// nor the body carries an escape, but the composition does.
    #[test]
    fn an_escape_composed_across_a_splice_is_decoded() {
        assert_eq!(unescape("100%100%"), "100\u{10}0%");
    }

    /// MSBuild splits a property into a list on the semicolons of the
    /// **escaped** text, so an escaped `%3b` is data. Oracle-pinned 2026-07-12:
    /// with `<D>A%3bB</D>`, `<X Include="$(D)"/>` is one item, `A;B`.
    #[test]
    fn a_list_splits_on_escaped_semicolons_only() {
        let list = Escaped::from_xml("A%3bB;C");
        let fragments: Vec<String> = list.split_list().map(|f| f.unescape()).collect();
        assert_eq!(fragments, vec!["A;B".to_string(), "C".to_string()]);

        // Decoding first would have produced three entries — the bug this
        // ordering exists to prevent.
        assert_eq!(list.unescape().split(';').count(), 3);
    }

    /// Glob metacharacters are classified before decoding, for the same reason:
    /// an escaped `%2a` is a literal star in a filename, not a wildcard.
    #[test]
    fn a_wildcard_is_classified_before_decoding() {
        assert!(Escaped::from_xml("a*.props").is_filespec_wildcard());
        assert!(!Escaped::from_xml("star%2afile.props").is_filespec_wildcard());
        assert_eq!(
            Escaped::from_xml("star%2afile.props").unescape(),
            "star*file.props"
        );
        // A live wildcard beside an escaped one: MSBuild takes the whole
        // filespec literally.
        assert!(!Escaped::from_xml("*.props%2a").is_filespec_wildcard());
        assert!(!Escaped::from_xml("a%3F?.fs").is_filespec_wildcard());
        // An escaped `;` is data, not a wildcard of either kind.
        assert!(Escaped::from_xml("a%3b*.fs").is_filespec_wildcard());
    }

    proptest! {
        /// `contains_escaped_wildcards` is MSBuild's substring search; it must
        /// agree with whether [`unescape`] decodes some escape to a wildcard, or
        /// the classification and the decode would disagree about which stars
        /// are data.
        #[test]
        fn escaped_wildcard_search_agrees_with_the_decoder(s in "[%2aAfF35*x]{0,10}") {
            let bytes = s.as_bytes();
            let mut at = 0;
            let mut decodes_a_wildcard = false;
            while at < bytes.len() {
                if bytes[at] == b'%'
                    && at + 2 < bytes.len()
                    && bytes[at + 1].is_ascii_hexdigit()
                    && bytes[at + 2].is_ascii_hexdigit()
                {
                    let c = unescape(&s[at..at + 3]);
                    decodes_a_wildcard |= c == "*" || c == "?";
                    at += 3;
                } else {
                    at += 1;
                }
            }
            prop_assert_eq!(contains_escaped_wildcards(&s), decodes_a_wildcard);
        }
    }

    /// Padding is trimmed *before* decoding, because an escaped `%20` is a
    /// literal space in the value — a file named `Custom.targets ` is written
    /// `Custom.targets%20`, and trimming after decoding would probe a different
    /// filename.
    #[test]
    fn trimming_happens_in_the_domain() {
        let padded = Escaped::from_xml("  Custom.targets%20  ");
        assert_eq!(padded.trimmed_unescaped(), "Custom.targets ");
        // Decoding first would have eaten the escaped space along with the
        // authored padding.
        assert_eq!(padded.unescape().trim(), "Custom.targets");
    }

    proptest! {
        /// **The law.** Escaping and unescaping round-trips for every string —
        /// this is what makes the domain sound, and what lets a value be stored
        /// escaped and read back exactly once.
        #[test]
        fn unescape_of_escape_is_the_identity(s in ".*") {
            prop_assert_eq!(unescape(&escape(&s)), s);
        }

        /// Escaping leaves no reserved character live: every reserved byte in
        /// the output is the `%` of an escape it introduced.
        #[test]
        fn escape_leaves_no_live_reserved_character(s in ".*") {
            let escaped = escape(&s);
            let bytes = escaped.as_bytes();
            for (i, b) in bytes.iter().enumerate() {
                if CHARS_TO_ESCAPE.contains(b) {
                    prop_assert_eq!(*b, b'%', "live reserved char at {} in {:?}", i, escaped);
                    prop_assert!(
                        bytes.get(i + 1).copied().and_then(decode_hex_digit).is_some()
                            && bytes.get(i + 2).copied().and_then(decode_hex_digit).is_some(),
                        "bare `%` at {} in {:?}",
                        i,
                        escaped
                    );
                }
            }
        }

        /// Text with no `%` is already outside the reach of the decoder, so
        /// unescaping it is a no-op (the `IndexOf('%') == -1` fast path).
        #[test]
        fn unescape_is_the_identity_on_percent_free_text(s in "[^%]*") {
            prop_assert_eq!(unescape(&s), s);
        }

        /// `Escaped` never loses the two ways in: XML text is taken verbatim,
        /// computed text is escaped, and both read back correctly.
        #[test]
        fn the_two_entrances_agree_on_what_comes_out(s in ".*") {
            prop_assert_eq!(Escaped::from_computed(&s).unescape(), s.clone());
            let from_xml = Escaped::from_xml(s.clone());
            prop_assert_eq!(from_xml.as_escaped(), s);
        }
    }
}
