//! Test how name resolution responds to missing assembly information. Use
//! [`lacking`] to apply the same changes to an [`AssemblyEnv`] that the
//! language server would make after a read failed.

use crate::AssemblyEnv;

/// Information the host couldn't read from a referenced assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gap {
    /// The entire DLL was unreadable. Its identity, automatic imports and
    /// extension members are unknown.
    UnreadReference,
    /// The host knew the assembly's name but couldn't read its automatic
    /// imports or extension members.
    UnreadAutoOpens,
    /// A type the reader dropped, in this namespace (empty for the root).
    DroppedType(Vec<String>),
    /// An attribute whose owner the reader cannot name, in this namespace.
    UnreadableAttribute(Vec<String>),
}

/// Clone `env` and mark each gap as the language server would. Both
/// environments share the name and type tables, so IDs can be compared
/// directly.
pub fn lacking(env: &AssemblyEnv, gaps: &[Gap]) -> AssemblyEnv {
    let mut env = env.clone();
    for gap in gaps {
        match gap {
            Gap::UnreadReference => {
                env.mark_referenced_assemblies_incomplete();
                env.mark_extension_surface_unknowable();
            }
            Gap::UnreadAutoOpens => env.mark_extension_surface_unknowable(),
            Gap::DroppedType(namespace) => env.mark_namespace_dropped_type(namespace.clone()),
            Gap::UnreadableAttribute(namespace) => {
                env.mark_namespace_unreadable_attribute(namespace.clone());
            }
        }
    }
    env
}

#[cfg(test)]
mod tests {
    use super::{Gap, lacking};
    use crate::assembly_env::AssemblyEnv;
    use crate::assembly_env::from_views_tests::module_entity;

    #[test]
    fn an_unread_reference_costs_both_facts() {
        let env = AssemblyEnv::from_entities(vec![module_entity("Probe", &["Ns"], "M")]);
        assert!(!env.identities_incomplete());
        assert!(!env.retained_auto_open_is_uncertain());
        let unread = lacking(&env, &[Gap::UnreadReference]);
        assert!(unread.identities_incomplete());
        assert!(unread.retained_auto_open_is_uncertain());
        // The source env is left as it was.
        assert!(!env.identities_incomplete());
    }

    #[test]
    fn unread_auto_opens_leave_identities_complete() {
        let env = AssemblyEnv::from_entities(vec![module_entity("Probe", &["Ns"], "M")]);
        let unread = lacking(&env, &[Gap::UnreadAutoOpens]);
        assert!(!unread.identities_incomplete());
        assert!(unread.retained_auto_open_is_uncertain());
    }
}
