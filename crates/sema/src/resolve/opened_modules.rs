//! The libraries' names in a file that opens one of its own project's modules
//! (#1981).
//!
//! Suppose that a file opens the project's module `Lib` and then uses `List.map`.
//! `Lib` may hold a `List` of its own, and F# would read that one. So the file can
//! only be answered with the library's `List.map` if two things are certain.
//!
//! 1. **The project doesn't supply the name.** Every module, type and extension
//!    member that `Lib` brings into scope is declared by some file of the project,
//!    whether an implementation or a signature. (A file without a header is a module
//!    too, and its name declares that.) So if no file declares a `List`, the name is
//!    a library's, whatever `Lib` holds and however deep
//!    ([`Resolver::project_may_supply`]).
//! 2. **The libraries have only one thing that it can be.** The walk over the scopes
//!    doesn't always take them in F#'s order (#1778), and doesn't know of everything
//!    that F# has open. So it isn't asked which of two things wins. Instead there must
//!    be only one, public or not, in all that the text of the file's `open`s can reach,
//!    and F# must be certain to have it in scope (`assembly_env/sole.rs`). The name is
//!    then read in the one place that has that thing, and only as that thing
//!    ([`Resolver::held_to`]).
//!
//! Two forms of use are answered:
//!
//! - an expression that begins with `head.next`, where `next` is a module's value or a
//!   type's member, or a nested type that has the name after it
//!   ([`Resolver::expression_scope`]);
//! - a type's name by itself ([`Resolver::type_is_declared_once`]).
//!
//! All others decline: patterns, dotted types, and paths that begin with a namespace.
//!
//! The project's **values** need more care. Those of an opened module are entries of the
//! scope ([`Resolver::open_module_values`]), so one called `List` is found before a path
//! gets here. But the walk may not know that some module is open, or may have no entry
//! for one of its values. So a value that the project binds anywhere by the name counts
//! too ([`Resolver::project_binds`]). If an `open` may bring values that the walk can't
//! list, nothing is answered past it: only the modules in
//! [`DottedOpacity::project_modules`] are open to all this.
//!
//! And the project must have been **read to the end**. The parser may recover from a
//! syntax error by skipping a declaration that F# still reads, so nothing is answered
//! past damaged text ([`Resolver::declarations_read_through`]).
//!
//! Four tests under `tests/all/` compare the answers with F#'s:
//! `own_module_names_grid` for what the project may declare, `own_module_contest_grid`
//! and `own_module_cases` for what the libraries may hold and how it can be open, and
//! `own_module_damage_grid` for files with a syntax error.
//!
//! [`DottedOpacity::project_modules`]: super::state::DottedOpacity::project_modules

use borzoi_cst::syntax::{SyntaxToken, TextRange, TextSize};

use super::contributors::BareNames;
use super::model::{DeclineCause, DeclineSite, Resolution};
use super::name_order::Contributor;
use super::open_scope::PrefixRef;
use super::state::{Resolver, TieredResolution};
use super::unknowables::Unknowable;
use crate::assembly_env::EntityHandle;
use crate::assembly_env::library_names::{CanonicalPath, Reach};
use crate::def::id_text;

/// Where to read a dotted expression in the referenced assemblies.
pub(super) enum ExpressionScope<'a> {
    /// In the first scope that has it. No module of the project's is open.
    Any,
    /// Only in `scope`, where its first names are `holders`
    /// ([`AssemblyEnv::sole_reading_of`](crate::assembly_env::AssemblyEnv::sole_reading_of)).
    Sole {
        scope: Contributor<'a>,
        holders: Vec<EntityHandle>,
    },
    /// Nowhere, because something else that is in scope may supply it.
    Unknown,
}

