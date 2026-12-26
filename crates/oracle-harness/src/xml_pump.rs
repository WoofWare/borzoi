//! Nesting pumps: documents that repeat a path of a real XML document until it
//! is thousands of levels deep, for checking that a reader of untrusted XML
//! never recurses once per level.
//!
//! `roxmltree` itself parses iteratively, but code that walks the tree it
//! returns can still recurse per element, and on a deep enough file that
//! overflows the stack — which aborts the process rather than panicking, so no
//! `catch_unwind` recovers it. Such a walk only recurses along the paths its
//! grammar recurses through (`<Choose>` → `<When>` → `<Choose>` in MSBuild), so
//! a hand-written deep `<i><i><i>…` document misses it. A pump finds it
//! without knowing the grammar: for every element `D` and ancestor `A` at most a
//! few levels above it, the document with `A`'s content up to `D` repeated
//! `k` times, so every path the inputs contain recurs `k` deep. Feed the
//! pumps an input that holds every construct of the grammar.
//!
//! Each pump is well-formed: element `A` is `prefix D suffix`, where `prefix`
//! holds the start tags from `A` down to `D`'s parent and `suffix` their end
//! tags, so `prefixᵏ D suffixᵏ` balances.

use std::collections::HashSet;

/// One pumped document.
pub struct Pump {
    /// The element path that recurs, `A/…/D`, for naming a failure.
    pub path: String,
    /// How many times the path recurs.
    pub repeats: usize,
    /// The pumped document.
    pub text: String,
}

/// Every pump of `source` along a path of at most `max_span` element levels
/// (`A` a proper ancestor of `D`, `depth(D) - depth(A) <= max_span`), each path
/// repeated so the document is about `levels` elements deeper, but never so
/// many times that the pumped region exceeds `byte_budget`. A path is pumped
/// once, at its first occurrence: the same tag path elsewhere in the document
/// recurses through the same code. A path is of names as written, prefix and
/// all, as a reader that matches qualified names (MSBuild) tells them apart:
/// `ext:When` is not `When` to it, and a walk may take one where it skips the
/// other.
///
/// Panics if `source` is not well-formed XML: the pumps of a malformed input
/// test nothing.
pub fn pumps(source: &str, max_span: usize, levels: usize, byte_budget: usize) -> Vec<Pump> {
    let doc = roxmltree::Document::parse(source)
        .unwrap_or_else(|e| panic!("a pump input must be well-formed XML: {e}"));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for d in doc.descendants().filter(roxmltree::Node::is_element) {
        let mut path = vec![written_name(source, d).to_owned()];
        for (span, a) in (1..=max_span).zip(d.ancestors().skip(1).filter(|n| n.is_element())) {
            path.insert(0, written_name(source, a).to_owned());
            let key = path.join("/");
            if !seen.insert(key.clone()) {
                continue;
            }
            let (a_range, d_range) = (a.range(), d.range());
            let prefix = &source[a_range.start..d_range.start];
            let suffix = &source[d_range.end..a_range.end];
            let unit = prefix.len() + suffix.len();
            let repeats = (levels / span).min(byte_budget / unit.max(1));
            if repeats < 2 {
                continue;
            }
            let mut text = String::with_capacity(source.len() + unit * repeats);
            text.push_str(&source[..a_range.start]);
            for _ in 0..repeats {
                text.push_str(prefix);
            }
            text.push_str(&source[d_range.clone()]);
            for _ in 0..repeats {
                text.push_str(suffix);
            }
            text.push_str(&source[a_range.end..]);
            out.push(Pump {
                path: key,
                repeats,
                text,
            });
        }
    }
    out
}

/// The name of the element `node` of `source` as written, prefix and all.
fn written_name<'a>(source: &'a str, node: roxmltree::Node<'_, '_>) -> &'a str {
    let tag = &source[node.range().start + 1..];
    let end = tag
        .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        .unwrap_or(tag.len());
    &tag[..end]
}

/// The stack the pumps run on: Rust's default for a spawned thread, and what
/// every test thread gets. A reader that survives a pump here survives it on
/// any thread the LSP runs it on.
pub const PUMP_STACK_BYTES: usize = 2 << 20;

