//! Binding an IL type reference to its definition the way a *metadata*
//! consumer binds it — Roslyn's PE importer, the CLR loader — rather than the
//! way F# name resolution does.
//!
//! The env's type-position lookups ([`AssemblyEnv::lookup_type`] and the
//! abbreviation chase) work in F#'s logical-name domain and keep F#'s rules:
//! public-only, source names, first-wins slots. A consumer reproducing a C#
//! tool's reading of metadata (the `<inheritdoc>` expansion in the LSP) needs
//! the other reading: a `TypeRef` names one assembly by simple name (or, with
//! `assembly: None`, the referencing type's own module), a namespace, and a
//! `/`-separated chain of metadata names, each with its `` `n `` arity
//! suffix; the definition is the type whose `TypeDef` was written with
//! exactly that name and suffix (not the parameter count, which the suffix
//! need not match, and never an F# pickle marker, which has no `TypeDef`) in
//! exactly that assembly, following the assembly's type forwarders when it
//! only forwards the name. Accessibility plays no part — Roslyn imports every
//! type of a referenced assembly.
//!
//! The assembly is bound by identity, as Roslyn's reference manager binds an
//! `AssemblyRef`: the sole loaded DLL with the reference's simple name, and
//! only when that DLL's public-key token is the reference's — a reference
//! across tokens (or between a strong and a weak name) stays unresolved.
//! Version does not take part: Roslyn unifies a reference with the one
//! definition of its name whether that definition's version is higher or
//! lower. A forwarder's `AssemblyRef` is bound the same way.
//!
//! Exact or nothing: an assembly name that no loaded DLL — or more than one —
//! carries, a name that matches twice, a name some type holds with no suffix
//! recorded (a marker, or a suffix the projection does not take as an arity,
//! which a same-module reference spells stripped), or a namespace in which
//! some DLL dropped an undecodable type, all decline with a typed reason.

use borzoi_assembly::{AssemblyIdentity, EntityKind, TypeRef};

use super::{AssemblyEnv, AssemblyKey, EntityHandle};
use crate::hash::{HashMap, HashSet};

/// What [`AssemblyEnv::il_type_definition`] established about a type reference
/// in compiled metadata. Only [`Self::Resolved`] identifies a declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IlTypeDefinition {
    /// The declaration named by the reference.
    Resolved(EntityHandle),
    /// The reference is a primitive, array, type variable or other type without
    /// a named definition.
    NotNamed,
    /// The assembly or type wasn't found, or the number of type parameters
    /// recorded for each part of the name didn't match.
    NotFound,
    /// The available names don't identify a unique type. For example, two DLLs
    /// may have the same simple name, or a manifest may also require a matching
    /// culture.
    Ambiguous,
    /// A type in this namespace couldn't be decoded. It could be another match.
    DroppedNearby,
    /// Following type forwarders exceeded the lookup limit.
    ForwarderChainTooLong,
    /// The only matching DLL has a different public key token, or its identity
    /// couldn't be read.
    IdentityMismatch,
}

/// More forwarder hops than any real facade layering has (`netstandard` →
/// `System.Runtime` → `System.Private.CoreLib` is two).
const FORWARDER_FUEL: usize = 8;

/// One segment of a reference's name: the name without its `` `n `` suffix
/// (as the projection keeps both type and reference names), and that suffix
/// ([`borzoi_assembly::Entity::metadata_arity_suffix`] on the definition).
type Segment<'a> = (&'a str, usize);

