//! The serving precedence's two steps, held to its documented table.
//!
//! [`resolver_verdict`] then [`Undecided::with_inference`] are the one
//! definition of what go-to-definition serves at a cursor, and
//! [`served_resolution_with_range`] is their composition. The table they
//! implement, over the closed case set of what the resolver recorded at the
//! cursor × what inference offers there, where inference's member resolution
//! is "held" when the range of the resolver's record at the cursor holds the
//! member's range:
//!
//! | resolver \ inference | absent         | no member resolution | member resolution, held | member resolution, not held |
//! |----------------------|----------------|----------------------|-------------------------|-----------------------------|
//! | nothing              | nothing        | nothing              | (no range to hold it)   | inference's                 |
//! | a deferral           | the deferral   | the deferral         | inference's             | the deferral                |
//! | any other answer     | the resolver's | the resolver's       | the resolver's          | the resolver's              |
//!
//! with every answer tagged by the fold that recorded it ([`ServedBy`]), and
//! an inference answer carrying back the value its caller paired with it.
//!
//! The cells are reached with real values: every snippet is resolved and
//! inferred against a real `System.Runtime.dll`, with and without a real
//! `FSharp.Core.dll` (without it the resolver defers F#'s operators), and
//! every resolved file is paired with every snippet's inference (and with
//! none) at every byte. The precedence reads the two recorded maps alone, so
//! a resolver's record crossed with another snippet's inference is a point of
//! its domain like any other; the crossing is what reaches the cell where the
//! resolver answers and inference holds a member resolution at the same byte
//! that the answer's range does not hold, which no snippet here reaches with
//! its own two folds. Each reachable cell's count is asserted non-zero, so no
//! cell passes vacuously.

use std::collections::{BTreeMap, HashSet};

use borzoi::handlers::{
    ResolverVerdict, ServedBy, resolver_verdict, served_records, served_resolution_with_range,
    smallest_member_resolution_with_range, smallest_resolution_with_range,
};
use borzoi::position::is_cursor_offset;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::{
    AssemblyEnv, InferredFile, PrecedingTypes, ProjectItems, Resolution, ResolvedFile,
    SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::{ensure_fsharp_core_dll, ensure_system_runtime_dll};

/// What the resolver recorded at a byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ResolverCell {
    Nothing,
    Deferral,
    Answer,
}

/// What inference offers at a byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum InferenceCell {
    Absent,
    NoMemberResolution,
    /// A member resolution whose range the resolver's record at the byte
    /// holds.
    MemberHeld,
    /// A member resolution with no resolver record at the byte, or one whose
    /// range does not hold it.
    MemberNotHeld,
}

/// A cell of the table: what the resolver recorded × what inference offers.
type Cell = (ResolverCell, InferenceCell);

/// A served answer with the fold that recorded it, the caller having paired
/// nothing with the inference.
type Served = Option<(TextRange, Resolution, ServedBy<()>)>;

/// Every cell, but `(Nothing, MemberHeld)`: with no resolver record there is
/// no range to hold a member.
const ALL_CELLS: [Cell; 11] = {
    use InferenceCell as I;
    use ResolverCell as R;
    [
        (R::Nothing, I::Absent),
        (R::Nothing, I::NoMemberResolution),
        (R::Nothing, I::MemberNotHeld),
        (R::Deferral, I::Absent),
        (R::Deferral, I::NoMemberResolution),
        (R::Deferral, I::MemberHeld),
        (R::Deferral, I::MemberNotHeld),
        (R::Answer, I::Absent),
        (R::Answer, I::NoMemberResolution),
        (R::Answer, I::MemberHeld),
        (R::Answer, I::MemberNotHeld),
    ]
};

/// Snippets whose resolver and inference records between them land in every
/// cell: member accesses inference resolves (on a literal, a local, a
/// parameter, a chain), ones nothing resolves, plain local and module-level
/// names the resolver answers, and a static member's path glued to an
/// operator, whose last name inference records where the operator's
/// deferral (without `FSharp.Core.dll`) starts.
const SNIPPETS: &[&str] = &[
    "module M\nlet n = \"hi\".Length\n",
    "module M\nlet s = \"hi\"\nlet n = s.Length\n",
    "module M\nlet f (s: string) = s.ToUpper().Length + s.Length\n",
    "module M\nlet u = nowhere.Length\n",
    "module M\nlet x = 1\nlet y = x + x\n",
    "module M\nlet t = System.String.Empty\nlet l = t.Length\n",
    "let s = \"abc\"\nlet c = s.Contains \"b\"\n",
    "module M\nlet π = 10\nlet ab = 1\nlet c = 1+π+ab+1\n",
    "module M\r\nlet é = \"é\"\r\nlet l = System.String.IsNullOrEmpty é\r\n",
    "module M\nlet a = System.GC.KeepAlive(*)\n",
];