/// Run `f` on a fresh thread with a [`PUMP_STACK_BYTES`] stack, returning its
/// result, or re-raising its panic on the caller's thread.
///
/// A stack overflow in `f` aborts the whole test binary: that is the failure
/// the pumps exist to show, and it is loud, if blunt. The thread is named
/// `pump <label>`, and on macOS and Linux Rust's overflow handler writes
/// `thread 'pump <label>' (<id>) has overflowed its stack` to the process's
/// own stderr, which libtest does not capture, before it aborts: so the
/// abort names its case under the default capture. An abort that is not a
/// stack overflow (`std::process::abort()`, a failed allocation) names no
/// case.
pub fn on_pump_stack<T: Send + 'static>(label: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let handle = std::thread::Builder::new()
        .name(format!("pump {label}"))
        .stack_size(PUMP_STACK_BYTES)
        .spawn(f)
        .expect("spawn a pump thread");
    match handle.join() {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// The deepest element nesting in `text` (an element at top level is 1).
    fn depth(text: &str) -> usize {
        let doc = roxmltree::Document::parse(text).expect("a pump is well-formed");
        doc.descendants()
            .map(|n| n.ancestors().filter(|a| a.is_element()).count())
            .max()
            .unwrap_or(0)
    }

    /// The depth of the deepest element at or below the first element named
    /// `name`, counted from the document's top.
    fn deepest_under(source: &str, name: &str) -> usize {
        let doc = roxmltree::Document::parse(source).unwrap();
        let a = doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == name)
            .unwrap();
        a.descendants()
            .map(|n| n.ancestors().filter(|a| a.is_element()).count())
            .max()
            .unwrap()
    }

    #[test]
    fn every_pump_is_well_formed_and_as_deep_as_it_claims() {
        // Every tag is distinct, so a path's first segment names its `A`.
        let source = r#"<?xml version="1.0"?>
<!-- lead -->
<P xmlns="urn:x"><A k="v"><B>t<C/><![CDATA[<D>]]></B><B2/></A><E>x</E></P>"#;
        let base = depth(source);
        let pumps = pumps(source, 3, 100, 1 << 20);
        let paths: Vec<&str> = pumps.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "P/A", "A/B", "P/A/B", "B/C", "A/B/C", "P/A/B/C", "A/B2", "P/A/B2", "P/E"
            ]
        );
        for pump in &pumps {
            let span = pump.path.matches('/').count();
            assert_eq!(pump.repeats, 100 / span, "{}", pump.path);
            // The innermost copy of `A` sits `(repeats - 1) * span` levels
            // below the original, with all of `A`'s content inside it.
            let a = pump.path.split('/').next().unwrap();
            assert_eq!(
                depth(&pump.text),
                base.max(deepest_under(source, a) + (pump.repeats - 1) * span),
                "{}",
                pump.path
            );
        }
        // The same document as a tree, so each pump's text is held to the
        // tree model's too.
        let element = |name, attribute, content: Vec<Content>| Element {
            name,
            attribute,
            short: true,
            content,
        };
        let doc = Document {
            lead: "<?xml version=\"1.0\"?>\n<!-- lead -->\n",
            root: element(
                "P",
                " xmlns=\"urn:x\"",
                vec![
                    Content::Element(element(
                        "A",
                        " k=\"v\"",
                        vec![
                            Content::Element(element(
                                "B",
                                "",
                                vec![
                                    Content::Other("t"),
                                    Content::Element(element("C", "", vec![])),
                                    Content::Other("<![CDATA[<D>]]>"),
                                ],
                            )),
                            Content::Element(element("B2", "", vec![])),
                        ],
                    )),
                    Content::Element(element("E", "", vec![Content::Other("x")])),
                ],
            ),
            tail: "",
        };
        assert_eq!(write_document(doc.lead, &doc.root, doc.tail), source);
        let got: Vec<(String, usize, String)> = pumps
            .into_iter()
            .map(|p| (p.path, p.repeats, p.text))
            .collect();
        assert_eq!(got, model(&doc, 3, 100, 1 << 20));
    }

    /// The repeats are the most whole units that fit the byte budget, and a
    /// path that fits fewer than two is not pumped: each side of each bound,
    /// for a unit of 7 bytes (`<a>` and `</a>`).
    #[test]
    fn the_byte_budget_caps_the_repeats() {
        let source = "<a><b>0123456789</b></a>";
        for (budget, repeats) in [
            (0, None),
            (6, None),
            (7, None),
            (13, None),
            (14, Some(2)),
            (20, Some(2)),
            (21, Some(3)),
            (69, Some(9)),
            (70, Some(10)),
        ] {
            let got = pumps(source, 1, 1_000_000, budget);
            let Some(repeats) = repeats else {
                assert!(got.is_empty(), "budget {budget}");
                continue;
            };
            let [pump] = <[Pump; 1]>::try_from(got).ok().expect("one path");
            assert_eq!(pump.path, "a/b");
            assert_eq!(pump.repeats, repeats, "budget {budget}");
            assert_eq!(
                pump.text,
                format!(
                    "{}<b>0123456789</b>{}",
                    "<a>".repeat(repeats),
                    "</a>".repeat(repeats)
                ),
                "budget {budget}"
            );
        }
    }

    /// `levels` caps the repeats as the budget does: `levels / span` of them,
    /// and nothing below two.
    #[test]
    fn the_levels_cap_the_repeats() {
        let source = "<a><b><c/></b></a>";
        for (levels, expected) in [
            (0, vec![]),
            (1, vec![]),
            (2, vec![("a/b", 2), ("b/c", 2)]),
            (3, vec![("a/b", 3), ("b/c", 3)]),
            (4, vec![("a/b", 4), ("b/c", 4), ("a/b/c", 2)]),
            (5, vec![("a/b", 5), ("b/c", 5), ("a/b/c", 2)]),
        ] {
            let got: Vec<(String, usize)> = pumps(source, 2, levels, 1 << 20)
                .into_iter()
                .map(|p| (p.path, p.repeats))
                .collect();
            let expected: Vec<(String, usize)> = expected
                .into_iter()
                .map(|(p, r)| (p.to_owned(), r))
                .collect();
            assert_eq!(got, expected, "levels {levels}");
        }
    }

    /// A malformed input is refused loudly, not answered with no pumps, under
    /// bounds that would pump it and under each bound that would leave a
    /// well-formed input none.
    #[test]
    fn a_malformed_input_panics() {
        for source in ["<a>", "", "<a></b>"] {
            for (max_span, levels, byte_budget) in [
                (3, 100, 1 << 20),
                (0, 100, 1 << 20),
                (3, 0, 1 << 20),
                (3, 100, 0),
            ] {
                let caught = crate::panic_silence::catch_unwind_silent(|| {
                    pumps(source, max_span, levels, byte_budget)
                });
                let bounds = (max_span, levels, byte_budget);
                assert!(caught.is_err(), "{source:?} was pumped under {bounds:?}");
                let panic = crate::panic_silence::take_silenced_panic().expect("captured");
                assert!(
                    panic
                        .message
                        .starts_with("a pump input must be well-formed XML: "),
                    "{source:?} under {bounds:?}: {:?}",
                    panic.message
                );
            }
        }
    }

    /// A generated element: its name, the attribute text after it, and its
    /// content, written self-closing when it has none and `short` is set.
    #[derive(Debug, Clone)]
    struct Element {
        name: &'static str,
        attribute: &'static str,
        short: bool,
        content: Vec<Content>,
    }

    #[derive(Debug, Clone)]
    enum Content {
        Element(Element),
        /// Character data, a CDATA section, a comment or a processing
        /// instruction, written as it is.
        Other(&'static str),
    }

    /// A generated document: what precedes the root, the root, what follows.
    #[derive(Debug, Clone)]
    struct Document {
        lead: &'static str,
        root: Element,
        tail: &'static str,
    }

    fn write_element(e: &Element, out: &mut String) {
        out.push('<');
        out.push_str(e.name);
        out.push_str(e.attribute);
        if e.content.is_empty() && e.short {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for c in &e.content {
            match c {
                Content::Element(child) => write_element(child, out),
                Content::Other(text) => out.push_str(text),
            }
        }
        out.push_str("</");
        out.push_str(e.name);
        out.push('>');
    }

    fn write_document(lead: &str, root: &Element, tail: &str) -> String {
        let mut out = lead.to_owned();
        write_element(root, &mut out);
        out.push_str(tail);
        out
    }

    fn written_len(e: &Element) -> usize {
        let mut out = String::new();
        write_element(e, &mut out);
        out.len()
    }

    /// `e` with the element reached by the content indices `steps` replaced
    /// by `with`.
    fn replaced(e: &Element, steps: &[usize], with: Element) -> Element {
        let Some((&first, rest)) = steps.split_first() else {
            return with;
        };
        let mut e = e.clone();
        let Content::Element(child) = &e.content[first] else {
            unreachable!("a step names an element");
        };
        e.content[first] = Content::Element(replaced(child, rest, with));
        e
    }

    /// `a` nested in itself `k` times along `steps`, with `d` innermost.
    fn nested(a: &Element, steps: &[usize], k: usize, d: &Element) -> Element {
        let inner = if k == 1 {
            d.clone()
        } else {
            nested(a, steps, k - 1, d)
        };
        replaced(a, steps, inner)
    }

    /// An element with the content indices that reach it from the root.
    type Placed<'e> = (&'e Element, Vec<usize>);

    /// Every element under `e`, in document order, each as the chain of
    /// elements from the root down to it.
    fn chains<'e>(
        e: &'e Element,
        steps: &mut Vec<usize>,
        chain: &mut Vec<Placed<'e>>,
        out: &mut Vec<Vec<Placed<'e>>>,
    ) {
        chain.push((e, steps.clone()));
        out.push(chain.clone());
        for (i, c) in e.content.iter().enumerate() {
            if let Content::Element(child) = c {
                steps.push(i);
                chains(child, steps, chain, out);
                steps.pop();
            }
        }
        chain.pop();
    }

    /// The pumps of `doc`, worked out on the tree: every chain of elements
    /// `A … D` at most `max_span` levels long, in document order of `D` and
    /// then by length, the first occurrence of each chain of names only; the
    /// most repeats `r` with `r * span <= levels` and `r` copies of what `A`
    /// holds around `D` within `byte_budget`; and the document rewritten with
    /// `A` nested in itself `r` times.
    fn model(
        doc: &Document,
        max_span: usize,
        levels: usize,
        byte_budget: usize,
    ) -> Vec<(String, usize, String)> {
        let mut all = Vec::new();
        chains(&doc.root, &mut Vec::new(), &mut Vec::new(), &mut all);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for chain in all {
            let (d, d_steps) = chain.last().expect("a chain ends at its element");
            for span in 1..=max_span.min(chain.len() - 1) {
                let (a, a_steps) = &chain[chain.len() - 1 - span];
                let path = chain[chain.len() - 1 - span..]
                    .iter()
                    .map(|(e, _)| e.name)
                    .collect::<Vec<_>>()
                    .join("/");
                if !seen.insert(path.clone()) {
                    continue;
                }
                let unit = written_len(a) - written_len(d);
                let repeats = (0..=levels)
                    .take_while(|r| r * span <= levels && r * unit <= byte_budget)
                    .last()
                    .unwrap_or(0);
                if repeats < 2 {
                    continue;
                }
                let a_to_d = &d_steps[a_steps.len()..];
                let pumped = replaced(&doc.root, a_steps, nested(a, a_to_d, repeats, d));
                out.push((path, repeats, write_document(doc.lead, &pumped, doc.tail)));
            }
        }
        out
    }

    fn element() -> impl Strategy<Value = Element> {
        // Multi-byte characters in names, attributes and text, so a unit
        // counted in anything but bytes is seen.
        // A prefixed name beside its local name, which a path tells apart: the
        // root binds the prefix ([`document`]).
        let name = proptest::sample::select(vec!["a", "b", "é", "p:a"]);
        let attribute = proptest::sample::select(vec![
            "",
            " k=\"v\"",
            " xmlns=\"urn:x\"",
            " k='&gt;/'",
            " k=\"中\"",
        ]);
        let other = proptest::sample::select(vec![
            "t",
            " ",
            "&amp;",
            "🦀",
            "<![CDATA[<a>]]>",
            "<!--<b>-->",
            "<?pi <é>?>",
        ]);
        let leaf = (name.clone(), attribute.clone(), any::<bool>()).prop_map(
            |(name, attribute, short)| Element {
                name,
                attribute,
                short,
                content: Vec::new(),
            },
        );
        // Beside the spine: an empty element, one holding another, or
        // something that is not an element.
        let beside = prop_oneof![
            2 => leaf.clone().prop_map(Content::Element),
            1 => (name.clone(), attribute.clone(), leaf.clone()).prop_map(|(name, attribute, child)| {
                Content::Element(Element {
                    name,
                    attribute,
                    short: false,
                    content: vec![Content::Element(child)],
                })
            }),
            2 => other.prop_map(Content::Other),
        ];
        // A spine of 1 to 6 elements, so every span up to the longest a
        // caller asks for has a chain to pump, each with up to two things
        // beside its child on the spine.
        (0usize..=5).prop_flat_map(move |depth| {
            let mut spine = leaf.clone().boxed();
            for _ in 0..depth {
                spine = (
                    name.clone(),
                    attribute.clone(),
                    proptest::collection::vec(beside.clone(), 0..3),
                    spine,
                    any::<proptest::sample::Index>(),
                )
                    .prop_map(|(name, attribute, mut content, child, at)| {
                        content.insert(at.index(content.len() + 1), Content::Element(child));
                        Element {
                            name,
                            attribute,
                            short: false,
                            content,
                        }
                    })
                    .boxed();
            }
            spine
        })
    }

    /// `attribute`, the root's, with the prefix `p` bound beside it.
    fn binding_the_prefix(attribute: &'static str) -> &'static str {
        match attribute {
            "" => " xmlns:p=\"urn:p\"",
            " k=\"v\"" => " k=\"v\" xmlns:p=\"urn:p\"",
            " xmlns=\"urn:x\"" => " xmlns=\"urn:x\" xmlns:p=\"urn:p\"",
            " k='&gt;/'" => " k='&gt;/' xmlns:p=\"urn:p\"",
            " k=\"中\"" => " k=\"中\" xmlns:p=\"urn:p\"",
            other => unreachable!("no root attribute {other:?}"),
        }
    }

    fn document() -> impl Strategy<Value = Document> {
        (
            proptest::sample::select(vec![
                "",
                " ",
                "\n\t",
                "<?xml version=\"1.0\"?>\n",
                "<?xml version=\"1.0\"?>\n<!-- <a> -->\n",
            ]),
            element(),
            proptest::sample::select(vec!["", "\n ", "\n<!-- </a> -->"]),
        )
            .prop_map(|(lead, mut root, tail)| {
                root.attribute = binding_the_prefix(root.attribute);
                Document { lead, root, tail }
            })
    }

    proptest! {
        /// Every pump, its repeats and its text are the tree model's, over
        /// documents whose names repeat (so a chain of names recurs), spans
        /// from none to the longest chain and past it, and level and byte
        /// bounds on each side of two repeats.
        #[test]
        fn the_pumps_are_the_tree_models(
            doc in document(),
            max_span in 0usize..=7,
            levels in 0usize..=14,
            byte_budget in prop_oneof![1 => 0usize..=300, 2 => 300usize..=4000],
        ) {
            let source = write_document(doc.lead, &doc.root, doc.tail);
            let got: Vec<(String, usize, String)> = pumps(&source, max_span, levels, byte_budget)
                .into_iter()
                .map(|p| (p.path, p.repeats, p.text))
                .collect();
            prop_assert_eq!(got, model(&doc, max_span, levels, byte_budget), "{}", source);
        }
    }

    /// At a chain of seven elements, the longest span is pumped when
    /// `max_span` reaches it and not one below, and a `max_span` past it
    /// adds nothing.
    #[test]
    fn the_span_bound_holds_at_the_longest_chain() {
        let mut spine = Element {
            name: "v",
            attribute: "",
            short: true,
            content: Vec::new(),
        };
        for name in ["u", "t", "s", "r", "q", "p"] {
            spine = Element {
                name,
                attribute: "",
                short: false,
                content: vec![Content::Other("x"), Content::Element(spine)],
            };
        }
        let doc = Document {
            lead: "",
            root: spine,
            tail: "",
        };
        let source = write_document(doc.lead, &doc.root, doc.tail);
        for (max_span, longest) in [(5, false), (6, true), (7, true)] {
            let got: Vec<(String, usize, String)> = pumps(&source, max_span, 12, 1 << 20)
                .into_iter()
                .map(|p| (p.path, p.repeats, p.text))
                .collect();
            assert_eq!(
                got.iter().any(|(path, ..)| path == "p/q/r/s/t/u/v"),
                longest,
                "max_span {max_span}"
            );
            assert_eq!(
                got,
                model(&doc, max_span, 12, 1 << 20),
                "max_span {max_span}"
            );
        }
    }

    /// What this thread's stack holds, as the platform's threads library
    /// reports it.
    #[cfg(target_os = "macos")]
    fn this_threads_stack_bytes() -> usize {
        // SAFETY: `pthread_self` names the calling thread, which is running.
        unsafe { libc::pthread_get_stacksize_np(libc::pthread_self()) }
    }

    /// What this thread's stack holds, as the platform's threads library
    /// reports it.
    #[cfg(target_os = "linux")]
    fn this_threads_stack_bytes() -> usize {
        let mut attr = std::mem::MaybeUninit::<libc::pthread_attr_t>::uninit();
        // SAFETY: `pthread_getattr_np` initialises `attr` for the running
        // calling thread when it returns 0, which is asserted before `attr`
        // is read; it is destroyed once read.
        unsafe {
            assert_eq!(
                libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()),
                0
            );
            let mut attr = attr.assume_init();
            let mut size = 0;
            assert_eq!(libc::pthread_attr_getstacksize(&attr, &mut size), 0);
            libc::pthread_attr_destroy(&mut attr);
            size
        }
    }

    /// The callback runs on a thread of its own, with at least
    /// [`PUMP_STACK_BYTES`] of stack, and its value comes back.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_callback_runs_on_a_fresh_thread() {
        let caller = std::thread::current().id();
        let (thread, stack, value) = on_pump_stack("stack", || {
            (std::thread::current().id(), this_threads_stack_bytes(), 7)
        });
        assert_ne!(thread, caller, "the callback ran on the caller's thread");
        assert_eq!(value, 7);
        assert!(stack >= PUMP_STACK_BYTES, "{stack} < {PUMP_STACK_BYTES}");
    }

    #[derive(Debug, PartialEq)]
    struct Payload(u32);

    /// A panic in the callback reaches the caller with its own payload.
    #[test]
    fn a_panic_in_the_callback_reaches_the_caller_with_its_payload() {
        let caught = std::panic::catch_unwind(|| {
            on_pump_stack("panics", || {
                let _silence = crate::panic_silence::silence_panics_here();
                std::panic::panic_any(Payload(37))
            })
        })
        .expect_err("the panic propagates");
        assert_eq!(caught.downcast_ref::<Payload>(), Some(&Payload(37)));
    }

    const CHILD_VAR: &str = "BORZOI_XML_PUMP_CHILD";

    /// Child entry for the cases that need a process of their own:
    /// `overflow` recurses without end on a pump thread, and `pump` and
    /// `default` write `stack <n>`,
    /// the stack a pump thread or a default thread gets. Each stack is
    /// measured in a process of its own, so neither thread can be handed the
    /// other's stack once it has exited (glibc keeps the stacks of joined
    /// threads for reuse).
    #[test]
    #[ignore = "child-process entry for the pump overflow and stack tests"]
    fn child() {
        match crate::stack_probe::requested_case(CHILD_VAR).as_deref() {
            None => {}
            Some("overflow") => {
                on_pump_stack("the overflow", || recurse(0));
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Some("pump") => {
                let stack = on_pump_stack("stack", this_threads_stack_bytes);
                eprintln!("stack {stack}");
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Some("default") => {
                let stack = std::thread::spawn(this_threads_stack_bytes)
                    .join()
                    .expect("measure a default thread");
                eprintln!("stack {stack}");
            }
            Some(other) => panic!("no child case {other:?}"),
        }
    }

    /// Recurse without end: each frame keeps a buffer the optimiser cannot
    /// drop, and the branch it cannot see past keeps the call from becoming a
    /// loop.
    fn recurse(depth: u64) -> u64 {
        let frame = std::hint::black_box([depth; 64]);
        if std::hint::black_box(true) {
            recurse(frame[0] + 1) + frame[63]
        } else {
            frame[1]
        }
    }

    /// A child copy of this test binary running [`child`]'s case `case`, with
    /// `env` added to its environment and no `RUST_MIN_STACK` inherited from
    /// this one; libtest's capture is on unless `nocapture` (an inherited
    /// `RUST_TEST_NOCAPTURE` is removed).
    fn child_command(case: &str, env: &[(&str, &str)], nocapture: bool) -> std::process::Command {
        let mut cmd =
            std::process::Command::new(std::env::current_exe().expect("this test binary"));
        cmd.args([
            "--exact",
            "xml_pump::tests::child",
            "--ignored",
            "--test-threads=1",
        ])
        .env(CHILD_VAR, case)
        .env_remove("RUST_MIN_STACK")
        .envs(env.iter().copied());
        if nocapture {
            cmd.arg("--nocapture");
        } else {
            cmd.env_remove("RUST_TEST_NOCAPTURE");
        }
        cmd
    }

    /// What [`child`] wrote to stderr for case `case`, run with capture off
    /// and required to succeed.
    fn run_child(case: &str, env: &[(&str, &str)]) -> String {
        let out = borzoi_spawn::BoundedCommand::new(child_command(case, env, true))
            .timeout(std::time::Duration::from_secs(900))
            .run_ok(format!("the pump child {case}"));
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    /// The stack the thread of [`child`]'s case `case` (`pump` or `default`)
    /// gets in a child run with `env`.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn child_stack(case: &str, env: &[(&str, &str)]) -> usize {
        let stderr = run_child(case, env);
        stderr
            .lines()
            .find_map(|l| l.strip_prefix("stack "))
            .unwrap_or_else(|| panic!("no stack line:\n{stderr}"))
            .parse()
            .expect("a stack size")
    }

    /// A pump thread's stack is the one a thread spawned with Rust's default
    /// gets, and it is the one `on_pump_stack` asks for, not whatever a
    /// default thread gets: under `RUST_MIN_STACK`, which moves the default,
    /// it stays what it was.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_pump_stack_is_the_default_and_does_not_follow_it() {
        let (pump, default) = (child_stack("pump", &[]), child_stack("default", &[]));
        assert_eq!(pump, default, "a pump thread's stack is the default one");
        let moved = (PUMP_STACK_BYTES * 2).to_string();
        let moved = [("RUST_MIN_STACK", moved.as_str())];
        let (moved_pump, moved_default) =
            (child_stack("pump", &moved), child_stack("default", &moved));
        assert_ne!(
            moved_default, default,
            "RUST_MIN_STACK did not move the child's default stack, so this shows nothing"
        );
        assert_eq!(
            moved_pump, pump,
            "the pump thread's stack moved with the default"
        );
    }

    /// A callback that overflows its pump thread's stack kills the process,
    /// and its stderr names the case under libtest's default capture: the
    /// overflow handler writes the thread's name, `pump <label>`, past the
    /// capture.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn an_overflow_names_its_case_under_capture() {
        let out = borzoi_spawn::BoundedCommand::new(child_command("overflow", &[], false))
            .timeout(std::time::Duration::from_secs(900))
            .run()
            .unwrap_or_else(|e| panic!("the pump child overflow: {e}"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "the overflow child succeeded:\n{stderr}"
        );
        assert!(
            stderr.contains("thread 'pump the overflow'")
                && stderr.contains("has overflowed its stack"),
            "the abort does not name its case:\n{stderr}"
        );
    }
}
