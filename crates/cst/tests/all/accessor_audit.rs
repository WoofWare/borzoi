//! `accessor_trace::audit`: the nodes whose child lists accessors read, and
//! the nodes exhaustive views classified, so a walk that must decline on a
//! child it does not account for is held to reading no node it did not view.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::accessor_trace::{audit, enter};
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

/// A walk's own `children()` is not an accessor's read: it sees every child.
#[test]
fn a_raw_child_walk_outside_any_accessor_is_not_a_read() {
    let li = first::<LongIdent>("let x = A.B\n");
    let (_, seen) = audit(|| li.syntax().children_with_tokens().count());
    assert!(seen.read.is_empty());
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

/// A subtree walk or a step across the tree, inside an accessor during an
/// audit, reads lists the audit cannot name one by one: refused, loudly.
/// Outside an audit, or outside an accessor, both are free.
#[test]
fn a_subtree_walk_inside_an_accessor_during_an_audit_is_refused() {
    let li = first::<LongIdent>("let x = A.B\n");
    let token = li.idents().next().expect("a segment");
    let refused = |f: &dyn Fn()| {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            audit(|| {
                let _open = enter("test::subtree");
                f();
            })
        }))
        .is_err()
    };
    assert!(refused(&|| {
        let _ = li.syntax().descendants().count();
    }));
    assert!(refused(&|| {
        let _ = li.syntax().descendants_with_tokens().count();
    }));
    assert!(refused(&|| drop(li.syntax().first_token_where(|_| true))));
    assert!(refused(&|| drop(token.next_token())));
    let _open = enter("test::outside");
    assert_eq!(li.syntax().descendants().count(), 1);
    drop(_open);
    let (n, _) = audit(|| li.syntax().descendants().count());
    assert_eq!(n, 1);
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
    assert_eq!(kinds(&seen.unaccounted()), [SyntaxKind::LONG_IDENT]);
}

/// A parse made under an audit counts for nothing: the views the parse-time
/// check calls do not account for the walk's reads.
#[test]
fn a_parse_inside_an_audit_earns_nothing() {
    let ((), seen) = audit(|| {
        let li = first::<LongIdent>("let x = A.B\n");
        li.idents().for_each(drop);
    });
    assert!(seen.classified.is_empty());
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
    /// No child list: its own kind, range, text or parent pointers.
    Pure,
    /// The same-named method of a node or token, which has its own role.
    Delegates,
}

/// Every method of `SyntaxNode`, `SyntaxToken`, `SyntaxElement` and the
/// generic `NodeOrToken`, and their `Display` and `Debug`, with its role.
/// `every_navigation_method_has_its_role` holds `flat.rs` to it both ways,
/// and each role to the hook its body must (or must not) call.
const NAVIGATION: &[(&str, Role)] = {
    use Role::{Delegates, OwnList, ParentList, Pure, Refused};
    &[
        ("SyntaxNode::kind", Pure),
        ("SyntaxNode::text_range", Pure),
        ("SyntaxNode::index", Pure),
        ("SyntaxNode::text", Refused),
        ("SyntaxNode::reference_green", Pure),
        ("SyntaxNode::table_heap_bytes", Pure),
        ("SyntaxNode::structurally_eq", Refused),
        ("SyntaxNode::structure", Refused),
        ("SyntaxNode::parent", Pure),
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
        ("SyntaxToken::kind", Pure),
        ("SyntaxToken::text_range", Pure),
        ("SyntaxToken::index", Pure),
        ("SyntaxToken::text", Pure),
        ("SyntaxToken::parent", Pure),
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
    ]
};

/// Every method of the tree's handles in `crates/cst/src/syntax/flat.rs`,
/// keyed as [`NAVIGATION`] keys it, with its body's tokens, whitespace
/// removed.
fn navigation_methods() -> std::collections::BTreeMap<String, String> {
    use quote::ToTokens;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/syntax/flat.rs");
    let src = std::fs::read_to_string(&path).expect("read flat.rs");
    let file = syn::parse_file(&src).expect("parse flat.rs");
    let handles = ["SyntaxNode", "SyntaxToken", "SyntaxElement", "NodeOrToken"];
    let mut out = std::collections::BTreeMap::new();
    for item in file.items {
        let syn::Item::Impl(imp) = item else { continue };
        let syn::Type::Path(ty) = &*imp.self_ty else {
            continue;
        };
        let ty = ty.path.segments.last().expect("a type").ident.to_string();
        if !handles.contains(&ty.as_str()) {
            continue;
        }
        let owner = match &imp.trait_ {
            None => ty.clone(),
            Some((_, tr, _)) => {
                let tr = tr.segments.last().expect("a trait").ident.to_string();
                if !matches!(tr.as_str(), "Display" | "Debug") {
                    continue;
                }
                format!("{tr} for {ty}")
            }
        };
        for item in imp.items {
            let syn::ImplItem::Fn(f) = item else { continue };
            let public = matches!(f.vis, syn::Visibility::Public(_)) || imp.trait_.is_some();
            if !public {
                continue;
            }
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
        "accessor_trace::token_walk(",
    ];
    for (name, role) in table {
        let body = &methods[name];
        let calls = |hook: &str| body.contains(hook);
        let ok = match role {
            Role::OwnList => calls(hooks[0]),
            Role::ParentList => calls(hooks[1]),
            Role::Refused => calls(hooks[2]) || calls(hooks[3]),
            Role::Pure => !hooks.iter().any(|h| calls(h)),
            Role::Delegates => {
                let method = name.rsplit("::").next().expect("a method");
                !hooks.iter().any(|h| calls(h))
                    && (method == "fmt" || body.contains(&format!(".{method}(")))
            }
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

/// A view an accessor calls inside its own body accounts for nothing: the
/// walk sees only what the accessor picked.
#[test]
fn a_view_inside_an_accessor_accounts_for_nothing() {
    let li = first::<LongIdent>("let x = A.B\n");
    let (_, seen) = audit(|| {
        let _open = enter("test::filtering_view");
        drop(li.view().expect("a plain path"));
        li.syntax().children_with_tokens().count()
    });
    assert!(seen.classified.is_empty());
    assert_eq!(kinds(&seen.unaccounted()), [SyntaxKind::LONG_IDENT]);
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
