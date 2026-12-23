//! What a test's env lacks, said in one place.
//!
//! A host tells an [`AssemblyEnv`] what it failed to read when it builds it
//! ([`AssemblyEnv::from_projections`]). A test that wants an env lacking
//! something asks [`lacking`] for it, naming each [`Gap`], and the env records
//! them through the function the constructors use, so the states tests build
//! are the ones a host builds: in particular an unread reference always costs
//! both the identity fact and the extension fact
//! ([`crate::ReferenceCoverage::SomeUnread`]).

use crate::AssemblyEnv;
use crate::assembly_env::ProjectionGaps;

/// One thing a host can fail to read out of its references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gap {
    /// A reference the host could not read at all: its identity, its
    /// auto-open list and its extensions are all unknown.
    UnreadReference,
    /// An assembly whose `[<AutoOpen>]` list, or whose extension surface, the
    /// host could not read, though it could name the assembly.
    UnreadAutoOpens,
    /// A type the reader dropped, in this namespace (empty for the root).
    DroppedType(Vec<String>),
    /// An attribute whose owner the reader cannot name, in this namespace.
    UnreadableAttribute(Vec<String>),
}

/// `env` as a host would build it had it also failed to read each of `gaps`.
///
/// A clone, so it shares `env`'s name and type tables: a test may compare
/// what the two envs answer id for id.
pub fn lacking(env: &AssemblyEnv, gaps: &[Gap]) -> AssemblyEnv {
    let mut recorded = ProjectionGaps::default();
    for gap in gaps {
        match gap {
            Gap::UnreadReference => recorded.some_unread = true,
            Gap::UnreadAutoOpens => recorded.auto_opens_unread = true,
            Gap::DroppedType(namespace) => {
                recorded.dropped_type_namespaces.push(namespace.clone());
            }
            Gap::UnreadableAttribute(namespace) => {
                recorded
                    .unreadable_attribute_namespaces
                    .push(namespace.clone());
            }
        }
    }
    let mut env = env.without_memos();
    env.record_gaps(recorded);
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
