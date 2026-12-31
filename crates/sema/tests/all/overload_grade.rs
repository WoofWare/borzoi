//! The comparison of our answer with FCS's tells one overload from another
//! ([`grade_assembly_answer`]), over the members of the .NET libraries and
//! FSharp.Core.
//!
//! Each member is graded against the record FCS would give for each member of
//! its name on its type: its own agrees, and any other's differs. What FCS
//! really writes is checked by the corpus sweeps, which compare it with real
//! uses.

use borzoi_sema::test_support::{
    AssemblyDecl, AssemblyGrade, assembly_answer_names_it, assembly_member_id,
    assembly_resolution_decl, grade_assembly_answer,
};
use borzoi_sema::{AssemblyEnv, EntityHandle, Resolution};

use crate::common::{fsharp_core_env, full_bcl_env};

/// FCS's record of the member that `res` refers to.
fn record(env: &AssemblyEnv, res: Resolution) -> AssemblyDecl {
    let id = assembly_member_id(env, res).expect("the member's documentation ID");
    AssemblyDecl {
        kind: Some("member".to_string()),
        // FCS leaves out the return type that ends a conversion's ID.
        xml_doc_sig: id.split('~').next().map(str::to_string),
        ..assembly_resolution_decl(env, res)
    }
}

/// How many pairs of overloads differ, and how many members share an ID with
/// another, among the public types of `env`.
fn grade_every_overload(env: &AssemblyEnv) -> (usize, usize) {
    fn walk(env: &AssemblyEnv, parent: EntityHandle, counts: &mut (usize, usize)) {
        let members: Vec<_> = env.member_indices(parent).collect();
        for &ours in &members {
            let name = env.member_display_name(parent, ours);
            let answer = Resolution::Member { parent, idx: ours };
            let own = record(env, answer);
            if !assembly_answer_names_it(env, answer, &own) {
                // Two types of one name, say: the overload doesn't come into it.
                continue;
            }
            let mut shared = false;
            for &theirs in &members {
                if theirs == ours || env.member_display_name(parent, theirs) != name {
                    continue;
                }
                let theirs = record(
                    env,
                    Resolution::Member {
                        parent,
                        idx: theirs,
                    },
                );
                if theirs.xml_doc_sig == own.xml_doc_sig {
                    shared = true;
                } else {
                    assert_eq!(
                        grade_assembly_answer(env, answer, &theirs),
                        AssemblyGrade::Differs,
                        "{own:?} against {theirs:?}"
                    );
                    counts.0 += 1;
                }
            }
            counts.1 += usize::from(shared);
            assert_eq!(
                grade_assembly_answer(env, answer, &own),
                if shared {
                    AssemblyGrade::UnsettledOverload
                } else {
                    AssemblyGrade::Agrees
                },
                "{own:?}"
            );
            for signature in [None, Some("M:Nothing.At.All".to_string())] {
                let unknown = AssemblyDecl {
                    xml_doc_sig: signature,
                    ..own.clone()
                };
                assert_eq!(
                    grade_assembly_answer(env, answer, &unknown),
                    AssemblyGrade::UnsettledOverload,
                    "{unknown:?}"
                );
            }
        }
        for &child in env.children(parent) {
            walk(env, child, counts);
        }
    }
    let mut counts = (0, 0);
    for &root in env.top_level_handles() {
        walk(env, root, &mut counts);
    }
    counts
}

#[test]
fn another_overload_of_the_right_name_differs() {
    let (differing, _) = grade_every_overload(full_bcl_env());
    assert!(differing > 10_000, "only {differing} pairs of overloads");
}

#[test]
fn another_overload_in_fsharp_core_differs() {
    let (differing, _) = grade_every_overload(fsharp_core_env());
    assert!(differing > 100, "only {differing} pairs of overloads");
}
