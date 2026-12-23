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
use borzoi_sema::test_support::{
    HeadView, MemberHeadName, MemberHeadParts, member_head_name, member_head_parts, record_arms,
    recording_arms,
};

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
/// did. Recovered heads included. Which variants the reader's arms reach is
/// [`the_member_head_reader_s_arms_are_all_audited`]'s.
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
        // An argument of each common kind.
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
        let (reading, seen) = audit(|| member_head_name(&member_head));
        let result = reading.name;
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
}

/// The member head of the one member `src` declares: the long-identifier
/// pattern of its binding, or of its get/set head.
fn member_head_of(src: &str, root: &SyntaxNode) -> LongIdentPat {
    root.descendants_of::<LongIdentPat>()
        .find(|l| {
            let parent = l.syntax().parent();
            parent
                .as_ref()
                .is_some_and(|p| p.kind() == SyntaxKind::GET_SET_MEMBER)
                || parent
                    .and_then(|b| b.parent())
                    .is_some_and(|m| m.kind() == SyntaxKind::MEMBER_DEFN)
        })
        .unwrap_or_else(|| panic!("{src:?} has a member head"))
}

/// The head reader the member walks share (#1206) reads no node it did not
/// view, over member heads of every shape the walks meet, recovered ones
/// included, each pinned to what it reads: the head identifier's segments
/// and whether an active pattern's name sits beside the identifier or in it,
/// or that a view refused a child.
#[test]
fn the_shared_member_head_reader_reads_no_node_it_did_not_view() {
    let viewed = |segments: &[&str], active_pattern: bool| MemberHeadParts::Viewed {
        segments: segments.iter().map(|s| (*s).to_owned()).collect(),
        active_pattern,
    };
    let heads = [
        ("member s.A = 1", viewed(&["s", "A"], false)),
        ("member s.G<'a> (x: 'a) = 1", viewed(&["s", "G"], false)),
        ("member this.N(x) = x", viewed(&["this", "N"], false)),
        ("member s.``Q R`` = 1", viewed(&["s", "``Q R``"], false)),
        (
            "static member (+) (a: string, b: int) = 0",
            viewed(&["+"], false),
        ),
        ("static member B () = 2", viewed(&["B"], false)),
        ("member x.A.B.C y = 0", viewed(&["x", "A", "B", "C"], false)),
        ("member x.F (a = 1) = 1", viewed(&["x", "F"], false)),
        // Recovery leaves `new` the head identifier's only segment.
        ("member x.new = 1", viewed(&["new"], false)),
        ("member _.(|Big|_|) x = None", viewed(&["_"], true)),
        (
            "member x.(|Big|_|) with get () = None",
            viewed(&["x"], true),
        ),
        ("member x.P with get () = 1", viewed(&["x", "P"], false)),
        ("member s.( |Big|_| ) (x: int) = None", viewed(&["s"], true)),
        ("member x.A.(|B|_|) y = None", viewed(&["x", "A"], true)),
        ("static member (+) (a = b) = 0", viewed(&["+"], false)),
        ("static member (|Big|_|) x = None", viewed(&[], true)),
        ("member = 0", viewed(&[], false)),
        ("member )A = 0", viewed(&["A"], false)),
        ("member x.A.global = 0", MemberHeadParts::Unviewed),
        ("member x.A.)(+) y = 0", MemberHeadParts::Unviewed),
    ];
    let mut wrong = Vec::new();
    for (head, expected) in heads {
        let src = format!("module M\ntype System.String with\n    {head}\n");
        let parsed = parse(&src);
        let member_head = member_head_of(&src, &parsed.root);
        let (parts, seen) = audit(|| member_head_parts(&member_head));
        assert!(
            seen.unaccounted().is_empty(),
            "{head:?}: the reader read {:?} without viewing it",
            seen.unaccounted()
        );
        if parts != expected {
            wrong.push(format!("{head:?}: {parts:?}, not {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Where a fragment goes in a generated member head.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// The head identifier (after `member`).
    Head,
    /// Straight after the head, with no space (type parameters, an adjacent
    /// argument).
    Adjacent,
    /// An argument, after a space.
    Arg,
}

/// Spellings that may place each child variant of the two views under a
/// member head, keyed by the variant's tag. Held to the views' `TAGS`, so a
/// variant the views come to declare needs spellings before this passes.
const PATTERN_FRAGMENTS: &[(&str, &[(Place, &str)])] = {
    use Place::{Adjacent, Arg, Head};
    &[
        (
            "LongIdent",
            &[(Head, "x.F"), (Head, "F"), (Head, "x.A.B"), (Head, "(+)")],
        ),
        ("ActivePatName", &[(Head, "x.(|A|_|)"), (Head, "(|A|_|)")]),
        ("TyparDecls", &[(Adjacent, "<'a>")]),
        ("NamePatPairs", &[(Arg, "(a = 1)"), (Adjacent, "(a = 1)")]),
        ("NamedPat", &[(Arg, "a")]),
        ("LongIdentPat", &[(Arg, "A.B")]),
        ("WildcardPat", &[(Arg, "_")]),
        ("ParenPat", &[(Arg, "(a)")]),
        ("ConstPat", &[(Arg, "1")]),
        ("NullPat", &[(Arg, "null")]),
        ("TuplePat", &[(Arg, "struct (a, b)"), (Arg, "a, b")]),
        ("ArrayOrListPat", &[(Arg, "[a]")]),
        ("RecordPat", &[(Arg, "{A = a}")]),
        ("QuotePat", &[(Arg, "<@ 1 @>")]),
        ("OptionalValPat", &[(Arg, "?a")]),
        // The lex filter's zero-width virtual before an adjacent argument,
        // and debris with text.
        ("Token(Error)", &[(Adjacent, "(a)"), (Arg, ")")]),
    ]
};

const IDENTIFIER_FRAGMENTS: &[(&str, &[(Place, &str)])] = {
    use Place::Head;
    &[
        (
            "ActivePatName",
            &[(Head, "x.A.(|B|_|)"), (Head, "A.(|B|_|)")],
        ),
        ("Token(Ident)", &[(Head, "x.F")]),
        ("Token(Dot)", &[(Head, "x.F")]),
        ("Token(New)", &[(Head, "x.new")]),
        ("Token(LParen)", &[(Head, "x.(+)")]),
        ("Token(RParen)", &[(Head, "x.(+)")]),
    ]
};

/// Every member head the fragments compose: each head spelling, with or
/// without each adjacent fragment, then up to two arguments.
fn generated_heads() -> Vec<String> {
    let all = || {
        PATTERN_FRAGMENTS
            .iter()
            .chain(IDENTIFIER_FRAGMENTS)
            .flat_map(|(_, f)| f.iter())
    };
    let of = |place: Place| -> BTreeSet<&'static str> {
        all()
            .filter(|(p, _)| *p == place)
            .map(|(_, s)| *s)
            .collect()
    };
    let (heads, adjacent, args) = (of(Place::Head), of(Place::Adjacent), of(Place::Arg));
    let mut arg_runs: Vec<String> = vec![String::new()];
    for a in &args {
        arg_runs.push(format!(" {a}"));
        for b in &args {
            arg_runs.push(format!(" {a} {b}"));
        }
    }
    let mut out = Vec::new();
    for head in &heads {
        for adj in std::iter::once("").chain(adjacent.iter().copied()) {
            for run in &arg_runs {
                out.push(format!("member {head}{adj}{run} = 1"));
            }
        }
    }
    out
}

/// Every arm of the member-head reader that some generated member head
/// reaches runs under the audit, and reads no node it did not view. The
/// heads are composed from a spelling of each variant of both views (the
/// fragment tables, held to the views' `TAGS`); the arms reached are those
/// the reader's own loops report, not the views' children, so an arm is
/// credited only where it ran. The variants no generated head reaches are
/// the generator's to find, and are pinned here so a change either way shows.
#[test]
fn the_member_head_reader_s_arms_are_all_audited() {
    let keys = |t: &'static [(&'static str, &'static [(Place, &'static str)])]| {
        t.iter().map(|(k, _)| *k).collect::<Vec<&'static str>>()
    };
    assert_eq!(
        keys(PATTERN_FRAGMENTS),
        LongIdentPatChild::TAGS,
        "a spelling per pattern variant"
    );
    assert_eq!(
        keys(IDENTIFIER_FRAGMENTS),
        LongIdentChild::TAGS,
        "a spelling per identifier variant"
    );
    let mut reached: BTreeSet<(HeadView, &'static str)> = BTreeSet::new();
    let heads = generated_heads();
    for head in &heads {
        let src = format!("module M\ntype System.String with\n    {head}\n");
        let parsed = parse(&src);
        let member_heads = parsed.root.descendants_of::<LongIdentPat>().filter(|l| {
            let parent = l.syntax().parent();
            parent
                .as_ref()
                .is_some_and(|p| p.kind() == SyntaxKind::GET_SET_MEMBER)
                || parent
                    .and_then(|b| b.parent())
                    .is_some_and(|m| m.kind() == SyntaxKind::MEMBER_DEFN)
        });
        for l in member_heads {
            let (reading, seen) = audit(|| member_head_name(&l));
            assert!(
                seen.unaccounted().is_empty(),
                "{head:?}: the reader read {:?} without viewing it",
                seen.unaccounted()
            );
            reached.extend(reading.arms);
        }
    }
    let unreached = |view: HeadView, tags: &[&'static str]| -> Vec<&'static str> {
        tags.iter()
            .copied()
            .filter(|t| !reached.contains(&(view, *t)))
            .collect()
    };
    assert_eq!(
        (
            unreached(HeadView::Pattern, LongIdentPatChild::TAGS),
            unreached(HeadView::Identifier, LongIdentChild::TAGS),
        ),
        (vec![], vec!["ActivePatName"]),
        "arms of the member-head reader no generated head reaches ({} heads)",
        heads.len()
    );
}

/// A panic out of the reader's recording (as a refused read during an audit
/// raises) leaves recording off, and the next reading sees only its own arms.
#[test]
fn a_panic_through_the_reader_s_recording_leaves_it_off() {
    let panicked = {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(|| record_arms(|| panic!("a refused read"))).is_err()
    };
    assert!(panicked);
    assert!(!recording_arms(), "recording outlived the panic");
    let parsed = parse("module M\ntype System.String with\n    member s.A = 1\n");
    let head = parsed
        .root
        .descendants_of::<LongIdentPat>()
        .next()
        .expect("a member head");
    let reading = member_head_name(&head);
    assert_eq!(reading.name, MemberHeadName::Named("A".to_owned()));
    assert!(!recording_arms());
    assert_eq!(
        reading.arms,
        [
            (HeadView::Pattern, "LongIdent"),
            (HeadView::Identifier, "Token(Ident)"),
            (HeadView::Identifier, "Token(Dot)"),
            (HeadView::Identifier, "Token(Ident)"),
        ]
    );
}
