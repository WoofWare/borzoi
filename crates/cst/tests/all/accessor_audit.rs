//! `accessor_trace::audit`: the nodes whose child lists accessors read, and
//! the nodes exhaustive views classified, so a walk that must decline on a
//! child it does not account for is held to reading no node it did not view.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::accessor_trace::{RawRead, audit, enter, raw_reads};
use borzoi_cst::syntax::{AstNode, GetSetMember, LongIdent, ModuleOrNamespace, SyntaxKind};

fn first<N: AstNode>(src: &str) -> N {
    parse(src)
        .root
        .descendants()
        .find_map(N::cast)
        .unwrap_or_else(|| panic!("{src:?} holds no such node"))
}

fn kinds(unaccounted: &[(SyntaxKind, borzoi_cst::syntax::TextRange)]) -> Vec<SyntaxKind> {
    unaccounted.iter().map(|(k, _)| *k).collect()
}

#[test]
fn an_accessor_s_read_is_recorded_and_a_view_accounts_for_it() {
    let li = first::<LongIdent>("let x = A.B\n");
    let (n, seen) = audit(|| li.idents().count());
    assert_eq!(n, 2);
    assert!(seen.read.contains(li.syntax()));
    assert!(seen.classified.is_empty());
    assert_eq!(
        seen.unaccounted(),
        [(SyntaxKind::LONG_IDENT, li.syntax().text_range())]
    );

    let ((), seen) = audit(|| {
        li.view().expect("a plain path");
        li.idents().for_each(drop);
    });
    assert!(seen.classified.contains(li.syntax()));
    assert!(seen.unaccounted().is_empty(), "{:?}", seen.unaccounted());
}

/// The walk's own child walk is a read like an accessor's: the audit's rule
/// is that every list read is of a node the walk viewed whole.
#[test]
fn a_walk_s_own_child_walk_is_a_read() {
    let li = first::<LongIdent>("let x = A.B\n");
    let (_, seen) = audit(|| li.syntax().children_with_tokens().count());
    assert_eq!(kinds(&seen.unaccounted()), [SyntaxKind::LONG_IDENT]);
}

/// An iterator an accessor returns runs its reads when the walk polls it,
/// after the accessor's call has closed: each is a read all the same.
#[test]
fn reads_an_returned_iterator_makes_later_are_reads() {
    let li = first::<LongIdent>("let f = A.(|B|_|)\n");
    let pattern_name = li
        .syntax()
        .children()
        .next()
        .expect("an active-pattern name");
    let (n, seen) = audit(|| {
        let iter = {
            let _open = enter("test::returns_an_iterator");
            li.syntax()
                .children()
                .filter(|n| n.first_child_or_token().is_some())
        };
        li.view().expect("declared children");
        iter.count()
    });
    assert_eq!(n, 1);
    assert!(
        seen.read.contains(&pattern_name),
        "the predicate read the child's list"
    );
    assert_eq!(kinds(&seen.unaccounted()), [SyntaxKind::ACTIVE_PAT_NAME]);
}

/// An accessor that reads a child's children (`GetSetMember::name` reads the
/// head pattern's) records both; one that calls another accessor on its own
/// node (`ModuleOrNamespace::is_anon` calls `kind`) records the node.
#[test]
fn reads_inside_nested_and_child_reads_are_recorded() {
    let g = first::<GetSetMember>("type T() =\n    member x.P with get () = 1\n");
    let (_, seen) = audit(|| g.name());
    let mut read = kinds(&seen.unaccounted());
    read.sort_by_key(|k| *k as u16);
    let mut expected = vec![SyntaxKind::GET_SET_MEMBER, SyntaxKind::LONG_IDENT_PAT];
    expected.sort_by_key(|k| *k as u16);
    assert_eq!(read, expected);

    let m = first::<ModuleOrNamespace>("module M\nlet x = 1\n");
    let (anon, seen) = audit(|| m.is_anon());
    assert!(!anon);
    assert_eq!(
        kinds(&seen.unaccounted()),
        [SyntaxKind::MODULE_OR_NAMESPACE]
    );
}

/// A sibling step reads the parent's child list.
#[test]
fn a_sibling_step_inside_an_accessor_reads_the_parent() {
    let li = first::<LongIdent>("let x = A.B\n");
    let parent = li.syntax().parent().expect("a parent");
    let (_, seen) = audit(|| {
        let _open = enter("test::sibling");
        li.syntax().next_sibling_or_token()
    });
    assert!(seen.read.contains(&parent));
    assert_eq!(seen.read.len(), 1);
}

/// A subtree walk or a step across the tree passes over lists the audit
/// cannot name one by one: refused, loudly, while an audit runs, inside an
/// accessor or not. Outside an audit it is free.
#[test]
fn a_subtree_walk_during_an_audit_is_refused() {
    let li = first::<LongIdent>("let x = A.B\n");
    let token = li.idents().next().expect("a segment");
    let refused = |inside_an_accessor: bool, f: &dyn Fn()| {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            audit(|| {
                let _open = inside_an_accessor.then(|| enter("test::subtree"));
                f();
            })
        }))
        .is_err()
    };
    for inside in [true, false] {
        assert!(refused(inside, &|| {
            let _ = li.syntax().descendants().count();
        }));
        assert!(refused(inside, &|| {
            let _ = li.syntax().descendants_with_tokens().count();
        }));
        assert!(refused(inside, &|| drop(
            li.syntax().first_token_where(|_| true)
        )));
        assert!(refused(inside, &|| drop(token.next_token())));
    }
    // Built outside the audit, advanced inside it: refused as it advances.
    let walk = std::cell::RefCell::new(Some(li.syntax().descendants()));
    assert!(refused(false, &|| {
        let _ = walk.borrow_mut().take().expect("once").count();
    }));
    let _open = enter("test::outside");
    assert_eq!(li.syntax().descendants().count(), 1);
}

