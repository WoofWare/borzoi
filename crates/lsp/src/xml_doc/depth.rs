//! A pre-parse bound on XML element nesting.
//!
//! `roxmltree` parses iteratively, but the doc-file reader walks what it
//! parses recursively — the member scan over a whole file, and the
//! [`super::tree::DocElement`] conversion, and everything downstream of it, over
//! each entry — so a file nesting a few hundred thousand elements would
//! overflow the stack and abort the process: the LSP, here, over a `.xml` that
//! any NuGet package can ship. [`parse_bounded`] scans the text for its nesting
//! depth first and only parses it when that depth is within a bound, which
//! bounds every one of those walks at once.
//!
//! The scan must never *under*-estimate the depth of the tree `roxmltree` builds;
//! over-estimating merely refuses a file. It follows the same lexical grammar
//! for the constructs that decide nesting — start/end/empty-element tags,
//! comments, CDATA, processing instructions, quoted attribute values — and
//! counts every `<` that `roxmltree` would treat as an element start, whether or
//! not the document later turns out malformed.

/// The deepest element nesting [`parse_bounded`] accepts.
///
/// The deepest shipped doc file found nests 10 levels (`doc` → `members` →
/// `member` → `remarks` → `list` → `item` → `description` → …; measured over
/// the .NET 10 reference pack, FSharp.Core, and 1,154 NuGet packages). 32 is
/// three times the deepest real file, so the bound refuses no real file while
/// holding every recursive walk of a parsed one to a few dozen frames.
pub const MAX_FILE_DEPTH: usize = 32;

/// Why [`parse_bounded`] produced no document.
#[derive(Debug)]
pub enum BoundedParseError {
    /// The text nests elements deeper than the bound.
    TooDeep,
    Xml(roxmltree::Error),
}

impl std::fmt::Display for BoundedParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BoundedParseError::TooDeep => {
                write!(f, "elements nested deeper than {MAX_FILE_DEPTH}")
            }
            BoundedParseError::Xml(e) => e.fmt(f),
        }
    }
}

/// Parse `text` with `roxmltree`, refusing it up front if its element nesting
/// exceeds [`MAX_FILE_DEPTH`].
pub fn parse_bounded(text: &str) -> Result<roxmltree::Document<'_>, BoundedParseError> {
    if max_nesting(text) > MAX_FILE_DEPTH {
        return Err(BoundedParseError::TooDeep);
    }
    roxmltree::Document::parse(text).map_err(BoundedParseError::Xml)
}

/// An upper bound on the element nesting depth `roxmltree` reaches on `text`:
/// exact for well-formed XML, never lower for anything else.
pub fn max_nesting(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut depth: usize = 0;
    let mut max: usize = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &bytes[i..];
        if rest.starts_with(b"<!--") {
            i = skip_past(bytes, i + 4, b"-->");
        } else if rest.starts_with(b"<![CDATA[") {
            i = skip_past(bytes, i + 9, b"]]>");
        } else if rest.starts_with(b"<?") {
            i = skip_past(bytes, i + 2, b"?>");
        } else if rest.starts_with(b"</") {
            depth = depth.saturating_sub(1);
            i = skip_past(bytes, i + 2, b">");
        } else if rest.starts_with(b"<!") {
            // A DOCTYPE (refused by `roxmltree`'s default options) or junk:
            // nothing that opens an element. Its internal subset may contain
            // `>`, but stopping early only makes later `<` count, which can
            // only raise the estimate.
            i = skip_past(bytes, i + 2, b">");
        } else {
            // A start tag. Every one counts as an open, before knowing whether
            // it is self-closing: `roxmltree` recurses only for an open tag, so
            // this is an over-estimate by at most one level for `<a/>`.
            depth += 1;
            max = max.max(depth);
            let (end, self_closing) = scan_start_tag(bytes, i + 1);
            if self_closing {
                depth -= 1;
            }
            i = end;
        }
    }
    max
}

