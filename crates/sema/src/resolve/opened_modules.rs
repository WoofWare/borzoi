//! What an `open` of one of the project's own modules may change (#1981).
//!
//! F# adds an opened module's contents to the name environment, with those of
//! its `[<AutoOpen>]` descendants, and looks a dotted path up there by its
//! first name. While such a module is open, any name could be one of its own.
//! But every module, type and extension member it adds is **declared by some
//! file of the project**. So a path whose first name the project declares
//! nowhere is a referenced assembly's, whatever the module holds, at whatever
//! depth and however its attributes are written.
//!
//! The question is asked of the project, not of the modules that are open,
//! because an `open` is one route into scope among several: an `[<AutoOpen>]`
//! module of the file's own namespace may bring a module `List` as well.
//!
//! Which assembly's is a second question. The walk over the scopes does not
//! take them in F#'s order throughout (#1778), and that it finds nothing in one
//! is no proof that F# would not. So past an opened module it answers only where
//! all of these hold:
//!
//! - **What is open is what the walk takes to be open.** By each `open` F# opens at
//!   most one namespace or module of the assemblies', and the walk reads that one
//!   ([`Certified::is_read_whole`](super::open_certify::Certified::is_read_whole)).
//!   F# has nothing more in scope, as it may in a `rec` block
//!   ([`Resolver::something_unread_may_be_in_scope`]), and nothing less
//!   ([`Resolver::only_the_walk_opens`]).
//! - **What is there and not seen counts.** That is what is not public, and what
//!   the projection shows otherwise than F# reads it
//!   (`assembly_env/holders.rs`).
//! - **There is nothing to choose between.** Name by name, *one* type, module or
//!   namespace the path can name so far holds the next name, and nothing else may
//!   be read there instead ([`Resolver::one_assembly_reading`]). F# reads that one
//!   in whatever order it looks.
//! - **The walk reads there what F# does.** Only a reading of the whole path
//!   commits ([`Resolver::resolve_assembly_path_over`]).
//!
//! An opened module's *values* are entries of the scope
//! ([`Resolver::open_module_values`]) and take a path's first name there, so
//! they are not asked about, but for one kind. A capitalised name in a pattern of
//! the module's own (`let Version, name = …`) may be a value or a constructor's
//! name, and has no entry: so those are asked about by name, wherever in the
//! project they are ([`Resolver::a_module_pattern_may_bind`]). An `open` that may
//! bring a value the walk cannot list is opaque whatever the name: only a module
//! in [`DottedOpacity::project_modules`] is answered for, and only while nothing
//! else in scope is opaque.
//!
//! "Declares nowhere" is a claim about every declaration in scope, so it holds
//! only where the walk has read them all. Text the parser recovered from may
//! declare a module or a type that the tree does not show, so nothing is answered
//! past any ([`Resolver::declarations_read_through`]).
//!
//! `tests/all/opened_module_head_grid.rs` holds what the project may declare to
//! FCS, `opened_module_contest_grid.rs` what two scopes of the assemblies may
//! hold and how each may be open, and `opened_module_damage_grid.rs` a file with a
//! syntax error.
//!
//! [`DottedOpacity::project_modules`]: super::state::DottedOpacity::project_modules

use std::slice;

use borzoi_cst::syntax::{SyntaxToken, TextSize};

use super::model::Resolution;
use super::name_order::{Contributor, Entered};
use super::open_scope::PrefixRef;
use super::state::Resolver;
use super::unknowables::Unknowable;
use crate::assembly_env::{Holder, Holding, ManifestSurfacePosition};
use crate::def::id_text;
use crate::hash::HashSet;
use crate::names::NameKey;

/// Where a dotted path stands.
#[derive(Clone, Copy)]
enum PathPosition {
    Expression,
    TypeOrPattern,
}

