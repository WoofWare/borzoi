//! Vary how a project file represents text in XML ([`Kind::XmlSpelling`]).
//!
//! For example, an attribute can contain a literal tab or the character
//! reference `&#9;`. An XML reader may turn a literal tab into a space.
//! MSBuild preserves the tab. Test both forms when comparing a reader
//! with MSBuild.
//!
//! Use [`escape`] for the ordinary spelling and [`spell`] for alternatives.
//! Some characters, including NUL, have no representation in XML 1.0.
//! [`escape`] reports the first such character. [`spell`] can still produce
//! a malformed example so you can check that a reader rejects it.

use std::sync::OnceLock;

use super::{Alphabet, Dimension, Entry, Kind};

/// Where to insert the text in an XML document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The content of an element.
    Element,
    /// The value of an attribute written between double quotes.
    Attribute,
}

/// How to write a value in XML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Every character as a decimal reference.
    DecimalRefs,
    /// Every character as a hexadecimal reference.
    HexRefs,
    /// Every character as a hexadecimal reference with upper-case digits and
    /// leading zeros.
    PaddedHexRefs,
    /// One or more CDATA sections (element content only).
    Cdata,
    /// Insert an empty comment between adjacent characters of the
    /// escaped text (element content only).
    CommentSplit,
    /// Escape markup but leave tabs and line breaks unchanged.
    LiteralWhitespace,
}

/// An XML fragment and whether a reader should accept it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spelt {
    /// Element content or an attribute value without the surrounding quotes.
    pub xml: String,
    /// False if the original text contains a character XML 1.0 disallows.
    pub well_formed: bool,
}

/// Returns `true` if XML 1.0 allows the character, even if it needs escaping.
pub fn representable(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

fn escaped_char(c: char, place: Place, literal_whitespace: bool, out: &mut String) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' if place == Place::Attribute => out.push_str("&quot;"),
        '\t' | '\n' | '\r' if !literal_whitespace => {
            out.push_str(&format!("&#{};", c as u32));
        }
        c => out.push(c),
    }
}

/// Escapes markup and writes tabs and line breaks as character references
/// so the reader can recover the original whitespace.
///
/// # Errors
///
/// Returns the first character XML 1.0 disallows.
pub fn escape(text: &str, place: Place) -> Result<String, char> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !representable(c) {
            return Err(c);
        }
        escaped_char(c, place, false, &mut out);
    }
    Ok(out)
}

/// Writes `text` using the requested spelling. Check [`Spelt::well_formed`]
/// before expecting a reader to accept the result.
///
/// Returns `None` if the spelling doesn't apply here or would produce
/// the same bytes as ordinary escaping. For example, attributes can't
/// contain comments, and a single character leaves no gap for a comment.
pub fn spell(text: &str, how: How, place: Place) -> Option<Spelt> {
    let well_formed = text.chars().all(representable);
    let xml = match how {
        How::DecimalRefs => text.chars().map(|c| format!("&#{};", c as u32)).collect(),
        How::HexRefs => text
            .chars()
            .map(|c| format!("&#x{:x};", c as u32))
            .collect(),
        How::PaddedHexRefs => text
            .chars()
            .map(|c| format!("&#x{:06X};", c as u32))
            .collect(),
        How::Cdata => {
            if place == Place::Attribute {
                return None;
            }
            // `]]>` cannot sit inside a section: end one between the
            // brackets and start another.
            format!("<![CDATA[{}]]>", text.replace("]]>", "]]]]><![CDATA[>"))
        }
        How::CommentSplit => {
            if place == Place::Attribute {
                return None;
            }
            let mut out = String::new();
            for (i, c) in text.chars().enumerate() {
                if i > 0 {
                    out.push_str("<!---->");
                }
                escaped_char(c, place, false, &mut out);
            }
            out
        }
        How::LiteralWhitespace => {
            let mut out = String::new();
            for c in text.chars() {
                escaped_char(c, place, true, &mut out);
            }
            out
        }
    };
    // Don't count a case if the reader would see the ordinary spelling.
    // Build the comparison string even for malformed text, which `escape`
    // would reject before we could compare the bytes.
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        escaped_char(c, place, false, &mut plain);
    }
    if plain == xml {
        return None;
    }
    Some(Spelt { xml, well_formed })
}