#[test]
fn nested_audits_each_see_their_own() {
    let li = first::<LongIdent>("let x = A.B\n");
    let m = first::<ModuleOrNamespace>("module M\nlet x = 1\n");
    let ((inner, ()), outer) = audit(|| {
        let inner = audit(|| {
            let _ = li.idents().count();
        })
        .1;
        m.is_anon();
        (inner, ())
    });
    assert_eq!(kinds(&inner.unaccounted()), [SyntaxKind::LONG_IDENT]);
    assert_eq!(
        kinds(&outer.unaccounted()),
        [SyntaxKind::MODULE_OR_NAMESPACE]
    );
}

/// A view that refuses a child accounts for nothing: a walk that reads the
/// node through a filtering accessor after the refusal is caught.
#[test]
fn a_refused_view_accounts_for_nothing() {
    let li = first::<LongIdent>("let g = f (Some t.) t.Name\n");
    let (n, seen) = audit(|| {
        assert!(li.view().is_err(), "the debris is refused");
        li.idents().count()
    });
    assert_eq!(n, 3);
    assert!(seen.classified.is_empty());
    assert!(seen.refused.contains(li.syntax()));
    assert_eq!(kinds(&seen.unaccounted()), [SyntaxKind::LONG_IDENT]);
    // A walk that declines on the refusal reads nothing: the view's own
    // reads are not the walk's.
    let (_, seen) = audit(|| li.view().is_err());
    assert!(seen.read.is_empty());
    assert!(seen.refused.contains(li.syntax()));
    assert!(seen.unaccounted().is_empty());
}

/// A parse made under an audit counts for nothing: neither the views the
/// parse-time check calls nor the parse's own reads are the walk's.
#[test]
fn a_parse_inside_an_audit_earns_nothing() {
    let (parsed, seen) = audit(|| parse("let x = A.B\n"));
    assert!(parsed.errors.is_empty());
    assert!(seen.classified.is_empty());
    assert!(seen.read.is_empty());
}

/// A children iterator built before the audit and advanced inside it reads
/// its node's list as it advances.
#[test]
fn a_children_iterator_reads_as_it_advances() {
    let li = first::<LongIdent>("let x = A.B\n");
    let iter = li.idents();
    let (n, seen) = audit(|| iter.count());
    assert_eq!(n, 2);
    assert_eq!(kinds(&seen.unaccounted()), [SyntaxKind::LONG_IDENT]);
}

/// A search by position or for a first or last token descends through child
/// lists the audit cannot name one by one: refused inside an accessor during
/// an audit. A child at a range reads its node's own list.
#[test]
fn positional_searches_inside_an_accessor_during_an_audit_are_refused() {
    let li = first::<LongIdent>("let x = A.B\n");
    let node = li.syntax().clone();
    let range = node.text_range();
    let refused = |f: &dyn Fn()| {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            audit(|| {
                let _open = enter("test::position");
                f();
            })
        }))
        .is_err()
    };
    assert!(refused(&|| drop(node.first_token())));
    assert!(refused(&|| drop(node.last_token())));
    assert!(refused(&|| drop(node.token_at_offset(range.start()))));
    assert!(refused(&|| drop(node.covering_element(range))));
    let (_, seen) = audit(|| {
        let _open = enter("test::range");
        node.child_or_token_at_range(range)
    });
    assert!(seen.read.contains(&node));
}

/// A read that no accessor makes is a raw one, whatever it reads, and one that an
/// accessor makes for its caller isn't.
#[test]
fn a_raw_read_is_one_that_no_accessor_makes() {
    let li = first::<LongIdent>("let x = A.B\n");
    let node = li.syntax();
    let raw = |read: &dyn Fn()| {
        let ((), raw) = raw_reads(read);
        raw.into_iter().collect::<Vec<_>>()
    };
    let token = li.idents().next().expect("a segment");
    assert_eq!(raw(&|| ignore(li.idents().count())), []);
    assert_eq!(raw(&|| ignore((node.kind(), token.text().to_owned()))), []);
    let children = [RawRead::Children(SyntaxKind::LONG_IDENT)];
    assert_eq!(
        raw(&|| ignore(node.children_with_tokens().count())),
        children
    );
    // A step to a sibling goes through the parent.
    let step = raw(&|| ignore(token.next_sibling_or_token()));
    assert_eq!(step, [children[0], RawRead::Place]);
    assert_eq!(raw(&|| ignore(node.first_token())), [RawRead::Subtree]);
    // An iterator of an accessor reads for the accessor, whenever it takes a step.
    let mut made_before = node.children_with_tokens();
    let ((), steps) = raw_reads(|| ignore(made_before.next()));
    assert_eq!(steps.into_iter().collect::<Vec<_>>(), children);
    let mut an_accessors = li.idents();
    let ((), steps) = raw_reads(|| ignore(an_accessors.next()));
    assert!(steps.is_empty());
    assert_eq!(raw(&|| ignore(audit(|| li.idents().count()))), []);
    assert_eq!(raw(&|| ignore(token.kind())), [RawRead::TokenKind]);
    let places: [&dyn Fn(); 7] = [
        &|| ignore(node.text_range()),
        &|| ignore(node.index()),
        &|| ignore(node.parent()),
        &|| ignore(node.ancestors().count()),
        &|| ignore(token.text_range()),
        &|| ignore(token.index()),
        &|| ignore(token.parent()),
    ];
    for place in places {
        assert_eq!(raw(place), [RawRead::Place]);
    }
}

