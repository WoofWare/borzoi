//! The one thing that a name can mean in the referenced assemblies, if there is only
//! one (#1981). `resolve/opened_modules.rs` says what this is for.
//!
//! [`LibraryNames::in_reach`] lists what a name can mean, going by the text of the file's
//! `open`s. So the answer doesn't depend on what the walk over the scopes takes to be
//! open, nor on the order in which it takes the scopes.
//!
//! A name can mean several things and still leave no doubt. Suppose that a namespace has a
//! module `Hd` and a type `Hd`, or two types of that name with different numbers of type
//! parameters. F# reads `Hd.next` in one that has `next`. If only one of them may have it,
//! F# reads it there.
//!
//! The list in reach can also have what F# finds only if the file's `open`s mean one thing and
//! not another. So the thing must be in scope for certain too ([`LibraryNames::is_in_scope`]).
//!
//! If `next` is a nested type, F# goes on and looks for the third name in that. So does this,
//! up to a name that isn't a type's. A path that ends in a type gets no answer: whether F#
//! can make a value of the type depends on its constructors.
//!
//! In a type of an F# library, only a union's case gets an answer. For such a library, F# goes
//! by its signature, and our index of that doesn't list the members of types
//! ([`AssemblyEnv::has_members_in_metadata`]).
//!
//! [`LibraryNames::in_reach`]: super::library_names::LibraryNames::in_reach
//! [`LibraryNames::is_in_scope`]: super::library_names::LibraryNames::is_in_scope

use borzoi_assembly::doc_id::DocIdDialect;
use borzoi_assembly::{Access, EntityKind, Member};

use super::existence::ACCESSOR_PREFIXES;
use super::library_names::{CanonicalPath, Found, HolderId, Reach, What};
use super::{
    AssemblyEnv, BaseChain, EntityHandle, StaticLookup, member_access, member_is_public,
    member_is_static, member_name,
};
use crate::names::{NameKey, PathKey};

/// What the first names of an expression mean in the assemblies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sole {
    /// A module, or a type and any nested types that the path goes on through. The name after
    /// those is a value, a member or a union case of the last.
    pub(crate) holders: Vec<EntityHandle>,
    /// The namespace that directly holds the first of them.
    pub(crate) scope: CanonicalPath,
}

impl AssemblyEnv {
    /// What F# takes the first names of the expression `path` for, if it finds them in the
    /// assemblies and can only take each for one thing. Say that the path begins with
    /// `head.next`. Then `head` is
    ///
    /// - a module, if a value of that module is the only thing called `next` that is
    ///   directly in any module or namespace called `head`. F# looks in those before it
    ///   looks in types; or
    /// - a type, if those modules and namespaces have nothing called `next`, and no other
    ///   type called `head` may have it.
    ///
    /// `None` if there may be a value called `head`, because F# would take that first.
    ///
    /// Things that aren't public count too. A friend of a library sees its internal things
    /// (`InternalsVisibleTo`), and a derived class sees protected ones.
    pub(crate) fn sole_reading_of(&self, path: &[String], reach: &Reach<'_>) -> Option<Sole> {
        let [head, rest @ ..] = path else {
            return None;
        };
        let next = rest.first()?;
        let named = self.library_names.in_reach(head, reach)?;
        if named.iter().any(|found| found.what == What::Value) {
            return None;
        }
        // Each module and namespace called `head`, by what it is as a holder.
        let heads = named.iter().filter_map(|found| {
            let is_a_holder = matches!(found.what, What::Namespace | What::Module);
            let holder = is_a_holder.then(|| self.library_names.holder_in(found.within, head))?;
            Some((holder?, found))
        });
        let heads: Vec<(HolderId, &Found)> = heads.collect();
        let holders = heads.iter().map(|&(holder, _)| holder).collect();
        let mut held = self.library_names.held_in(&holders, next);
        match (held.next(), held.next()) {
            (None, _) => {
                let (scope, holder) = self.sole_type_with(&named, head, next, reach)?;
                let holders = self.types_followed(holder, rest)?;
                Some(Sole { holders, scope })
            }
            (Some((holder, What::Value)), None) => {
                let heads = heads.iter().filter(|(h, _)| *h == holder);
                let mut heads = heads.map(|(_, found)| *found).peekable();
                let scope = self.library_names.path_of(heads.peek()?.within);
                let mut holders = self.shown(&scope, head);
                holders.retain(|&h| self.is_module(h));
                (holders.len() == 1 && self.are_in_scope(heads, reach))
                    .then_some(Sole { holders, scope })
            }
            _ => None,
        }
    }

