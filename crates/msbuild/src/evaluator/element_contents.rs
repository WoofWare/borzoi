//! The text MSBuild reads of an element, unexpanded
//! (`Utilities.GetXmlNodeInnerContents`), where the walk reproduces it: held
//! to MSBuild's reading by `tests/all/element_contents_diff.rs`. Read only by
//! the test-support probes.

use roxmltree::Node;

use crate::document::attribute;

use super::collect_element_text;

/// What MSBuild reads as the text of `element`, a property, a metadatum or
/// an inline task body, unexpanded (`Utilities.GetXmlNodeInnerContents`),
/// where the walk reproduces it: [`collect_element_text`] for text, CDATA
/// sections and comments alone, else [`inner_xml`].
pub(crate) fn element_inner_contents(element: Node<'_, '_>) -> Option<String> {
    collect_element_text(element).or_else(|| inner_xml(element))
}

/// The text of `element`, which holds an element or a processing
/// instruction, as MSBuild reads it (`Utilities.GetXmlNodeInnerContents`):
/// its inner text where it starts with a CDATA section after any
/// whitespace, else its inner XML as `XmlDocument` serializes it
/// ([`serialize_inner_xml`]). `None` where it holds neither, which MSBuild
/// reads otherwise, or where the walk does not reproduce that reading: a
/// text whose line ends `roxmltree` folds and MSBuild's reader keeps, an
/// `xml:space` scope, a CDATA section beside other text, a namespace
/// declared or a prefix spelt, or a value serializing would spell as a
/// reference. Held to MSBuild's reading by `tests/all/element_contents_diff.rs`.
fn inner_xml(element: Node<'_, '_>) -> Option<String> {
    if !element
        .children()
        .any(|child| child.is_element() || child.is_pi())
    {
        return None;
    }
    let source = element.document().input_text();
    let body = &source[element.range()];
    if body.contains("xml:space") || under_xml_space(element) {
        return None;
    }
    let first = element
        .children()
        .find(|child| !(child.is_text() && is_whitespace_node(*child)));
    if let Some(first) = first
        && first.is_text()
        && source[first.range()].trim_start().starts_with("<![CDATA[")
    {
        // The inner text: every text and CDATA section beneath it, joined,
        // but for a whitespace node, which MSBuild's reader drops. `roxmltree`
        // joins a CDATA section and the text beside it into one node, where
        // MSBuild's reader sees a section and a text, either of which may be
        // a whitespace node it drops, and folds line ends MSBuild's reader
        // keeps: a node that is not one piece read as MSBuild reads it
        // declines.
        let mut text = String::new();
        for descendant in element.descendants().filter(Node::is_text) {
            if is_whitespace_node(descendant) {
                continue;
            }
            #[allow(clippy::disallowed_methods)]
            let value = descendant.text()?;
            let raw = &source[descendant.range()];
            let one_piece = match raw
                .strip_prefix("<![CDATA[")
                .and_then(|rest| rest.strip_suffix("]]>"))
            {
                Some(section) => section == value,
                None => crate::document::text(descendant).is_some_and(|read| read == value),
            };
            if !one_piece {
                return None;
            }
            text.push_str(value);
        }
        return Some(text);
    }
    let mut out = String::new();
    for child in element.children() {
        serialize_inner_xml(child, &mut out, 0, None)?;
    }
    Some(out)
}

/// How deeply [`serialize_inner_xml`] descends into an element's contents
/// before it declines: it recurses once per element, and a body nested
/// deeper than any task holds would otherwise take the stack.
const MAX_TASK_BODY_DEPTH: usize = 64;

/// Whether `node` is in the scope of an `xml:space` attribute, under which
/// MSBuild's reader keeps whitespace the walk would drop: the walk declines
/// such a reading.
fn under_xml_space(node: Node<'_, '_>) -> bool {
    node.ancestors()
        .any(|element| crate::document::xml_space(element).is_some())
}

/// Whether the text node `node` is a whitespace node MSBuild's reader drops:
/// XML whitespace alone, no decimal reference spelling any of it.
fn is_whitespace_node(node: Node<'_, '_>) -> bool {
    let source = node.document().input_text();
    let raw = &source[node.range()];
    let is_xml_whitespace =
        |text: &str| text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
    crate::document::text(node).is_some_and(|value| is_xml_whitespace(&value))
        && !raw
            .match_indices("&#")
            .any(|(at, _)| raw[at + 2..].starts_with(|c: char| c.is_ascii_digit()))
}