#[cfg(test)]
thread_local! {
    /// How many types [`IlIndex::of`] and [`IlIndex::named`] have gone through.
    pub(super) static TYPES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The assemblies and the top-level types of an env, by the names that a reference
/// has for them. Made once, so that looking one up doesn't go through them all.
#[derive(Debug, Default, Clone)]
pub(super) struct IlIndex {
    /// The simple name of every assembly.
    names: HashSet<String>,
    /// Those names by what they are in lower and in upper case.
    in_one_case: HashMap<String, Vec<String>>,
    /// By [`borzoi_assembly::Entity::name`].
    types: HashMap<String, Vec<EntityHandle>>,
}

impl IlIndex {
    fn of(env: &AssemblyEnv) -> Self {
        let mut index = IlIndex::default();
        let identities = env.assembly_identities.iter().flatten();
        for name in identities.map(|a| &a.name) {
            index.names.insert(name.clone());
        }
        for &h in &env.top_level_types {
            #[cfg(test)]
            TYPES_READ.with(|n| n.set(n.get() + 1));
            let entity = env.entity(h);
            if !index.names.contains(&entity.assembly.name) {
                index.names.insert(entity.assembly.name.clone());
            }
            match index.types.get_mut(&entity.name) {
                Some(types) => types.push(h),
                None => {
                    index.types.insert(entity.name.clone(), vec![h]);
                }
            }
        }
        for name in &index.names {
            for folded in [name.to_lowercase(), name.to_uppercase()] {
                let spellings = index.in_one_case.entry(folded).or_default();
                spellings.push(name.clone());
            }
        }
        index
    }

    /// Whether an assembly has a name that differs from `name` only in case.
    fn has_another_spelling(&self, name: &str) -> bool {
        [name.to_lowercase(), name.to_uppercase()]
            .iter()
            .filter_map(|folded| self.in_one_case.get(folded))
            .flatten()
            .any(|other| other != name)
    }

    /// The top-level types called `name`, whatever their namespace and assembly.
    fn named(&self, name: &str) -> impl Iterator<Item = EntityHandle> + '_ {
        let types = self.types.get(name).into_iter().flatten().copied();
        #[cfg(test)]
        let types = types.inspect(|_| TYPES_READ.with(|n| n.set(n.get() + 1)));
        types
    }
}

impl AssemblyEnv {
    fn il_index(&self) -> &IlIndex {
        self.il_index.get_or_init(|| IlIndex::of(self))
    }

    /// Find the definition of a compiled type reference `ty`. Pass a handle
    /// `from` in the assembly containing the reference. This matters when the
    /// reference omits the assembly name.
    pub fn il_type_definition(&self, from: EntityHandle, ty: &TypeRef) -> IlTypeDefinition {
        self.il_type_definition_among(from, ty, |_| true)
    }

    /// [`Self::il_type_definition`] of a parent of `from`. An abbreviation beside it
    /// (`type B = B<int>`) makes nothing uncertain, as no reference in metadata is to
    /// one.
    pub(super) fn il_parent(&self, from: EntityHandle, ty: &TypeRef) -> IlTypeDefinition {
        self.il_type_definition_among(from, ty, |h| {
            let entity = self.entity(h);
            entity.kind != EntityKind::Abbreviation || entity.metadata_name.is_some()
        })
    }

    /// [`Self::il_type_definition`], if only the types of `may_be` count.
    fn il_type_definition_among(
        &self,
        from: EntityHandle,
        ty: &TypeRef,
        may_be: impl Fn(EntityHandle) -> bool,
    ) -> IlTypeDefinition {
        let TypeRef::Named {
            assembly,
            namespace,
            name,
            segment_arities,
            ..
        } = ty
        else {
            return IlTypeDefinition::NotNamed;
        };
        let names: Vec<&str> = name.split('/').collect();
        if segment_arities.len() != names.len() {
            return IlTypeDefinition::NotFound;
        }
        let segments: Vec<Segment<'_>> = names
            .into_iter()
            .zip(segment_arities.iter().copied())
            .collect();
        if self.namespace_has_dropped_type(namespace) {
            return IlTypeDefinition::DroppedNearby;
        }
        let mut key = match assembly {
            None => self.assembly_key(from),
            Some(identity) => match self.assembly_key_for(identity) {
                Ok(key) => key,
                Err(why) => return why,
            },
        };
        for _ in 0..FORWARDER_FUEL {
            let top = match self.top_level_in(key, namespace, segments[0], &may_be) {
                Ok(top) => top,
                Err(why) => return why,
            };
            if let Some(top) = top {
                return self.descend(top, &segments[1..], &may_be);
            }
            // Not declared here: a forwarder of this assembly may say where
            // the type lives now. Forwarders are keyed by the raw metadata
            // name, suffix included.
            let AssemblyKey::Provenance(id) = key else {
                return IlTypeDefinition::NotFound;
            };
            let (bare, arity) = segments[0];
            let raw = if arity == 0 {
                bare.to_string()
            } else {
                format!("{bare}`{arity}")
            };
            let Some(redirect) =
                self.assembly_forwarders[id.0 as usize].get(&(namespace.join("."), raw))
            else {
                return IlTypeDefinition::NotFound;
            };
            key = match self.assembly_key_for(redirect) {
                Ok(key) => key,
                Err(why) => return why,
            };
        }
        IlTypeDefinition::ForwarderChainTooLong
    }

