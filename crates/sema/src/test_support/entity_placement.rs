//! Check the assembly index against a depth-first search from each top-level
//! declaration. Each search may inspect the whole assembly environment.

use crate::{AssemblyEnv, EntityHandle};

/// Return the first path found from a top-level type to `target`, including
/// both ends. Returns `None` when `target` isn't reachable.
pub fn naive_enclosing_chain_from_root(
    env: &AssemblyEnv,
    target: EntityHandle,
) -> Option<Vec<EntityHandle>> {
    fn search(
        env: &AssemblyEnv,
        current: EntityHandle,
        target: EntityHandle,
        chain: &mut Vec<EntityHandle>,
    ) -> bool {
        chain.push(current);
        if current == target {
            return true;
        }
        for &child in env.children(current) {
            if search(env, child, target, chain) {
                return true;
            }
        }
        chain.pop();
        false
    }
    let mut chain = Vec::new();
    env.top_level_handles()
        .iter()
        .any(|&root| search(env, root, target, &mut chain))
        .then_some(chain)
}

/// Build the full F# name of `target` from the namespace and source names along
/// the path found by [`naive_enclosing_chain_from_root`].
pub fn naive_entity_full_name(env: &AssemblyEnv, target: EntityHandle) -> String {
    let source_name = |h: EntityHandle| {
        let e = env.entity(h);
        e.source_name.clone().unwrap_or_else(|| e.name.clone())
    };
    let mut segments: Vec<String> = Vec::new();
    match naive_enclosing_chain_from_root(env, target) {
        Some(chain) => {
            segments.extend(env.entity(chain[0]).namespace.iter().cloned());
            segments.extend(chain.into_iter().map(source_name));
        }
        None => {
            segments.extend(env.entity(target).namespace.iter().cloned());
            segments.push(source_name(target));
        }
    }
    segments.join(".")
}