impl Resolver<'_> {
    /// Whether the tree shows every declaration of the project that a use which ends at
    /// `end` has in scope. That is so if the parser recovered from nothing in the
    /// earlier files, and from nothing before `end` in this one. In a `rec` block, a
    /// later declaration is in scope too.
    pub(super) fn declarations_read_through(&self, end: TextSize) -> bool {
        !self.preceding.damaged && end <= self.declarations_read_to
    }

    /// Where to read the dotted expression `path`, which has no `global.`.
    pub(super) fn expression_scope(&self, path: &[SyntaxToken]) -> ExpressionScope<'_> {
        let opacity = &self.scope.opacity;
        if opacity.heads_unknowable_beyond_enumerable_project_modules() {
            return ExpressionScope::Unknown;
        }
        if !opacity.enumerable_project_module_open() {
            return ExpressionScope::Any;
        }
        let path: Vec<String> = path.iter().map(|t| id_text(t).to_string()).collect();
        let sole = match path.as_slice() {
            // A name in lower case is a value's, and the project may have a value of any
            // name.
            [head, rest @ ..]
                if !head.starts_with(char::is_lowercase)
                    && !self.project_may_supply(head, rest) =>
            {
                self.reach().and_then(|reach| {
                    let sole = self.assemblies.sole_reading_of(&path, &reach)?;
                    let scope = self
                        .contributors_in_order()
                        .find(|c| CanonicalPath::of(c.prefix.path) == sole.scope)?;
                    let holders = sole.holders;
                    Some(ExpressionScope::Sole { scope, holders })
                })
            }
            _ => None,
        };
        sole.unwrap_or(ExpressionScope::Unknown)
    }

    /// `read`, if it takes the first names of the expression for `holders`, and the next one
    /// for something in the last of those. `read` is what the walk finds in the one scope that
    /// [`Self::expression_scope`] gives. The walk looks up the names there by itself, so it can
    /// find other things. For example, it takes the type `Hd` before a `Hd<'T>`, though only
    /// that may have the next name.
    pub(super) fn held_to(
        holders: &[EntityHandle],
        read: TieredResolution<Vec<(TextRange, Resolution)>>,
    ) -> TieredResolution<Vec<(TextRange, Resolution)>> {
        let is_held = |payload: &[(TextRange, Resolution)]| {
            let read = |i: usize| payload.get(i).map(|(_, res)| *res);
            let mut each = holders.iter().enumerate();
            each.all(|(i, &holder)| read(i) == Some(Resolution::Entity(holder)))
                && read(holders.len()).is_some_and(|next| !matches!(next, Resolution::Entity(_)))
        };
        match read {
            TieredResolution::Resolved { payload, tier } if !is_held(&payload) => {
                TieredResolution::ShadowDeferred(DeclineSite {
                    cause: DeclineCause::OpaqueOpen,
                    tier,
                })
            }
            read => read,
        }
    }

    /// Whether the project may supply `head` in the expression `head.rest`, or whether some
    /// name in `rest` may be a static extension member, the project's or a library's.
    ///
    /// What an `[<AutoOpen>]` type lends doesn't count. F# looks for its static members only
    /// after modules and types, and it doesn't find its nested types at the front of a path.
    fn project_may_supply(&self, head: &str, rest: &[String]) -> bool {
        let extensions = self.assemblies.extension_view();
        // An `open type` also brings the nested types that the class inherits, and the
        // walk doesn't know of those (#2241).
        self.scope.opacity.qualified_paths_unmodelled()
            || self.project_may_name_head(head)
            || self.project_binds(head)
            || rest.iter().any(|name| {
                self.project_may_extend_a_type_with(name)
                    || extensions.static_member_extension_named_anywhere(name)
            })
    }

    /// Whether an `open` in scope may supply `path`: the path of a type, with `arity` type
    /// arguments, or a pattern's `Type.Case`.
    pub(super) fn open_may_supply_type_path(&self, path: &[String], arity: usize) -> bool {
        let opacity = &self.scope.opacity;
        if opacity.any_beyond_enumerable_project_modules() {
            return true;
        }
        if !opacity.enumerable_project_module_open() {
            return false;
        }
        match path {
            // F# looks up a type's name by itself among types only.
            [name] => self.project_type_named(name) || !self.type_is_declared_once(name, arity),
            _ => true,
        }
    }

    /// Whether at most one namespace that the file may have open holds a type `name` with
    /// `arity` type parameters, and the walk finds a type of the name there and nowhere
    /// else.
    fn type_is_declared_once(&self, name: &str, arity: usize) -> bool {
        let env = self.assemblies;
        let scope = self
            .reach()
            .and_then(|reach| env.sole_scope_of_type(name, arity, &reach));
        scope.is_some_and(|scope| {
            let mut seen = self
                .contributors_in_order()
                .map(|c| c.prefix)
                .filter(|prefix: &PrefixRef<'_>| env.has_a_type_named(prefix.key(), name))
                .map(|prefix| CanonicalPath::of(prefix.path))
                .peekable();
            seen.peek().is_some() == scope.is_some() && seen.all(|path| Some(path) == scope)
        })
    }

    /// What the file may have open here, going by its text. `None` if F# may have more open:
    ///
    /// - past an `open` that names a module by an abbreviation, or past damaged text;
    /// - in a `rec` block, where F# takes the declarations and `open`s in an order of its
    ///   own;
    /// - past a `namespace global` block, whose `open`s stay in force (#2223);
    /// - in a namespace that only the file's name says.
    pub(super) fn reach(&self) -> Option<Reach<'_>> {
        let is_known = !self.scope.opacity.has_unread()
            && !self.prescan.in_an_unwritten_namespace
            && !self.scope.recursive_module_active
            && !self.out.unknowables.contains(Unknowable::GlobalBlockOpen);
        is_known.then(|| Reach {
            opens: &self.scope.written_opens,
            namespace: CanonicalPath::of(self.enclosing_namespace()),
        })
    }

    /// Whether the project declares something that `head` could name at the front of a
    /// dotted path.
    ///
    /// A type or a nested module counts wherever the project declares it, because an
    /// `[<AutoOpen>]` may bring it here. So does a module abbreviation of this file. A
    /// file's own module or a namespace comes into scope only with the namespace that holds
    /// it. So it counts only if that is open: a test project's own `Acme.Parser.Tests`
    /// doesn't make every `Parser` the project's. But one that a signature declares, or that a
    /// file without a header is by its name, counts anywhere, because the walk may not know
    /// that its namespace is open.
    fn project_may_name_head(&self, head: &str) -> bool {
        self.project_type_named(head)
            || self.project_module_named(head)
            || self.preceding.unlisted_container_names.contains(head)
            || self.prescan.own_module_abbreviations.contains(head)
            || self.project_container_in_scope_named(head)
    }

    /// Whether this file or an earlier one binds a value called `name` in some module. If
    /// the walk knows that value to be in scope, it finds it before it asks this. But the
    /// walk may not know that the module is open, or may have no entry for the value.
    /// Only expressions ask, because the path of a type or a pattern can't begin with a
    /// value.
    fn project_binds(&self, name: &str) -> bool {
        self.prescan.bare_names.values.contains(name)
            || self.preceding.bare_names.values.contains(name)
    }

    /// Whether a file's own module or a namespace of the project is called `name`
    /// directly under a namespace in scope here: the root, this block's own,
    /// or an opened one.
    fn project_container_in_scope_named(&self, name: &str) -> bool {
        let names = self.assemblies.names();
        // Every path the project declares is interned, so a name the table
        // does not hold is in none of them.
        let Some(id) = names.lookup(name) else {
            return false;
        };
        let root = PrefixRef {
            id: names.root(),
            path: &[],
        };
        let opened = self
            .scope
            .open_shortening_prefixes
            .iter()
            .map(|open| PrefixRef {
                id: open.id,
                path: &open.path,
            });
        [root, self.enclosing_namespace_prefix()]
            .into_iter()
            .chain(opened)
            .any(|parent| {
                names.child(parent.id, id).is_some_and(|child| {
                    self.index.module_paths.contains_id(names, Some(child))
                        || self
                            .preceding
                            .module_headers
                            .contains_id(names, Some(child))
                        || {
                            let mut path = parent.path.to_vec();
                            path.push(name.to_string());
                            self.is_project_namespace_path(&path)
                        }
                })
            })
    }

    /// Whether a `type … with` of the project may add a static member called `name` to
    /// some type. Which type isn't asked: the augmentation may name it by way of an
    /// `open` (#1320), so we don't know. We don't collect operators or active patterns
    /// from augmentations either, so any of those may be one.
    fn project_may_extend_a_type_with(&self, name: &str) -> bool {
        name.starts_with("op_")
            || name.starts_with('|')
            || self.preceding.extension_statics.contains(name)
            || self.prescan.extension_statics.contains(name)
    }

    /// Whether a constructor called `name` may lose its name, past an `open` of a project
    /// module, to something that the scope has no entry for. That may be a value or a union's
    /// case, the project's or a library's, or a static member of an `[<AutoOpen>]` type of
    /// the project's.
    pub(super) fn an_unlisted_name_may_take(&self, name: &str) -> bool {
        let may_have_it = |bare: &BareNames| {
            bare.has_auto_open_type || bare.cases.contains(name) || bare.values.contains(name)
        };
        self.scope.opacity.enumerable_project_module_open()
            // Any value may be called a name in lower case, as in `expression_scope`.
            && (name.starts_with(char::is_lowercase)
                || may_have_it(&self.prescan.bare_names)
                || may_have_it(&self.preceding.bare_names)
                || self
                    .reach()
                    .is_none_or(|reach| self.assemblies.may_have_a_value_or_case(name, &reach)))
    }
}

