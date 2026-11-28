//! The walk audits (#1161): each walk that declines on a child it does not
//! account for, run under `borzoi_cst::syntax::accessor_trace::audit`, must
//! read no node's child list without viewing that node whole.
//!
//! They live in this crate, not beside their walks, because an audit needs
//! `borzoi-cst`'s `accessor-trace` feature, and a crate's dev-dependency
//! features reach its examples: `borzoi-sema`'s instruction-count examples
//! (`parse_counts`, `sema_counts`, `phase_timings`) must build exactly as
//! the server does. This crate measures nothing through its tests, and its
//! tests are a step of the whole-project gate.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::accessor_trace::audit;
use std::collections::BTreeSet;

use borzoi_cst::syntax::{
    AstNode, LongIdentChild, LongIdentPat, LongIdentPatChild, SyntaxKind, SyntaxNode,
};
use borzoi_sema::test_support::{MemberHeadName, member_head_name};

/// What a view did during the audited call.
#[derive(Debug, Clone, Copy, PartialEq)]
enum View {
    NotCalled,
    Whole,
    Refused,
}

/// The extension-name pass's member-head reader reads no node it did not
/// view, over member heads of every shape it decides, each pinned to the path
/// the audited call itself took: its result, and what the views it called
/// did. Recovered heads included. Every variant of both views is reached by
/// some fixture, or named as one no member head holds.
#[test]
fn the_member_head_reader_reads_no_node_it_did_not_view() {
    use View::{NotCalled, Refused, Whole};
    let named = |n: &str| MemberHeadName::Named(n.to_owned());
    let unnamed = MemberHeadName::Unnamed;
    // (head, result, the pattern's view, the head identifier's view)
    let heads = [
        ("member s.A = 1", named("A"), Whole, Whole),
        ("member s.G<'a> (x: 'a) = 1", named("G"), Whole, Whole),
        ("member this.N(x) = x", named("N"), Whole, Whole),
        ("member s.``Q R`` = 1", named("Q R"), Whole, Whole),
        (
            "static member (+) (a: string, b: int) = 0",
            named("op_Addition"),
            Whole,
            Whole,
        ),
        ("static member B () = 2", named("B"), Whole, Whole),
        ("member x.A.B.C y = 0", named("C"), Whole, Whole),
        // One row per argument-pattern kind the parser puts under a member
        // head, so every arm of the reader runs (the coverage check below).
        ("member x.F _ = 1", named("F"), Whole, Whole),
        ("member x.F [a] = 1", named("F"), Whole, Whole),
        ("member x.F null = 1", named("F"), Whole, Whole),
        ("member x.F 1 = 1", named("F"), Whole, Whole),
        ("member x.F <@ 1 @> = 1", named("F"), Whole, Whole),
        ("member x.F {A = a} = 1", named("F"), Whole, Whole),
        ("member x.F ?a = 1", named("F"), Whole, Whole),
        ("member x.F A.B = 1", named("F"), Whole, Whole),
        // Recovery leaves `new` a segment of the head identifier.
        ("member x.new = 1", named("new"), Whole, Whole),
        // The active-pattern name sits beside the head identifier: the
        // pattern's view declines before the identifier's is called.
        (
            "member _.(|Big|_|) x = None",
            unnamed.clone(),
            Whole,
            NotCalled,
        ),
        (
            "member x.(|Big|_|) with get () = None",
            unnamed.clone(),
            Whole,
            NotCalled,
        ),
        (
            "member s.( |Big|_| ) (x: int) = None",
            unnamed.clone(),
            Whole,
            NotCalled,
        ),
        // A named-field group beside the head identifier.
        (
            "static member (+) (a = b) = 0",
            unnamed.clone(),
            Whole,
            NotCalled,
        ),
        // No head identifier at all: an active pattern's name and an
        // argument.
        (
            "static member (|Big|_|) x = None",
            unnamed.clone(),
            Whole,
            NotCalled,
        ),
        // Recovery leaves a head identifier with no segment.
        ("member = 0", unnamed.clone(), Whole, Whole),
        // Recovery leaves debris with text before the head identifier.
        ("member )A = 0", unnamed.clone(), Whole, NotCalled),
        // Recovery leaves the `global` a token of the pattern.
        ("member x.A.global = 0", unnamed.clone(), Refused, NotCalled),
        // Recovery leaves the `)` debris inside the head identifier.
        ("member x.A.)(+) y = 0", unnamed.clone(), Whole, Refused),
    ];
    let (mut pattern_tags, mut identifier_tags) = (BTreeSet::new(), BTreeSet::new());
    for (head, expected, pattern_view, head_view) in heads {
        let src = format!("module M\ntype System.String with\n    {head}\n");
        let parsed = parse(&src);
        let member_head = parsed
            .root
            .descendants_of::<LongIdentPat>()
            .find(|l| {
                let parent = l.syntax().parent();
                parent
                    .as_ref()
                    .is_some_and(|p| p.kind() == SyntaxKind::GET_SET_MEMBER)
                    || parent
                        .and_then(|b| b.parent())
                        .is_some_and(|m| m.kind() == SyntaxKind::MEMBER_DEFN)
            })
            .unwrap_or_else(|| panic!("{head:?} has a member head"));
        if let Ok(children) = member_head.view() {
            pattern_tags.extend(children.iter().map(|c| c.tag()));
        }
        if let Some(Ok(children)) = member_head.head().map(|h| h.view()) {
            identifier_tags.extend(children.iter().map(|c| c.tag()));
        }
        let (result, seen) = audit(|| member_head_name(&member_head));
        let what =
            |node: &SyntaxNode| match (seen.classified.contains(node), seen.refused.contains(node))
            {
                (true, false) => Whole,
                (false, true) => Refused,
                (false, false) => NotCalled,
                (true, true) => panic!("{head:?}: one view both whole and refused"),
            };
        let identifier_view = member_head
            .head()
            .map_or(NotCalled, |identifier| what(identifier.syntax()));
        assert_eq!(
            (result, what(member_head.syntax()), identifier_view),
            (expected, pattern_view, head_view),
            "{head:?}"
        );
        assert!(
            seen.unaccounted().is_empty(),
            "{head:?}: the reader read {:?} without viewing it",
            seen.unaccounted()
        );
        for l in parsed.root.descendants_of::<LongIdentPat>() {
            let (_, seen) = audit(|| member_head_name(&l));
            assert!(
                seen.unaccounted().is_empty(),
                "{head:?}: the reader read {:?} without viewing it",
                seen.unaccounted()
            );
        }
    }
    // Every variant of both views is reached by some member head, but those
    // the parser never puts in one, each with the reason.
    let unreached = |tags: &[&'static str], seen: &BTreeSet<&'static str>| -> Vec<&'static str> {
        tags.iter().copied().filter(|t| !seen.contains(t)).collect()
    };
    assert_eq!(
        unreached(LongIdentPatChild::TAGS, &pattern_tags),
        // A tuple of arguments is parenthesised in a member head.
        ["TuplePat"],
        "member-head pattern variants no fixture reaches"
    );
    assert_eq!(
        unreached(LongIdentChild::TAGS, &identifier_tags),
        // An active pattern's name sits beside a member head's identifier.
        ["ActivePatName"],
        "member-head identifier variants no fixture reaches"
    );
}
