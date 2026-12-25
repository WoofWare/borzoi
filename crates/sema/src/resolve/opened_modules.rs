//! What an `open` of one of the project's own modules may change (#1981).
//!
//! F# adds an opened module's contents to the name environment, with those of
//! its `[<AutoOpen>]` descendants, and looks a dotted path up there by its
//! first name. While such a module is open, any name could be one of its own.
//! But every module, type and extension member it adds is **declared by some
//! file of the project**. So a path whose first name the project declares
//! nowhere reads as it would without the `open`, whatever the module holds, at
//! whatever depth and however its attributes are written.
//!
//! The question is asked of the project, not of the modules that are open,
//! because an `open` is one route into scope among several. An `[<AutoOpen>]`
//! module of the file's own namespace may bring a module `List` as well, and
//! the walk over the referenced assemblies does not rank what one brings
//! (#1778). With no module open the walk commits all the same. Here, where a
//! module is open, it commits only what no declaration of the project and no
//! order between two scopes can change, and only where one of them resolves
//! the whole path: the rest of that rule is
//! [`Resolver::resolve_assembly_path_over`]'s.
//!
//! An opened module's *values* are not asked about. They are entries of the
//! scope ([`Resolver::open_module_values`]) and take a path's first name there,
//! and an `open` that may bring a value the walk cannot list is opaque whatever
//! the name: only a module in [`DottedOpacity::project_modules`] is answered
//! for.
//!
//! "Declares nowhere" is a claim about every declaration in scope, so it holds
//! only where the walk has read them all. Text the parser recovered from may
//! declare a module or a type that the tree does not show, so past any an
//! opened project module is opaque ([`Resolver::declarations_read_through`]).
//!
//! `tests/all/opened_module_head_grid.rs` and, for a file with a syntax error,
//! `opened_module_damage_grid.rs` hold this to FCS.
//!
//! [`DottedOpacity::project_modules`]: super::state::DottedOpacity::project_modules

use borzoi_cst::syntax::{SyntaxToken, TextSize};

use super::open_scope::PrefixRef;
use super::state::Resolver;
use crate::assembly_env::ManifestSurfacePosition;
use crate::def::id_text;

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

    /// Whether an `open` in scope may supply the head of the dotted expression
    /// `path` (its segments past any `global.`), or a static member further
    /// along it: the path must then not be read past the `open`.
    pub(super) fn open_may_supply_expression(&self, path: &[SyntaxToken]) -> bool {
        let opacity = &self.scope.opacity;
        if opacity.heads_unknowable_beyond_enumerable_project_modules() {
            return true;
        }
        if !opacity.enumerable_project_module_open() {
            return false;
        }
        let path: Vec<String> = path.iter().map(|t| id_text(t).to_string()).collect();
        let Some((head, rest)) = path.split_first() else {
            return true;
        };
        self.project_may_name_head(head)
            || rest
                .iter()
                .any(|name| self.project_may_extend_a_type_with(name))
            || self.assemblies_may_supply_unwalked(&path)
    }

    /// Whether an `open` in scope may supply the head of `path`, a type's name
    /// or a pattern's `Type.Case`. Neither position reads an extension member,
    /// and each walk past this asks its own questions of the assemblies'
    /// `[<AutoOpen>]` surfaces.
    pub(super) fn open_may_supply_type_path(&self, path: &[String]) -> bool {
        let opacity = &self.scope.opacity;
        opacity.any_beyond_enumerable_project_modules()
            || (opacity.enumerable_project_module_open()
                && match path {
                    // F# looks a type's name on its own up among types alone.
                    [name] => self.project_type_named(name),
                    [head, ..] => self.project_may_name_head(head),
                    [] => true,
                })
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
    /// A module abbreviation is not asked about. It is in scope in its own
    /// file alone, where the walks past this decline a path it heads.
    fn project_may_name_head(&self, head: &str) -> bool {
        self.project_type_named(head)
            || self.project_module_named(head)
            || self.project_container_in_scope_named(head)
            // A headerless file is the module of its name.
            || self
                .preceding
                .implicit_module_shadows
                .iter()
                .any(|module| module.last().is_some_and(|last| last == head))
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

    /// Whether a referenced assembly may supply the dotted expression `path`
    /// from somewhere the walk over its prefixes
    /// ([`Self::contributors_in_order`]) does not look: an `[<AutoOpen>]`
    /// module nesting a module or type of the head's name, a value of that
    /// name such a module brings, a type the projection dropped, an
    /// abbreviation it could not read, or a static extension member of a later
    /// segment's name, on whatever type and in whatever module. A type's walk
    /// asks about the first name's itself ([`Self::decide_type_path`]).
    fn assemblies_may_supply_unwalked(&self, path: &[String]) -> bool {
        let Some((head, rest)) = path.split_first() else {
            return true;
        };
        let env = self.assemblies;
        let extensions = env.extension_view();
        env.manifest_auto_open_target_is_uncertain()
            || env.contested_auto_open_is_uncertain()
            || env.manifest_auto_open_surface_declares(head, ManifestSurfacePosition::DottedHead)
            || env.contested_auto_open_surface_declares(head, ManifestSurfacePosition::DottedHead)
            || env.assembly_bare_value_surface_could_supply(head)
            || rest
                .iter()
                .any(|name| extensions.extension_named_anywhere(name, true))
            || self.dropped_type_could_root_this_path(path)
            || self.every_contributor().any(|prefix| {
                env.auto_open_modules_in_namespace_shadow_type_named_at(prefix.key(), head)
                    || env.unknowable_abbreviations_in_namespace(prefix.path)
            })
    }
}
