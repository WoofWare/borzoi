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
    "module M\nlet π = 10\nlet ab = 1\nlet c = 1+π+ab+1\n",
    "module M\r\nlet é = \"é\"\r\nlet l = System.String.IsNullOrEmpty é\r\n",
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

/// [`served_records`] is the precedence read off cursor by cursor: the set of
/// what [`served_resolution_with_range`] answers at every byte a request's
/// cursor can be at ([`is_cursor_offset`]). Checked over every resolved file
/// crossed with every inference (and none), as the table above crosses them.
/// The crossing reaches records served at no byte (a member record under a
/// resolver answer over a longer range), records served at a byte inside a
/// multi-byte character but at no cursor, and records served only strictly
/// inside their range, at neither end; each is counted, so none passes
/// vacuously.
#[test]
fn served_records_are_what_some_cursor_is_served() {
    let env = real_env();
    let analysed: Vec<_> = SNIPPETS.iter().map(|src| analyse(src, &env)).collect();
    let mut unserved = 0;
    let mut off_cursor_only = 0;
    let mut inside_only = 0;
    for (src, (resolved, _)) in SNIPPETS.iter().zip(&analysed) {
        let inferences = std::iter::once(None).chain(analysed.iter().map(|(_, i)| Some(i)));
        for inferred in inferences {
            let at = |byte| served_resolution_with_range(resolved, inferred, byte);
            let want: HashSet<(TextRange, Resolution)> = (0..=src.len())
                .filter(|&byte| is_cursor_offset(src, byte))
                .filter_map(at)
                .collect();
            assert_eq!(served_records(resolved, inferred, src), want, "{src:?}");
            let members = inferred.map(InferredFile::member_resolutions);
            let records = resolved
                .resolutions()
                .iter()
                .chain(resolved.attribute_resolutions().iter())
                .chain(members.into_iter().flatten());
            for (&range, &res) in records {
                let (start, end) = (usize::from(range.start()), usize::from(range.end()));
                let served_at = |byte: usize| at(byte) == Some((range, res));
                if !want.contains(&(range, res)) {
                    unserved += 1;
                    off_cursor_only += usize::from((start..=end).any(served_at));
                } else if !served_at(start) && !served_at(end) {
                    inside_only += 1;
                }
            }
        }
    }
    assert!(
        unserved > 0 && off_cursor_only > 0 && inside_only > 0,
        "unserved {unserved}, served only off a cursor {off_cursor_only}, served only inside {inside_only}"
    );
}