    /// The one type among `named`, which are all called `head`, that may have `next`, and the
    /// namespace that it is directly in.
    fn sole_type_with(
        &self,
        named: &[Found],
        head: &str,
        next: &str,
        reach: &Reach<'_>,
    ) -> Option<(CanonicalPath, EntityHandle)> {
        let types = named.iter().filter(|f| matches!(f.what, What::Type { .. }));
        let types: Vec<&Found> = types.collect();
        let within = types.first()?.within;
        let scope = self.library_names.path_of(within);
        let mut shown = self.shown(&scope, head);
        shown.retain(|&h| !self.is_module(h));
        // Some type is in another namespace, or the reader doesn't show it.
        if types.iter().any(|found| found.within != within) || shown.len() != types.len() {
            return None;
        }
        shown.retain(|&t| self.may_have(t, next));
        match shown.as_slice() {
            &[holder] if self.are_in_scope(types.into_iter(), reach) => Some((scope, holder)),
            _ => None,
        }
    }

    /// Whether F# is certain to have all of `found` in scope.
    fn are_in_scope<'a>(
        &self,
        mut found: impl Iterator<Item = &'a Found>,
        reach: &Reach<'_>,
    ) -> bool {
        found.all(|found| self.library_names.is_in_scope(found, reach))
    }

    /// The type `holder` and the nested types that the first names of `rest` mean, one in the
    /// other, up to the one that has the next name as a member or a union case. `None` if F#
    /// may read any of those names as something else, or if all are types.
    fn types_followed(&self, holder: EntityHandle, rest: &[String]) -> Option<Vec<EntityHandle>> {
        let mut holders = vec![holder];
        for name in rest {
            let &holder = holders.last()?;
            // F# looks for a case before anything else.
            if self.union_case_index(holder, name).is_some() {
                return Some(holders);
            }
            // F# reads nothing of a type that inherits from one in an assembly that isn't
            // referenced.
            if matches!(self.base_chain(holder), BaseChain::Incomplete) {
                return None;
            }
            let found = self.found_in(holder, name)?;
            // F# may choose between something public there and something hidden.
            if found.contains(&false) {
                return None;
            }
            let mut nested = self.children(holder).to_vec();
            nested.retain(|&h| {
                let ty = self.entity(h);
                ty.name == *name && ty.access != Access::Private
            });
            match nested.as_slice() {
                // F# takes an inherited member of the name before it.
                &[ty] => (found.len() == 1).then(|| holders.push(ty))?,
                _ => return self.is_declared_in(holder, name).then_some(holders),
            }
        }
        None
    }

    /// The namespace that holds every type called `name` in reach, if there is only one such
    /// namespace and exactly one of the types has `arity` type parameters. `Some(None)` if
    /// there is no type of the name at all, and `None` if F# may choose between two.
    pub(crate) fn sole_scope_of_type(
        &self,
        name: &str,
        arity: usize,
        reach: &Reach<'_>,
    ) -> Option<Option<CanonicalPath>> {
        let named = self.library_names.in_reach(name, reach)?;
        let types = named.iter().filter(|f| matches!(f.what, What::Type { .. }));
        let types: Vec<&Found> = types.collect();
        let Some(within) = types.first().map(|found| found.within) else {
            return Some(None);
        };
        let of_arity = types.iter().filter(|f| f.what == What::Type { arity });
        (of_arity.count() == 1
            && types.iter().all(|found| found.within == within)
            && self.are_in_scope(types.into_iter(), reach))
        .then(|| Some(self.library_names.path_of(within)))
    }

    /// Whether F# may have a value or a union case called `name` in scope. It takes either
    /// before a type of the name.
    pub(crate) fn may_have_a_value_or_case(&self, name: &str, reach: &Reach<'_>) -> bool {
        let named = self.library_names.in_reach(name, reach);
        named.is_none_or(|named| {
            let mut named = named.iter();
            named.any(|found| matches!(found.what, What::Value | What::UnionCase))
        })
    }

    /// The public types and modules called `name` that the reader shows directly in the
    /// namespace `scope`.
    fn shown(&self, scope: &CanonicalPath, name: &str) -> Vec<EntityHandle> {
        let named = self.types_named(scope.names(), name);
        let is_there = |&&h: &&EntityHandle| {
            self.is_public(h) && CanonicalPath::of(&self.entity(h).namespace) == *scope
        };
        named.iter().filter(is_there).copied().collect()
    }

    /// Whether some project may find `name` in the type `handle`, or in a type that it
    /// inherits from.
    fn may_have(&self, handle: EntityHandle, name: &str) -> bool {
        // If the reader left out a type of the namespace, that may be a nested one, called
        // `name`.
        let may_lack_a_type =
            |&level: &EntityHandle| self.namespace_has_dropped_type(&self.entity(level).namespace);
        // The reader shows nothing in an abbreviation, but F# finds what its target has.
        self.entity(handle).kind == EntityKind::Abbreviation
            || self.levels_of(handle).iter().any(may_lack_a_type)
            || self
                .found_in(handle, name)
                .is_none_or(|found| !found.is_empty())
            || self.static_lookup(handle, name) != StaticLookup::Absent
    }

    /// For each thing that some project may find by `name` in the type `handle`, or in a type
    /// that the reader shows it to inherit from: whether it is public. `None` if we don't know
    /// what F# finds in one of those ([`Self::has_members_in_metadata`]).
    fn found_in(&self, handle: EntityHandle, name: &str) -> Option<Vec<bool>> {
        let mut found = Vec::new();
        for level in self.levels_of(handle) {
            if !self.has_members_in_metadata(level) {
                return None;
            }
            found.extend(self.found_directly_in(level, name));
        }
        Some(found)
    }

    /// Whether F# goes by the metadata for what the type `handle` has. It does for an assembly
    /// that isn't F#'s. For its own it goes by the signature, and that can have members which
    /// the metadata doesn't, or has by another name.
    fn has_members_in_metadata(&self, handle: EntityHandle) -> bool {
        self.doc_id_dialect(handle) == Some(DocIdDialect::Metadata)
    }

    /// [`Self::found_in`] of the type `handle` alone, whose members are in the metadata.
    fn found_directly_in(&self, handle: EntityHandle, name: &str) -> Vec<bool> {
        let entity = self.entity(handle);
        let members = entity.members.iter().filter(|m| is_found_by(m, name));
        let types = self.children(handle).iter().map(|&h| self.entity(h));
        let types = types.filter(|e| e.name == name).map(|e| e.access);
        // Only the library itself finds what is private there.
        let found = members.map(member_access).chain(types);
        let found = found.filter(|&access| access != Access::Private);
        found.map(|access| access == Access::Public).collect()
    }

    /// The type `handle` and the types that the reader shows it to inherit from. There may be
    /// more, and [`Self::static_lookup`] takes that into account.
    fn levels_of(&self, handle: EntityHandle) -> Vec<EntityHandle> {
        match self.base_chain(handle) {
            BaseChain::Complete(levels) | BaseChain::ObjectCapped(levels) => levels,
            BaseChain::Incomplete => vec![handle],
        }
    }

    /// Whether the type `handle` itself declares a public static member called `name`.
    fn is_declared_in(&self, handle: EntityHandle, name: &str) -> bool {
        let mut members = self.entity(handle).members.iter();
        members.any(|m| member_is_public(m) && member_is_static(m) && member_name(m) == name)
    }

    /// Whether a public type called `name` is directly in `namespace`.
    pub(crate) fn has_a_type_named(&self, namespace: PathKey<'_>, name: &str) -> bool {
        let named = self.types_named_at(namespace, NameKey::of(self.names(), name));
        named
            .iter()
            .any(|&h| self.is_public(h) && !self.is_module(h))
    }
}