/// What a method of the tree's handles reads, for the audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Its own node's child list: reported as a read of the node.
    OwnList,
    /// Its parent's child list (a sibling step or sibling iterator):
    /// reported as a read of the parent, when the iterator is built.
    ParentList,
    /// Lists the audit cannot name one by one (a subtree, a search by
    /// position, a step across the tree): refused during an audit.
    Refused,
    /// No child list: where a node or a token is. No audit's read, but a
    /// [`raw_reads`]'s.
    Place,
    /// No child list: the kind of a token. No audit's read, but a [`raw_reads`]'s.
    TokenKind,
    /// None of these: the kind of a node or the text of a token, say.
    Pure,
    /// The same-named method of a node or token, which has its own role.
    Delegates,
    /// A children iterator's step: reported as a read of the node whose
    /// children it walks, however long after it was built.
    Step,
    /// A read of a subtree's text, through `SyntaxText::as_str`, which is
    /// refused during an audit however long after the handle was made.
    Text,
}

/// Every method of `SyntaxNode`, `SyntaxToken`, `SyntaxElement` and the
/// generic `NodeOrToken`, and their `Display` and `Debug`, with its role.
/// `every_navigation_method_has_its_role` holds `flat.rs` to it both ways,
/// and each role to the hook its body must (or must not) call.
const NAVIGATION: &[(&str, Role)] = {
    use Role::{Delegates, OwnList, ParentList, Place, Pure, Refused, Step, Text, TokenKind};
    &[
        ("SyntaxNode::kind", Pure),
        ("SyntaxNode::text_range", Place),
        ("SyntaxNode::index", Place),
        ("SyntaxNode::text", Refused),
        ("SyntaxNode::reference_green", Refused),
        ("SyntaxNode::table_heap_bytes", Pure),
        ("SyntaxNode::structurally_eq", Refused),
        ("SyntaxNode::structure", Refused),
        ("SyntaxNode::parent", Place),
        ("SyntaxNode::ancestors", Pure),
        ("SyntaxNode::tree_top", Pure),
        ("SyntaxNode::children", OwnList),
        ("SyntaxNode::children_with_tokens", OwnList),
        ("SyntaxNode::first_child", OwnList),
        ("SyntaxNode::last_child", OwnList),
        ("SyntaxNode::first_child_or_token", OwnList),
        ("SyntaxNode::last_child_or_token", OwnList),
        ("SyntaxNode::next_sibling", ParentList),
        ("SyntaxNode::prev_sibling", ParentList),
        ("SyntaxNode::next_sibling_or_token", ParentList),
        ("SyntaxNode::prev_sibling_or_token", ParentList),
        ("SyntaxNode::first_token", Refused),
        ("SyntaxNode::last_token", Refused),
        ("SyntaxNode::siblings", ParentList),
        ("SyntaxNode::siblings_with_tokens", ParentList),
        ("SyntaxNode::descendants", Refused),
        ("SyntaxNode::descendants_where", Refused),
        ("SyntaxNode::descendants_of", Refused),
        ("SyntaxNode::tokens_where", Refused),
        ("SyntaxNode::first_token_where", Refused),
        ("SyntaxNode::last_token_where", Refused),
        ("SyntaxNode::descendants_with_tokens", Refused),
        ("SyntaxNode::preorder", Refused),
        ("SyntaxNode::preorder_with_tokens", Refused),
        ("SyntaxNode::token_at_offset", Refused),
        ("SyntaxNode::covering_element", Refused),
        ("SyntaxNode::child_or_token_at_range", OwnList),
        ("Display for SyntaxNode::fmt", Refused),
        // Its alternate form walks the subtree with `preorder_with_tokens`.
        ("Debug for SyntaxNode::fmt", Delegates),
        ("SyntaxToken::kind", TokenKind),
        ("SyntaxToken::text_range", Place),
        ("SyntaxToken::index", Place),
        ("SyntaxToken::text", Pure),
        ("SyntaxToken::parent", Place),
        ("SyntaxToken::parent_ancestors", Pure),
        ("SyntaxToken::ancestors", Pure),
        ("SyntaxToken::tree_top", Pure),
        ("SyntaxToken::next_sibling_or_token", ParentList),
        ("SyntaxToken::prev_sibling_or_token", ParentList),
        ("SyntaxToken::siblings_with_tokens", ParentList),
        ("SyntaxToken::next_token", Refused),
        ("SyntaxToken::prev_token", Refused),
        ("Display for SyntaxToken::fmt", Pure),
        ("Debug for SyntaxToken::fmt", Pure),
        ("SyntaxElement::kind", Delegates),
        ("SyntaxElement::text_range", Delegates),
        ("SyntaxElement::index", Delegates),
        ("SyntaxElement::parent", Delegates),
        ("SyntaxElement::ancestors", Pure),
        ("SyntaxElement::first_token", Delegates),
        ("SyntaxElement::last_token", Delegates),
        ("SyntaxElement::next_sibling_or_token", Delegates),
        ("SyntaxElement::prev_sibling_or_token", Delegates),
        ("NodeOrToken::into_node", Pure),
        ("NodeOrToken::into_token", Pure),
        ("NodeOrToken::as_node", Pure),
        ("NodeOrToken::as_token", Pure),
        ("Display for NodeOrToken::fmt", Delegates),
        ("Iterator for SyntaxNodeChildren::next", Step),
        ("Iterator for SyntaxElementChildren::next", Step),
        ("Iterator for Descendants::next", Refused),
        ("Iterator for DescendantsWhere::next", Refused),
        ("Iterator for TokensWhere::next", Refused),
        ("Iterator for DescendantsWithTokens::next", Refused),
        ("Iterator for Preorder::next", Refused),
        ("Iterator for PreorderWithTokens::next", Refused),
        // A value the refused `token_at_offset` computed.
        ("Iterator for TokenAtOffset::next", Pure),
        ("Iterator for TokenAtOffset::size_hint", Pure),
        ("TokenAtOffset::map", Pure),
        ("TokenAtOffset::right_biased", Pure),
        ("TokenAtOffset::left_biased", Pure),
        // Moves a refused walk past a subtree; reads no list.
        ("Preorder::skip_subtree", Pure),
        ("From<SyntaxNode> for SyntaxElement::from", Pure),
        ("From<SyntaxToken> for SyntaxElement::from", Pure),
        // The one reader of a subtree's text, which every other goes through.
        ("SyntaxText::as_str", Refused),
        ("SyntaxText::len", Pure),
        ("SyntaxText::is_empty", Pure),
        // A narrower handle; reads no text.
        ("SyntaxText::slice", Pure),
        ("SyntaxText::char_at", Text),
        ("SyntaxText::contains_char", Text),
        ("SyntaxText::find_char", Text),
        ("SyntaxText::for_each_chunk", Text),
        ("SyntaxText::try_for_each_chunk", Text),
        ("Debug for SyntaxText::fmt", Text),
        ("Display for SyntaxText::fmt", Text),
        ("PartialEq for SyntaxText::eq", Text),
        ("PartialEq<&str> for SyntaxText::eq", Text),
        ("PartialEq<str> for SyntaxText::eq", Text),
        ("From<SyntaxText> for String::from", Text),
        ("PartialEq<SyntaxText> for str::eq", Text),
        ("PartialEq<SyntaxText> for &str::eq", Text),
        ("PreorderWithTokens::skip_subtree", Pure),
    ]
};

