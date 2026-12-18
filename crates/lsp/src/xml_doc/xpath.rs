//! The XPath an `<inheritdoc>` selects inherited nodes with, restricted to the
//! subset documentation comments use and evaluated exactly as Roslyn's IDE
//! does (`XPathEvaluate` over the inherited document, whose root is the
//! inherited `<member>`).
//!
//! Roslyn builds the expression one of two ways, and both are modelled:
//!
//! - with no `path` attribute (or an empty one), from the `<inheritdoc>`'s own
//!   ancestry: `/*/node()[not(self::overloads)]` at the top of an entry, and
//!   `/*/summary/node()[not(self::overloads)]` inside a `<summary>` (an
//!   ancestor named `member` or `doc` becomes `*`) — [`default_path`];
//! - from the attribute, with `/*` prepended when it starts with `/` (the
//!   author writes `/summary`, meaning the entry's summary) — [`authored_path`].
//!
//! The subset is a location path of child steps, each a name test, `*` or
//! `node()`, filtered by `[@attr='value']` and `[not(self::name)]` predicates.
//! That covers every `path` measured in shipped documentation but a handful of
//! malformed ones. Anything else — another axis, a function, a position, a
//! prefix, whitespace between tokens — is [`Unsupported`] rather than
//! approximated, and the caller declines.

use super::tree::{DocElement, DocNode, name_is};

/// A parsed expression in the supported subset: child steps from the
/// document node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    test: Test,
    predicates: Vec<Predicate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Test {
    /// An element of this (unprefixed) name.
    Name(String),
    /// `*`: any element.
    AnyElement,
    /// `node()`: any child node.
    AnyNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Predicate {
    /// `[@name='value']`: an element whose unnamespaced attribute `name` is
    /// exactly `value`.
    AttributeEquals(String, String),
    /// `[not(self::name)]`: anything but an element named `name`.
    NotSelf(String),
}

/// An expression outside the modelled subset (or not XPath at all).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported(pub String);

/// The expression Roslyn evaluates for an `<inheritdoc>` without a `path`:
/// `ancestry` is the element names from the entry's root down to the
/// `<inheritdoc>`'s parent, inclusive.
pub fn default_path(ancestry: &[&str]) -> Result<Path, Unsupported> {
    // Roslyn tests these names `OrdinalIgnoreCase`, as it does every
    // documentation element name; the names it writes into the path are
    // matched by XPath, case-sensitively, as written.
    let member_or_doc = |name: &str| name_is(name, "member") || name_is(name, "doc");
    let mut text = String::new();
    match ancestry.last() {
        // Roslyn's shortcut for a top-level `<inheritdoc>`, and its general
        // form agree; a parent named `member`/`doc` anywhere takes it.
        Some(last) if member_or_doc(last) => text.push_str("/*"),
        None => text.push_str("/*"),
        Some(_) => {
            for name in ancestry {
                text.push('/');
                text.push_str(if member_or_doc(name) { "*" } else { name });
            }
        }
    }
    text.push_str("/node()[not(self::overloads)]");
    parse(&text)
}

/// The expression Roslyn evaluates for an authored `path` attribute.
pub fn authored_path(path: &str) -> Result<Path, Unsupported> {
    if path.starts_with('/') {
        parse(&format!("/*{path}"))
    } else {
        parse(path)
    }
}

/// Parse an expression of the subset.
/// The most terms — steps and predicates together — the subset takes. .NET's
/// XPath evaluator refuses expressions past a complexity bound of its own,
/// and documentation's paths hold a handful; this bound is far below .NET's
/// and far above any measured path.
pub const MAX_TERMS: usize = 64;

pub fn parse(text: &str) -> Result<Path, Unsupported> {
    let unsupported = || Unsupported(text.to_string());
    let mut rest = text.strip_prefix('/').unwrap_or(text);
    let mut steps = Vec::new();
    loop {
        let (step, after) = parse_step(rest).ok_or_else(unsupported)?;
        steps.push(step);
        let terms: usize = steps.iter().map(|s: &Step| 1 + s.predicates.len()).sum();
        if terms > MAX_TERMS {
            return Err(unsupported());
        }
        if after.is_empty() {
            break;
        }
        // `//` (descendant-or-self) is outside the subset: a step must
        // follow every `/`.
        rest = after.strip_prefix('/').ok_or_else(unsupported)?;
        if rest.is_empty() || rest.starts_with('/') {
            return Err(unsupported());
        }
    }
    Ok(Path { steps })
}

fn parse_step(text: &str) -> Option<(Step, &str)> {
    let (test, mut rest) = if let Some(rest) = text.strip_prefix("node()") {
        (Test::AnyNode, rest)
    } else if let Some(rest) = text.strip_prefix('*') {
        (Test::AnyElement, rest)
    } else {
        let (name, rest) = ncname(text)?;
        // A name followed by `(` is a function call or node-type test
        // (`text()`, `comment()`); `::` an axis.
        if rest.starts_with('(') || rest.starts_with(':') {
            return None;
        }
        (Test::Name(name.to_string()), rest)
    };
    let mut predicates = Vec::new();
    while let Some(inner) = rest.strip_prefix('[') {
        let (predicate, after) = parse_predicate(inner)?;
        predicates.push(predicate);
        rest = after.strip_prefix(']')?;
    }
    Some((Step { test, predicates }, rest))
}

fn parse_predicate(text: &str) -> Option<(Predicate, &str)> {
    if let Some(rest) = text.strip_prefix('@') {
        let (name, rest) = ncname(rest)?;
        let rest = rest.strip_prefix('=')?;
        let quote = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
        let body = &rest[1..];
        let end = body.find(quote)?;
        return Some((
            Predicate::AttributeEquals(name.to_string(), body[..end].to_string()),
            &body[end + 1..],
        ));
    }
    let rest = text.strip_prefix("not(self::")?;
    let (name, rest) = ncname(rest)?;
    Some((
        Predicate::NotSelf(name.to_string()),
        rest.strip_prefix(')')?,
    ))
}

/// An ASCII NCName at the start of `text`, and what follows it. Non-ASCII
/// name characters are legal XPath but outside the subset.
fn ncname(text: &str) -> Option<(&str, &str)> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let end = chars
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
        .map_or(text.len(), |(i, _)| i);
    if text[end..].starts_with(|c: char| !c.is_ascii()) {
        return None;
    }
    Some((&text[..end], &text[end..]))
}

