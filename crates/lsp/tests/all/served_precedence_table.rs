//! The serving precedence's two steps, held to its documented table.
//!
//! [`resolver_verdict`] then [`Undecided::with_inference`] are the one
//! definition of what go-to-definition serves at a cursor, and
//! [`served_resolution_with_range`] is their composition. The table they
//! implement, over the closed case set of what the resolver recorded at the
//! cursor × what inference offers there:
//!
//! | resolver \ inference | absent        | no member resolution | member resolution |
//! |----------------------|---------------|----------------------|-------------------|
//! | nothing              | nothing       | nothing              | inference's       |
//! | a deferral           | the deferral  | the deferral         | inference's       |
//! | any other answer     | the resolver's| the resolver's       | the resolver's    |
//!
//! with every answer tagged by the fold that recorded it ([`ServedBy`]), and
//! an inference answer carrying back the value its caller paired with it.
//!
//! The cells are reached with real values: every snippet is resolved and
//! inferred against a real `FSharp.Core.dll` and `System.Runtime.dll`, and
//! every resolved file is paired with every snippet's inference (and with
//! none) at every byte. The precedence reads the two recorded maps alone, so
//! a resolver's record crossed with another snippet's inference is a point of
//! its domain like any other; the crossing is what reaches the cell where the
//! resolver answers and inference holds a member resolution at the same byte,
//! which no snippet here reaches with its own two folds. Each cell's count is
//! asserted non-zero, so no cell passes vacuously.

use std::collections::BTreeMap;

use borzoi::handlers::{
    ResolverVerdict, ServedBy, resolver_verdict, served_resolution_with_range, served_somewhere_in,
    smallest_member_resolution_with_range, smallest_resolution_with_range,
};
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
    MemberResolution,
}

/// A cell of the table: what the resolver recorded × what inference offers.
type Cell = (ResolverCell, InferenceCell);

/// A served answer with the fold that recorded it, the caller having paired
/// nothing with the inference.
type Served = Option<(TextRange, Resolution, ServedBy<()>)>;

const ALL_CELLS: [Cell; 9] = {
    use InferenceCell as I;
    use ResolverCell as R;
    [
        (R::Nothing, I::Absent),
        (R::Nothing, I::NoMemberResolution),
        (R::Nothing, I::MemberResolution),
        (R::Deferral, I::Absent),
        (R::Deferral, I::NoMemberResolution),
        (R::Deferral, I::MemberResolution),
        (R::Answer, I::Absent),
        (R::Answer, I::NoMemberResolution),
        (R::Answer, I::MemberResolution),
    ]
};

/// Snippets whose resolver and inference records between them land in every
/// cell: member accesses inference resolves (on a literal, a local, a
/// parameter, a chain), ones nothing resolves, and plain local and
/// module-level names the resolver answers.
const SNIPPETS: &[&str] = &[
    "module M\nlet n = \"hi\".Length\n",
    "module M\nlet s = \"hi\"\nlet n = s.Length\n",
    "module M\nlet f (s: string) = s.ToUpper().Length + s.Length\n",
    "module M\nlet u = nowhere.Length\n",
    "module M\nlet x = 1\nlet y = x + x\n",
    "module M\nlet t = System.String.Empty\nlet l = t.Length\n",
    "let s = \"abc\"\nlet c = s.Contains \"b\"\n",
];

/// A real env over `FSharp.Core.dll` and `System.Runtime.dll`: without the
/// latter, `"hi".Length` has no declaration to resolve against, and inference
/// records no member resolution anywhere.
fn real_env() -> AssemblyEnv {
    let core =
        crate::common::host_fs::read(ensure_fsharp_core_dll()).expect("read FSharp.Core.dll");
    let sysrt =
        crate::common::host_fs::read(ensure_system_runtime_dll()).expect("read System.Runtime.dll");
    let views = vec![
        borzoi_assembly::Ecma335Assembly::parse(&core).expect("parse FSharp.Core.dll"),
        borzoi_assembly::Ecma335Assembly::parse(&sysrt).expect("parse System.Runtime.dll"),
    ];
    AssemblyEnv::from_views(&views).expect("build AssemblyEnv")
}

fn analyse(src: &str, env: &AssemblyEnv) -> (ResolvedFile, InferredFile) {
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
        (Some(_), Some(_)) => InferenceCell::MemberResolution,
    };
    let from_resolver = resolver.map(|(range, res)| (range, res, ServedBy::Resolver));
    let from_inference = member.map(|(range, res)| (range, res, ServedBy::Inference(())));
    let answer = match (resolver_cell, inference_cell) {
        (ResolverCell::Answer, _) => from_resolver,
        (_, InferenceCell::MemberResolution) => from_inference,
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
    let env = real_env();
    let analysed: Vec<_> = SNIPPETS.iter().map(|src| analyse(src, &env)).collect();
    let longest = SNIPPETS.iter().map(|src| src.len()).max().unwrap_or(0);
    let mut counts: BTreeMap<Cell, usize> = BTreeMap::new();
    for (resolved, _) in &analysed {
        let inferences = std::iter::once(None).chain(analysed.iter().map(|(_, i)| Some(i)));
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
    let env = real_env();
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

/// [`served_somewhere_in`] is the precedence read off byte by byte: a record
/// `(range, res)` is served somewhere in its range exactly when some byte of
/// the range, its ends included, is served `(range, res)`. Checked for every
/// record of the resolver's two maps and of the paired inference's member
/// table, over every resolved file crossed with every inference (and none),
/// as the table above crosses them. The crossing reaches records served at
/// no byte (a member record under a resolver answer over a longer range) and
/// records served only away from their last byte, so each verdict and the
/// helper's search past its first probe are reached, and counted.
#[test]
fn served_somewhere_in_is_some_byte_of_the_range_served_the_record() {
    let env = real_env();
    let analysed: Vec<_> = SNIPPETS.iter().map(|src| analyse(src, &env)).collect();
    let mut served = 0;
    let mut unserved = 0;
    let mut away_from_last = 0;
    for (resolved, _) in &analysed {
        let inferences = std::iter::once(None).chain(analysed.iter().map(|(_, i)| Some(i)));
        for inferred in inferences {
            let members = inferred.map(InferredFile::member_resolutions);
            let records = resolved
                .resolutions()
                .iter()
                .chain(resolved.attribute_resolutions().iter())
                .chain(members.into_iter().flatten());
            for (&range, &res) in records {
                let (start, end) = (usize::from(range.start()), usize::from(range.end()));
                let at = |byte| {
                    served_resolution_with_range(resolved, inferred, byte) == Some((range, res))
                };
                let want = (start..=end).any(at);
                assert_eq!(
                    served_somewhere_in(resolved, inferred, range, res),
                    want,
                    "{range:?} {res:?}"
                );
                if !want {
                    unserved += 1;
                } else {
                    served += 1;
                    if !(start < end && at(end - 1)) {
                        away_from_last += 1;
                    }
                }
            }
        }
    }
    assert!(
        served > 0 && unserved > 0 && away_from_last > 0,
        "served {served}, unserved {unserved}, served only away from the last byte {away_from_last}"
    );
}