/// Every method of the tree's handles in `crates/cst/src/syntax/flat.rs`,
/// keyed as [`NAVIGATION`] keys it, with its body's tokens, whitespace
/// removed.
/// Every identifier in `tokens`.
fn idents(tokens: proc_macro2::TokenStream, out: &mut std::collections::BTreeSet<String>) {
    for tt in tokens {
        match tt {
            proc_macro2::TokenTree::Ident(id) => {
                out.insert(id.to_string());
            }
            proc_macro2::TokenTree::Group(g) => idents(g.stream(), out),
            _ => {}
        }
    }
}

fn navigation_methods() -> std::collections::BTreeMap<String, String> {
    use quote::ToTokens;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/syntax/flat.rs");
    let src = std::fs::read_to_string(&path).expect("read flat.rs");
    let file = syn::parse_file(&src).expect("parse flat.rs");
    // The handles, and every type `flat.rs` implements `Iterator` for,
    // discovered from the source: a new iterator type cannot escape the
    // inventory by not being listed.
    let mut navigation: std::collections::BTreeSet<String> = [
        "SyntaxNode",
        "SyntaxToken",
        "SyntaxElement",
        "NodeOrToken",
        "SyntaxText",
    ]
    .map(String::from)
    .into();
    for item in &file.items {
        if let syn::Item::Impl(imp) = item
            && let Some((_, tr, _)) = &imp.trait_
            && tr.segments.last().is_some_and(|s| s.ident == "Iterator")
            && let syn::Type::Path(ty) = &*imp.self_ty
        {
            navigation.insert(ty.path.segments.last().expect("a type").ident.to_string());
        }
    }
    let mut out = std::collections::BTreeMap::new();
    for item in file.items {
        let syn::Item::Impl(imp) = item else { continue };
        // A path type by its name (`TokenAtOffset`, not `TokenAtOffset<T>`);
        // any other (`&str`) spelled out.
        let ty: String = match &*imp.self_ty {
            syn::Type::Path(p) => p.path.segments.last().expect("a type").ident.to_string(),
            other => other
                .to_token_stream()
                .to_string()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect(),
        };
        // An impl on a navigation type, or one whose trait takes one
        // (`PartialEq<SyntaxText> for str`, `From<SyntaxText> for String`).
        let trait_names_one = imp.trait_.as_ref().is_some_and(|(_, tr, _)| {
            let mut names = std::collections::BTreeSet::new();
            idents(tr.to_token_stream(), &mut names);
            names.iter().any(|n| navigation.contains(n))
        });
        if !navigation.contains(&ty) && !trait_names_one {
            continue;
        }
        let owner = match &imp.trait_ {
            None => ty.clone(),
            Some((_, tr, _)) => {
                // The trait with its arguments (`PartialEq<str>`), so two
                // impls of one trait keep apart.
                let tr: String = tr
                    .segments
                    .last()
                    .expect("a trait")
                    .to_token_stream()
                    .to_string()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                format!("{tr} for {ty}")
            }
        };
        for item in imp.items {
            let syn::ImplItem::Fn(f) = item else { continue };
            // Every method, whatever its visibility: a private one is still
            // a path a public one may read the tree through.
            let body: String = f
                .block
                .to_token_stream()
                .to_string()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            out.insert(format!("{owner}::{}", f.sig.ident), body);
        }
    }
    out
}