/// `node` written as `XmlTextWriter` writes it into an element's inner XML:
/// an element as `<name a="v" />` or `<name a="v">…</name>` (`"` around
/// every attribute value, its `&`, `<`, `>` and `"` as entities, the default
/// namespace declared after them where `written_namespace`, the one the
/// written XML already declares, is another), text with its `&`, `<` and
/// `>` as entities, a whitespace node not at all, a comment as written, a
/// processing instruction as `<?target data?>`. `None` where that is not
/// certain (see [`inner_xml`]).
fn serialize_inner_xml(
    node: Node<'_, '_>,
    out: &mut String,
    depth: usize,
    written_namespace: Option<&str>,
) -> Option<()> {
    if depth >= MAX_TASK_BODY_DEPTH {
        return None;
    }
    let source = node.document().input_text();
    let raw = &source[node.range()];
    let escape = |text: &str, attribute: bool| {
        let mut escaped = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '&' => escaped.push_str("&amp;"),
                '<' => escaped.push_str("&lt;"),
                '>' => escaped.push_str("&gt;"),
                '"' if attribute => escaped.push_str("&quot;"),
                '\n' if attribute => escaped.push_str("&#xA;"),
                '\r' if attribute => escaped.push_str("&#xD;"),
                '\t' | '\n' | '\r' => escaped.push(c),
                c if c.is_control() => return None,
                c => escaped.push(c),
            }
        }
        Some(escaped)
    };
    if node.is_element() {
        // A namespace declaration, which `roxmltree` keeps out of the
        // attributes and `XmlDocument` keeps among them, in their order,
        // even where it declares what is in scope already.
        let declares = super::loader::attribute_names(node)
            .iter()
            .any(|name| *name == "xmlns" || name.starts_with("xmlns:"));
        // An element in a namespace it inherits (the project's own, as most
        // `.targets` declare) is serialized with that declaration after its
        // attributes, where the inner XML has not declared it yet; one that
        // declares a namespace or spells a prefix declines, and so does one
        // in none beneath one in some (which would take `xmlns=""`).
        let name = node.tag_name().name();
        let unprefixed = raw[1..].starts_with(name)
            && raw[1 + name.len()..]
                .starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/');
        let namespace = node.tag_name().namespace();
        if declares || !unprefixed || (namespace.is_none() && written_namespace.is_some()) {
            return None;
        }
        out.push('<');
        out.push_str(name);
        for attr in node.attributes() {
            if attr.namespace().is_some() {
                return None;
            }
            let value = attribute(node, attr.name())?;
            out.push(' ');
            out.push_str(attr.name());
            out.push_str("=\"");
            out.push_str(&escape(&value, true)?);
            out.push('"');
        }
        if let Some(namespace) = namespace
            && written_namespace != Some(namespace)
        {
            out.push_str(" xmlns=\"");
            out.push_str(&escape(namespace, true)?);
            out.push('"');
        }
        if node.children().next().is_none() && raw.ends_with("/>") {
            out.push_str(" />");
        } else {
            out.push('>');
            // An element of text, CDATA sections and comments alone is read
            // piece by piece, a CDATA section kept as one.
            match crate::document::element_content(node) {
                Some(contents) => {
                    for content in contents {
                        match content {
                            crate::document::Content::Text {
                                whitespace: true, ..
                            } => {}
                            crate::document::Content::Text { value, .. } => {
                                out.push_str(&escape(&value, false)?);
                            }
                            crate::document::Content::CData(text) => {
                                out.push_str("<![CDATA[");
                                out.push_str(text);
                                out.push_str("]]>");
                            }
                            crate::document::Content::Comment(text) => {
                                out.push_str("<!--");
                                out.push_str(text);
                                out.push_str("-->");
                            }
                        }
                    }
                }
                None => {
                    for child in node.children() {
                        serialize_inner_xml(child, out, depth + 1, namespace)?;
                    }
                }
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
    } else if node.is_text() {
        if is_whitespace_node(node) {
            return Some(());
        }
        out.push_str(&escape(&crate::document::text(node)?, false)?);
    } else if node.is_comment() {
        out.push_str(raw);
    } else if let Some(instruction) = node.pi() {
        // Written from its target and data, a space between them however
        // the source spaced them, or none.
        out.push_str("<?");
        out.push_str(instruction.target);
        out.push(' ');
        out.push_str(instruction.value.unwrap_or(""));
        out.push_str("?>");
    }
    Some(())
}
