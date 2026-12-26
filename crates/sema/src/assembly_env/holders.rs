//! What a dotted path can go on inside, and whether the next name is there: what
//! a file with a project module open asks of a name that more than one thing in
//! the referenced assemblies may supply (`resolve/opened_modules.rs`).
//!
//! The answer has three values ([`Holding`]), as two things may be there that are
//! not seen to be: what the projection does not know, and what is not public. A
//! friend of a library sees its internal things (`InternalsVisibleTo`) and a
//! derived class a protected one. Which the project is, is not read (#999), so
//! such a thing may be what F# reads.
//!
//! A library whose F# signature could not be read may have an internal
//! abbreviation of any name anywhere. So with one among the references every
//! answer here is that something may be.

use borzoi_assembly::{Access, Entity, EntityKind, UnionCases};

use super::existence::canonical;
use super::{AssemblyEnv, BaseChain, EntityHandle, StaticLookup, member_access, member_name};
use crate::hash::HashSet;
use crate::names::{NameKey, PathKey};

/// Something the referenced assemblies declare that a dotted path can go on
/// inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Holder {
    /// A namespace, which may be one with nothing public in it.
    Namespace(Vec<String>),
    /// A type or a module.
    Entity(EntityHandle),
    /// An abbreviation that is not public. The projection leaves it out, so its
    /// name is all that is known of it.
    InternalAbbreviation,
}

/// Whether a path that goes on inside a [`Holder`] finds a name there: a value or
/// a member, inherited or its own, a union case, or a type, a module or a
/// namespace, whichever of them the path's position reads.
///
/// What a holder's parts answer, it answers the greatest of: F# may read what may
/// be there in place of what is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Holding {
    /// Nothing of the name is there.
    No,
    Yes,
    /// Something may be.
    Maybe,
}

impl Holding {
    /// What something of the name makes of it, being declared with `access`.
    fn by(access: Access) -> Holding {
        match access {
            Access::Public => Holding::Yes,
            Access::Private => Holding::No,
            _ => Holding::Maybe,
        }
    }

    fn of(parts: impl Iterator<Item = Holding>) -> Holding {
        parts.max().unwrap_or(Holding::No)
    }
}

/// The names of what is not public and the project may see
/// ([`may_be_visible`]), of one namespace, each as [`canonical`] spells it.
#[derive(Debug, Default, Clone)]
pub(super) struct InternalNames {
    /// The types directly in it that the projection holds.
    types: HashSet<String>,
    /// Everything in an `[<AutoOpen>]` module or type of it.
    through_auto_opens: HashSet<String>,
}

/// Whether some referencing assemblies see what is declared with `access` and
/// others do not.
fn may_be_visible(access: Access) -> bool {
    Holding::by(access) == Holding::Maybe
}

impl AssemblyEnv {
    /// Every type, module and namespace called `name` directly in `namespace`, at
    /// any arity, that the project sees or may see.
    pub(crate) fn holders_in_namespace(&self, namespace: PathKey<'_>, name: &str) -> Vec<Holder> {
        let names = self.names();
        let id = names.lookup(name);
        let mut holders = self.seen_holders(self.types_named_at(namespace, NameKey::new(id, name)));
        holders.extend(
            self.has_internal_abbreviation(namespace, name)
                .then_some(Holder::InternalAbbreviation),
        );
        // A path the table does not hold is no assembly's.
        if namespace
            .id
            .zip(id)
            .is_some_and(|(ns, id)| names.child(ns, id).is_some())
        {
            let below = [namespace.text, &[name.to_string()]].concat();
            if self.existence.may_name_a_namespace(&below) {
                holders.push(Holder::Namespace(below));
            }
        }
        holders
    }

    /// Every type, module and namespace called `name` directly in `holder`, at any
    /// arity, that the project sees or may see.
    pub(crate) fn holders_in(&self, holder: &Holder, name: &str) -> Vec<Holder> {
        match holder {
            Holder::Namespace(namespace) => {
                self.holders_in_namespace(PathKey::of(self.names(), namespace), name)
            }
            Holder::Entity(handle) => {
                let named: Vec<EntityHandle> = self
                    .children(*handle)
                    .iter()
                    .copied()
                    .filter(|&child| self.is_called(child, name))
                    .collect();
                let mut holders = self.seen_holders(&named);
                holders.extend(
                    self.existence
                        .may_hold_an_internal_abbreviation(name, || self.path_of(*handle))
                        .then_some(Holder::InternalAbbreviation),
                );
                holders
            }
            Holder::InternalAbbreviation => Vec::new(),
        }
    }

    /// Those of `entities` the project sees or may see.
    fn seen_holders(&self, entities: &[EntityHandle]) -> Vec<Holder> {
        entities
            .iter()
            .copied()
            .filter(|&entity| self.entity(entity).access != Access::Private)
            .map(Holder::Entity)
            .collect()
    }

