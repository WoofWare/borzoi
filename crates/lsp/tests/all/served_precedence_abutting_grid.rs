//! Where the serving precedence lets inference stand in for a resolver
//! deferral, held to FCS over a grid of adjacent-record shapes (#1526).
//!
//! The precedence serves, at a cursor, the resolver's smallest record there
//! unless it is a deferral; over a deferral, inference's smallest member
//! record stands in only where the deferral's range holds it
//! ([`inference_stands_in`]). A member record reaching outside the deferral
//! shares the cursor with it only at a byte where the two abut: a static
//! member's path glued to an operator the resolver defers
//! (`System.GC.KeepAlive(*)`, at the byte `(*)` starts), where inference
//! records the path's last name ending.
//!
//! The grid crosses member uses (static paths, instance members on a local,
//! a literal and a call's result, a generic method) with what can be glued
//! to either side of them (a parenthesised operator, an argument list, an
//! infix operator, a dot, a generic argument list, an enclosing application,
//! bracket or paren), each snippet a file of one project FCS checks whole,
//! against a real `FSharp.Core.dll` and `System.Runtime.dll`. Each file is
//! resolved and inferred on our side twice: with `FSharp.Core.dll` and
//! without it, where the resolver defers F#'s operators. Only files FCS
//! checks without error are graded; their number is pinned.
//!
//! At every cursor byte of a graded file:
//!
//! - **Where a deferral does not hold inference's record**, the deferral is
//!   served, and FCS's own record at the byte (the smallest containing it,
//!   as the precedence orders records) spans exactly the deferral's range: the
//!   decline is of the name FCS answers there, and inference's record would
//!   have named another. How many such bytes the grid reaches is pinned, so
//!   it cannot pass without reaching one.
//! - **Where inference stands in**, FCS's record at the byte names the same
//!   member (its assembly, declaring entity, name and kind, as
//!   `alias_resolve_through_diff` compares them), holds the served range and
//!   ends where it ends (FCS spans a member use from its receiver,
//!   `s.Length`, where inference records `Length`).