/// The table is every navigation method, and each body calls the hook its
/// role names (or, for `Pure` and `Delegates`, none): a navigation method
/// added without a role, or with a role its body does not keep, fails here.
#[test]
fn every_navigation_method_has_its_role() {
    let methods = navigation_methods();
    let table: std::collections::BTreeMap<&str, Role> = NAVIGATION.iter().copied().collect();
    let in_source: std::collections::BTreeSet<&str> = methods.keys().map(String::as_str).collect();
    let in_table: std::collections::BTreeSet<&str> = table.keys().copied().collect();
    assert_eq!(
        in_source.difference(&in_table).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "methods with no role in `NAVIGATION`"
    );
    assert_eq!(
        in_table.difference(&in_source).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "roles of methods `flat.rs` does not have"
    );
    let hooks = [
        "accessor_trace::children_read(self)",
        "accessor_trace::children_read(&parent)",
        "accessor_trace::subtree_read(",
        "accessor_trace::children_read(&SyntaxNode{tree:self.tree.clone(),id:self.parent,",
        "accessor_trace::place_read()",
        "accessor_trace::token_kind_read()",
    ];
    for (name, role) in table {
        let body = &methods[name];
        let calls = |hook: &str| body.contains(hook);
        let ok = match role {
            Role::OwnList => calls(hooks[0]),
            Role::ParentList => calls(hooks[1]),
            Role::Refused => calls(hooks[2]),
            Role::Step => calls(hooks[3]),
            Role::Place => calls(hooks[4]) && !hooks[..4].iter().any(|h| calls(h)),
            Role::TokenKind => calls(hooks[5]) && !hooks[..5].iter().any(|h| calls(h)),
            Role::Text => body.contains("as_str()") && !hooks.iter().any(|h| calls(h)),
            Role::Pure => !hooks.iter().any(|h| calls(h)),
            // Exercised for what it does by `every_delegation_behaves_as_its_target`.
            Role::Delegates => !hooks.iter().any(|h| calls(h)),
        };
        assert!(ok, "`{name}` is {role:?}, which its body does not keep");
    }
}

/// A sibling iterator an accessor returns reads the parent's list when its
/// caller consumes it, after the accessor's call has closed: the read is
/// reported when the iterator is built.
#[test]
fn a_sibling_iterator_reports_its_parent_when_built() {
    use borzoi_cst::syntax::Direction;
    let li = first::<LongIdent>("let x = A.B\n");
    let parent = li.syntax().parent().expect("a parent");
    let (iter, seen) = audit(|| {
        let iter = {
            let _open = enter("test::siblings");
            li.syntax().siblings_with_tokens(Direction::Next)
        };
        iter.count()
    });
    assert!(iter > 0);
    assert!(seen.read.contains(&parent));
}

/// No accessor calls a view, so every view that runs during an audit is the
/// walk's own: an accessor that viewed a node and returned only some of its
/// children would hand the walk the view's credit for children it never
/// saw. Held at the token level: neither `view` nor `view_of` (the
/// `view-reference` check's dispatcher, which calls a view) appears anywhere
/// in `union.rs`, so no method call, path (`LongIdent::view`), function
/// value or macro argument can name one.
#[test]
fn no_accessor_calls_a_view() {
    fn views(tokens: proc_macro2::TokenStream, out: &mut Vec<String>) {
        for tt in tokens {
            match tt {
                proc_macro2::TokenTree::Ident(id) if id == "view" || id == "view_of" => {
                    out.push(format!("{id:?}"));
                }
                proc_macro2::TokenTree::Group(g) => views(g.stream(), out),
                _ => {}
            }
        }
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/syntax/union.rs");
    let tokens: proc_macro2::TokenStream = std::fs::read_to_string(path)
        .expect("read union.rs")
        .parse()
        .expect("tokenize union.rs");
    let mut found = Vec::new();
    views(tokens, &mut found);
    assert_eq!(found, Vec::<String>::new(), "`view` named in union.rs");
}

/// A subtree's text or shape, read inside an accessor during an audit, is a
/// subtree read: refused.
#[test]
fn structural_reads_inside_an_accessor_during_an_audit_are_refused() {
    let li = first::<LongIdent>("let x = A.B\n");
    let node = li.syntax().clone();
    let refused = |f: &dyn Fn()| {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            audit(|| {
                let _open = enter("test::structure");
                f();
            })
        }))
        .is_err()
    };
    assert!(refused(&|| drop(node.structure())));
    assert!(refused(&|| {
        let _ = node.structurally_eq(&node);
    }));
    assert!(refused(&|| drop(node.text())));
    assert!(refused(&|| drop(node.to_string())));
}