    /// Whether a path that goes on inside `holder` finds `name` there.
    pub(crate) fn holding(&self, holder: &Holder, name: &str) -> Holding {
        match holder {
            Holder::InternalAbbreviation => Holding::Maybe,
            Holder::Namespace(namespace) => self.namespace_holding(namespace, name),
            Holder::Entity(alias) if self.is_abbreviation(*alias) => {
                match self.resolve_abbreviation_target(*alias) {
                    Some(target) => self.entity_holding(target, name),
                    None => Holding::Maybe,
                }
            }
            Holder::Entity(handle) => self.entity_holding(*handle, name),
        }
    }

    fn namespace_holding(&self, namespace: &[String], name: &str) -> Holding {
        let named = self.holders_in_namespace(PathKey::of(self.names(), namespace), name);
        let named = named.iter().map(|holder| match holder {
            Holder::Entity(entity) => Holding::by(self.entity(*entity).access),
            Holder::Namespace(below) if self.has_namespace(below) => Holding::Yes,
            Holder::Namespace(_) | Holder::InternalAbbreviation => Holding::Maybe,
        });
        // F# reads a union's case straight from its namespace too.
        let case = self.case_holding(self.types_in_namespace(namespace), name);
        let hidden_case = self
            .existence
            .may_hold_a_hidden_case(name, || namespace.to_vec());
        Holding::of(
            named
                .chain([case])
                .chain(hidden_case.then_some(Holding::Maybe)),
        )
    }

    fn entity_holding(&self, handle: EntityHandle, name: &str) -> Holding {
        // F# looks for a case in the union it is one of, or in the module that
        // union is in.
        let unions = match self.is_authoritative_module(handle) {
            true => self.children(handle),
            false => std::slice::from_ref(&handle),
        };
        let levels = self.levels_looked_in(handle);
        let levels = levels.iter().map(|&level| self.level_holding(level, name));
        match Holding::of(levels.chain([self.case_holding(unions, name)])) {
            // The walk's own lookup may still find what it cannot tell.
            Holding::No if self.static_lookup(handle, name) != StaticLookup::Absent => {
                Holding::Maybe
            }
            holding => holding,
        }
    }

    /// Whether `level` declares a member, a type or a module called `name`, or
    /// holds something of the name that the projection leaves out.
    fn level_holding(&self, level: EntityHandle, name: &str) -> Holding {
        let members = self.entity(level).members.iter();
        let members = members
            .filter(|m| member_name(m) == name)
            .map(|m| Holding::by(member_access(m)));
        let children = self.children(level).iter();
        let children = children
            .filter(|&&child| self.is_called(child, name))
            .map(|&child| Holding::by(self.entity(child).access));
        let path = || self.path_of(level);
        let left_out = self.existence.may_hold_an_internal_abbreviation(name, path)
            || self.existence.may_hold_a_hidden_case(name, path);
        Holding::of(
            members
                .chain(children)
                .chain(left_out.then_some(Holding::Maybe)),
        )
    }

    /// Whether one of `entities` is a union that lists a case called `name`, though
    /// it be `[<RequireQualifiedAccess>]`: F# reads it straight from the namespace or
    /// the module that declares them.
    fn case_holding(&self, entities: &[EntityHandle], name: &str) -> Holding {
        let entities = entities.iter().map(|&handle| self.entity(handle));
        let unions = entities.filter(|e| e.kind == EntityKind::Union);
        Holding::of(unions.map(|union| match &union.union_cases {
            UnionCases::Unknowable => Holding::Maybe,
            UnionCases::Known(cases) if cases.iter().any(|case| case.name == name) => Holding::Yes,
            UnionCases::Known(_) => Holding::No,
        }))
    }

    /// Whether one of `holders` is a public module with a single value called
    /// `name`, which is then what F# reads in it.
    pub(crate) fn a_module_has_the_value(&self, holders: &[Holder], name: &str) -> bool {
        holders.iter().any(|holder| {
            matches!(*holder, Holder::Entity(module)
                if self.is_public(module)
                    && self.is_authoritative_module(module)
                    && matches!(self.static_lookup(module, name), StaticLookup::Resolved(_)))
        })
    }

    /// Whether an `open` of `namespace` may bring something called `name` that is
    /// not public and that the project may see, through an `[<AutoOpen>]` module
    /// or type of it.
    pub(crate) fn auto_opens_may_lend(&self, namespace: PathKey<'_>, name: &str) -> bool {
        self.internal_names(namespace)
            .is_some_and(|internal| internal.through_auto_opens.contains(canonical(name)))
    }

    /// [`Self::auto_opens_may_lend`], or as a type directly in `namespace`.
    pub(crate) fn may_lend_a_type(&self, namespace: PathKey<'_>, name: &str) -> bool {
        self.auto_opens_may_lend(namespace, name)
            || self.has_internal_abbreviation(namespace, name)
            || self
                .internal_names(namespace)
                .is_some_and(|internal| internal.types.contains(canonical(name)))
    }

    /// Whether an `open` of `namespace` may bring a union case called `name` that
    /// is not public.
    pub(crate) fn may_lend_a_hidden_case(&self, namespace: PathKey<'_>, name: &str) -> bool {
        self.existence
            .may_hold_a_hidden_case(name, || namespace.text.to_vec())
    }

