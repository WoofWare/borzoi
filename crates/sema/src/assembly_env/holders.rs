//! What a dotted path can go on inside, and whether the next name is there: what
//! a file with a project module open asks of a name that more than one thing in
//! the referenced assemblies may supply (`resolve/opened_modules.rs`).
//!
//! The answer has three values ([`Holding`]), as two things may be there that are
//! not seen to be: what the projection does not show as F# reads it, and what is
//! not public. A friend of a library sees its internal things
//! (`InternalsVisibleTo`) and a derived class a protected one. Which the project
//! is, is not read (#999), so such a thing may be what F# reads.
//!
//! What the projection does not show is found by comparing it with the library's F#
//! signature ([`super::existence`]). A library whose signature could not be read
//! may have anything of any name anywhere. So with one among the references every
//! answer here is that something may be.

use borzoi_assembly::{Access, Entity, EntityKind, UnionCases};

use super::existence::{ACCESSOR_PREFIXES, canonical};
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
    /// A type or a module that the projection does not show as F# reads it, so its
    /// name is all that counts, and whether it has type parameters.
    Misread { generic: bool },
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
    /// A type or a module is there at which F# ends some expressions at most, and which
    /// it passes over in others ([`AssemblyEnv::ends_an_expression`]).
    Seldom,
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