/// The property or the event that `name` is an accessor's name of.
fn accessed(name: &str) -> Option<&str> {
    ACCESSOR_PREFIXES.iter().find_map(|p| name.strip_prefix(p))
}

/// Whether F# finds `member` by `name`: its own, or that of an accessor of a property or an
/// event.
fn is_found_by(member: &Member, name: &str) -> bool {
    let own = member_name(member);
    let has_accessors = matches!(member, Member::Property(_) | Member::Event(_));
    own == name || has_accessors && accessed(name) == Some(own)
}

#[cfg(test)]
mod tests {
    use super::{AssemblyEnv, DocIdDialect};
    use crate::assembly_env::AssemblyProjectionInput;
    use crate::assembly_env::existence::ExistenceInput;
    use crate::assembly_env::from_views_tests::{
        abbrev_marker, forwarder_input, module_entity, static_int_prop, system_ref, type_parameter,
    };
    use crate::assembly_env::library_names::{CanonicalPath, Reach};
    use borzoi_assembly::{
        Access, Entity, EntityKind, ExistenceIndex, IlTypeRow, IlVisibility, PickleLayer,
        PickledEntityKind, PickledEntityRow, SkippedMember, TypeRef, UnionCase, UnionCases,
    };

    /// The class `namespace.Hd`, with `arity` type parameters. It has `Lf` if `has_it`.
    fn class(namespace: &str, arity: usize, has_it: bool) -> Entity {
        let name = match arity {
            0 => "Hd".to_string(),
            _ => format!("Hd`{arity}"),
        };
        Entity {
            kind: EntityKind::Class,
            generic_parameters: (0..arity).map(type_parameter).collect(),
            members: has_it.then(|| static_int_prop("Lf")).into_iter().collect(),
            metadata_name: Some(name),
            ..module_entity("Lib", &[namespace], "Hd")
        }
    }

