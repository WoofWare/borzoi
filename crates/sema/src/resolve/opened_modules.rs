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
//! is no proof that F# would not. So past an opened module it is asked only
//! where there is nothing to choose between: where, name by name, **one** type,
//! module or namespace the path can name so far holds the next name, and no
//! other may ([`Resolver::one_assembly_reading`]). F# reads that one in whatever
//! order it looks. And only a reading of the whole path commits
//! ([`Resolver::resolve_assembly_path_over`]).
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
//! declare a module or a type that the tree does not show, so past any an
//! opened project module is opaque ([`Resolver::declarations_read_through`]).
//!
//! `tests/all/opened_module_head_grid.rs` holds what the project may declare to
//! FCS, `opened_module_contest_grid.rs` what two scopes of the assemblies may
//! hold, and `opened_module_damage_grid.rs` a file with a syntax error.
//!
//! [`DottedOpacity::project_modules`]: super::state::DottedOpacity::project_modules

use borzoi_cst::syntax::{SyntaxToken, TextSize};

use super::open_scope::PrefixRef;
use super::state::Resolver;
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
    /// ending by `end` has in scope: the parser recovered from nothing in an
    /// earlier file, nor in this one before `end`, or anywhere in it within a
    /// `rec` block, where a later declaration is in scope too.
    pub(super) fn declarations_read_through(&self, end: TextSize) -> bool {
        let end = if self.scope.recursive_module_active {
            TextSize::new(u32::MAX)
        } else {
            end
        };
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
        let path: Vec<String> = path.iter().map(|t| id_text(t).to_string()).collect();
        let [head, rest @ ..] = path.as_slice() else {
            return true;
        };
        opacity.qualified_paths_unmodelled()
            || self.project_may_name_head(head)
            || self.a_module_pattern_may_bind(head)
            || rest
                .iter()
                .any(|name| self.project_may_extend_a_type_with(name))
            || self.auto_opens_may_bring(head)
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
        match path {
            [] => true,
            // F# looks a type's name on its own up among types alone.
            [name] => {
                self.project_type_named(name)
                    || self.a_type_may_be_lent(name)
                    || !self.one_assembly_type(name, arity)
            }
            [head, ..] => {
                self.project_may_name_head(head)
                    || self.auto_opens_may_bring(head)
                    || !self.one_assembly_reading(path, PathPosition::TypeOrPattern)
            }
        }
    }

    /// Whether F# has at most one way to read `path` into the referenced
    /// assemblies: of the things it can name so far, at each name up to the first
    /// type, no two may hold the next name, and one that may does. F# then reads
    /// that one, in whatever order it looks. No type along the path was one the
    /// reader dropped.
    fn one_assembly_reading(&self, path: &[String], position: PathPosition) -> bool {
        if self.dropped_type_could_root_this_path(path) {
            return false;
        }
        let env = self.assemblies;
        let is_type =
            |h: &Holder| matches!(h, Holder::Entity(e) if !env.is_authoritative_module(*e));
        let mut inside: Option<Holder> = None;
        for pair in path.windows(2) {
            let [name, next] = pair else {
                unreachable!("a window of two names")
            };
            // Everything of the name, by what declares it.
            let named: Vec<Vec<Holder>> = match &inside {
                None => self
                    .distinct_assembly_scopes()
                    .into_iter()
                    .map(|scope| env.holders_in_namespace(scope.key(), name))
                    .collect(),
                Some(holder) => vec![env.holders_in(holder, name)],
            };
            let mut holders: Vec<(Holder, Holding)> = Vec::new();
            for siblings in named {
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
                    let holding = env.holding(&holder, next);
                    if holding != Holding::No
                        || is_type(&holder) && matches!(types, TypesOfTheName::Shadow)
                    {
                        holders.push((holder, holding));
                    }
                }
            }
            match holders.as_slice() {
                [] => return true,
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
    /// is declared, or a module header or a namespace.
    ///
    /// A type's or a nested module's name counts at any place, since an
    /// `[<AutoOpen>]` on the way to it may bring it here. A file's module and
    /// a namespace come into scope only with the namespace holding them, so
    /// one counts only where that is open: a test project's own
    /// `Acme.Parser.Tests` does not make `Parser` its own.
    ///
    /// Two more are not asked about, as the walks past this decline a path either
    /// heads: a module abbreviation, in scope in its own file alone, and the
    /// module that a file with no header is.
    fn project_may_name_head(&self, head: &str) -> bool {
        self.project_type_named(head)
            || self.project_module_named(head)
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
    /// what [`Self::auto_opens_may_lend`] asks about, through an `[<AutoOpen>]`
    /// module.
    fn auto_opens_may_bring(&self, name: &str) -> bool {
        self.auto_opens_may_lend(name)
            || self
                .every_contributor()
                .any(|scope| self.auto_opened_in(scope, name))
    }

    /// Whether an `open` in scope may bring something called `name`, through an
    /// `[<AutoOpen>]` module, that the project sees only as a friend of its
    /// library.
    fn auto_opens_may_lend(&self, name: &str) -> bool {
        let env = self.assemblies;
        env.manifest_auto_opens_may_lend(name)
            || self
                .every_contributor()
                .any(|scope| env.auto_opens_may_lend(scope.key(), name))
    }

    /// The same, or directly, as a type.
    fn a_type_may_be_lent(&self, name: &str) -> bool {
        self.auto_opens_may_lend(name)
            || self
                .every_contributor()
                .any(|scope| self.assemblies.may_lend_a_type(scope.key(), name))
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