    /// [`Self::auto_opens_may_lend`], or directly, of what the references'
    /// `[<assembly: AutoOpen>]` attributes open that no walk over the scopes
    /// visits.
    pub(crate) fn manifest_auto_opens_may_lend(&self, name: &str) -> bool {
        self.manifest_internal_names
            .get_or_init(|| {
                let modules = self
                    .auto_open_module_handles
                    .iter()
                    .map(|&(module, public)| (module, !public))
                    .collect();
                let mut names = HashSet::default();
                self.collect_opened(modules, &mut names);
                for (_, namespace) in &self.contested_auto_opens {
                    let types = self.types_in_namespace(namespace);
                    let types_of = types.iter().map(|&handle| self.entity(handle));
                    for e in types_of.filter(|e| may_be_visible(e.access)) {
                        insert_names(e, &mut names);
                    }
                    names.extend(self.existence.left_out_of(namespace).cloned());
                    self.collect_opened(self.auto_opened_among(types, false), &mut names);
                }
                names
            })
            .contains(canonical(name))
    }

    /// The names of what is not public in `namespace`, `None` where no assembly
    /// declares a type directly in it.
    fn internal_names(&self, namespace: PathKey<'_>) -> Option<&InternalNames> {
        let types = self.types_by_namespace.types_in_namespace(namespace);
        let memo = self.types_by_namespace.internal_names_memo(namespace)?;
        Some(memo.get_or_init(|| {
            let mut internal = InternalNames::default();
            for &handle in types {
                let e = self.entity(handle);
                if may_be_visible(e.access) && !self.is_authoritative_module(handle) {
                    insert_names(e, &mut internal.types);
                }
            }
            self.collect_opened(
                self.auto_opened_among(types, false),
                &mut internal.through_auto_opens,
            );
            internal
        }))
    }

    /// Whether `namespace` may hold an abbreviation called `name` that is not
    /// public.
    fn has_internal_abbreviation(&self, namespace: PathKey<'_>, name: &str) -> bool {
        self.existence
            .may_hold_an_internal_abbreviation(name, || namespace.text.to_vec())
    }

    /// The `[<AutoOpen>]` modules and types among `entities` that the project
    /// sees or may see, each with whether it is `hidden`: not public, or in
    /// something that is not.
    fn auto_opened_among(
        &self,
        entities: &[EntityHandle],
        hidden: bool,
    ) -> Vec<(EntityHandle, bool)> {
        entities
            .iter()
            .map(|&handle| (handle, self.entity(handle)))
            .filter(|(_, e)| e.is_auto_open && e.access != Access::Private)
            .map(|(handle, e)| (handle, hidden || e.access != Access::Public))
            .collect()
    }

    /// Add to `names` what opening the modules `open`, each with whether it is
    /// hidden, and the `[<AutoOpen>]` ones in them, brings that is hidden and that
    /// the project may see.
    fn collect_opened(&self, mut open: Vec<(EntityHandle, bool)>, names: &mut HashSet<String>) {
        let hides = |access: Access, hidden: bool| {
            may_be_visible(access) || hidden && access == Access::Public
        };
        while let Some((module, hidden)) = open.pop() {
            let e = self.entity(module);
            names.extend(
                e.members
                    .iter()
                    .filter(|m| hides(member_access(m), hidden))
                    .map(|m| canonical(member_name(m)).to_string()),
            );
            for &child in self.children(module) {
                let c = self.entity(child);
                if hides(c.access, hidden) {
                    insert_names(c, names);
                }
            }
            names.extend(self.existence.left_out_of(&self.path_of(module)).cloned());
            open.extend(self.auto_opened_among(self.children(module), hidden));
        }
    }

    /// The type or module `handle` and, for a type, what it is seen to inherit
    /// from.
    fn levels_looked_in(&self, handle: EntityHandle) -> Vec<EntityHandle> {
        if self.is_authoritative_module(handle) {
            return vec![handle];
        }
        match self.base_chain(handle) {
            BaseChain::Complete(levels) | BaseChain::ObjectCapped(levels) => levels,
            BaseChain::Incomplete => vec![handle],
        }
    }

    /// Whether the source or the metadata calls `handle` `name`.
    fn is_called(&self, handle: EntityHandle, name: &str) -> bool {
        let entity = self.entity(handle);
        entity.name == name || entity.source_name.as_deref() == Some(name)
    }

    /// The namespace and the enclosing entities of `handle`, and its own name.
    fn path_of(&self, handle: EntityHandle) -> Vec<String> {
        let chain = self.enclosing_chain(handle);
        let mut path = self.entity(chain[0]).namespace.clone();
        path.extend(chain.into_iter().map(|e| self.display_name(e)));
        path
    }
}

/// Add to `names` what the source and the metadata call `e`.
fn insert_names(e: &Entity, names: &mut HashSet<String>) {
    names.insert(canonical(&e.name).to_string());
    if let Some(source) = &e.source_name {
        names.insert(canonical(source).to_string());
    }
}