/// A real env over `System.Runtime.dll`, and over `FSharp.Core.dll` too
/// where `with_core`: without the former, `"hi".Length` has no declaration
/// to resolve against, and inference records no member resolution anywhere;
/// without the latter, the resolver defers F#'s operators.
fn real_env(with_core: bool) -> AssemblyEnv {
    let sysrt =
        crate::common::host_fs::read(ensure_system_runtime_dll()).expect("read System.Runtime.dll");
    let mut images = vec![sysrt];
    if with_core {
        images.push(
            crate::common::host_fs::read(ensure_fsharp_core_dll()).expect("read FSharp.Core.dll"),
        );
    }
    let views = images
        .iter()
        .map(|image| borzoi_assembly::Ecma335Assembly::parse(image).expect("parse the assembly"))
        .collect::<Vec<_>>();
    AssemblyEnv::from_views(&views).expect("build AssemblyEnv")
}

/// Every snippet analysed in each env, with its source.
fn analysed() -> Vec<(&'static str, ResolvedFile, InferredFile)> {
    [real_env(true), real_env(false)]
        .iter()
        .flat_map(|env| {
            SNIPPETS.iter().map(move |src| {
                let (resolved, inferred) = analyse(src, env);
                (*src, resolved, inferred)
            })
        })
        .collect()
}

fn analyse(src: &str, env: &AssemblyEnv) -> (ResolvedFile, InferredFile) {
    #[expect(
        clippy::disallowed_methods,
        reason = "a test's parse of its own fixture"
    )]
    let parse = borzoi_cst::parser::parse(src);
    let recovery = SyntaxRecovery::of(&parse);
    let file = ImplFile::cast(parse.root).expect("source parses as an impl file");
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    (resolved, inferred)
}

/// The table, read off the primitive lookups: the cell a byte is in, and the
/// answer the table gives there.
fn expected(
    resolved: &ResolvedFile,
    inferred: Option<&InferredFile>,
    byte: usize,
) -> (Cell, Served) {
    let resolver = smallest_resolution_with_range(resolved, byte);
    let member =
        inferred.and_then(|inferred| smallest_member_resolution_with_range(inferred, byte));
    let resolver_cell = match resolver {
        None => ResolverCell::Nothing,
        Some((_, Resolution::Deferred(_))) => ResolverCell::Deferral,
        Some(_) => ResolverCell::Answer,
    };
    let inference_cell = match (inferred, member) {
        (None, _) => InferenceCell::Absent,
        (Some(_), None) => InferenceCell::NoMemberResolution,
        (Some(_), Some((member, _))) => match resolver {
            Some((range, _)) if range.contains_range(member) => InferenceCell::MemberHeld,
            _ => InferenceCell::MemberNotHeld,
        },
    };
    let from_resolver = resolver.map(|(range, res)| (range, res, ServedBy::Resolver));
    let from_inference = member.map(|(range, res)| (range, res, ServedBy::Inference(())));
    let answer = match (resolver_cell, inference_cell) {
        (ResolverCell::Answer, _) => from_resolver,
        (ResolverCell::Deferral, InferenceCell::MemberHeld)
        | (ResolverCell::Nothing, InferenceCell::MemberNotHeld) => from_inference,
        (ResolverCell::Deferral | ResolverCell::Nothing, _) => from_resolver,
    };
    ((resolver_cell, inference_cell), answer)
}

/// The two steps, composed as go-to-definition composes them.
fn two_steps(resolved: &ResolvedFile, inferred: Option<&InferredFile>, byte: usize) -> Served {
    match resolver_verdict(resolved, byte) {
        ResolverVerdict::Served(range, res) => Some((range, res, ServedBy::Resolver)),
        ResolverVerdict::Undecided(undecided) => {
            undecided.with_inference(inferred.map(|inferred| (inferred, ())))
        }
    }
}