    /// The assembly `dll`, which isn't F#'s and has the types `roots`.
    fn assembly(dll: &str, roots: Vec<Entity>) -> AssemblyProjectionInput {
        let row = |ty: &Entity| IlTypeRow {
            namespace: ty.namespace.clone(),
            enclosing: Vec::new(),
            name: ty.metadata_name.clone().expect("its name"),
            visibility: IlVisibility::Public,
            auto_open: false,
            extension: false,
            unreadable_attribute: false,
        };
        let existence = ExistenceInput::Read(ExistenceIndex {
            il: roots.iter().map(row).collect(),
            pickle: PickleLayer::NotFSharp,
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        });
        AssemblyProjectionInput {
            existence,
            signature_non_authoritative: true,
            doc_id_dialect: Some(DocIdDialect::Metadata),
            ..forwarder_input(dll, roots, Vec::new())
        }
    }

    /// The number of type parameters of the class that `Hd.Lf` is read in, where the file
    /// opens `open`.
    fn read_in(env: &AssemblyEnv, open: &str) -> Option<usize> {
        let reach = Reach {
            opens: &[CanonicalPath::of(&[open])],
            namespace: CanonicalPath::default(),
        };
        let path = ["Hd", "Lf"].map(str::to_string);
        let sole = env.sole_reading_of(&path, &reach)?;
        Some(env.entity(sole.holders[0]).generic_parameters.len())
    }