const TABLE: &[(Dimension, How, &str)] = &[
    (
        Dimension::CharRef,
        How::DecimalRefs,
        "decimal references: `&#10;` is a line feed that no line-based scan of the file sees",
    ),
    (Dimension::CharRef, How::HexRefs, "hexadecimal references"),
    (
        Dimension::CharRef,
        How::PaddedHexRefs,
        "hexadecimal references with upper-case digits and leading zeros",
    ),
    (
        Dimension::Cdata,
        How::Cdata,
        "a CDATA section: `&#10;` inside one is seven characters, not a line feed",
    ),
    (
        Dimension::CommentSplit,
        How::CommentSplit,
        "comments inside the text, which MSBuild reads around",
    ),
    (
        Dimension::LiteralWhitespace,
        How::LiteralWhitespace,
        "tabs and line breaks as themselves, which XML normalises in an attribute and at a line end and MSBuild does not",
    ),
];

/// All alternative ways to write a value in XML.
pub fn alphabet() -> &'static Alphabet<How> {
    static ALPHABET: OnceLock<Alphabet<How>> = OnceLock::new();
    ALPHABET.get_or_init(|| {
        Alphabet::new(
            Kind::XmlSpelling,
            TABLE
                .iter()
                .map(|(dimension, value, why)| Entry {
                    dimension: *dimension,
                    value: *value,
                    why,
                })
                .collect(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// One entry per [`How`] variant. Update this list alongside [`listed`].
    const EVERY_HOW: [How; 6] = [
        How::DecimalRefs,
        How::HexRefs,
        How::PaddedHexRefs,
        How::Cdata,
        How::CommentSplit,
        How::LiteralWhitespace,
    ];

    /// The index of each variant in [`EVERY_HOW`]. The exhaustive match
    /// makes the compiler flag any missing variants.
    fn listed(how: How) -> usize {
        match how {
            How::DecimalRefs => 0,
            How::HexRefs => 1,
            How::PaddedHexRefs => 2,
            How::Cdata => 3,
            How::CommentSplit => 4,
            How::LiteralWhitespace => 5,
        }
    }

    /// Characters on both sides of each XML 1.0 `Char` boundary, paired
    /// with whether XML allows them.
    const CHAR_BOUNDS: &[(char, bool)] = &[
        ('\0', false),
        ('\u{8}', false),
        ('\t', true),
        ('\n', true),
        ('\u{b}', false),
        ('\u{c}', false),
        ('\r', true),
        ('\u{e}', false),
        ('\u{1f}', false),
        ('\u{20}', true),
        ('\u{d7ff}', true),
        ('\u{e000}', true),
        ('\u{fffd}', true),
        ('\u{fffe}', false),
        ('\u{ffff}', false),
        ('\u{10000}', true),
        ('\u{10ffff}', true),
    ];

    /// A single character has no gaps for comments. If it also contains
    /// no whitespace, neither spelling should produce an example.
    #[test]
    fn spell_skips_variants_identical_to_ordinary_escaping() {
        for text in ["a", "\0", "\u{b}"] {
            for how in [How::CommentSplit, How::LiteralWhitespace] {
                assert_eq!(spell(text, how, Place::Element), None, "{text:?} {how:?}");
            }
        }
        assert_eq!(
            spell("\0\0", How::CommentSplit, Place::Element),
            Some(Spelt {
                xml: "\0<!---->\0".to_owned(),
                well_formed: false
            })
        );
        assert_eq!(
            spell("\0\n", How::LiteralWhitespace, Place::Element),
            Some(Spelt {
                xml: "\0\n".to_owned(),
                well_formed: false
            })
        );
    }

    /// Parses the fragment with `roxmltree` and returns the resulting
    /// text. Element content must consist entirely of text (including
    /// CDATA) and empty comments.
    fn read_back(spelt: &str, place: Place) -> Result<String, Unread> {
        let document = match place {
            Place::Element => format!("<p>{spelt}</p>"),
            Place::Attribute => format!("<p a=\"{spelt}\"/>"),
        };
        let parsed =
            roxmltree::Document::parse(&document).map_err(|e| Unread::Malformed(e.to_string()))?;
        let root = parsed.root_element();
        match place {
            Place::Element => {
                let mut text = String::new();
                for node in root.children() {
                    match node.node_type() {
                        roxmltree::NodeType::Text => {
                            text.push_str(node.text().unwrap_or_default());
                        }
                        roxmltree::NodeType::Comment if node.text() == Some("") => {}
                        other => return Err(Unread::NotText(format!("{other:?}"))),
                    }
                }
                Ok(text)
            }
            Place::Attribute => Ok(root.attribute("a").unwrap_or_default().to_owned()),
        }
    }

    /// Why [`read_back`] didn't return text.
    #[derive(Debug, PartialEq)]
    enum Unread {
        /// The XML reader rejected the document.
        Malformed(String),
        /// The element contained an unexpected node, such as a child
        /// element or a processing instruction.
        NotText(String),
    }

    /// Concatenates the contents of consecutive CDATA sections. Returns
    /// `None` for empty input or input containing any other syntax.
    fn cdata_payload(xml: &str) -> Option<String> {
        const OPEN: &str = "<![CDATA[";
        const CLOSE: &str = "]]>";
        let mut rest = xml;
        let mut payload = String::new();
        loop {
            let section = rest.strip_prefix(OPEN)?;
            let end = section.find(CLOSE)?;
            payload.push_str(&section[..end]);
            rest = &section[end + CLOSE.len()..];
            if rest.is_empty() {
                return Some(payload);
            }
        }
    }

    /// Replaces the character references for tabs and line breaks in an
    /// escaped value with literal whitespace.
    fn whitespace_refs_raw(plain: &str) -> String {
        plain
            .replace("&#9;", "\t")
            .replace("&#10;", "\n")
            .replace("&#13;", "\r")
    }

    /// Replaces line endings and tabs with spaces for comparison across
    /// readers that normalise literal whitespace differently.
    fn whitespace_folded(text: &str) -> String {
        text.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ")
    }

    /// The tabs and line breaks of `text`, in order.
    fn raw_whitespace(text: &str) -> String {
        text.chars()
            .filter(|c| matches!(c, '\t' | '\r' | '\n'))
            .collect()
    }

    #[test]
    fn the_alphabet_covers_every_spelling_dimension() {
        assert_eq!(alphabet().kind(), Kind::XmlSpelling);
    }

    /// Check that every spelling appears exactly once.
    #[test]
    fn the_alphabet_holds_every_spelling_once() {
        let mut seen = [0usize; EVERY_HOW.len()];
        for entry in alphabet().entries() {
            seen[listed(entry.value)] += 1;
        }
        assert_eq!(seen, [1; EVERY_HOW.len()], "{EVERY_HOW:?}");
        for (i, how) in EVERY_HOW.into_iter().enumerate() {
            assert_eq!(listed(how), i, "{how:?}");
        }
    }

    /// Use text containing a tab to check that the output uses the
    /// syntax promised by the example's dimension.
    #[test]
    fn rendered_syntax_matches_the_declared_dimension() {
        for entry in alphabet().entries() {
            let xml = spell("a\tb", entry.value, Place::Element)
                .unwrap_or_else(|| panic!("{:?} wrote nothing", entry.value))
                .xml;
            let shown = if xml.contains("<![CDATA[") {
                Dimension::Cdata
            } else if xml.contains("<!---->") {
                Dimension::CommentSplit
            } else if xml.contains("&#") && !xml.contains(['a', 'b']) {
                Dimension::CharRef
            } else if xml.contains('\t') {
                Dimension::LiteralWhitespace
            } else {
                panic!("{:?} wrote {xml:?}, which shows no dimension", entry.value);
            };
            assert_eq!(entry.dimension, shown, "{:?} wrote {xml:?}", entry.value);
        }
    }

    /// Compare [`representable`] and a reader's handling of character
    /// references at the boundaries of the XML 1.0 character ranges.
    #[test]
    fn representable_matches_xml_character_boundaries() {
        for &(c, held) in CHAR_BOUNDS {
            assert_eq!(representable(c), held, "{c:?}");
            let reference = format!("&#{};", c as u32);
            assert_eq!(
                read_back(&reference, Place::Element).ok(),
                held.then(|| c.to_string()),
                "{c:?}"
            );
        }
    }

    /// Check the exact fragments for a single input, including the digit
    /// case and padding of references, escaping rules and CDATA sections
    /// split at each `]]>`.
    #[test]
    fn each_spelling_produces_the_expected_xml() {
        let text = "j\t<\"é";
        for (how, xml) in [
            (How::DecimalRefs, "&#106;&#9;&#60;&#34;&#233;"),
            (How::HexRefs, "&#x6a;&#x9;&#x3c;&#x22;&#xe9;"),
            (
                How::PaddedHexRefs,
                "&#x00006A;&#x000009;&#x00003C;&#x000022;&#x0000E9;",
            ),
            (How::Cdata, "<![CDATA[j\t<\"é]]>"),
            (
                How::CommentSplit,
                "j<!---->&#9;<!---->&lt;<!---->\"<!---->é",
            ),
            (How::LiteralWhitespace, "j\t&lt;\"é"),
        ] {
            assert_eq!(
                spell(text, how, Place::Element).map(|s| s.xml).as_deref(),
                Some(xml),
                "{how:?}"
            );
        }
        assert_eq!(
            spell("a]]>b]]>c", How::Cdata, Place::Element)
                .map(|s| s.xml)
                .as_deref(),
            Some("<![CDATA[a]]]]><![CDATA[>b]]]]><![CDATA[>c]]>")
        );
        assert_eq!(
            read_back(
                "<![CDATA[a]]]]><![CDATA[>b]]]]><![CDATA[>c]]>",
                Place::Element
            )
            .as_deref(),
            Ok("a]]>b]]>c")
        );
        assert_eq!(
            escape("j\t<>&\"é", Place::Element).as_deref(),
            Ok("j&#9;&lt;&gt;&amp;\"é")
        );
        assert_eq!(
            escape("j\t<>&\"é", Place::Attribute).as_deref(),
            Ok("j&#9;&lt;&gt;&amp;&quot;é")
        );
        assert_eq!(
            spell("j\t\"", How::LiteralWhitespace, Place::Attribute)
                .map(|s| s.xml)
                .as_deref(),
            Some("j\t&quot;")
        );
        assert_eq!(
            spell("\t a\r\n", How::LiteralWhitespace, Place::Attribute)
                .map(|s| s.xml)
                .as_deref(),
            Some("\t a\r\n")
        );
        assert_eq!(
            spell("", How::Cdata, Place::Element)
                .map(|s| s.xml)
                .as_deref(),
            Some("<![CDATA[]]>")
        );
        for how in [How::Cdata, How::CommentSplit] {
            assert_eq!(spell("ab", how, Place::Attribute), None, "{how:?}");
        }
    }

    /// Combine markup, whitespace, CDATA terminators, multibyte characters
    /// and characters near each boundary of the XML 1.0 character ranges.
    fn text() -> impl Strategy<Value = String> {
        let mut pieces: Vec<String> = [
            "a", "b", "<", ">", "&", "\"", "'", " ", "\t", "\r", "\n", "\r\n", ";", "%", "]]>",
            "]", "!", "-", "é", "🦀",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        pieces.extend(CHAR_BOUNDS.iter().map(|(c, _)| c.to_string()));
        proptest::collection::vec(proptest::sample::select(pieces), 0..12)
            .prop_map(|pieces| pieces.concat())
    }

    proptest! {
        /// Check that each distinct spelling preserves the original text
        /// apart from XML whitespace normalisation. If the text contains
        /// a forbidden character, ordinary escaping must report the first
        /// one, and the reader must reject any generated fragment.
        #[test]
        fn every_spelling_reads_back(
            text in text(),
            place in prop_oneof![Just(Place::Element), Just(Place::Attribute)],
        ) {
            let forbidden = text.chars().find(|c| CHAR_BOUNDS.contains(&(*c, false)));
            let plain = escape(&text, place);
            match &plain {
                Ok(plain) => {
                    prop_assert_eq!(forbidden, None);
                    prop_assert_eq!(read_back(plain, place), Ok(text.clone()));
                }
                Err(c) => prop_assert_eq!(Some(*c), forbidden),
            }
            for how in EVERY_HOW {
                // What each spelling needs of a text to write anything the
                // plain spelling does not.
                let realised = match how {
                    // The plain spelling writes a tab or a line break as a
                    // decimal reference already.
                    How::DecimalRefs => text.chars().any(|c| !matches!(c, '\t' | '\r' | '\n')),
                    How::HexRefs | How::PaddedHexRefs => !text.is_empty(),
                    How::Cdata => place == Place::Element,
                    How::CommentSplit => place == Place::Element && text.chars().count() > 1,
                    How::LiteralWhitespace => text.contains(['\t', '\r', '\n']),
                };
                let Some(spelt) = spell(&text, how, place) else {
                    prop_assert!(!realised, "{:?} of {text:?} was not spelt", how);
                    continue;
                };
                prop_assert!(realised, "{:?} of {text:?} is the plain spelling", how);
                if let Ok(plain) = &plain {
                    prop_assert_ne!(&spelt.xml, plain);
                }
                // The raw spellings' sources, exactly: CDATA sections whose
                // payloads are the text, and the plain spelling with only its
                // whitespace references written raw.
                match how {
                    How::Cdata => prop_assert_eq!(
                        cdata_payload(&spelt.xml),
                        Some(text.clone()),
                        "{:?}",
                        spelt.xml
                    ),
                    How::LiteralWhitespace => {
                        if let Ok(plain) = &plain {
                            prop_assert_eq!(&spelt.xml, &whitespace_refs_raw(plain));
                        }
                    }
                    _ => {}
                }
                // Written raw, whitespace is the reader's to normalise, so
                // the source holds it as it is, in a text XML cannot hold as
                // in one it can.
                if matches!(how, How::LiteralWhitespace | How::Cdata) {
                    prop_assert_eq!(
                        raw_whitespace(&spelt.xml),
                        raw_whitespace(&text),
                        "{:?}",
                        how
                    );
                }
                prop_assert_eq!(spelt.well_formed, forbidden.is_none(), "{:?} of {:?}", how, text);
                let read = read_back(&spelt.xml, place);
                if forbidden.is_some() {
                    prop_assert!(
                        matches!(read, Err(Unread::Malformed(_))),
                        "{:?} of {:?} read as {:?}", how, text, read
                    );
                    continue;
                }
                let read = read.unwrap_or_else(|e| panic!("{how:?} of {text:?}: {e:?}"));
                match how {
                    // The reader normalises raw whitespace its own way;
                    // nothing else may move.
                    How::LiteralWhitespace | How::Cdata => prop_assert_eq!(
                        whitespace_folded(&read),
                        whitespace_folded(&text),
                        "{:?}",
                        how
                    ),
                    _ => prop_assert_eq!(read, text.clone(), "{:?}", how),
                }
            }
        }
    }

    #[test]
    fn escape_rejects_forbidden_characters_and_spell_marks_them_invalid() {
        assert_eq!(escape("a\u{1}b", Place::Element), Err('\u{1}'));
        assert_eq!(escape("a\0b", Place::Attribute), Err('\0'));
        // The first of two, whichever order they come in.
        assert_eq!(escape("a\u{1}\0b", Place::Element), Err('\u{1}'));
        assert_eq!(escape("a\0\u{1}b", Place::Element), Err('\0'));
        for how in EVERY_HOW {
            let spelt = spell("a\u{1}b", how, Place::Element);
            if how == How::LiteralWhitespace {
                assert_eq!(spelt, None, "no whitespace to write raw");
                continue;
            }
            let spelt = spelt.unwrap_or_else(|| panic!("{how:?} wrote nothing"));
            assert!(!spelt.well_formed, "{how:?}");
            let read = read_back(&spelt.xml, Place::Element);
            assert!(
                matches!(read, Err(Unread::Malformed(_))),
                "{how:?} wrote a forbidden character a conforming reader accepts: {read:?}"
            );
        }
    }
}