#[test]
fn the_two_steps_and_their_composition_follow_the_table_in_every_cell() {
    let analysed = analysed();
    let longest = SNIPPETS.iter().map(|src| src.len()).max().unwrap_or(0);
    let mut counts: BTreeMap<Cell, usize> = BTreeMap::new();
    for (_, resolved, _) in &analysed {
        let inferences = std::iter::once(None).chain(analysed.iter().map(|(_, _, i)| Some(i)));
        for inferred in inferences {
            for byte in 0..=longest {
                let (cell, want) = expected(resolved, inferred, byte);
                *counts.entry(cell).or_default() += 1;
                assert_eq!(
                    two_steps(resolved, inferred, byte),
                    want,
                    "the two steps at byte {byte}, cell {cell:?}"
                );
                assert_eq!(
                    served_resolution_with_range(resolved, inferred, byte),
                    want.map(|(range, res, _)| (range, res)),
                    "the composition at byte {byte}, cell {cell:?}"
                );
            }
        }
    }
    for cell in ALL_CELLS {
        assert!(
            counts.get(&cell).copied().unwrap_or(0) > 0,
            "no byte reached cell {cell:?}; reached: {counts:?}"
        );
    }
}

/// The value paired with the inference comes back exactly when inference's
/// answer is the one served, so go-to-definition's env for an inference
/// answer is the env that inference ran against.
#[test]
fn an_inference_answer_carries_back_what_its_caller_paired_with_it() {
    let env = real_env(true);
    let src = "module M\nlet n = \"hi\".Length\n";
    let byte = src.find("Length").expect("the needle occurs") + 2;
    let (resolved, inferred) = analyse(src, &env);
    let ResolverVerdict::Undecided(undecided) = resolver_verdict(&resolved, byte) else {
        panic!("the resolver defers a member access to inference");
    };
    let served = undecided.with_inference(Some((&inferred, "inference's env")));
    assert!(
        matches!(
            served,
            Some((
                _,
                Resolution::Member { .. },
                ServedBy::Inference("inference's env")
            ))
        ),
        "{served:?}"
    );
}

/// A served record and another it clashes with.
pub(crate) type Clash = ((TextRange, Resolution), (TextRange, Resolution));

/// The pairs of answers in `served` (records other than a deferral or
/// `Unresolved`) that break what [`served_records`] promises of them: two
/// answers at one range, or two of one resolution one inside the other.
/// Every pair is compared, so this shares nothing with the check
/// [`served_records`] makes of itself.
pub(crate) fn clashing_answers(served: &HashSet<(TextRange, Resolution)>) -> Vec<Clash> {
    let answers: Vec<(TextRange, Resolution)> = served
        .iter()
        .filter(|(_, res)| !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved))
        .copied()
        .collect();
    let mut clashes = Vec::new();
    for (i, &a) in answers.iter().enumerate() {
        for &b in &answers[i + 1..] {
            let one_range = a.0 == b.0;
            let nested = a.1 == b.1 && (a.0.contains_range(b.0) || b.0.contains_range(a.0));
            if one_range || nested {
                clashes.push((a, b));
            }
        }
    }
    clashes
}

/// Over every snippet, in each env, with its own inference and with none:
/// no range is served as two answers, and the ranges served as one answer
/// never nest. The snippet gluing a static member's path to an operator is
/// the shape that would break it: inference records the member's last name,
/// inside the path the resolver serves as the same member.
#[test]
fn served_answers_are_one_per_range_and_never_nest_within_a_resolution() {
    for (src, resolved, inferred) in &analysed() {
        for inferred in [None, Some(inferred)] {
            let clashes = clashing_answers(&served_records(resolved, inferred, src));
            assert!(clashes.is_empty(), "{src:?}: {clashes:?}");
        }
    }
}

/// [`served_records`] is the precedence read off cursor by cursor: the set of
/// what [`served_resolution_with_range`] answers at every byte a request's
/// cursor can be at ([`is_cursor_offset`]). Checked over every resolved file
/// crossed with every inference (and none), as the table above crosses them:
/// the sweep held to the precedence's own composition over real records. The
/// shapes the sweep must get right (length ties at a cursor, empty records,
/// bytes no cursor is at) are its generated property's, beside it in
/// `borzoi::handlers`.
#[test]
fn served_records_are_what_some_cursor_is_served() {
    let analysed = analysed();
    for (src, resolved, _) in &analysed {
        let inferences = std::iter::once(None).chain(analysed.iter().map(|(_, _, i)| Some(i)));
        for inferred in inferences {
            let want: HashSet<(TextRange, Resolution)> = (0..=src.len())
                .filter(|&byte| is_cursor_offset(src, byte))
                .filter_map(|byte| served_resolution_with_range(resolved, inferred, byte))
                .collect();
            assert_eq!(served_records(resolved, inferred, src), want, "{src:?}");
        }
    }
}