impl Path {
    /// The nodes the expression selects from the document whose only child
    /// is `root`, in document order, cloned; `None` for a tree a namespace
    /// touches anywhere. The subset's name tests are unprefixed, so they match
    /// only elements and attributes in no namespace, which the tree's local
    /// names cannot tell apart from the rest.
    pub fn select(&self, root: &DocElement) -> Option<Vec<DocNode>> {
        if root.any_namespaced() {
            return None;
        }
        // The document node is not an element; model it as one whose only
        // child is the root.
        let document = DocElement::new("", Vec::new(), vec![DocNode::Element(root.clone())]);
        let mut current: Vec<&DocNode> = Vec::new();
        let document_node = DocNode::Element(document);
        current.push(&document_node);
        for step in &self.steps {
            let mut next: Vec<&DocNode> = Vec::new();
            for node in current {
                if let DocNode::Element(parent) = node {
                    next.extend(parent.children.iter().filter(|c| step.matches(c)));
                }
            }
            current = next;
        }
        Some(current.into_iter().cloned().collect())
    }
}

impl Step {
    fn matches(&self, node: &DocNode) -> bool {
        let test = match (&self.test, node) {
            (Test::AnyNode, _) => true,
            (Test::AnyElement, DocNode::Element(_)) => true,
            (Test::Name(name), DocNode::Element(e)) => e.name == *name,
            (_, DocNode::Text(_)) => false,
        };
        test && self.predicates.iter().all(|p| match (p, node) {
            (Predicate::AttributeEquals(name, value), DocNode::Element(e)) => {
                e.attribute(name) == Some(value.as_str())
            }
            (Predicate::AttributeEquals(..), DocNode::Text(_)) => false,
            (Predicate::NotSelf(name), DocNode::Element(e)) => e.name != *name,
            (Predicate::NotSelf(_), DocNode::Text(_)) => true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn tree(xml: &str) -> DocElement {
        let doc = roxmltree::Document::parse(xml).unwrap();
        DocElement::from_roxmltree(doc.root_element()).unwrap()
    }

    fn names(nodes: &[DocNode]) -> Vec<String> {
        nodes
            .iter()
            .map(|n| match n {
                DocNode::Element(e) => format!("<{}>{}", e.name, e.text_content()),
                DocNode::Text(t) => format!("{t:?}"),
            })
            .collect()
    }

    #[test]
    fn the_default_path_follows_the_ancestry() {
        for (ancestry, expected) in [
            (&[][..], "/*/node()[not(self::overloads)]"),
            (&["member"][..], "/*/node()[not(self::overloads)]"),
            (&["doc"][..], "/*/node()[not(self::overloads)]"),
            (
                &["member", "summary"][..],
                "/*/summary/node()[not(self::overloads)]",
            ),
            (
                &["doc", "param", "member", "list"][..],
                "/*/param/*/list/node()[not(self::overloads)]",
            ),
            // A parent named `member` or `doc` anywhere takes the shortcut.
            (
                &["member", "summary", "doc"][..],
                "/*/node()[not(self::overloads)]",
            ),
            (
                &["member", "summary", "Member"][..],
                "/*/node()[not(self::overloads)]",
            ),
            // Those names are tested ignoring case; the others are written
            // into the path as they are spelled.
            (
                &["DOC", "Param", "MEMBER", "list"][..],
                "/*/Param/*/list/node()[not(self::overloads)]",
            ),
        ] {
            assert_eq!(
                default_path(ancestry).unwrap(),
                parse(expected).unwrap(),
                "{ancestry:?}"
            );
        }
    }

    #[test]
    fn an_authored_absolute_path_is_rooted_at_the_entry() {
        for (authored, expected) in [
            ("/summary", "/*/summary"),
            ("summary", "summary"),
            ("member/summary", "member/summary"),
            ("/summary/para", "/*/summary/para"),
        ] {
            assert_eq!(
                authored_path(authored).unwrap(),
                parse(expected).unwrap(),
                "{authored:?}"
            );
        }
    }

    #[test]
    fn selection_is_children_in_document_order() {
        let root = tree(
            r#"<member name="X"><summary>s</summary><overloads>o</overloads><param name="a">pa</param><param name="b">pb</param></member>"#,
        );
        let all = default_path(&["member"]).unwrap().select(&root).unwrap();
        assert_eq!(names(&all), ["<summary>s", "<param>pa", "<param>pb"]);
        let b = authored_path("/param[@name='b']")
            .unwrap()
            .select(&root)
            .unwrap();
        assert_eq!(names(&b), ["<param>pb"]);
        let inside = default_path(&["member", "summary"])
            .unwrap()
            .select(&root)
            .unwrap();
        assert_eq!(names(&inside), ["\"s\""]);
        // Relative to the document node, `summary` names nothing: the
        // document's one child is the entry.
        assert!(
            authored_path("summary")
                .unwrap()
                .select(&root)
                .unwrap()
                .is_empty()
        );
        // The children of two parents: the first parent's before the
        // second's.
        let both = authored_path("/param/node()")
            .unwrap()
            .select(&root)
            .unwrap();
        assert_eq!(names(&both), ["\"pa\"", "\"pb\""]);
        // A text node has no attribute to test, and is no element to name.
        let mixed = tree(r#"<member>t<param name="b">pb</param>u</member>"#);
        let select = |path: &str| names(&authored_path(path).unwrap().select(&mixed).unwrap());
        assert_eq!(select("/node()[@name='b']"), ["<param>pb"]);
        assert_eq!(select("/node()[not(self::param)]"), ["\"t\"", "\"u\""]);
        assert_eq!(select("/*"), ["<param>pb"]);
        // One step from the document node selects the entry itself, whole.
        assert_eq!(
            authored_path("*").unwrap().select(&root).unwrap(),
            [DocNode::Element(root.clone())]
        );
        // A namespace anywhere in the tree, on an element or an attribute,
        // declines the selection.
        for xml in [
            r#"<member><summary xmlns="urn:x">s</summary></member>"#,
            r#"<member><summary xml:lang="en">s</summary></member>"#,
            r#"<member><summary>s</summary><param xml:lang="en">p</param></member>"#,
            r#"<member><summary>s<para>p</para><para xmlns="urn:x">q</para></summary></member>"#,
        ] {
            assert_eq!(
                default_path(&["member"]).unwrap().select(&tree(xml)),
                None,
                "{xml}"
            );
        }
    }

    /// Each boundary of the parser from its refusing side, each beside an
    /// expression one edit away that it takes.
    #[test]
    fn outside_the_subset_is_unsupported() {
        for text in [
            "//summary",
            "/*//summary",
            "/*/summary/text()",
            "/*/param[1]",
            "/*/param[@name = 'a']",
            "/*/x:summary",
            "/*/param[@name='unterminated]",
            "/",
            "",
            "/*/",
            "/*/following-sibling::x",
            "count(/*)",
            // whitespace on either side of each predicate token
            "/*/param[@name ='a']",
            "/*/param[@name= 'a']",
            "/*/param[@ name='a']",
            "/*/param[ @name='a']",
            "/*/param[@name='a' ]",
            "/*/node()[not( self::overloads)]",
            "/*/node()[not(self:: overloads)]",
            "/*/node()[not(self::overloads )]",
            "/*/ summary",
            "/ summary",
            " /summary",
            // a value that is not a quoted literal
            "/*/param[@name=aba]",
            "/*/param[@name=a]",
            "/*/param[@name=#a#]",
            "/*/param[@name=`a`]",
            "/*/param[@name='a'b']",
            "/*/param[@name=\"a\"b\"]",
            "/*/param[@name='a\"]",
            // an unclosed predicate or `not(`
            "/*/param[@name='a'",
            "/*/node()[not(self::overloads)",
            "/*/node()[not(self::overloads]",
            "/*/param[@name='a']]",
            // a predicate cut short at each token
            "/*/param[",
            "/*/param[@",
            "/*/param[@name",
            "/*/param[@name=",
            "/*/param[@name'a']",
            "/*/node()[not(",
            "/*/node()[not(self::",
            // a step that does not follow a `/`
            "/*/summary*",
            "/*/summary[@name='a']param",
            "/*/node()node()",
            // names outside the ASCII NCName subset
            "/*/1summary",
            "/*/-summary",
            "/*/.summary",
            "/*/ésummary",
            "/*/summé",
            "/*/param[@1name='a']",
            "/*/node()[not(self::1x)]",
            // another predicate or function form
            "/*/node()[self::overloads]",
            "/*/node()[not(child::overloads)]",
            "/*/summary()",
        ] {
            assert!(parse(text).is_err(), "{text:?} parsed");
        }
        for text in [
            "/*/param[@name='a']",
            "/*/param[@name=\"a\"]",
            "/*/param[@name='a\"b']",
            "/*/param[@name=\"a'b\"]",
            "/*/param[@name='']",
            "/*/node()[not(self::overloads)]",
            "/*/summary1",
            "/*/_summary",
            "/*/s-u.m_1",
            "/*/param[@name='a'][not(self::x)][@cref='b']",
            "/*/summary/*",
            "/summary",
            "/*/param[@name='é]/[x']",
        ] {
            assert!(parse(text).is_ok(), "{text:?} refused");
        }
    }

    /// The term bound from both sides, however the terms split between
    /// steps and predicates: every path of `MAX_TERMS` terms parses and
    /// every path of one more is refused, for every number of steps with
    /// the predicates all on the first step, all on the last, or dealt
    /// round the steps in turn, and for two steps every split of the
    /// predicates between them.
    #[test]
    fn the_term_bound_is_inclusive() {
        let path = |counts: &[usize]| {
            counts
                .iter()
                .map(|&n| format!("*{}", "[not(self::x)]".repeat(n)))
                .collect::<Vec<_>>()
                .join("/")
        };
        let mut checked = 0;
        for terms in [MAX_TERMS, MAX_TERMS + 1] {
            let mut splits: Vec<Vec<usize>> = Vec::new();
            for steps in 1..=terms {
                let predicates = terms - steps;
                let mut first = vec![0; steps];
                first[0] = predicates;
                let mut last = vec![0; steps];
                last[steps - 1] = predicates;
                let dealt = (0..steps)
                    .map(|i| predicates / steps + usize::from(i < predicates % steps))
                    .collect();
                splits.extend([first, last, dealt]);
            }
            splits.extend((0..=terms - 2).map(|on_first| vec![on_first, terms - 2 - on_first]));
            for counts in splits {
                assert_eq!(counts.len() + counts.iter().sum::<usize>(), terms);
                assert_eq!(
                    parse(&format!("/{}", path(&counts))).is_ok(),
                    terms <= MAX_TERMS,
                    "{terms} terms as {counts:?}"
                );
                checked += 1;
            }
        }
        assert_eq!(
            checked,
            3 * (MAX_TERMS + MAX_TERMS + 1) + (MAX_TERMS - 1) + MAX_TERMS
        );
    }

    /// Element names spanning the case and the NCName characters the subset
    /// takes; the case variants of `summary` and `overloads` tell a
    /// case-blind comparison from the exact one.
    const NAMES: &[&str] = &[
        "summary",
        "Summary",
        "overloads",
        "Overloads",
        "param",
        "_x",
        "a-b.c1",
    ];
    const ATTRIBUTES: &[&str] = &["name", "cref"];
    /// Attribute values: a case variant (`A`), the empty value, each quote,
    /// and a multibyte character beside the subset's own punctuation.
    const VALUES: &[&str] = &["a", "A", "b", "", "it's", "say \"x\"", "é]/[x"];

    /// A name of [`NAMES`], half the time from its two case pairs.
    fn name() -> impl Strategy<Value = &'static str> + Clone {
        prop_oneof![
            prop::sample::select(&NAMES[..4]),
            prop::sample::select(NAMES)
        ]
    }

    /// A value of [`VALUES`], half the time `a` or `A`.
    fn value() -> impl Strategy<Value = &'static str> + Clone {
        prop_oneof![
            prop::sample::select(&VALUES[..2]),
            prop::sample::select(VALUES)
        ]
    }

    fn step() -> impl Strategy<Value = Step> {
        let test = prop_oneof![
            2 => name().prop_map(|n| Test::Name(n.to_owned())),
            3 => Just(Test::AnyElement),
            3 => Just(Test::AnyNode),
        ];
        let predicate = prop_oneof![
            2 => (prop::sample::select(ATTRIBUTES), value())
                .prop_map(|(a, v)| Predicate::AttributeEquals(a.to_owned(), v.to_owned())),
            3 => name().prop_map(|n| Predicate::NotSelf(n.to_owned())),
        ];
        (test, prop::collection::vec(predicate, 0..3))
            .prop_map(|(test, predicates)| Step { test, predicates })
    }

    fn path() -> impl Strategy<Value = Path> {
        prop::collection::vec(step(), 1..5).prop_map(|steps| Path { steps })
    }

    /// A path to select with: mostly rooted at the entry by a bare `*`, as
    /// every path Roslyn builds is, then up to three more steps, so that a
    /// selection is often non-empty and often spans several parents.
    fn selection_path() -> impl Strategy<Value = Path> {
        let entry = prop_oneof![
            3 => Just(Step {
                test: Test::AnyElement,
                predicates: Vec::new(),
            }),
            1 => step(),
        ];
        (entry, prop::collection::vec(step(), 0..4)).prop_map(|(entry, rest)| Path {
            steps: std::iter::once(entry).chain(rest).collect(),
        })
    }

    /// `path` as XPath text, rooted or not, each literal in whichever quote
    /// it does not hold (`'` where it holds neither and `single` is set).
    fn print(path: &Path, rooted: bool, single: bool) -> String {
        let mut out = String::new();
        for (i, step) in path.steps.iter().enumerate() {
            if rooted || i > 0 {
                out.push('/');
            }
            match &step.test {
                Test::Name(name) => out.push_str(name),
                Test::AnyElement => out.push('*'),
                Test::AnyNode => out.push_str("node()"),
            }
            for predicate in &step.predicates {
                match predicate {
                    Predicate::AttributeEquals(name, value) => {
                        let quote = if value.contains('\'') || (!single && !value.contains('"')) {
                            '"'
                        } else {
                            '\''
                        };
                        out.push_str(&format!("[@{name}={quote}{value}{quote}]"));
                    }
                    Predicate::NotSelf(name) => out.push_str(&format!("[not(self::{name})]")),
                }
            }
        }
        out
    }

    /// A namespace-free element tree over [`NAMES`], each element with or
    /// without a `name` and a `cref` from [`VALUES`], text runs among the
    /// elements.
    fn element() -> impl Strategy<Value = DocElement> {
        let attributes = (
            prop::option::weighted(0.8, value()),
            prop::option::weighted(0.8, value()),
        )
            .prop_map(|(name, cref)| {
                let mut attributes = Vec::new();
                if let Some(v) = name {
                    attributes.push(("name".to_owned(), v.to_owned()));
                }
                if let Some(v) = cref {
                    attributes.push(("cref".to_owned(), v.to_owned()));
                }
                attributes
            });
        let leaf = (name(), attributes.clone())
            .prop_map(|(name, attributes)| DocElement::new(name, attributes, Vec::new()));
        leaf.prop_recursive(4, 96, 3, move |inner| {
            (
                name(),
                attributes.clone(),
                prop::collection::vec(
                    prop_oneof![
                        3 => inner.prop_map(DocNode::Element),
                        1 => "[xy ]{1,2}".prop_map(DocNode::Text),
                    ],
                    1..5,
                ),
            )
                .prop_map(|(name, attributes, children)| {
                    DocElement::new(name, attributes, children)
                })
        })
    }

    /// Whether `node` passes `step`, read off the subset's definition: a name
    /// test takes an element of exactly that name, `*` any element, `node()`
    /// any node; `[@a='v']` an element whose `a` is `v`; `[not(self::n)]`
    /// anything but an element named exactly `n`.
    fn passes(step: &Step, node: &DocNode) -> bool {
        let element = match node {
            DocNode::Element(e) => Some(e),
            DocNode::Text(_) => None,
        };
        let test = match &step.test {
            Test::AnyNode => true,
            Test::AnyElement => element.is_some(),
            Test::Name(name) => element.is_some_and(|e| e.name == *name),
        };
        test && step.predicates.iter().all(|predicate| match predicate {
            Predicate::AttributeEquals(name, value) => {
                element.is_some_and(|e| e.attributes.iter().any(|(n, v)| n == name && v == value))
            }
            Predicate::NotSelf(name) => !element.is_some_and(|e| e.name == *name),
        })
    }

    /// The reference selection: every node of the document, walked once in
    /// document order (preorder from the document node, whose one child is
    /// `root`), kept where it sits exactly as many levels down as the path
    /// has steps and it and each of its ancestors below the document pass
    /// the step at their level.
    fn reference(path: &Path, root: &DocElement) -> Vec<DocNode> {
        fn walk(path: &Path, node: &DocNode, level: usize, out: &mut Vec<DocNode>) {
            if !passes(&path.steps[level], node) {
                return;
            }
            if level + 1 == path.steps.len() {
                out.push(node.clone());
                return;
            }
            if let DocNode::Element(e) = node {
                for child in &e.children {
                    walk(path, child, level + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(path, &DocNode::Element(root.clone()), 0, &mut out);
        out
    }

    proptest! {
        /// Every expression of the subset parses back to the steps and
        /// predicates it was printed from, with either quote, rooted or not.
        #[test]
        fn every_expression_of_the_subset_parses_to_what_it_says(
            path in path(),
            rooted in any::<bool>(),
            single in any::<bool>(),
        ) {
            prop_assert_eq!(parse(&print(&path, rooted, single)), Ok(path));
        }

        /// The selection is the reference's: the same nodes, whole, in
        /// document order.
        #[test]
        fn selection_is_the_references(root in element(), path in selection_path()) {
            prop_assert_eq!(path.select(&root), Some(reference(&path, &root)));
        }
    }

    /// What one drawn case puts the selection through, counted by
    /// [`the_selection_generator_reaches_each_boundary`]. A comparison is
    /// counted only where it decides: the node meets the step in every
    /// other respect and leads on through the rest of the path to a
    /// selected node, so an exact and a case-blind comparison (or, for a
    /// text node, a true and a false attribute test) select differently.
    #[derive(Default)]
    struct Reached {
        /// Something selected at all.
        nonempty: bool,
        /// Nodes selected under two or more parents (document order across
        /// parents).
        several_parents: bool,
        /// A text node met by `node()` under an attribute test.
        text_under_attribute: bool,
        /// A name test, an element named as it is but for case.
        name_case: bool,
        /// A `not(self::…)`, an element named as it is but for case.
        not_self_case: bool,
        /// An attribute test, an element whose attribute holds its value but
        /// for case.
        attribute_case: bool,
    }

    fn reached(path: &Path, root: &DocElement) -> Reached {
        let mut out = Reached::default();
        let mut frontier = vec![DocNode::Element(root.clone())];
        for (level, step) in path.steps.iter().enumerate() {
            let candidates: Vec<&DocNode> = if level == 0 {
                frontier.iter().collect()
            } else {
                frontier
                    .iter()
                    .filter_map(|n| match n {
                        DocNode::Element(e) => Some(e.children.iter()),
                        DocNode::Text(_) => None,
                    })
                    .flatten()
                    .collect()
            };
            let parents = frontier
                .iter()
                .filter(|parent| match parent {
                    DocNode::Element(e) => level > 0 && e.children.iter().any(|c| passes(step, c)),
                    DocNode::Text(_) => false,
                })
                .count();
            if level + 1 == path.steps.len() && parents >= 2 {
                out.several_parents = true;
            }
            let mut next = Vec::new();
            for node in candidates {
                // Whether `node` meets the step's test and every predicate
                // but the `skip`th.
                let meets_but = |skip: Option<usize>, test: bool| {
                    (!test
                        || passes(
                            &Step {
                                test: step.test.clone(),
                                predicates: Vec::new(),
                            },
                            node,
                        ))
                        && step.predicates.iter().enumerate().all(|(i, p)| {
                            Some(i) == skip
                                || passes(
                                    &Step {
                                        test: Test::AnyNode,
                                        predicates: vec![p.clone()],
                                    },
                                    node,
                                )
                        })
                };
                let case_only = |a: &str, b: &str| a != b && a.eq_ignore_ascii_case(b);
                // A comparison here decides the selection only where the
                // node, once past this step, leads to a selected node.
                let leads_on = selects_below(&path.steps[level + 1..], node);
                match node {
                    DocNode::Text(_) => {
                        if leads_on
                            && step.test == Test::AnyNode
                            && step
                                .predicates
                                .iter()
                                .any(|p| matches!(p, Predicate::AttributeEquals(..)))
                        {
                            out.text_under_attribute = true;
                        }
                    }
                    DocNode::Element(_) if !leads_on => {}
                    DocNode::Element(e) => {
                        if let Test::Name(n) = &step.test
                            && case_only(n, &e.name)
                            && meets_but(None, false)
                        {
                            out.name_case = true;
                        }
                        for (i, predicate) in step.predicates.iter().enumerate() {
                            match predicate {
                                Predicate::NotSelf(n) => {
                                    if case_only(n, &e.name) && meets_but(Some(i), true) {
                                        out.not_self_case = true;
                                    }
                                }
                                Predicate::AttributeEquals(a, v) => {
                                    if e.attribute(a).is_some_and(|actual| case_only(actual, v))
                                        && meets_but(Some(i), true)
                                    {
                                        out.attribute_case = true;
                                    }
                                }
                            }
                        }
                    }
                }
                if passes(step, node) {
                    next.push(node.clone());
                }
            }
            frontier = next;
        }
        out.nonempty = !frontier.is_empty();
        out
    }

    /// Whether `rest`, applied below `node`, selects anything: true for no
    /// steps left, else some child passes the next step and leads on.
    fn selects_below(rest: &[Step], node: &DocNode) -> bool {
        let Some((step, rest)) = rest.split_first() else {
            return true;
        };
        match node {
            DocNode::Element(e) => e
                .children
                .iter()
                .any(|c| passes(step, c) && selects_below(rest, c)),
            DocNode::Text(_) => false,
        }
    }

    /// The selection property's generators reach each boundary of
    /// [`Step::matches`] and of the walk: without this the property could
    /// pass by drawing only cases that select nothing.
    #[test]
    fn the_selection_generator_reaches_each_boundary() {
        use proptest::strategy::ValueTree;
        use proptest::test_runner::TestRunner;
        let mut runner = TestRunner::deterministic();
        let (trees, paths) = (element(), selection_path());
        let draws = 1000;
        let mut counts = [0usize; 6];
        for _ in 0..draws {
            let root = trees.new_tree(&mut runner).unwrap().current();
            let path = paths.new_tree(&mut runner).unwrap().current();
            let r = reached(&path, &root);
            for (count, hit) in counts.iter_mut().zip([
                r.nonempty,
                r.several_parents,
                r.text_under_attribute,
                r.name_case,
                r.not_self_case,
                r.attribute_case,
            ]) {
                *count += usize::from(hit);
            }
        }
        // Each in at least 2% of the draws.
        assert!(
            counts.iter().all(|&c| c >= draws / 50),
            "{counts:?} of {draws}"
        );
    }
}