    /// The key of the loaded DLL `reference` binds to: the sole one with its
    /// simple name, and only when that one's public-key token is the
    /// reference's. Simple names compare case-insensitively (Roslyn's
    /// `AssemblyIdentityComparer`, the CLR binder alike), so a loaded DLL
    /// whose name differs from the reference's only in case could be the one
    /// bound: the binding is ambiguous. A binder also matches culture and
    /// flags (content type, `Retargetable`), which a `TypeRef` does not carry,
    /// so a name some manifest qualifies by either — or any name, when those
    /// were not read — is ambiguous too.
    fn assembly_key_for(
        &self,
        reference: &AssemblyIdentity,
    ) -> Result<AssemblyKey<'_>, IlTypeDefinition> {
        let key = self.assembly_key_named(&reference.name)?;
        let bound = match key {
            AssemblyKey::Provenance(id) => self
                .assembly_identities
                .get(id.0 as usize)
                .and_then(Option::as_ref),
            AssemblyKey::Identity(identity) => Some(identity),
        };
        match bound {
            Some(definition) if definition.public_key_token == reference.public_key_token => {
                Ok(key)
            }
            _ => Err(IlTypeDefinition::IdentityMismatch),
        }
    }

    /// The key of the sole loaded DLL with simple name `name` — see
    /// [`Self::assembly_key_for`], which also checks the token.
    fn assembly_key_named(&self, name: &str) -> Result<AssemblyKey<'_>, IlTypeDefinition> {
        if !self.qualified_names_read || self.qualified_names.contains(&name.to_lowercase()) {
            return Err(IlTypeDefinition::Ambiguous);
        }
        let index = self.il_index();
        if index.has_another_spelling(name) {
            return Err(IlTypeDefinition::Ambiguous);
        }
        if let Some(key) = self.unique_assembly_key_for_name(name) {
            return Ok(key);
        }
        Err(
            if index.names.contains(name) || self.assembly_identities_incomplete {
                IlTypeDefinition::Ambiguous
            } else {
                IlTypeDefinition::NotFound
            },
        )
    }

    /// The top-level type of DLL `key` in `namespace` with the name and arity
    /// of `segment`, if it declares one.
    fn top_level_in(
        &self,
        key: AssemblyKey<'_>,
        namespace: &[String],
        (bare, arity): Segment<'_>,
        may_be: &impl Fn(EntityHandle) -> bool,
    ) -> Result<Option<EntityHandle>, IlTypeDefinition> {
        let named = self.il_index().named(bare).filter(|&h| {
            let entity = self.entity(h);
            entity.namespace == namespace && self.assembly_key(h) == key && may_be(h)
        });
        bind_segment(self, named, arity)
    }

    /// Descend from `parent` through the nested segments `rest`.
    fn descend(
        &self,
        parent: EntityHandle,
        rest: &[Segment<'_>],
        may_be: &impl Fn(EntityHandle) -> bool,
    ) -> IlTypeDefinition {
        let Some((&(bare, arity), rest)) = rest.split_first() else {
            return IlTypeDefinition::Resolved(parent);
        };
        let named = self
            .children(parent)
            .iter()
            .copied()
            .filter(|&c| self.entity(c).name == bare && may_be(c));
        match bind_segment(self, named, arity) {
            Ok(Some(child)) => self.descend(child, rest, may_be),
            Ok(None) => IlTypeDefinition::NotFound,
            Err(why) => why,
        }
    }
}

/// The one of `named` (the candidates with a segment's bare name) whose
/// `TypeDef` was written with suffix `arity`. A candidate with no suffix
/// recorded — a pickle marker, or a `TypeDef` whose suffix the projection
/// does not take as an arity (`` Foo`0 ``), which a same-module reference
/// spells stripped, exactly like a reference to a genuine `Foo` — may be the
/// one the reference names, so any such candidate makes the segment
/// ambiguous.
fn bind_segment(
    env: &AssemblyEnv,
    named: impl Iterator<Item = EntityHandle>,
    arity: usize,
) -> Result<Option<EntityHandle>, IlTypeDefinition> {
    let mut found = None;
    for h in named {
        match env.entity(h).metadata_arity_suffix() {
            None => return Err(IlTypeDefinition::Ambiguous),
            Some(n) if n == arity => {
                if found.replace(h).is_some() {
                    return Err(IlTypeDefinition::Ambiguous);
                }
            }
            Some(_) => {}
        }
    }
    Ok(found)
}
