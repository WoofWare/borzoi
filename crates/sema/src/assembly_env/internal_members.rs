//! What a type of a library has that only the library's friends see (#999).
//!
//! A library can name another assembly as its friend (`InternalsVisibleTo`). F# then finds the
//! library's internal members too when it compiles that assembly. Inference picks a member from
//! the public ones alone, and we don't know who the library's friends are. So where a type may
//! have an internal member of the name, a use of that name gets no answer
//! ([`AssemblyEnv::may_have_an_internal`]).
//!
//! In a class that inherits from a library's, F# finds the protected members of that too. They
//! don't matter here, because inference doesn't look inside classes.

use borzoi_assembly::{Access, EntityKind, Member};

use super::{
    ACCESSOR_PREFIXES, AssemblyEnv, BaseChain, EntityHandle, InterfaceChain, member_access,
    member_name,
};

impl AssemblyEnv {
    /// Whether the type `handle`, or one that it inherits from, may have an internal member
    /// that F# finds by `name`.
    ///
    /// This goes by the metadata. In an F# assembly, what is private to a file is internal there
    /// too, so this can say more than it has to.
    pub(crate) fn may_have_an_internal(&self, handle: EntityHandle, name: &str) -> bool {
        let levels = match self.entity(handle).kind {
            EntityKind::Interface => match self.interface_member_chain(handle) {
                InterfaceChain::Complete(levels) | InterfaceChain::ObjectCapped(levels) => levels,
                InterfaceChain::Incomplete => vec![handle],
            },
            _ => match self.base_chain(handle) {
                BaseChain::Complete(levels) | BaseChain::ObjectCapped(levels) => levels,
                BaseChain::Incomplete => vec![handle],
            },
        };
        let mut members = levels.iter().flat_map(|&level| &self.entity(level).members);
        members.any(|member| {
            let access = member_access(member);
            matches!(access, Access::Internal | Access::ProtectedOrInternal)
                && is_found_by(member, name)
        })
    }
}

/// Whether F# finds `member` by `name`: its own, or that of an accessor of a property or an
/// event.
fn is_found_by(member: &Member, name: &str) -> bool {
    let own = member_name(member);
    let has_accessors = matches!(member, Member::Property(_) | Member::Event(_));
    let mut accessed = ACCESSOR_PREFIXES.iter().map(|p| name.strip_prefix(p));
    own == name || has_accessors && accessed.any(|property| property == Some(own))
}