    /// Two types of one name, told apart by their type parameters. The one that is seen to
    /// have the next name is not answered for where the other may have it.
    #[test]
    fn a_type_withholds_its_namesake_where_it_may_have_the_next_name() {
        let env = |other: Entity| {
            let types = vec![other, class("N", 1, true)];
            let input = assembly("Lib", types);
            AssemblyEnv::from_assemblies_with_projection_knowability(vec![input])
        };
        assert_eq!(read_in(&env(class("N", 0, false)), "N"), Some(1));
        assert_eq!(read_in(&env(class("N", 0, true)), "N"), None);
        // It has what its target does.
        let abbreviation = abbrev_marker("Lib", &["N"], "Hd", None);
        assert_eq!(read_in(&env(abbreviation), "N"), None);
        // The reader couldn't make out one of its members.
        let mut lacking = class("N", 0, false);
        lacking.skipped_members = vec![SkippedMember {
            name: "Lf".to_string(),
            reason: "for the test".to_string(),
        }];
        assert_eq!(read_in(&env(lacking), "N"), None);
        // The type that the reader left out may be one called `Lf` in it.
        let mut env = env(class("N", 0, false));
        env.mark_namespace_dropped_type(vec!["N".to_string()]);
        assert_eq!(read_in(&env, "N"), None);
    }

    /// The index doesn't list what a type of an F# library has, but for a union's cases. So such
    /// a type may have any name, and so may one that inherits from it.
    #[test]
    fn a_type_of_an_fsharp_library_is_read_for_a_union_case_alone() {
        let union = || Entity {
            kind: EntityKind::Union,
            union_cases: UnionCases::Known(vec![UnionCase::unread("Lf", 0)]),
            ..class("N", 0, false)
        };
        let read = |fsharp: Entity, another: Option<Entity>| {
            let fsharp = AssemblyProjectionInput {
                signature_non_authoritative: false,
                doc_id_dialect: Some(DocIdDialect::FSharp),
                ..assembly("FSharp", vec![fsharp])
            };
            let another = another.map(|ty| assembly("Another", vec![ty]));
            let inputs = [fsharp].into_iter().chain(another).collect();
            let env = AssemblyEnv::from_assemblies_with_projection_knowability(inputs);
            read_in(&env, "N")
        };
        assert_eq!(read(union(), None), Some(0));
        assert_eq!(read(class("N", 0, true), None), None);
        assert_eq!(read(union(), Some(class("N", 1, false))), Some(0));
        assert_eq!(read(class("N", 0, false), Some(class("N", 1, true))), None);
        // The class of the other library inherits from the F# one.
        let base = Entity {
            name: "Stream".to_string(),
            metadata_name: Some("Stream".to_string()),
            ..class("System", 0, false)
        };
        let heir = Entity {
            base_type: Some(system_ref("FSharp", "Stream")),
            ..class("N", 0, true)
        };
        assert_eq!(read(base, Some(heir)), None);
    }

    /// The index lists a type that the reader couldn't make out. That may have the next name
    /// too.
    #[test]
    fn a_type_that_the_reader_lacks_withholds_its_namesake() {
        let env = |lacked: usize| {
            let types = vec![class("N", 0, false), class("N", 1, true)];
            let mut input = assembly("Lib", types);
            input.roots.drain(..lacked);
            AssemblyEnv::from_assemblies_with_projection_knowability(vec![input])
        };
        assert_eq!(read_in(&env(0), "N"), Some(1));
        assert_eq!(read_in(&env(1), "N"), None);
    }

    /// F# reads nothing in a type that inherits from one in an assembly that the project
    /// doesn't reference.
    #[test]
    fn a_type_that_inherits_from_an_unreferenced_assembly_is_not_read() {
        let lib = || {
            let base_type = Some(system_ref("Base", "Stream"));
            let class = Entity {
                base_type,
                ..class("N", 0, true)
            };
            assembly("Lib", vec![class])
        };
        let base = Entity {
            kind: EntityKind::Class,
            ..module_entity("Base", &["System"], "Stream")
        };
        let base = assembly("Base", vec![base]);
        let env = AssemblyEnv::from_assemblies_with_projection_knowability;
        assert_eq!(read_in(&env(vec![lib(), base]), "N"), Some(0));
        assert_eq!(read_in(&env(vec![lib()]), "N"), None);
    }