/// The fixture every navigation method is exercised on: a long identifier
/// with siblings and a parent, and its first token.
struct Fixture {
    node: borzoi_cst::syntax::SyntaxNode,
    token: borzoi_cst::syntax::SyntaxToken,
}

/// A call of each method whose role has a hook, on [`Fixture`].
type Exercise = (&'static str, fn(&Fixture));

const EXERCISES: &[Exercise] = {
    use borzoi_cst::syntax::Direction;
    &[
        ("SyntaxNode::text", |f| drop(f.node.text())),
        ("SyntaxNode::structurally_eq", |f| {
            let _ = f.node.structurally_eq(&f.node);
        }),
        ("SyntaxNode::structure", |f| drop(f.node.structure())),
        ("SyntaxNode::children", |f| drop(f.node.children())),
        ("SyntaxNode::children_with_tokens", |f| {
            drop(f.node.children_with_tokens())
        }),
        ("SyntaxNode::first_child", |f| drop(f.node.first_child())),
        ("SyntaxNode::last_child", |f| drop(f.node.last_child())),
        ("SyntaxNode::first_child_or_token", |f| {
            drop(f.node.first_child_or_token())
        }),
        ("SyntaxNode::last_child_or_token", |f| {
            drop(f.node.last_child_or_token())
        }),
        ("SyntaxNode::next_sibling", |f| drop(f.node.next_sibling())),
        ("SyntaxNode::prev_sibling", |f| drop(f.node.prev_sibling())),
        ("SyntaxNode::next_sibling_or_token", |f| {
            drop(f.node.next_sibling_or_token())
        }),
        ("SyntaxNode::prev_sibling_or_token", |f| {
            drop(f.node.prev_sibling_or_token())
        }),
        ("SyntaxNode::first_token", |f| drop(f.node.first_token())),
        ("SyntaxNode::last_token", |f| drop(f.node.last_token())),
        ("SyntaxNode::siblings", |f| {
            drop(f.node.siblings(Direction::Next))
        }),
        ("SyntaxNode::siblings_with_tokens", |f| {
            drop(f.node.siblings_with_tokens(Direction::Next))
        }),
        ("SyntaxNode::descendants", |f| drop(f.node.descendants())),
        ("SyntaxNode::descendants_where", |f| {
            drop(f.node.descendants_where(|_| true))
        }),
        ("SyntaxNode::descendants_of", |f| {
            drop(f.node.descendants_of::<LongIdent>())
        }),
        ("SyntaxNode::tokens_where", |f| {
            drop(f.node.tokens_where(|_| true))
        }),
        ("SyntaxNode::first_token_where", |f| {
            drop(f.node.first_token_where(|_| true))
        }),
        ("SyntaxNode::last_token_where", |f| {
            drop(f.node.last_token_where(|_| true))
        }),
        ("SyntaxNode::descendants_with_tokens", |f| {
            drop(f.node.descendants_with_tokens())
        }),
        ("SyntaxNode::preorder", |f| drop(f.node.preorder())),
        ("SyntaxNode::preorder_with_tokens", |f| {
            drop(f.node.preorder_with_tokens())
        }),
        ("SyntaxNode::token_at_offset", |f| {
            drop(f.node.token_at_offset(f.node.text_range().start()))
        }),
        ("SyntaxNode::covering_element", |f| {
            drop(f.node.covering_element(f.node.text_range()))
        }),
        ("SyntaxNode::child_or_token_at_range", |f| {
            drop(f.node.child_or_token_at_range(f.node.text_range()))
        }),
        ("Display for SyntaxNode::fmt", |f| drop(f.node.to_string())),
        ("SyntaxNode::reference_green", |f| {
            let _ = f.node.tree_top().reference_green();
        }),
        ("SyntaxToken::next_sibling_or_token", |f| {
            drop(f.token.next_sibling_or_token())
        }),
        ("SyntaxToken::prev_sibling_or_token", |f| {
            drop(f.token.prev_sibling_or_token())
        }),
        ("SyntaxToken::siblings_with_tokens", |f| {
            drop(f.token.siblings_with_tokens(Direction::Next))
        }),
        ("SyntaxToken::next_token", |f| drop(f.token.next_token())),
        ("SyntaxToken::prev_token", |f| drop(f.token.prev_token())),
    ]
};

/// Each iterator step with a hook: the iterator is built on [`Fixture`]
/// before the audit, and only stepped inside it.
type IteratorExercise = (&'static str, fn(&Fixture) -> Box<dyn FnMut()>);

/// A method or step to run under an audit, by name.
type Run = (&'static str, Box<dyn FnMut()>);

const ITERATOR_EXERCISES: &[IteratorExercise] = &[
    // `as_str` is private: every text reader below reaches it.
    ("SyntaxText::as_str", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t.contains_char('.');
        })
    }),
    ("SyntaxText::char_at", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t.char_at(0.into());
        })
    }),
    ("SyntaxText::contains_char", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t.contains_char('.');
        })
    }),
    ("SyntaxText::find_char", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t.find_char('.');
        })
    }),
    ("SyntaxText::for_each_chunk", |f| {
        let t = text(f);
        Box::new(move || t.for_each_chunk(|_| {}))
    }),
    ("SyntaxText::try_for_each_chunk", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t.try_for_each_chunk(|_| Ok::<(), ()>(()));
        })
    }),
    ("Debug for SyntaxText::fmt", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = format!("{t:?}");
        })
    }),
    ("Display for SyntaxText::fmt", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t.to_string();
        })
    }),
    ("PartialEq for SyntaxText::eq", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t == t.clone();
        })
    }),
    ("PartialEq<&str> for SyntaxText::eq", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t == "A.B";
        })
    }),
    ("From<SyntaxText> for String::from", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = String::from(t.clone());
        })
    }),
    ("PartialEq<SyntaxText> for str::eq", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = *"A.B" == t;
        })
    }),
    ("PartialEq<SyntaxText> for &str::eq", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = "A.B" == t;
        })
    }),
    ("PartialEq<str> for SyntaxText::eq", |f| {
        let t = text(f);
        Box::new(move || {
            let _ = t == *"A.B";
        })
    }),
    ("Iterator for SyntaxNodeChildren::next", |f| {
        let mut it = f.node.children();
        Box::new(move || {
            let _ = it.next();
        })
    }),
    ("Iterator for SyntaxElementChildren::next", |f| {
        let mut it = f.node.children_with_tokens();
        Box::new(move || {
            let _ = it.next();
        })
    }),
    ("Iterator for Descendants::next", |f| {
        let mut it = f.node.descendants();
        Box::new(move || {
            let _ = it.next();
        })
    }),
    ("Iterator for DescendantsWhere::next", |f| {
        let mut it = f.node.descendants_where(|_| true);
        Box::new(move || {
            let _ = it.next();
        })
    }),
    ("Iterator for TokensWhere::next", |f| {
        let mut it = f.node.tokens_where(|_| true);
        Box::new(move || {
            let _ = it.next();
        })
    }),
    ("Iterator for DescendantsWithTokens::next", |f| {
        let mut it = f.node.descendants_with_tokens();
        Box::new(move || {
            let _ = it.next();
        })
    }),
    ("Iterator for Preorder::next", |f| {
        let mut it = f.node.preorder();
        Box::new(move || {
            let _ = it.next();
        })
    }),
    ("Iterator for PreorderWithTokens::next", |f| {
        let mut it = f.node.preorder_with_tokens();
        Box::new(move || {
            let _ = it.next();
        })
    }),
];

