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