    /// The class `Hd` has a class `Lf` in it, and inherits something else of that name. F# reads
    /// an inherited member first, and passes over a class that it can't see.
    #[test]
    fn a_nested_class_is_not_followed_where_something_inherited_may_be_meant() {
        let nested = |access| Entity {
            name: "Lf".to_string(),
            metadata_name: Some("Lf".to_string()),
            namespace: Vec::new(),
            members: vec![static_int_prop("Th")],
            access,
            ..class("N", 0, false)
        };
        let followed = |own: Access, inherited: Entity| {
            let inherited = Entity {
                name: "Base".to_string(),
                metadata_name: Some("Base".to_string()),
                ..inherited
            };
            let hd = Entity {
                nested_types: vec![nested(own)],
                base_type: Some(TypeRef::Named {
                    assembly: None,
                    namespace: vec!["N".to_string()],
                    name: "Base".to_string(),
                    type_args: Vec::new(),
                    segment_arities: vec![0],
                }),
                ..class("N", 0, false)
            };
            let input = assembly("Lib", vec![hd, inherited]);
            let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![input]);
            let reach = Reach {
                opens: &[CanonicalPath::of(&["N"])],
                namespace: CanonicalPath::default(),
            };
            let path = ["Hd", "Lf", "Th"].map(str::to_string);
            let sole = env.sole_reading_of(&path, &reach);
            sole.map(|sole| sole.holders.len())
        };
        let nothing = class("N", 0, false);
        assert_eq!(followed(Access::Public, nothing), Some(2));
        let member = class("N", 0, true);
        assert_eq!(followed(Access::Public, member), None);
        let another = Entity {
            nested_types: vec![nested(Access::Public)],
            ..class("N", 0, false)
        };
        assert_eq!(followed(Access::Public, another.clone()), None);
        assert_eq!(followed(Access::Private, another), None);
    }

    /// An assembly can have as many modules of one name as it has namespaces, and its attributes
    /// can open them all.
    #[test]
    fn a_library_may_have_many_modules_of_one_name() {
        let namespaces: Vec<String> = (0..50_000).map(|i| format!("N{i}")).collect();
        let module = |namespace: &String| PickledEntityRow {
            namespace: vec![namespace.clone()],
            enclosing: Vec::new(),
            logical_name: "Hd".to_string(),
            compiled_name: "Hd".to_string(),
            kind: PickledEntityKind::Module,
            public: true,
            auto_open: false,
            extension: false,
            union_cases: Vec::new(),
            values: vec!["Lf".to_string()],
        };
        let library = AssemblyProjectionInput {
            existence: ExistenceInput::Read(ExistenceIndex {
                il: Vec::new(),
                pickle: PickleLayer::Read {
                    rows: namespaces.iter().map(module).collect(),
                    strings: Default::default(),
                },
                extensions: Vec::new(),
                may_have_unlisted_types: false,
            }),
            auto_opens: namespaces,
            ..assembly("Lib", Vec::new())
        };
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![library]);
        assert_eq!(read_in(&env, "N"), None);
    }

    /// An assembly's attribute opens a namespace in every file, but only what that assembly
    /// declares there. So a type of another assembly in the same place doesn't make up for one
    /// that is in reach somewhere else.
    #[test]
    fn a_type_withholds_its_namesake_in_another_namespace() {
        let opened = || AssemblyProjectionInput {
            auto_opens: vec!["Core".to_string()],
            ..assembly("Opened", vec![class("Core", 1, true)])
        };
        let beside = assembly("Beside", vec![class("Core", 0, false)]);
        let elsewhere = assembly("Elsewhere", vec![class("N", 0, true)]);
        let env = AssemblyEnv::from_assemblies_with_projection_knowability;
        assert_eq!(read_in(&env(vec![opened()]), "N"), Some(1));
        assert_eq!(read_in(&env(vec![opened(), beside, elsewhere]), "N"), None);
    }
}