/// A text handle on the fixture's node, made outside any audit.
fn text(f: &Fixture) -> borzoi_cst::syntax::SyntaxText {
    f.node.text()
}

/// Each hook a role names runs, in the build every consumer links: the
/// method or iterator step, run under an audit, reports the node its role
/// names, or (refused) panics, outside any accessor. A hook spelled in the
/// source but compiled out fails here.
#[test]
fn every_navigation_hook_runs() {
    let li = first::<LongIdent>("let x = A.B\n");
    let fixture = Fixture {
        node: li.syntax().clone(),
        token: li.idents().next().expect("a segment"),
    };
    let hooked: std::collections::BTreeSet<&str> = NAVIGATION
        .iter()
        .filter(|(_, role)| {
            matches!(
                role,
                Role::OwnList | Role::ParentList | Role::Refused | Role::Step | Role::Text
            )
        })
        .map(|(name, _)| *name)
        .collect();
    let exercised: std::collections::BTreeSet<&str> = EXERCISES
        .iter()
        .map(|(n, _)| *n)
        .chain(ITERATOR_EXERCISES.iter().map(|(n, _)| *n))
        .collect();
    assert_eq!(
        hooked, exercised,
        "every hooked method is exercised, and only those"
    );
    let role = |name: &str| {
        NAVIGATION
            .iter()
            .find(|(n, _)| *n == name)
            .expect("a role")
            .1
    };
    let runs: Vec<Run> = EXERCISES
        .iter()
        .map(|(name, call)| {
            let f = Fixture {
                node: fixture.node.clone(),
                token: fixture.token.clone(),
            };
            let call = *call;
            (*name, Box::new(move || call(&f)) as Box<dyn FnMut()>)
        })
        .chain(
            ITERATOR_EXERCISES
                .iter()
                .map(|(name, prepare)| (*name, prepare(&fixture))),
        )
        .collect();
    for (name, mut run) in runs {
        match role(name) {
            Role::OwnList | Role::ParentList | Role::Step => {
                let expected = match (role(name), name.starts_with("SyntaxToken::")) {
                    (Role::OwnList | Role::Step, _) => fixture.node.clone(),
                    (_, true) => fixture.token.parent().expect("a parent"),
                    (_, false) => fixture.node.parent().expect("a parent"),
                };
                let ((), seen) = audit(&mut run);
                assert!(
                    seen.read.contains(&expected) && seen.read.len() == 1,
                    "`{name}` reported {:?}, not the `{:?}` its role names",
                    seen.read.iter().map(|n| n.kind()).collect::<Vec<_>>(),
                    expected.kind()
                );
            }
            Role::Refused | Role::Text => {
                let refused = {
                    let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| audit(&mut run)))
                        .is_err()
                };
                assert!(refused, "`{name}` is not refused during an audit");
            }
            Role::Place | Role::TokenKind | Role::Pure | Role::Delegates => {
                unreachable!("only hooked methods are exercised")
            }
        }
    }
}