/// The index just past the first occurrence of `needle` at or after `from`, or
/// the end of the input when there is none.
fn skip_past(bytes: &[u8], from: usize, needle: &[u8]) -> usize {
    bytes
        .get(from..)
        .and_then(|tail| tail.windows(needle.len()).position(|w| w == needle))
        .map_or(bytes.len(), |p| from + p + needle.len())
}

/// Scan a start tag's remainder from just after its `<`: returns the index past
/// its closing `>` and whether it was `/>`. Quoted attribute values may contain
/// `>` and `/`; a `<` inside one is illegal XML, so the tag ends there — the
/// caller resumes at that `<`, which can only raise the estimate.
fn scan_start_tag(bytes: &[u8], mut i: usize) -> (usize, bool) {
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) if b == b'<' => return (i, false),
            Some(_) => {}
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => {
                    let self_closing = i > 0 && bytes[i - 1] == b'/';
                    return (i + 1, self_closing);
                }
                b'<' => return (i, false),
                _ => {}
            },
        }
        i += 1;
    }
    (i, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A generated well-formed XML element tree, printed with the lexical
    /// constructs that could fool a depth scanner: attribute values holding
    /// `>` and `/>` in either quote, comments, CDATA and processing
    /// instructions holding tag-like text and each legal prefix of their own
    /// terminator, and self-closing elements.
    #[derive(Debug, Clone)]
    enum Node {
        Element {
            attr: Option<(String, Quote)>,
            children: Vec<Node>,
        },
        Text(String),
        Comment(String),
        Cdata(String),
        Pi(String),
    }

    /// Which quote an attribute value is printed in.
    #[derive(Debug, Clone, Copy)]
    enum Quote {
        Double,
        Single,
    }

    fn tricky_text() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                Just("<a>"),
                Just("</a>"),
                Just("<a/>"),
                Just("/>"),
                Just(">"),
                Just("-"),
                Just("--"),
                Just("->"),
                Just("]"),
                Just("]]"),
                Just("?"),
                Just("\""),
                Just("'"),
                Just("x"),
                // Four bytes, one char: byte offsets and char counts part.
                Just("😀"),
            ],
            0..6,
        )
        .prop_map(|parts| parts.concat())
    }

    fn attr() -> impl Strategy<Value = Option<(String, Quote)>> {
        proptest::option::of((
            tricky_text(),
            prop_oneof![Just(Quote::Double), Just(Quote::Single)],
        ))
    }

    fn node() -> impl Strategy<Value = Node> {
        let leaf = prop_oneof![
            "[a-z😀 ]{0,4}".prop_map(Node::Text),
            tricky_text().prop_map(Node::Comment),
            tricky_text().prop_map(Node::Cdata),
            tricky_text().prop_map(Node::Pi),
            attr().prop_map(|attr| Node::Element {
                attr,
                children: Vec::new(),
            }),
        ];
        leaf.prop_recursive(12, 64, 4, |inner| {
            (attr(), proptest::collection::vec(inner, 0..4))
                .prop_map(|(attr, children)| Node::Element { attr, children })
        })
    }

    /// `text` with every occurrence of `illegal` broken by replacing its
    /// last byte with `_`, so whatever prefix of it the text holds stays.
    fn without(text: &str, illegal: &str) -> String {
        let broken = format!("{}_", &illegal[..illegal.len() - 1]);
        let mut out = text.to_owned();
        while out.contains(illegal) {
            out = out.replace(illegal, &broken);
        }
        out
    }

    fn print(node: &Node, out: &mut String) {
        match node {
            Node::Element { attr, children } => {
                out.push_str("<e");
                if let Some((value, quote)) = attr {
                    // Attribute values may not contain `<` or their own
                    // quote; an entity stands in for each.
                    let value = value.replace('<', "&lt;");
                    match quote {
                        Quote::Double => {
                            out.push_str(&format!(" v=\"{}\"", value.replace('"', "&quot;")));
                        }
                        Quote::Single => {
                            out.push_str(&format!(" v='{}'", value.replace('\'', "&apos;")));
                        }
                    }
                }
                if children.is_empty() {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    for child in children {
                        print(child, out);
                    }
                    out.push_str("</e>");
                }
            }
            Node::Text(t) => out.push_str(t),
            Node::Comment(t) => {
                // A comment may not contain `--` or end in `-`; a lone `-`
                // stays.
                let mut body = without(t, "--");
                if body.ends_with('-') {
                    body.push('_');
                }
                out.push_str(&format!("<!--{body}-->"));
            }
            Node::Cdata(t) => out.push_str(&format!("<![CDATA[{}]]>", without(t, "]]>"))),
            Node::Pi(t) => out.push_str(&format!("<?pi {}?>", without(t, "?>"))),
        }
    }

    /// The depth `roxmltree` actually recurses to: the number of *open*
    /// (non-empty) elements on the deepest path, plus one for an empty
    /// element at the bottom (the scanner counts every start tag).
    fn true_depth(node: roxmltree::Node<'_, '_>) -> usize {
        node.children()
            .filter(|c| c.is_element())
            .map(|c| 1 + true_depth(c))
            .max()
            .unwrap_or(0)
    }

    proptest! {
        /// On well-formed input the scan is exact, however the tag-like text is
        /// hidden in attributes, comments, CDATA, and processing instructions.
        #[test]
        fn the_scan_is_exact_on_well_formed_xml(children in proptest::collection::vec(node(), 0..4)) {
            let root = Node::Element { attr: None, children };
            let mut text = String::new();
            print(&root, &mut text);
            let doc = roxmltree::Document::parse(&text)
                .unwrap_or_else(|e| panic!("generated XML must be well-formed ({e}):\n{text}"));
            prop_assert_eq!(max_nesting(&text), 1 + true_depth(doc.root_element()), "{}", text);
        }

        /// Lexical noise spliced in anywhere: whenever `roxmltree` still
        /// accepts the result, the scan still matches it exactly. The scan
        /// runs on every result, the ones `roxmltree` rejects included;
        /// what it owes those is graded by the pinned cases of
        /// `rejected_text_scans_at_least_as_deep_as_roxmltree_reaches`.
        #[test]
        fn the_scan_tracks_roxmltree_through_lexical_noise(
            children in proptest::collection::vec(node(), 0..4),
            splices in proptest::collection::vec(
                (any::<proptest::sample::Index>(), prop_oneof![
                    Just("<"), Just(">"), Just("/"), Just("\""), Just("'"), Just("!"),
                    Just("-"), Just("["), Just("]"), Just("?"), Just("<e>"), Just("</e>"),
                    Just("<e/>"), Just("<!--"), Just("-->"), Just("<![CDATA["), Just("]]>"),
                    Just("😀"),
                ]),
                1..4,
            ),
        ) {
            let root = Node::Element { attr: None, children };
            let mut text = String::new();
            print(&root, &mut text);
            for (at, noise) in splices {
                let mut at = at.index(text.len() + 1);
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                text.insert_str(at, noise);
            }
            let scanned = max_nesting(&text);
            if let Ok(doc) = roxmltree::Document::parse(&text) {
                prop_assert_eq!(scanned, 1 + true_depth(doc.root_element()), "{}", text);
            }
        }
    }

    /// Each construct the scan skips, holding before tag-like text a legal
    /// prefix of its own terminator, or a start that would complete the
    /// terminator with the opener's last bytes (`<!---` and `<!-->`): the
    /// scan must not end it early and count what follows.
    #[test]
    fn a_terminators_prefix_does_not_end_its_construct() {
        for (text, depth) in [
            ("<r><!-- -<a><a> --></r>", 1),
            ("<r><!---><a><a> --></r>", 1),
            ("<r><!--><a><a> --></r>", 1),
            ("<r><![CDATA[ ]]<a><a> ]]></r>", 1),
            ("<r><![CDATA[ ]<a> ]]></r>", 1),
            ("<r><?pi ?<a><a> ?></r>", 1),
            ("<r><e v='/>'><e/></e></r>", 3),
            ("<r><e v=\"/>\"><e/></e></r>", 3),
            ("<r><e v='\"/>'><e/></e></r>", 3),
            ("<r><e v=\"'/>\"><e/></e></r>", 3),
        ] {
            let doc = roxmltree::Document::parse(text).unwrap_or_else(|e| panic!("{e}: {text}"));
            assert_eq!(1 + true_depth(doc.root_element()), depth, "{text}");
            assert_eq!(max_nesting(text), depth, "{text}");
        }
    }

    /// Multi-byte text in each place the scan passes over, before the
    /// deepest start tag and with fewer closing bytes after it than the
    /// text has bytes beyond its chars: a scan that counted chars where it
    /// means bytes would stop short of that tag.
    #[test]
    fn multibyte_text_before_the_deepest_tag_is_scanned() {
        for text in [
            "<r>😀😀😀<a/></r>",
            "<r v='😀😀😀'><a/></r>",
            "<r><!--😀😀😀--><a/></r>",
            "<r><![CDATA[😀😀😀]]><a/></r>",
            "<r><?pi 😀😀😀?><a/></r>",
        ] {
            let doc = roxmltree::Document::parse(text).unwrap_or_else(|e| panic!("{e}: {text}"));
            assert_eq!(1 + true_depth(doc.root_element()), 2, "{text}");
            assert_eq!(max_nesting(text), 2, "{text}");
        }
    }

    /// Text `roxmltree` rejects, at each place the scan meets malformed
    /// input (a close with nothing open, a construct or tag left
    /// unterminated, a `<` inside a tag): the scan never reports less than
    /// the nesting `roxmltree` opened before its error, given beside each.
    #[test]
    fn rejected_text_scans_at_least_as_deep_as_roxmltree_reaches() {
        for (text, reached) in [
            ("</e><e/>", 0),
            ("<e><e></e></e></e><e/>", 2),
            ("<e></e></e><e><e><e/>", 1),
            ("<e><e/><!--</e>", 2),
            ("<e><e></e><e><e><!--", 3),
            ("<e><e/><![CDATA[</e>", 2),
            ("<e><e/><?pi </e>", 2),
            ("<e><e/></e", 2),
            ("<e><!DOCTYPE x><e/>", 1),
            ("<e><e v='x", 1),
            ("<e><e v='x<e/>", 1),
            ("<e><e <e/>", 1),
        ] {
            assert!(roxmltree::Document::parse(text).is_err(), "{text} parsed");
            assert!(
                max_nesting(text) >= reached,
                "{text}: {}",
                max_nesting(text)
            );
        }
    }

    /// A deep document is refused as too deep, and the bound is inclusive:
    /// [`MAX_FILE_DEPTH`] levels parse, one more is refused. The scan stays
    /// exact past the bound, on every chain up to twice it and on a very
    /// deep one. (That the scan runs before `roxmltree` is not observed
    /// here: both orders give the same result.)
    #[test]
    fn a_deep_document_is_refused_and_the_bound_is_inclusive() {
        let nested = |depth: usize| format!("{}{}", "<i>".repeat(depth), "</i>".repeat(depth));
        for depth in (0..=2 * MAX_FILE_DEPTH).chain([1_000_000]) {
            assert_eq!(max_nesting(&nested(depth)), depth);
        }
        assert!(matches!(
            parse_bounded(&nested(1_000_000)),
            Err(BoundedParseError::TooDeep)
        ));
        let at_bound = nested(MAX_FILE_DEPTH);
        let doc = parse_bounded(&at_bound).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(1 + true_depth(doc.root_element()), MAX_FILE_DEPTH);
        assert!(matches!(
            parse_bounded(&nested(MAX_FILE_DEPTH + 1)),
            Err(BoundedParseError::TooDeep)
        ));
    }
}
