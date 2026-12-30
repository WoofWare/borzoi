//! Check that results don't depend on the order in which names and types enter
//! the tables.
//!
//! Resolve the same project against two environments with different insertion
//! orders. Use [`rekeyed`] or [`rekeyed_inference`] to put the results in the
//! same environment before comparing them.

use crate::{AssemblyEnv, InferredProject, ResolvedProject, Ty};

/// Rebuild `env` with a fresh name table. Insert the paths in `first`, in
/// order, before adding the assembly names.
pub fn with_fresh_names(env: &AssemblyEnv, first: &[Vec<String>]) -> AssemblyEnv {
    env.with_fresh_names(first)
}

/// Like [`with_fresh_names`], also rebuild the type table. Insert `first_types`
/// before any other types. Each inference session starts with `session_seed`
/// followed by the variables in `session_vars`. Both lists of types come from
/// `types_from`.
pub fn with_fresh_names_and_types(
    env: &AssemblyEnv,
    first: &[Vec<String>],
    types_from: &AssemblyEnv,
    first_types: &[Ty],
    session_seed: &[Ty],
    session_vars: &[u32],
) -> AssemblyEnv {
    env.with_fresh_names_and_types(
        first,
        Some(types_from),
        first_types,
        session_seed,
        session_vars,
    )
}

/// Translate the IDs in a project resolved against `from` so you can compare it
/// with one resolved against `to`.
pub fn rekeyed(project: &ResolvedProject, from: &AssemblyEnv, to: &AssemblyEnv) -> ResolvedProject {
    project.rekey_names(from.names(), to.names())
}

/// Translate the types in a project inferred against `from` so you can compare
/// it with one inferred against `to`.
pub fn rekeyed_inference(
    project: &InferredProject,
    from: &AssemblyEnv,
    to: &AssemblyEnv,
) -> InferredProject {
    project.rekey_names(from, to)
}

/// All paths in insertion order, including the empty path. Each path is a list
/// of segments.
pub fn interned_paths(env: &AssemblyEnv) -> Vec<Vec<String>> {
    env.names()
        .paths()
        .map(|p| {
            env.names()
                .segments(p)
                .into_iter()
                .map(str::to_string)
                .collect()
        })
        .collect()
}

/// All types in insertion order.
pub fn interned_types(env: &AssemblyEnv) -> Vec<Ty> {
    env.types().all().collect()
}