/// What running `f` under an audit did: whether it was refused, and the
/// kinds of the nodes it read.
fn outcome(f: &dyn Fn()) -> (bool, Vec<SyntaxKind>) {
    let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| audit(f))) {
        Err(_) => (true, Vec::new()),
        Ok(((), seen)) => {
            let mut read: Vec<SyntaxKind> = seen.read.iter().map(|n| n.kind()).collect();
            read.sort_by_key(|k| *k as u16);
            (false, read)
        }
    }
}

/// Use a value for nothing.
fn ignore<T>(_: T) {}

/// A delegating method, called on an element, beside what it delegates to,
/// called on the node or token directly.
type Delegation = (
    &'static str,
    fn(&borzoi_cst::syntax::SyntaxElement),
    fn(&borzoi_cst::syntax::SyntaxElement),
);

const DELEGATIONS: &[Delegation] = {
    use borzoi_cst::syntax::NodeOrToken::{Node, Token};
    &[
        (
            "SyntaxElement::kind",
            |e| ignore(e.kind()),
            |e| match e {
                Node(n) => ignore(n.kind()),
                Token(t) => ignore(t.kind()),
            },
        ),
        (
            "SyntaxElement::text_range",
            |e| ignore(e.text_range()),
            |e| match e {
                Node(n) => ignore(n.text_range()),
                Token(t) => ignore(t.text_range()),
            },
        ),
        (
            "SyntaxElement::index",
            |e| ignore(e.index()),
            |e| match e {
                Node(n) => ignore(n.index()),
                Token(t) => ignore(t.index()),
            },
        ),
        (
            "SyntaxElement::parent",
            |e| ignore(e.parent()),
            |e| match e {
                Node(n) => ignore(n.parent()),
                Token(t) => ignore(t.parent()),
            },
        ),
        (
            "SyntaxElement::first_token",
            |e| ignore(e.first_token()),
            |e| match e {
                Node(n) => ignore(n.first_token()),
                Token(t) => ignore(t.clone()),
            },
        ),
        (
            "SyntaxElement::last_token",
            |e| ignore(e.last_token()),
            |e| match e {
                Node(n) => ignore(n.last_token()),
                Token(t) => ignore(t.clone()),
            },
        ),
        (
            "SyntaxElement::next_sibling_or_token",
            |e| ignore(e.next_sibling_or_token()),
            |e| match e {
                Node(n) => ignore(n.next_sibling_or_token()),
                Token(t) => ignore(t.next_sibling_or_token()),
            },
        ),
        (
            "SyntaxElement::prev_sibling_or_token",
            |e| ignore(e.prev_sibling_or_token()),
            |e| match e {
                Node(n) => ignore(n.prev_sibling_or_token()),
                Token(t) => ignore(t.prev_sibling_or_token()),
            },
        ),
        (
            "Display for NodeOrToken::fmt",
            |e| ignore(e.to_string()),
            |e| match e {
                Node(n) => ignore(n.to_string()),
                Token(t) => ignore(t.to_string()),
            },
        ),
    ]
};

/// A delegating method does under an audit exactly what its target does, on
/// a node and on a token; `Debug` for a node is refused in its alternate form
/// (the subtree) and reads nothing in its plain one. So a delegating body
/// rewritten to read the tree itself fails here, whatever it calls.
#[test]
fn every_delegation_behaves_as_its_target() {
    let li = first::<LongIdent>("let x = A.B\n");
    let node = borzoi_cst::syntax::NodeOrToken::Node(li.syntax().clone());
    let token = borzoi_cst::syntax::NodeOrToken::Token(li.idents().next().expect("a segment"));
    let delegating: std::collections::BTreeSet<&str> = NAVIGATION
        .iter()
        .filter(|(_, role)| *role == Role::Delegates)
        .map(|(name, _)| *name)
        .collect();
    let exercised: std::collections::BTreeSet<&str> = DELEGATIONS
        .iter()
        .map(|(n, _, _)| *n)
        .chain(["Debug for SyntaxNode::fmt"])
        .collect();
    assert_eq!(
        delegating, exercised,
        "every delegating method is exercised"
    );
    for (name, via, direct) in DELEGATIONS {
        for element in [&node, &token] {
            assert_eq!(
                outcome(&|| via(element)),
                outcome(&|| direct(element)),
                "`{name}` on {element:?} does not do what it delegates to"
            );
        }
    }
    let n = li.syntax().clone();
    assert_eq!(outcome(&|| drop(format!("{n:?}"))), (false, Vec::new()));
    assert!(
        outcome(&|| drop(format!("{n:#?}"))).0,
        "alternate `Debug` is refused"
    );
}