#[cfg(test)]
mod tests {
    use borzoi_cst::syntax::TextRange;

    use super::super::model::{ContributorKind, Resolution};
    use super::super::state::{Resolver, TieredResolution};
    use crate::assembly_env::from_views_tests::module_entity;
    use crate::assembly_env::{AssemblyEnv, MemberIndex};

    /// The walk's reading stands only if it takes each name for what F# can only take it for.
    #[test]
    fn a_reading_of_something_else_does_not_stand() {
        let names = ["A", "B", "C"];
        let entities = names.map(|name| module_entity("Lib", &["N"], name));
        let env = AssemblyEnv::from_entities(entities.to_vec());
        let namespace = ["N".to_string()];
        let handle = |name| env.lookup_type(&namespace, name, 0).expect("N has it");
        let [a, b, c] = names.map(handle);
        let member = Resolution::Member {
            parent: b,
            idx: MemberIndex::new(0),
        };
        let [first, second, other] = [a, b, c].map(Resolution::Entity);
        for (read, stands) in [
            (&[first, second, member][..], true),
            (&[other, second, member], false),
            (&[first, other, member], false),
            (&[first, second, other], false),
            (&[first, second], false),
        ] {
            let payload = read.iter().map(|&res| (TextRange::default(), res));
            let read_as = TieredResolution::Resolved {
                payload: payload.collect(),
                tier: ContributorKind::Root,
            };
            let held = Resolver::held_to(&[a, b], read_as);
            let is_held = matches!(held, TieredResolution::Resolved { .. });
            assert_eq!(is_held, stands, "{read:?}");
        }
    }
}