/// What F# calls `e`, whatever the metadata does.
pub(super) fn source_name(e: &Entity) -> &str {
    e.source_name.as_ref().unwrap_or(&e.name)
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
        let named = self.types_named_at(namespace, NameKey::new(id, name));
        let mut holders = self.seen_holders(named, name);
        let is_misread = |&generic: &bool| self.has_misread_type(namespace, name, generic);
        let misread = [false, true].into_iter().filter(is_misread);
        holders.extend(misread.map(|generic| Holder::Misread { generic }));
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
    /// arity. It holds the name for certain ([`Holding::Yes`]), so nothing there is
    /// misread or may be hidden.
    pub(crate) fn holders_in(&self, holder: &Holder, name: &str) -> Vec<Holder> {
        match holder {
            Holder::Namespace(namespace) => {
                self.holders_in_namespace(PathKey::of(self.names(), namespace), name)
            }
            Holder::Entity(handle) => self.seen_holders(self.children(*handle), name),
            Holder::Misread { .. } => Vec::new(),
        }
    }

    /// Those of `entities` called `name` that the project sees or may see.
    fn seen_holders(&self, entities: &[EntityHandle], name: &str) -> Vec<Holder> {
        entities
            .iter()
            .copied()
            .filter(|&entity| self.entity(entity).access != Access::Private)
            .filter(|&entity| source_name(self.entity(entity)) == name)
            .map(Holder::Entity)
            .collect()
    }

    /// Whether a path that goes on inside `holder` finds `name` there, as an
    /// expression that ends with it if `ends`.
    pub(crate) fn holding(&self, holder: &Holder, name: &str, ends: bool) -> Holding {
        match holder {
            Holder::Misread { .. } => Holding::Maybe,
            Holder::Namespace(namespace) => self.namespace_holding(namespace, name, ends),
            Holder::Entity(alias) if self.is_abbreviation(*alias) => {
                match self.resolve_abbreviation_target(*alias) {
                    Some(target) => self.entity_holding(target, name, ends),
                    None => Holding::Maybe,
                }
            }
            Holder::Entity(handle) => self.entity_holding(*handle, name, ends),
        }
    }

    /// What a type or a module that has the name makes of [`Self::holding`].
    fn holding_by(&self, entity: EntityHandle, ends: bool) -> Holding {
        match Holding::by(self.entity(entity).access) {
            Holding::Yes if ends => self.ends_an_expression(entity),
            holding => holding,
        }
    }

    /// Whether F# ends an expression at `entity`, a public type or module. It does at
    /// a type it finds a constructor for, though it may then not let that be called
    /// (`ResolveObjectConstructorPrim`). At any other type it does in `nameof`, and
    /// where type arguments and a `.` follow (`GetLongIdentTypeNameInfo`), and passes
    /// over it in any other expression.
    fn ends_an_expression(&self, entity: EntityHandle) -> Holding {
        match self.entity(entity).kind {
            EntityKind::Struct
            | EntityKind::Enum
            | EntityKind::Interface
            | EntityKind::Delegate
            | EntityKind::Exception => Holding::Yes,
            EntityKind::Class if self.has_a_constructor(entity) => Holding::Yes,
            EntityKind::Abbreviation => self
                .resolve_abbreviation_target(entity)
                .map_or(Holding::Maybe, |target| self.ends_an_expression(target)),
            EntityKind::Class
            | EntityKind::Union
            | EntityKind::Record
            | EntityKind::Measure
            | EntityKind::Module => Holding::Seldom,
        }
    }

    /// Whether F# finds a public constructor of the class `class`: the metadata may
    /// show one that a signature file hides.
    fn has_a_constructor(&self, class: EntityHandle) -> bool {
        self.terminal_expression_value(class)
            && !self
                .existence
                .may_dispute_a_member(".ctor", || self.path_of(class))
    }

    fn namespace_holding(&self, namespace: &[String], name: &str, ends: bool) -> Holding {
        let named = self.holders_in_namespace(PathKey::of(self.names(), namespace), name);
        let named = named.iter().map(|holder| match holder {
            Holder::Entity(entity) => self.holding_by(*entity, ends),
            Holder::Namespace(below) if self.has_namespace(below) => Holding::Yes,
            Holder::Namespace(_) | Holder::Misread { .. } => Holding::Maybe,
        });
        // F# reads a union's case straight from its namespace too.
        let types = self.types_in_namespace(namespace).iter().copied();
        let case = self.case_holding(types, name);
        let hidden_case = self
            .existence
            .may_hold_a_hidden_case(name, || namespace.to_vec());
        Holding::of(
            named
                .chain([case])
                .chain(hidden_case.then_some(Holding::Maybe)),
        )
    }

    fn entity_holding(&self, handle: EntityHandle, name: &str, ends: bool) -> Holding {
        // F# looks for a case in the union it is one of, or in the module that
        // union is in.
        let unions = match self.is_authoritative_module(handle) {
            true => self.children(handle),
            false => std::slice::from_ref(&handle),
        };
        let levels = self.levels_looked_in(handle);
        let levels = levels.iter();
        let levels = levels.map(|&level| self.level_holding(level, name, ends));
        let case = self.case_holding(unions.iter().copied(), name);
        match Holding::of(levels.chain([case])) {
            // The walk's own lookup may still find what it cannot tell.
            Holding::No if self.static_lookup(handle, name) != StaticLookup::Absent => {
                Holding::Maybe
            }
            holding => holding,
        }
    }

    /// Whether `level` declares a member, a type or a module called `name`, or may
    /// hold one that the projection does not show. F# finds a property or an event
    /// by its accessors' names too.
    fn level_holding(&self, level: EntityHandle, name: &str, ends: bool) -> Holding {
        let members = self.entity(level).members.iter();
        let members = members
            .filter(|m| member_name(m) == name)
            .map(|m| Holding::by(member_access(m)));
        let children = self.children(level).iter();
        let children = children
            .filter(|&&child| source_name(self.entity(child)) == name)
            .map(|&child| self.holding_by(child, ends));
        let path = || self.path_of(level);
        let accessed = ACCESSOR_PREFIXES.iter().find_map(|p| name.strip_prefix(p));
        let is_misread = |generic| self.existence.may_hold_a_misread_type(name, generic, path);
        let may_be = is_misread(false)
            || is_misread(true)
            || self.existence.may_hold_a_hidden_case(name, path)
            || self.existence.may_dispute_a_member(name, path)
            || accessed.is_some_and(|of| self.level_holding(level, of, ends) != Holding::No);
        Holding::of(
            members
                .chain(children)
                .chain(may_be.then_some(Holding::Maybe)),
        )
    }

    /// Whether F# rejects a use of `holder` for an attribute (`[<Obsolete(…, true)>]`)
    /// that it has, or something it is in. It then records nothing of a path that goes
    /// on inside it.
    pub(crate) fn is_refused(&self, holder: &Holder) -> bool {
        matches!(holder, Holder::Entity(handle) if self.use_rejected_on_path(*handle))
    }

    /// Whether `holder` is a type with type parameters.
    pub(crate) fn is_generic(&self, holder: &Holder) -> bool {
        match holder {
            Holder::Namespace(_) => false,
            Holder::Entity(handle) => !self.entity(*handle).generic_parameters.is_empty(),
            Holder::Misread { generic } => *generic,
        }
    }

    /// Whether `holder` holds an exception or a union case called `name`. In an
    /// expression or a pattern F# reads either before a type, a module or a
    /// namespace of the name, and then looks no further; but for a case of an
    /// `[<RequireQualifiedAccess>]` union, which it looks for last.
    pub(crate) fn holds_a_constructor(&self, holder: &Holder, name: &str) -> bool {
        let declared = match holder {
            Holder::Namespace(path) => self.types_in_namespace(path),
            Holder::Entity(module) => self.children(*module),
            Holder::Misread { .. } => &[],
        };
        let is_an_exception = |handle: EntityHandle| {
            let entity = self.entity(handle);
            entity.kind == EntityKind::Exception && source_name(entity) == name
        };
        let declared = declared.iter().copied();
        let unions = declared
            .clone()
            .filter(|&handle| !self.is_require_qualified_access(handle));
        declared.clone().any(is_an_exception) || self.case_holding(unions, name) != Holding::No
    }

    /// Whether one of `entities` is a union that lists a case called `name`, though
    /// it be `[<RequireQualifiedAccess>]`: F# reads it straight from the namespace or
    /// the module that declares them.
    fn case_holding(&self, entities: impl Iterator<Item = EntityHandle>, name: &str) -> Holding {
        let entities = entities.map(|handle| self.entity(handle));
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

    /// [`Self::auto_opens_may_lend`], or as a type directly in `namespace`, with
    /// `arity` parameters.
    pub(crate) fn may_lend_a_type(&self, namespace: PathKey<'_>, name: &str, arity: usize) -> bool {
        self.auto_opens_may_lend(namespace, name)
            || self.has_misread_type(namespace, name, arity > 0)
            || self
                .internal_names(namespace)
                .is_some_and(|internal| internal.types.contains(canonical(name)))
    }

    /// [`Self::auto_opens_may_lend`] of an `open` of `module`, which brings what is
    /// directly in it too.
    pub(crate) fn a_module_may_lend(&self, module: EntityHandle, name: &str) -> bool {
        let mut is_lent = false;
        self.each_opened(vec![(module, false)], |lent| {
            is_lent |= lent == canonical(name);
        });
        is_lent
    }

    /// Whether an assembly other than FSharp.Core declares a type, a module or a
    /// namespace called `name` directly in `namespace`.
    pub(crate) fn others_than_core_hold(&self, namespace: PathKey<'_>, name: &str) -> bool {
        let below = [namespace.text, &[name.to_string()]].concat();
        let types = self.types_in_namespace(namespace.text).iter();
        let mut foreign = types.filter(|&&handle| !self.is_of_core(handle));
        foreign.any(|&handle| source_name(self.entity(handle)) == name)
            || self.foreign_namespaces().contains(&below)
    }

    fn is_of_core(&self, handle: EntityHandle) -> bool {
        self.entity(handle).assembly.name == "FSharp.Core"
    }

    /// The namespaces below `Microsoft`, where all that F# opens in every file is,
    /// that an assembly other than FSharp.Core declares a type in, or further below.
    fn foreign_namespaces(&self) -> &HashSet<Vec<String>> {
        self.foreign_namespaces.get_or_init(|| {
            let foreign = self.top_level_types.iter();
            let foreign = foreign.filter(|&&handle| !self.is_of_core(handle));
            let foreign = foreign.map(|&handle| self.entity(handle).namespace.as_slice());
            let below =
                foreign.filter(|namespace| namespace.first().is_some_and(|n| n == "Microsoft"));
            let prefixes = below.flat_map(|ns| (2..=ns.len()).map(|k| ns[..k].to_vec()));
            prefixes.collect()
        })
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
                self.each_opened(modules, |name| {
                    names.insert(name.to_string());
                });
                for (_, namespace) in &self.contested_auto_opens {
                    let types = self.types_in_namespace(namespace);
                    let types_of = types.iter().map(|&handle| self.entity(handle));
                    for e in types_of.filter(|e| may_be_visible(e.access)) {
                        names.insert(canonical(source_name(e)).to_string());
                    }
                    names.extend(self.existence.left_out_of(namespace).cloned());
                    self.each_opened(self.auto_opened_among(types, false), |name| {
                        names.insert(name.to_string());
                    });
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
                    let name = canonical(source_name(e)).to_string();
                    internal.types.insert(name);
                }
            }
            self.each_opened(self.auto_opened_among(types, false), |name| {
                internal.through_auto_opens.insert(name.to_string());
            });
            internal
        }))
    }

    /// Whether `namespace` may hold a type called `name` that the projection does
    /// not show as F# reads it, one with type parameters if `generic`.
    fn has_misread_type(&self, namespace: PathKey<'_>, name: &str, generic: bool) -> bool {
        self.existence
            .may_hold_a_misread_type(name, generic, || namespace.text.to_vec())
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

    /// Call `visit` with the name of everything that opening the modules `open`,
    /// each with whether it is hidden, and the `[<AutoOpen>]` ones in them, brings
    /// that is hidden and that the project may see. A name may come twice.
    fn each_opened(&self, mut open: Vec<(EntityHandle, bool)>, mut visit: impl FnMut(&str)) {
        let hides = |access: Access, hidden: bool| {
            may_be_visible(access) || hidden && access == Access::Public
        };
        while let Some((module, hidden)) = open.pop() {
            let e = self.entity(module);
            for member in e.members.iter() {
                if hides(member_access(member), hidden) {
                    visit(canonical(member_name(member)));
                }
            }
            for &child in self.children(module) {
                let c = self.entity(child);
                if hides(c.access, hidden) {
                    visit(canonical(source_name(c)));
                }
            }
            for name in self.existence.left_out_of(&self.path_of(module)) {
                visit(name);
            }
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

    /// The namespace and the enclosing entities of `handle`, and its own name.
    fn path_of(&self, handle: EntityHandle) -> Vec<String> {
        let chain = self.enclosing_chain(handle);
        let mut path = self.entity(chain[0]).namespace.clone();
        path.extend(chain.into_iter().map(|e| self.display_name(e)));
        path
    }
}

#[cfg(test)]
mod tests {
    use super::{AssemblyEnv, Holder, Holding};
    use crate::assembly_env::existence::ExistenceInput;
    use crate::assembly_env::from_views_tests::{module_entity, op_method};
    use borzoi_assembly::{
        EntityKind, ExistenceIndex, Member, PickleLayer, PickledEntityKind, PickledEntityRow,
        UnionCases,
    };

    /// A signature file may hide a constructor that the metadata shows as public. F#
    /// then passes over the class at the end of an expression.
    #[test]
    fn a_class_ends_an_expression_where_its_constructor_is_found() {
        let mut constructor = op_method(".ctor", None);
        if let Member::Method(method) = &mut constructor {
            method.is_constructor = true;
        }
        let mut class = module_entity("Lib", &["A"], "C");
        class.kind = EntityKind::Class;
        class.members = vec![constructor];
        let classes = [class];
        for (found, holding) in [(true, Holding::Yes), (false, Holding::Seldom)] {
            let row = PickledEntityRow {
                namespace: vec!["A".to_string()],
                enclosing: Vec::new(),
                logical_name: "C".to_string(),
                compiled_name: "C".to_string(),
                kind: PickledEntityKind::Type,
                public: true,
                auto_open: false,
                extension: false,
                hidden_cases: Vec::new(),
                members: found.then(|| ".ctor".to_string()).into_iter().collect(),
                arity: 0,
            };
            let index = ExistenceIndex {
                il: Vec::new(),
                pickle: PickleLayer::Read(vec![row]),
                extensions: Vec::new(),
            };
            let mut env = AssemblyEnv::from_entities(classes.to_vec());
            env.existence.add(&ExistenceInput::Read(index), &classes);
            let namespace = Holder::Namespace(vec!["A".to_string()]);
            assert_eq!(env.holding(&namespace, "C", true), holding);
        }
    }

    /// A union whose cases the reader could not make out may have one of any name.
    #[test]
    fn a_union_of_unknown_cases_may_hold_any_constructor() {
        let namespace = Holder::Namespace(vec!["A".to_string()]);
        for (union_cases, may_hold) in [
            (UnionCases::Unknowable, true),
            (UnionCases::Known(Vec::new()), false),
        ] {
            let mut union = module_entity("Lib", &["A"], "U");
            union.kind = EntityKind::Union;
            union.union_cases = union_cases;
            let env = AssemblyEnv::from_entities(vec![union]);
            assert_eq!(env.holds_a_constructor(&namespace, "Case"), may_hold);
        }
    }
}
