//! Measure which earlier files must have their bodies checked to infer types in
//! a later file. Types, records and union cases can be read from declarations.
//! A reference to a value can also require inference in the file that defines
//! it.

use std::collections::BTreeSet;

use crate::hash::HashMap;
use crate::{AssemblyEnv, InferredProject, ItemId, ProjectFile, Resolution, ResolvedProject};

/// Compare the types, union cases, records and constructor names found by
/// [`crate::infer_project()`] with the results from declarations alone.
/// Describe the first file where they differ, or return `None` if they agree
/// throughout.
pub fn whole_prefix_facts_divergence(
    files: &[ProjectFile],
    resolved: &ResolvedProject,
    env: &AssemblyEnv,
    inferred: &InferredProject,
) -> Option<String> {
    crate::infer_project::whole_prefix_facts_divergence(files, resolved, env, inferred)
}

/// For each file, list the earlier files it might need for inference, directly
/// or indirectly. If `C.fs` uses a value from `B.fs` and `B.fs` uses one from
/// `A.fs`, both appear in the result for `C.fs`.
///
/// The list includes resolved uses that inference may skip.
pub fn inference_demand_closures(resolved: &ResolvedProject) -> Vec<BTreeSet<usize>> {
    let mut value_file: HashMap<ItemId, usize> = HashMap::default();
    for (file, rf) in resolved.files().iter().enumerate() {
        for export in rf.exports().iter() {
            if export.case_kind().is_none() {
                value_file.insert(export.id(), file);
            }
        }
    }
    let mut closures: Vec<BTreeSet<usize>> = Vec::with_capacity(resolved.len());
    for (file, rf) in resolved.files().iter().enumerate() {
        let mut closure = BTreeSet::new();
        for resolution in rf.resolutions().values() {
            if let Resolution::Item(id) = resolution
                && !rf.owns_item(*id)
                && let Some(&declaring) = value_file.get(id)
                && declaring < file
                && closure.insert(declaring)
            {
                closure.extend(closures[declaring].iter().copied());
            }
        }
        closures.push(closure);
    }
    closures
}