use borzoi::handlers::{
    inference_stands_in, served_records, served_resolution_with_range,
    smallest_member_resolution_with_range, smallest_resolution_with_range,
};
use borzoi::position::is_cursor_offset;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::{
    AssemblyEnv, InferredFile, PrecedingTypes, ProjectItems, Resolution, ResolvedFile,
    SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::{
    NormalisedProjectUse, OracleRefScope, ensure_fsharp_core_dll, ensure_system_runtime_dll,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// Member uses: static method and property paths, a generic method, and
/// instance members on a local, a literal and a call's result.
const HEADS: &[&str] = &[
    "System.GC.KeepAlive",
    "System.String.IsNullOrEmpty",
    "s.Length",
    "s.Contains",
    "\"hi\".Length",
    "s.ToUpper()",
    "System.String.Empty",
    "System.Array.Empty<int>()",
    "System.Math.Abs",
    "s.Equals",
    "System.Console.WriteLine",
    "System.Object.ReferenceEquals",
];

/// What is glued to a head (`{h}`), on either side.
const TEMPLATES: &[&str] = &[
    "{h}(*)",
    "{h}(+)",
    "{h}( * )",
    "{h}((*))",
    "{h}(*)(*)",
    "{h} (*)",
    "(*){h}",
    "{h}(s)",
    "{h}(1)",
    "{h}(s,s)",
    "{h}(s)(*)",
    "{h}+1",
    "1+{h}",
    "{h}*{h}",
    "{h}.ToString()",
    "{h}.Length",
    "{h}<int>",
    "id{h}",
    "[{h}]",
    "({h})",
];

/// How many of the grid's files FCS checks without error.
const CLEAN_FILES: usize = 57;

/// How many cursor bytes, over both of our envs, have a deferral that does
/// not hold inference's record: `System.GC.KeepAlive(*)` without
/// `FSharp.Core.dll`, at the byte `(*)` starts.
const NOT_HELD_BYTES: usize = 1;

fn env(with_core: bool) -> AssemblyEnv {
    let mut images = vec![
        crate::common::host_fs::read(ensure_system_runtime_dll()).expect("read System.Runtime.dll"),
    ];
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

/// Every head glued into every template, as the file `S{i}` of the grid.
fn grid_sources() -> Vec<String> {
    HEADS
        .iter()
        .flat_map(|head| TEMPLATES.iter().map(move |t| t.replace("{h}", head)))
        .enumerate()
        .map(|(i, expr)| format!("module S{i}\nlet s = \"hi\"\nlet a = {expr}\n"))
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

/// FCS's record at `byte` under the precedence's own order: the shortest
/// containing it (ends included), then one `byte` is strictly inside, then
/// the earliest start.
fn fcs_at(uses: &[NormalisedProjectUse], byte: usize) -> Option<&NormalisedProjectUse> {
    uses.iter()
        .filter(|u| u.start <= byte && byte <= u.end)
        .min_by_key(|u| (u.end - u.start, byte == u.end, u.start))
}

fn span(range: TextRange) -> (usize, usize) {
    (usize::from(range.start()), usize::from(range.end()))
}

#[test]
fn inference_stands_in_for_a_deferral_only_where_fcs_agrees() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let sources: Vec<(std::path::PathBuf, String)> = grid_sources()
        .into_iter()
        .enumerate()
        .map(|(i, src)| {
            let path = dir.path().join(format!("S{i}.fs"));
            std::fs::write(&path, &src).expect("write a grid file");
            (path, src)
        })
        .collect();
    let paths: Vec<&std::path::Path> = sources.iter().map(|(p, _)| p.as_path()).collect();
    let core = ensure_fsharp_core_dll();
    let sysrt = ensure_system_runtime_dll();
    let json = invoke_fcs_dump_project_with_refs(
        &paths,
        &[core.as_path(), sysrt.as_path()],
        OracleRefScope::Exclusive,
        &[],
        None,
    );
    let files = parse_fcs_uses_project(&json, &sources);
    assert_eq!(files.len(), sources.len(), "FCS reports every grid file");
    let clean: Vec<_> = files
        .iter()
        .filter(|file| file.errors.is_empty())
        .map(|file| {
            let (_, src) = sources
                .iter()
                .find(|(path, _)| *path == file.path)
                .expect("a reported file is a grid file");
            (src.as_str(), file.uses.as_slice())
        })
        .collect();
    assert_eq!(clean.len(), CLEAN_FILES, "the grid's FCS-clean files");

    let mut not_held = Vec::new();
    let mut stood_in = 0usize;
    for env in [env(true), env(false)] {
        for &(src, uses) in &clean {
            let (resolved, inferred) = analyse(src, &env);
            for byte in (0..=src.len()).filter(|&byte| is_cursor_offset(src, byte)) {
                let resolver = smallest_resolution_with_range(&resolved, byte);
                let member = smallest_member_resolution_with_range(&inferred, byte);
                let served = served_resolution_with_range(&resolved, Some(&inferred), byte);
                let fcs = fcs_at(uses, byte);
                let deferral = match resolver {
                    Some((range, Resolution::Deferred(_))) => Some(range),
                    Some(_) => continue,
                    None => None,
                };
                let Some((member_range, member_res)) = member else {
                    continue;
                };
                if inference_stands_in(deferral, member_range) {
                    stood_in += 1;
                    assert_eq!(served, member, "{src:?} at {byte}");
                    let fcs = fcs.unwrap_or_else(|| {
                        panic!("{src:?} at {byte}: FCS records nothing where inference serves")
                    });
                    let (start, end) = span(member_range);
                    assert!(
                        fcs.start <= start
                            && fcs.end == end
                            && crate::alias_resolve_through_diff::agrees(
                                &env, &resolved, member_res, fcs
                            ),
                        "{src:?} at {byte}: inference serves {member_range:?}, FCS {fcs:?}"
                    );
                } else {
                    let deferral = deferral.expect("with no resolver record, inference stands in");
                    assert_eq!(
                        served, resolver,
                        "{src:?} at {byte}: the deferral is served"
                    );
                    assert_eq!(
                        fcs.map(|u| (u.start, u.end)),
                        Some(span(deferral)),
                        "{src:?} at {byte}: FCS answers the deferral's name"
                    );
                    not_held.push((src, byte));
                }
            }
        }
    }
    assert_eq!(
        not_held.len(),
        NOT_HELD_BYTES,
        "bytes where a deferral does not hold inference's record: {not_held:?}"
    );
    assert!(stood_in > 0, "no byte where inference stands in");
}

/// How many of inference's member records, over every grid file in both of
/// our envs, lie strictly inside a range the resolver is served as the same
/// member: a static member's last name, inside its path.
const MEMBERS_INSIDE_THEIR_PATH: usize = 38;

/// Over every grid file, FCS-clean or not, in both of our envs, with its own
/// inference and with none: no range is served as two answers, and the
/// ranges served as one answer never nest. Inference's record of a static
/// member's last name lies inside the path the resolver serves as that
/// member, and is not served: how many such records the grid reaches is
/// pinned, so the check cannot pass without reaching the shape it is about.
#[test]
fn served_answers_are_one_per_range_and_never_nest_within_a_resolution() {
    let mut inside = 0usize;
    for env in [env(true), env(false)] {
        for src in grid_sources() {
            let (resolved, inferred) = analyse(&src, &env);
            for inferred in [None, Some(&inferred)] {
                let served = served_records(&resolved, inferred, &src);
                let clashes = crate::served_precedence_table::clashing_answers(&served);
                assert!(clashes.is_empty(), "{src:?}: {clashes:?}");
                let Some(inferred) = inferred else {
                    continue;
                };
                inside += inferred
                    .member_resolutions()
                    .iter()
                    .filter(|&(member, res)| {
                        served.iter().any(|(range, r)| {
                            r == res && range != member && range.contains_range(*member)
                        })
                    })
                    .count();
            }
        }
    }
    assert_eq!(inside, MEMBERS_INSIDE_THEIR_PATH);
}