/// What the types that share a name with other things count for, where a path
/// goes on from that name.
#[derive(Clone, Copy)]
enum TypesOfTheName {
    /// As much as a module or a namespace: one counts where it may hold the next
    /// name.
    Hold,
    /// More. In a type's path F# reads the latest type of the first name before
    /// any module, and no other type of it, so each counts whatever it holds.
    Shadow,
    /// Nothing. In an expression F# reads the modules of the first name before
    /// any type of it, and the walk reads a module before the types beside it, so
    /// where that module has a value of the next name neither reads a type.
    Yield,
}

impl Resolver<'_> {
    /// Whether the tree shows every declaration of the project that a use
    /// ending by `end` has in scope, outside a `rec` block: the parser recovered
    /// from nothing in an earlier file, nor in this one before `end`.
    pub(super) fn declarations_read_through(&self, end: TextSize) -> bool {
        !self.preceding.damaged && end <= self.declarations_read_to
    }

    /// Whether an `open` in scope may change what the dotted expression `path`
    /// (its segments past any `global.`) reads: the path must then not be read
    /// past the `open`.
    pub(super) fn open_may_supply_expression(&self, path: &[SyntaxToken]) -> bool {
        let opacity = &self.scope.opacity;
        if opacity.heads_unknowable_beyond_enumerable_project_modules() {
            return true;
        }
        if !opacity.enumerable_project_module_open() {
            return false;
        }
        if self.something_unread_may_be_in_scope() {
            return true;
        }
        let path: Vec<String> = path.iter().map(|t| id_text(t).to_string()).collect();
        let [head, rest @ ..] = path.as_slice() else {
            return true;
        };
        self.project_may_name_head(head)
            || self.a_module_pattern_may_bind(head)
            || self.a_case_may_be_none(head)
            || rest
                .iter()
                .any(|name| self.project_may_extend_a_type_with(name))
            || self.auto_opens_may_bring(head)
            || self.only_the_walk_opens(head)
            || self.assemblies_may_supply_unwalked(&path)
            || !self.one_assembly_reading(&path, PathPosition::Expression)
    }

    /// Whether an `open` in scope may change what `path` reads: a type's name,
    /// with `arity` type arguments, or a pattern's `Type.Case`. Neither position
    /// reads an extension member, and each walk past this asks its own questions
    /// of the assemblies' `[<AutoOpen>]` surfaces.
    pub(super) fn open_may_supply_type_path(&self, path: &[String], arity: usize) -> bool {
        let opacity = &self.scope.opacity;
        if opacity.any_beyond_enumerable_project_modules() {
            return true;
        }
        if !opacity.enumerable_project_module_open() {
            return false;
        }
        if self.something_unread_may_be_in_scope() {
            return true;
        }
        match path {
            [] => true,
            // F# looks a type's name on its own up among types alone.
            [name] => {
                self.project_type_named(name)
                    || self.a_type_may_be_lent(name, arity)
                    || self.only_the_walk_opens(name)
                    || !self.one_assembly_type(name, arity)
            }
            [head, ..] => {
                self.project_may_name_head(head)
                    || self.auto_opens_may_bring(head)
                    || self.only_the_walk_opens(head)
                    || !self.one_assembly_reading(path, PathPosition::TypeOrPattern)
            }
        }
    }

    /// Whether F# may have something in scope here that the walk does not know of.
    /// That is what an `open` or damaged text may bring
    /// ([`OpenOpacityState::has_unread`]); in a `rec` block, what an `open` after the
    /// use brings, and what is declared after an `open` of the module that holds it;
    /// and past a `namespace global` block, what that block's `open`s bring.
    ///
    /// [`OpenOpacityState::has_unread`]: super::open_scope::OpenOpacityState::has_unread
    fn something_unread_may_be_in_scope(&self) -> bool {
        self.scope.opacity.has_unread()
            || self.scope.recursive_module_active
            || self.out.unknowables.contains(Unknowable::GlobalBlockOpen)
    }

    /// Whether F# has at most one way to read `path` into the referenced
    /// assemblies: of the things it can name so far, at each name up to the first
    /// type, no two may hold the next name, and one that may does. F# then reads
    /// that one, in whatever order it looks.
    ///
    /// Three more things keep F#'s record of the path from being the walk's: a type
    /// along it that the reader dropped; two libraries' modules at one path, or a
    /// module and a namespace, where F# may record one for the name and read the next
    /// name in the other; and a type or a module that F# rejects a use of.
    ///
    /// Past the first name an exception or a union case would be read before any of
    /// them. (The first name's are entries of the scope, or
    /// [`Self::assemblies_may_supply_unwalked`] asks about them; and a case comes
    /// last there.)
    ///
    /// Where nothing holds the next name the walk might still answer the names
    /// before it, and F# read the path as something else altogether.
    fn one_assembly_reading(&self, path: &[String], position: PathPosition) -> bool {
        if self.dropped_type_could_root_this_path(path) {
            return false;
        }
        let env = self.assemblies;
        let is_type =
            |h: &Holder| matches!(h, Holder::Entity(e) if !env.is_authoritative_module(*e));
        let mut inside: Option<Holder> = None;
        for (i, pair) in path.windows(2).enumerate() {
            let [name, next] = pair else {
                unreachable!("a window of two names")
            };
            let ends = matches!(position, PathPosition::Expression) && i + 2 == path.len();
            // Everything of the name, by what declares it.
            let named: Vec<Vec<Holder>> = match &inside {
                None => self
                    .distinct_assembly_scopes()
                    .into_iter()
                    .map(|scope| env.holders_in_namespace(scope.key(), name))
                    .collect(),
                Some(holder) => {
                    let named = env.holders_in(holder, name);
                    // F# and the walk read a value of the name first, and what
                    // follows is member access on it. So it is on a case, where the
                    // name is nothing else.
                    if named.is_empty() || env.a_module_has_the_value(slice::from_ref(holder), name)
                    {
                        return true;
                    }
                    if env.holds_a_constructor(holder, name) {
                        return false;
                    }
                    vec![named]
                }
            };
            let mut holders: Vec<(Holder, Holding)> = Vec::new();
            for siblings in named {
                let containers = siblings.iter().filter(|holder| match holder {
                    Holder::Namespace(_) => true,
                    Holder::Entity(e) => env.is_authoritative_module(*e),
                    Holder::Misread { .. } => false,
                });
                if containers.count() > 1 {
                    return false;
                }
                // What F# does with a type of the first name that it would not
                // do with one further along.
                let types = match position {
                    _ if inside.is_some() => TypesOfTheName::Hold,
                    PathPosition::TypeOrPattern => TypesOfTheName::Shadow,
                    PathPosition::Expression if env.a_module_has_the_value(&siblings, next) => {
                        TypesOfTheName::Yield
                    }
                    PathPosition::Expression => TypesOfTheName::Hold,
                };
                for holder in siblings {
                    if is_type(&holder) && matches!(types, TypesOfTheName::Yield) {
                        continue;
                    }
                    let holding = env.holding(&holder, next, ends);
                    if holding != Holding::No
                        || is_type(&holder) && matches!(types, TypesOfTheName::Shadow)
                    {
                        holders.push((holder, holding));
                    }
                }
            }
            // In an expression F# tries the types of a name by how many parameters
            // they have, so one that has none and holds the next name comes before
            // every generic one. The walk may take a generic one first, but not one
            // that is misread, of which it sees nothing.
            let is_read_first = |(holder, holding): &(Holder, Holding)| {
                *holding == Holding::Yes && is_type(holder) && !env.is_generic(holder)
            };
            if matches!(position, PathPosition::Expression) && holders.iter().any(is_read_first) {
                holders.retain(|(holder, _)| *holder != Holder::Misread { generic: true });
            }
            match holders.as_slice() {
                [(only, _)] if env.is_refused(only) => return false,
                [(only, Holding::Yes)] if is_type(only) => return true,
                [(_, Holding::Yes)] => inside = holders.pop().map(|(only, _)| only),
                _ => return false,
            }
        }
        true
    }

    /// Whether the scope F# reads the type `name` from, with `arity` type
    /// arguments, is known: it is the latest explicit `open` that has one, and
    /// otherwise the one other scope that may, itself or in an `[<AutoOpen>]`
    /// module. What order F# reads those others in depends on the order of the
    /// references.
    fn one_assembly_type(&self, name: &str, arity: usize) -> bool {
        let env = self.assemblies;
        let key = NameKey::of(env.names(), name);
        let has_one = |scope: PrefixRef<'_>| {
            env.public_types_named_at_arity_at(scope.key(), key, arity)
                .into_iter()
                .any(|entity| !env.is_authoritative_module(entity))
        };
        self.every_contributor().explicit_opens().any(has_one)
            || self
                .distinct_assembly_scopes()
                .into_iter()
                .filter(|&scope| has_one(scope) || self.auto_opened_in(scope, name))
                .count()
                <= 1
    }

    /// Whether an `[<AutoOpen>]` module of the assemblies' part of the namespace
    /// `scope` holds a type or a module called `name`.
    fn auto_opened_in(&self, scope: PrefixRef<'_>, name: &str) -> bool {
        self.assemblies
            .auto_open_modules_in_namespace_shadow_type_named_at(scope.key(), name)
    }

    /// The namespaces whose contents are in scope, each once.
    fn distinct_assembly_scopes(&self) -> Vec<PrefixRef<'_>> {
        let mut seen = HashSet::default();
        self.contributors_in_order()
            .map(|contributor| contributor.prefix)
            .filter(|scope| seen.insert(scope.id))
            .collect()
    }

    /// Whether the project declares something in scope that `head` could name
    /// at the front of a dotted path: a type or a nested module, wherever it
    /// is declared, a module abbreviation of this file, or a module header or a
    /// namespace.
    ///
    /// A type's or a nested module's name counts at any place, since an
    /// `[<AutoOpen>]` on the way to it may bring it here. A file's module and
    /// a namespace come into scope only with the namespace holding them, so
    /// one counts only where that is open: a test project's own
    /// `Acme.Parser.Tests` does not make `Parser` its own.
    ///
    /// The module that a file with no header is, is not asked about, as the walks
    /// past this decline a path that it heads.
    fn project_may_name_head(&self, head: &str) -> bool {
        self.project_type_named(head)
            || self.project_module_named(head)
            || self.prescan.own_module_abbreviations.contains(head)
            || self.project_container_in_scope_named(head)
    }

    /// Whether a pattern in some module of the project, up to here, may bind
    /// `name` as a value of its module that the scope has no entry for
    /// ([`FileContributions::pattern_values`]). Neither a type's path nor a
    /// pattern's reads a value, so only expressions ask.
    ///
    /// [`FileContributions::pattern_values`]: super::contributors::FileContributions::pattern_values
    fn a_module_pattern_may_bind(&self, name: &str) -> bool {
        self.out.contributions.pattern_values.contains(name)
            || self.preceding.pattern_values.contains(name)
    }

    /// Whether the latest thing in scope called `name` is a union case that may not
    /// exist: `type W = X` declares one only where F# finds no type `X` (#2143). The
    /// walk passes over a case at the front of a path, and F# reads a value that stands
    /// before it where there is none.
    fn a_case_may_be_none(&self, name: &str) -> bool {
        self.lookup_entry(name).is_some_and(|entry| {
            entry.opened_case && matches!(entry.resolution, Resolution::Deferred(_))
        })
    }

    /// Whether a module header or a namespace of the project is called `name`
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

    /// Whether a `type … with` of the project may add a static member called
    /// `name` to some type. Names are all it is asked about: the head of an
    /// augmentation may reach its type through an `open` (#1320), so which
    /// type it extends is not known. An operator's compiled name and an active
    /// pattern's are not read off an augmentation, so any of those may be one.
    fn project_may_extend_a_type_with(&self, name: &str) -> bool {
        name.starts_with("op_")
            || name.starts_with('|')
            || self.preceding.extension_statics.contains(name)
            || self.prescan.extension_statics.contains(name)
    }

    /// Whether an `open` in scope may bring a type or a module called `name`, or
    /// what [`Self::opens_may_lend`] asks about, through an `[<AutoOpen>]`
    /// module.
    fn auto_opens_may_bring(&self, name: &str) -> bool {
        self.opens_may_lend(name)
            || self
                .every_contributor()
                .any(|scope| self.auto_opened_in(scope, name))
    }

    /// Whether an `open` in scope may bring something called `name`, of a module or
    /// through an `[<AutoOpen>]` one, that the project sees only as a friend of its
    /// library, or that the projection does not show as F# reads it.
    fn opens_may_lend(&self, name: &str) -> bool {
        let env = self.assemblies;
        env.manifest_auto_opens_may_lend(name)
            || self
                .every_contributor()
                .any(|scope| env.auto_opens_may_lend(scope.key(), name))
            || {
                let modules = self.scope.open_shortening_prefixes.iter();
                let modules = modules.filter(|open| open.module_reading);
                modules
                    .flat_map(|open| self.opened_assembly_modules(&open.path))
                    .any(|module| env.a_module_may_lend(module, name))
            }
    }

    /// Whether the walk may take `name` to be in scope where F# does not. Of the
    /// namespaces F# opens in every file whatever the references' attributes say, it
    /// opens FSharp.Core's part, and the walk the whole.
    fn only_the_walk_opens(&self, name: &str) -> bool {
        let is_core_alone =
            |c: &Contributor<'_>| c.entered == Entered::ImplicitOpen { assembly: None };
        self.every_contributor()
            .only(is_core_alone)
            .any(|scope| self.assemblies.others_than_core_hold(scope.key(), name))
    }

    /// The same, or directly, as a type with `arity` parameters.
    fn a_type_may_be_lent(&self, name: &str, arity: usize) -> bool {
        self.opens_may_lend(name)
            || self
                .every_contributor()
                .any(|scope| self.assemblies.may_lend_a_type(scope.key(), name, arity))
    }

    /// Whether, with a project module open, what the scope has no entry for may
    /// take the name `name` from a constructor: a value that a module's pattern
    /// binds, or a library's union case that is not public.
    pub(super) fn an_unlisted_name_may_take(&self, name: &str) -> bool {
        self.scope.opacity.enumerable_project_module_open()
            && (self.a_module_pattern_may_bind(name)
                || self
                    .every_contributor()
                    .any(|scope| self.assemblies.may_lend_a_hidden_case(scope.key(), name)))
    }

    /// Whether a referenced assembly may supply the dotted expression `path`
    /// from somewhere the walk over its prefixes
    /// ([`Self::contributors_in_order`]) does not look: what its manifest opens
    /// in every file may hold something of the head's name, or bring a value of
    /// it, and a static extension member may have a later segment's name, on
    /// whatever type and in whatever module. A type's walk asks about the first
    /// itself ([`Self::decide_type_path`]).
    fn assemblies_may_supply_unwalked(&self, path: &[String]) -> bool {
        let Some((head, rest)) = path.split_first() else {
            return true;
        };
        let env = self.assemblies;
        let extensions = env.extension_view();
        env.manifest_auto_open_surface_declares(head, ManifestSurfacePosition::DottedHead)
            || env.contested_auto_open_surface_declares(head, ManifestSurfacePosition::DottedHead)
            || env.assembly_bare_value_surface_could_supply(head)
            || rest
                .iter()
                .any(|name| extensions.extension_named_anywhere(name, true))
    }
}
