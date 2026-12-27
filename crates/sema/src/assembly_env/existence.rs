//! The extension gate's existence questions, answered from the referenced
//! assemblies' raw metadata ([`borzoi_assembly::existence`]) and nothing
//! else.
//!
//! Name resolution reads an assembly through the [`Entity`] projection, which
//! filters what a referencing assembly cannot name. A friend assembly
//! (`InternalsVisibleTo`) sees what the filter took away, so a question of
//! existence ("may anything, of any accessibility, sit at this path?") reads
//! the [`ExistenceSet`] instead. It is built from each assembly's
//! [`ExistenceIndex`]: every `TypeDef` row and every entity of the host F#
//! pickle, at every accessibility, which `assembly_entities_diff` holds to FCS
//! and to `System.Reflection.Metadata`. The set's fields are private to this
//! module and it holds no reference to the env, so the open certification,
//! which is handed only an `&ExistenceSet`, cannot reach name resolution's
//! view at all.
//!
//! Names are compared in one canonical spelling per segment: a generic arity
//! suffix (`` `1 ``) and a module's `Module` suffix are stripped, on the
//! index's side and the query's alike. Two names that differ only in those
//! read as one, which can only make the set answer "something may be there"
//! more often.

use std::sync::OnceLock;

use crate::hash::{HashMap, HashSet};

use borzoi_assembly::{
    Entity, EntityKind, ExistenceIndex, PickleLayer, PickledEntityKind, PickledEntityRow,
};

use super::{member_is_public, member_name};

/// What one referenced assembly contributes to the extension gate's existence
/// questions: everything it declares, at every accessibility.
#[derive(Debug, Clone)]
pub enum ExistenceInput {
    /// The assembly's existence index, read from its metadata.
    Read(ExistenceIndex),
    /// The index could not be read: the assembly may declare anything.
    Unread,
    /// The assembly is synthetic (a test's hand-built entities), and its
    /// entities are everything it declares.
    Synthetic,
}

/// What an entity lends to an `open` of what it is directly inside, besides its own
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Lends {
    /// Its own children's short names: an `[<AutoOpen>]` module, or an entity with
    /// an attribute whose owner is unreadable (which may be that marker).
    Children,
    /// Any short name: an `[<AutoOpen>]` abbreviation, whose target the index does
    /// not record.
    Anything,
}

impl Lends {
    fn of(auto_open: bool, abbreviation: bool) -> Option<Lends> {
        match (auto_open, abbreviation) {
            (false, _) => None,
            (true, false) => Some(Lends::Children),
            (true, true) => Some(Lends::Anything),
        }
    }
}

/// The short names that opening a container lends through a chain of `[<AutoOpen>]`
/// entities, whatever their accessibility.
#[derive(Debug, Clone, Default)]
struct LentNames {
    by_container: HashMap<Vec<String>, HashSet<String>>,
    /// The containers that may lend any name.
    of_any: HashSet<Vec<String>>,
    /// The names that are directly in one of [`ExistenceSet::auto_open_bases`], or
    /// that it lends, and whether one may lend any.
    under_the_bases: HashSet<String>,
    a_base_lends_any: bool,
}

/// Everything the referenced assemblies declare, at every accessibility, as
/// the extension gate's existence questions read it.
#[derive(Debug, Clone, Default)]
pub struct ExistenceSet {
    /// Every prefix of every namespace and of every entity's path.
    prefixes: HashSet<Vec<String>>,
    /// Every prefix of every namespace alone.
    namespaces: HashSet<Vec<String>>,
    /// Every entity's path (namespace, enclosing entities, name).
    entities: HashSet<Vec<String>>,
    /// The paths of the entities that lend something to an `open` of the namespace or
    /// entity they are directly inside.
    lenders: HashMap<Vec<String>, Lends>,
    /// What those come to, worked out when first asked for.
    lent: OnceLock<LentNames>,
    /// The containers holding, anywhere in their entity tree, an abbreviation
    /// marked `[<Extension>]` or `[<AutoOpen>]` (at any accessibility): its
    /// namespace and each enclosing module's path. Each brings its target's
    /// extensions wherever the container is opened.
    abbreviation_lenders: HashSet<Vec<String>>,
    /// The modules of F# assemblies, at every accessibility. An `open` finds these
    /// and [`Self::namespaces`], and no type.
    modules: HashSet<Vec<String>>,
    /// The types and modules that the projection does not show as F# reads them, by
    /// what they are directly in. It shows nothing of an abbreviation that is not
    /// public, or that is of a unit of measure, as neither is in the metadata, nor of
    /// what the reader drops. And it shows a type with a unit among its parameters
    /// with fewer, as the metadata does not count that, and one whose name in the
    /// metadata spells another number of them with as many as it has.
    misread_types: LeftOut,
    /// Those of them that F# or the projection gives type parameters. The others are
    /// in [`Self::misread_types`], and one that has some by one count alone is in
    /// both.
    misread_generics: LeftOut,
    /// The union cases that are not public, by what F# reads them from: their
    /// union, and the namespace or the module that is directly in.
    hidden_cases: LeftOut,
    /// The names of members that F# and the projection disagree about, by the
    /// type or the module that has them ([`disagreements`]).
    disputed_members: LeftOut,
    /// Every assembly-level `[<assembly: AutoOpen("…")>]` path, whatever it
    /// names and whether or not name resolution opens it (a namespace another
    /// assembly also declares is contested, and not opened there): each is a
    /// container whose contents answer to short names in every file.
    auto_open_bases: Vec<Vec<String>>,
    /// Every member that may be an extension, by every name a call may spell
    /// it ([`borzoi_assembly::ExtensionRow`]).
    extensions: HashMap<String, Vec<ExtensionSite>>,
    /// Some input was synthetic: its entities, not an index, are the truth,
    /// so the extension query reads them ([`Self::extensions_from_entities`]).
    synthetic: bool,
    /// Some assembly's declarations are unknown.
    unknowable: bool,
}

/// Names F# may find where the projection does not show what it finds, by the
/// paths of what holds them. Both are canonical.
#[derive(Debug, Clone, Default)]
struct LeftOut {
    names: HashSet<String>,
    by_holder: HashMap<Vec<String>, HashSet<String>>,
}

impl LeftOut {
    fn add(&mut self, name: &str, holder: &[String]) {
        self.names.insert(name.to_string());
        let held = self.by_holder.entry(holder.to_vec()).or_default();
        held.insert(name.to_string());
    }

    fn held_by(&self, holder: &[String]) -> Option<&HashSet<String>> {
        self.by_holder.get(&canonical_path(holder))
    }

    fn holds(&self, name: &str, holder: impl FnOnce() -> Vec<String>) -> bool {
        let name = canonical(name);
        // Most names are in nothing, and a path costs more to make.
        self.names.contains(name)
            && self
                .held_by(&holder())
                .is_some_and(|held| held.contains(name))
    }
}

/// The projected `roots` and all that is nested in them, by their namespaces and
/// the names their enclosers and they have in the metadata.
fn by_metadata_path(roots: &[Entity]) -> HashMap<Vec<&str>, &Entity> {
    let mut found = HashMap::default();
    let mut open: Vec<(Vec<&str>, &Entity)> = roots
        .iter()
        .map(|root| (root.namespace.iter().map(String::as_str).collect(), root))
        .collect();
    while let Some((mut path, entity)) = open.pop() {
        let compiled = entity
            .metadata_name
            .as_ref()
            .or(entity.marker_compiled_name.as_ref());
        path.push(compiled.unwrap_or(&entity.name));
        open.extend(entity.nested_types.iter().map(|e| (path.clone(), e)));
        found.insert(path, entity);
    }
    found
}

/// The names of members that `row`, which is what F# reads, and its projection
/// `entity` disagree about: those F# finds in it and the projection does not show,
/// and those the projection shows as public and F# does not find. (What is not
/// public and in `entity` alone, a signature file may hide: nobody sees it.)
fn disagreements<'a>(row: &'a PickledEntityRow, entity: &'a Entity) -> Vec<&'a str> {
    let found: HashSet<&str> = row.members.iter().map(String::as_str).collect();
    let shown: HashSet<&str> = entity.members.iter().map(member_name).collect();
    let public = entity.members.iter().filter(|m| member_is_public(m));
    found
        .difference(&shown)
        .copied()
        .chain(public.map(member_name).filter(|name| !found.contains(name)))
        .collect()
}

/// Where one possible extension is declared.
#[derive(Debug, Clone)]
struct ExtensionSite {
    /// The declaring entity's namespace, canonical.
    namespace: Vec<String>,
    /// The namespace followed by the declaring entity and its enclosers.
    container: Vec<String>,
    /// `Some(true)` for an instance extension, `Some(false)` for a static
    /// one, `None` when either.
    instance: Option<bool>,
}

/// The accessor spellings an F# property or event compiles to.
pub(super) const ACCESSOR_PREFIXES: [&str; 4] = ["get_", "set_", "add_", "remove_"];

/// `name` in the set's canonical spelling.
pub(super) fn canonical(name: &str) -> &str {
    let bare = name.split('`').next().unwrap_or(name);
    match bare.strip_suffix("Module") {
        Some(stem) if !stem.is_empty() => stem,
        _ => bare,
    }
}

/// The number of type parameters in a type's logical name, by which F# finds it in
/// a type annotation. A unit of measure counts for an abbreviation there, and not
/// for another type, whose metadata has as many as its name says.
fn arity_in_name(logical_name: &str) -> usize {
    let arity = logical_name.rsplit_once('`').map(|(_, arity)| arity);
    arity.and_then(|arity| arity.parse().ok()).unwrap_or(0)
}

fn canonical_path(path: &[String]) -> Vec<String> {
    path.iter().map(|s| canonical(s).to_string()).collect()
}

impl ExistenceSet {
    /// Add one assembly's contribution, whose projection is `roots`.
    pub(crate) fn add(&mut self, input: &ExistenceInput, roots: &[Entity]) {
        self.lent = OnceLock::new();
        match input {
            ExistenceInput::Read(index) => self.add_index(index, roots),
            ExistenceInput::Unread => self.unknowable = true,
            ExistenceInput::Synthetic => {
                self.synthetic = true;
                for root in roots {
                    let namespace = canonical_path(&root.namespace);
                    self.add_namespace(&namespace);
                    self.add_entity(&namespace, &namespace, root);
                }
            }
        }
    }

    /// Record that some assembly's declarations are unknown.
    pub(crate) fn mark_unknowable(&mut self) {
        self.unknowable = true;
    }

    /// Record an assembly-level auto-open path (FSharp.Core's implicit
    /// `Microsoft` included).
    pub(crate) fn add_auto_open_base(&mut self, path: Vec<String>) {
        self.lent = OnceLock::new();
        if !self.auto_open_bases.contains(&path) {
            self.auto_open_bases.push(path);
        }
    }

    /// Every assembly-level auto-open path ([`Self::add_auto_open_base`]).
    pub(crate) fn auto_open_bases(&self) -> &[Vec<String>] {
        &self.auto_open_bases
    }

    fn add_namespace(&mut self, namespace: &[String]) {
        // Longest first, as in [`Self::add_path`].
        for k in (0..=namespace.len()).rev() {
            if !self.namespaces.insert(namespace[..k].to_vec()) {
                break;
            }
        }
    }

    fn add_prefixes(&mut self, path: &[String]) {
        // Longest first: every prefix of a held path is held, so the first
        // one already present ends the walk, and a wide tree costs one insert
        // per new prefix rather than one per prefix per path.
        for k in (0..=path.len()).rev() {
            if !self.prefixes.insert(path[..k].to_vec()) {
                break;
            }
        }
    }

    /// Add the path of an entity, and what it lends.
    fn add_entity_path(&mut self, path: Vec<String>, lends: Option<Lends>) {
        self.add_prefixes(&path);
        if let Some(lends) = lends {
            let most = self.lenders.entry(path.clone()).or_insert(lends);
            *most = lends.max(*most);
        }
        self.entities.insert(path);
    }

    fn add_index(&mut self, index: &ExistenceIndex, roots: &[Entity]) {
        for row in &index.extensions {
            let namespace = canonical_path(&row.namespace);
            let mut container = namespace.clone();
            container.extend(row.enclosing.iter().map(|s| canonical(s).to_string()));
            for name in &row.names {
                self.extensions
                    .entry(name.clone())
                    .or_default()
                    .push(ExtensionSite {
                        namespace: namespace.clone(),
                        container: container.clone(),
                        instance: row.instance,
                    });
            }
        }
        for row in &index.il {
            let mut path = canonical_path(&row.namespace);
            self.add_namespace(&path);
            path.extend(row.enclosing.iter().map(|s| canonical(s).to_string()));
            path.push(canonical(&row.name).to_string());
            let lends = row.auto_open || row.unreadable_attribute;
            self.add_entity_path(path, lends.then_some(Lends::Children));
        }
        match &index.pickle {
            PickleLayer::NotFSharp => {
                for root in roots {
                    self.add_misnamed(root, &canonical_path(&root.namespace), 0);
                }
            }
            PickleLayer::Unreadable(_) => self.unknowable = true,
            PickleLayer::Read(rows) => {
                let projected = by_metadata_path(roots);
                for row in rows {
                    let namespace = canonical_path(&row.namespace);
                    if row.kind == PickledEntityKind::Namespace {
                        let mut path = namespace;
                        path.push(canonical(&row.logical_name).to_string());
                        self.add_namespace(&path);
                        self.add_prefixes(&path);
                        continue;
                    }
                    self.add_namespace(&namespace);
                    let abbreviation = row.kind == PickledEntityKind::Abbreviation;
                    let lends = Lends::of(row.auto_open, abbreviation);
                    let mut parent = namespace;
                    let namespace_len = parent.len();
                    parent.extend(row.enclosing.iter().map(|s| canonical(s).to_string()));
                    if abbreviation && (row.extension || row.auto_open) {
                        for k in namespace_len..=parent.len() {
                            self.abbreviation_lenders.insert(parent[..k].to_vec());
                        }
                    }
                    let metadata_path = row.namespace.iter().chain(&row.enclosing);
                    let metadata_path: Vec<&str> = metadata_path
                        .chain([&row.compiled_name])
                        .map(String::as_str)
                        .collect();
                    let entity = projected.get(&metadata_path);
                    let disputed = entity.map(|entity| disagreements(row, entity));
                    let mut spellings = vec![canonical(&row.logical_name).to_string()];
                    let compiled = canonical(&row.compiled_name).to_string();
                    if !spellings.contains(&compiled) {
                        spellings.push(compiled);
                    }
                    for name in spellings {
                        let mut path = parent.clone();
                        path.push(name.clone());
                        let shown_arity = entity.map(|e| e.generic_parameters.len());
                        if shown_arity != Some(row.arity) {
                            for arity in [row.arity, arity_in_name(&row.logical_name)] {
                                self.misread_at(arity > 0).add(&name, &parent);
                            }
                        }
                        if row.kind == PickledEntityKind::Module {
                            self.modules.insert(path.clone());
                        }
                        for member in disputed.iter().flatten() {
                            self.disputed_members.add(canonical(member), &path);
                        }
                        for case in row.hidden_cases.iter().map(|case| canonical(case)) {
                            self.hidden_cases.add(case, &parent);
                            self.hidden_cases.add(case, &path);
                        }
                        self.add_entity_path(path, lends);
                    }
                }
            }
        }
    }

    /// Record `entity`, directly inside `parent`, as misread if its name in the
    /// metadata spells another number of type parameters than it has beyond its
    /// encloser's, which are `inherited` of its own; and so for each nested in it. No
    /// type that C# source declares is so named. F# finds a type by the number in its
    /// name.
    fn add_misnamed(&mut self, entity: &Entity, parent: &[String], inherited: usize) {
        let parameters = entity.generic_parameters.len();
        let spelled = entity.metadata_arity_suffix();
        if spelled.map(|own| own + inherited) != Some(parameters) {
            for generic in [false, true] {
                self.misread_at(generic)
                    .add(canonical(&entity.name), parent);
            }
        }
        if !entity.nested_types.is_empty() {
            let path = [parent, &[canonical(&entity.name).to_string()]].concat();
            for nested in &entity.nested_types {
                self.add_misnamed(nested, &path, parameters);
            }
        }
    }

    /// Add `entity`, directly inside `parent`, whose top-level ancestor's
    /// namespace is `namespace` (a nested entity's own is empty).
    fn add_entity(&mut self, namespace: &[String], parent: &[String], entity: &Entity) {
        let abbreviation = entity.kind == EntityKind::Abbreviation;
        if abbreviation && (entity.is_extension_container || entity.is_auto_open) {
            for k in namespace.len()..=parent.len() {
                self.abbreviation_lenders.insert(parent[..k].to_vec());
            }
        }
        // One walk per distinct spelling: a module's metadata and source
        // names (`MModule`, `M`) are one canonical name.
        let mut spellings = vec![canonical(&entity.name).to_string()];
        if let Some(source) = &entity.source_name {
            let source = canonical(source).to_string();
            if !spellings.contains(&source) {
                spellings.push(source);
            }
        }
        let lends = Lends::of(entity.is_auto_open, abbreviation);
        for name in spellings {
            let mut path = parent.to_vec();
            path.push(name);
            if entity.kind == EntityKind::Module {
                self.modules.insert(path.clone());
            }
            self.add_entity_path(path.clone(), lends);
            for nested in &entity.nested_types {
                self.add_entity(namespace, &path, nested);
            }
        }
    }

    /// Whether the assemblies hold nothing, of any accessibility, at or under
    /// `path`: no namespace at or under it, and no entity whose path it is or
    /// begins. Nothing at `path` means nothing at any extension of it.
    pub(crate) fn holds_nothing_at(&self, path: &[String]) -> bool {
        !self.unknowable && !self.prefixes.contains(&canonical_path(path))
    }

    /// Whether no entity, of any accessibility, sits at any split of `path`:
    /// every prefix of it the assemblies hold is a namespace.
    pub(crate) fn names_namespaces_only(&self, path: &[String]) -> bool {
        let path = canonical_path(path);
        !self.unknowable && (1..=path.len()).all(|k| !self.entities.contains(&path[..k]))
    }

    /// Whether `path` may be a namespace that some assembly declares something
    /// in, or below, at any accessibility.
    pub(crate) fn may_name_a_namespace(&self, path: &[String]) -> bool {
        self.unknowable || self.namespaces.contains(&canonical_path(path))
    }

    /// Whether `path` may be an F# module that some assembly declares, at any
    /// accessibility.
    pub(crate) fn may_name_a_module(&self, path: &[String]) -> bool {
        self.unknowable || self.modules.contains(&canonical_path(path))
    }

    fn misread_at(&mut self, generic: bool) -> &mut LeftOut {
        match generic {
            true => &mut self.misread_generics,
            false => &mut self.misread_types,
        }
    }

    /// The names of what F# may find in the namespace, the module or the type
    /// `path` where the projection does not show what it finds, as far as the
    /// assemblies' declarations are known.
    pub(crate) fn left_out_of(&self, path: &[String]) -> impl Iterator<Item = &String> {
        [
            &self.misread_types,
            &self.misread_generics,
            &self.hidden_cases,
            &self.disputed_members,
        ]
        .into_iter()
        .filter_map(|left_out| left_out.held_by(path))
        .flatten()
    }

    /// Whether a type or a module called `name` that the projection does not show as
    /// F# reads it may be directly in the namespace or the module `path` names, one
    /// with type parameters if `generic` and otherwise one without.
    pub(crate) fn may_hold_a_misread_type(
        &self,
        name: &str,
        generic: bool,
        path: impl FnOnce() -> Vec<String>,
    ) -> bool {
        let misread = match generic {
            true => &self.misread_generics,
            false => &self.misread_types,
        };
        self.unknowable || misread.holds(name, path)
    }

    /// Whether F# may find a member called `name` in the type or the module `path`
    /// names where the projection shows none, or the other way about.
    pub(crate) fn may_dispute_a_member(
        &self,
        name: &str,
        path: impl FnOnce() -> Vec<String>,
    ) -> bool {
        self.unknowable || self.disputed_members.holds(name, path)
    }

    /// Whether F# may read a union case called `name` that is not public from the
    /// union, the module or the namespace `path` names. It reads one whoever asks,
    /// and then says that it is not accessible.
    pub(crate) fn may_hold_a_hidden_case(
        &self,
        name: &str,
        path: impl FnOnce() -> Vec<String>,
    ) -> bool {
        self.unknowable || self.hidden_cases.holds(name, path)
    }

    /// Whether opening `path` may lend `name` as a short name through an
    /// `[<AutoOpen>]` chain, whatever the chain's accessibility: a child
    /// answering to `name` of an auto-open entity directly inside `path`, or
    /// (transitively) inside such an entity; or an auto-open abbreviation
    /// anywhere on such a chain, whose target may hold anything.
    pub(crate) fn lends_a_short_name_under(&self, path: &[String], name: &str) -> bool {
        if self.unknowable {
            return true;
        }
        let path = canonical_path(path);
        let lent = self.lent_names();
        lent.of_any.contains(&path)
            || lent
                .by_container
                .get(&path)
                .is_some_and(|names| names.contains(canonical(name)))
    }

    /// Whether a path that starts with `head` may lead anywhere from one of
    /// [`Self::auto_open_bases`]: something called `head` is directly in it, or it
    /// lends one.
    pub(crate) fn auto_open_bases_lead_to(&self, head: &str) -> bool {
        let lent = self.lent_names();
        self.unknowable || lent.a_base_lends_any || lent.under_the_bases.contains(canonical(head))
    }

    /// The containers whose `open` brings what is directly in the entity at `path`
    /// under its short name: the one that entity is in, if it lends anything, and
    /// so on outwards.
    fn lent_to<'a>(&'a self, path: &'a [String]) -> impl Iterator<Item = &'a [String]> {
        let mut at = path;
        std::iter::from_fn(move || {
            self.lenders.get(at)?;
            let (_, within) = at.split_last()?;
            at = within;
            Some(within)
        })
    }

    fn lent_names(&self) -> &LentNames {
        self.lent.get_or_init(|| {
            let mut lent = LentNames::default();
            for entity in &self.entities {
                let Some((name, within)) = entity.split_last() else {
                    continue;
                };
                for container in self.lent_to(within) {
                    let names = lent.by_container.entry(container.to_vec());
                    names.or_default().insert(name.clone());
                }
            }
            for (path, lends) in &self.lenders {
                if *lends == Lends::Anything {
                    let containers = self.lent_to(path).map(<[String]>::to_vec);
                    lent.of_any.extend(containers);
                }
            }
            let bases: HashSet<Vec<String>> = self
                .auto_open_bases
                .iter()
                .map(|base| canonical_path(base))
                .collect();
            for base in &bases {
                lent.a_base_lends_any |= lent.of_any.contains(base);
                let names = lent.by_container.get(base).into_iter().flatten();
                lent.under_the_bases.extend(names.cloned());
            }
            for path in &self.prefixes {
                if let Some((name, within)) = path.split_last()
                    && bases.contains(within)
                {
                    lent.under_the_bases.insert(name.clone());
                }
            }
            lent
        })
    }

    /// Whether some input was synthetic, so that its entities answer the
    /// extension query rather than the index.
    pub(crate) fn extensions_from_entities(&self) -> bool {
        self.synthetic
    }

    /// Whether a member that may be an extension of `name` (`is_static`: for
    /// a type-qualified call) is declared anywhere in one of `containers`'
    /// entity trees: a namespace's whole tree, or a module path's subtree.
    /// `name` is also read in each accessor spelling, and without one, since
    /// a call may reach a property or event by either.
    pub(crate) fn extension_named<'c>(
        &self,
        containers: impl IntoIterator<Item = &'c [String]>,
        name: &str,
        is_static: bool,
    ) -> bool {
        if self.unknowable {
            return true;
        }
        let sites = self.sites(name, is_static);
        if sites.is_empty() {
            return false;
        }
        containers.into_iter().any(|container| {
            let container = canonical_path(container);
            sites.iter().any(|site| {
                site.namespace == container
                    || (container.len() > site.namespace.len()
                        && site.container.starts_with(&container))
            })
        })
    }

    /// The declarations of every member that may be an extension of `name`
    /// (`is_static`: for a type-qualified call), read in each accessor
    /// spelling and without one.
    fn sites(&self, name: &str, is_static: bool) -> Vec<&ExtensionSite> {
        let bare = ACCESSOR_PREFIXES
            .iter()
            .find_map(|p| name.strip_prefix(p))
            .unwrap_or(name);
        let mut spellings = vec![name.to_string(), bare.to_string()];
        spellings.extend(ACCESSOR_PREFIXES.iter().map(|p| format!("{p}{bare}")));
        spellings.sort();
        spellings.dedup();
        spellings
            .iter()
            .filter_map(|s| self.extensions.get(s))
            .flatten()
            .filter(|site| site.instance.is_none_or(|instance| instance != is_static))
            .collect()
    }

    /// Whether any referenced assembly may declare an extension of `name`
    /// anywhere: the universe an `open` the gate cannot enumerate draws from.
    /// When it holds none, no `open` can bring one, enumerated or not. An
    /// unknowable or synthetic set, or any abbreviation marked
    /// `[<Extension>]` or `[<AutoOpen>]` (whose target the index does not
    /// record), may hold every name.
    pub(crate) fn extension_named_anywhere(&self, name: &str, is_static: bool) -> bool {
        self.unknowable
            || self.synthetic
            || !self.abbreviation_lenders.is_empty()
            || !self.sites(name, is_static).is_empty()
    }

    /// Whether the container at `namespace` (a namespace, or a module's path)
    /// holds, anywhere in its entity tree, an abbreviation marked
    /// `[<Extension>]` or `[<AutoOpen>]` at any accessibility, which brings
    /// its target's extensions into scope wherever the container is opened.
    pub(crate) fn lends_extensions_through_an_abbreviation(&self, namespace: &[String]) -> bool {
        self.unknowable
            || self
                .abbreviation_lenders
                .contains(&canonical_path(namespace))
    }
}

#[cfg(test)]
mod tests {
    use super::{ExistenceInput, ExistenceSet};
    use crate::assembly_env::from_views_tests::{module_entity, type_parameter};
    use borzoi_assembly::{
        Access, Entity, ExistenceIndex, IlTypeRow, IlVisibility, Member, PickleLayer,
        PickledEntityKind, PickledEntityRow,
    };
    use proptest::bool::weighted;
    use proptest::prelude::*;
    use proptest::sample::select;

    fn segs(path: &str) -> Vec<String> {
        path.split('.').map(str::to_owned).collect()
    }

    fn il(namespace: &str, enclosing: &[&str], name: &str, auto_open: bool) -> IlTypeRow {
        IlTypeRow {
            namespace: segs(namespace),
            enclosing: enclosing.iter().map(|s| (*s).to_string()).collect(),
            name: name.to_string(),
            visibility: IlVisibility::NotPublic,
            auto_open,
            extension: false,
            unreadable_attribute: false,
        }
    }

    fn pickled(namespace: &str, name: &str, kind: PickledEntityKind) -> PickledEntityRow {
        PickledEntityRow {
            namespace: segs(namespace),
            enclosing: Vec::new(),
            logical_name: name.to_string(),
            compiled_name: name.to_string(),
            kind,
            public: false,
            auto_open: false,
            extension: false,
            hidden_cases: Vec::new(),
            members: Vec::new(),
            arity: 0,
        }
    }

    /// `A.M` (internal) holds an auto-open `Inner` holding `Hidden`, `A.N`
    /// holds only an internal type, and `B` holds only an internal
    /// `[<Extension>]` abbreviation.
    fn set(inner_auto_open: bool) -> ExistenceSet {
        let mut alias = pickled("B", "Alias", PickledEntityKind::Abbreviation);
        alias.extension = true;
        let mut nested = pickled("D", "Nested", PickledEntityKind::Abbreviation);
        nested.enclosing = vec!["MModule".to_string()];
        nested.auto_open = true;
        let index = ExistenceIndex {
            il: vec![
                il("A", &[], "MModule", false),
                il("A", &["MModule"], "Inner", inner_auto_open),
                il("A", &["MModule", "Inner"], "Hidden", false),
                il("A.N", &[], "Only`1", false),
            ],
            pickle: PickleLayer::Read(vec![
                pickled("", "B", PickledEntityKind::Namespace),
                alias,
                nested,
            ]),
            extensions: Vec::new(),
        };
        let mut set = ExistenceSet::default();
        set.add(&ExistenceInput::Read(index), &[]);
        set
    }

    #[test]
    fn the_set_reads_what_a_path_reaches_whatever_its_accessibility() {
        let whole = set(true);
        for (path, nothing) in [
            ("A", false),
            ("A.M", false),
            ("A.MModule", false),
            ("A.M.Inner.Hidden", false),
            ("A.N", false),
            ("A.N.Only", false),
            ("B", false),
            ("B.Alias", false),
            ("A.M.X", true),
            ("A.N.X", true),
            ("C", true),
        ] {
            assert_eq!(whole.holds_nothing_at(&segs(path)), nothing, "{path}");
        }
        assert!(whole.names_namespaces_only(&segs("A.N")));
        assert!(!whole.names_namespaces_only(&segs("A.M.Inner")));
        assert!(whole.lends_a_short_name_under(&segs("A.M"), "Hidden"));
        assert!(!whole.lends_a_short_name_under(&segs("A.M"), "Inner"));
        assert!(!whole.lends_a_short_name_under(&segs("A"), "Hidden"));
        assert!(!set(false).lends_a_short_name_under(&segs("A.M"), "Hidden"));
        assert!(whole.lends_extensions_through_an_abbreviation(&segs("B")));
        assert!(whole.lends_extensions_through_an_abbreviation(&segs("D.M")));
        assert!(whole.lends_extensions_through_an_abbreviation(&segs("D")));
        assert!(!whole.lends_extensions_through_an_abbreviation(&segs("A")));
    }

    /// A synthetic module `N.MModule` (source name `M`) holding a marked
    /// abbreviation: the abbreviation lends at `N` and `N.M`, not at the
    /// root, and the module's two spellings are walked once.
    #[test]
    fn a_synthetic_nested_abbreviation_lends_at_its_own_containers() {
        use crate::assembly_env::from_views_tests::module_entity;
        use borzoi_assembly::EntityKind;

        let mut alias = module_entity("Lib", &[], "Alias");
        alias.kind = EntityKind::Abbreviation;
        alias.is_extension_container = true;
        // A chain of modules each spelled twice alike, ending at the alias: were the
        // two spellings walked separately, the walk would not end.
        let mut inner = alias;
        for depth in (0..48).rev() {
            let mut m = module_entity("Lib", &[], &format!("L{depth}Module"));
            m.source_name = Some(format!("L{depth}"));
            m.nested_types = vec![inner];
            inner = m;
        }
        let mut top = module_entity("Lib", &["N"], "MModule");
        top.source_name = Some("M".to_string());
        top.nested_types = vec![inner];
        let mut set = ExistenceSet::default();
        set.add(&ExistenceInput::Synthetic, &[top]);
        assert!(set.lends_extensions_through_an_abbreviation(&segs("N")));
        assert!(set.lends_extensions_through_an_abbreviation(&segs("N.M")));
        assert!(!set.lends_extensions_through_an_abbreviation(&[]));
        assert!(!set.lends_extensions_through_an_abbreviation(&segs("Other")));
    }

    /// F# calls `Prop` what the metadata calls `Alias`, and a signature file keeps
    /// `Hidden` from it.
    #[test]
    fn a_member_is_in_dispute_where_one_side_alone_has_the_name() {
        use crate::assembly_env::from_views_tests::{module_entity, static_int_prop};

        let mut hidden = static_int_prop("Hidden");
        if let Member::Property(property) = &mut hidden {
            property.access = Access::Internal;
        }
        let mut shown = module_entity("Lib", &["A"], "Widget");
        shown.members = vec![static_int_prop("Both"), static_int_prop("Alias"), hidden];
        let mut row = pickled("A", "Widget", PickledEntityKind::Type);
        row.members = vec!["Both".to_string(), "Prop".to_string()];
        let index = ExistenceIndex {
            il: Vec::new(),
            pickle: PickleLayer::Read(vec![row]),
            extensions: Vec::new(),
        };
        let mut set = ExistenceSet::default();
        set.add(&ExistenceInput::Read(index), &[shown]);
        for (name, disputed) in [
            ("Both", false),
            ("Prop", true),
            ("Alias", true),
            ("Hidden", false),
            ("Neither", false),
        ] {
            let answer = set.may_dispute_a_member(name, || segs("A.Widget"));
            assert_eq!(answer, disputed, "{name}");
        }
    }

    /// `Erased` and `DroppedErased` have a unit of measure that the metadata does
    /// not count, and of the last three nothing is shown.
    #[test]
    fn a_type_is_misread_at_each_arity_that_either_side_gives_it() {
        use crate::assembly_env::from_views_tests::module_entity;

        let of_arity = |name: &str, arity: usize| PickledEntityRow {
            arity,
            ..pickled("A", name, PickledEntityKind::Type)
        };
        let index = ExistenceIndex {
            il: Vec::new(),
            pickle: PickleLayer::Read(vec![
                of_arity("Alike", 0),
                of_arity("Erased", 1),
                of_arity("Dropped", 0),
                of_arity("DroppedGeneric`2", 2),
                of_arity("DroppedErased", 1),
            ]),
            extensions: Vec::new(),
        };
        let shown = ["Alike", "Erased"].map(|name| module_entity("Lib", &["A"], name));
        let mut set = ExistenceSet::default();
        set.add(&ExistenceInput::Read(index), &shown);
        for (name, plain, generic) in [
            ("Alike", false, false),
            ("Erased", true, true),
            ("Dropped", true, false),
            ("DroppedGeneric", false, true),
            ("DroppedErased", true, true),
            ("Neither", false, false),
        ] {
            let at = |generic| set.may_hold_a_misread_type(name, generic, || segs("A"));
            assert_eq!((at(false), at(true)), (plain, generic), "{name}");
        }
    }

    #[test]
    fn a_path_is_told_for_a_namespace_or_a_module() {
        let mut nested = pickled("A", "Inner", PickledEntityKind::Module);
        nested.enclosing = vec!["MModule".to_string()];
        let index = ExistenceIndex {
            il: vec![il("N.P", &[], "Only", false)],
            pickle: PickleLayer::Read(vec![
                pickled("A", "MModule", PickledEntityKind::Module),
                nested,
                pickled("A", "T", PickledEntityKind::Type),
            ]),
            extensions: Vec::new(),
        };
        let mut set = ExistenceSet::default();
        set.add(&ExistenceInput::Read(index), &[]);
        for (path, namespace, module) in [
            ("A", true, false),
            ("A.M", false, true),
            ("A.M.Inner", false, true),
            ("A.T", false, false),
            ("N", true, false),
            ("N.P", true, false),
            ("N.P.Only", false, false),
            ("Neither", false, false),
        ] {
            let path = segs(path);
            let answer = (
                set.may_name_a_namespace(&path),
                set.may_name_a_module(&path),
            );
            assert_eq!(answer, (namespace, module), "{path:?}");
        }
    }

    /// An entity's path, whether it is `[<AutoOpen>]`, and whether an abbreviation.
    type Marked = (Vec<&'static str>, bool, bool);

    /// [`ExistenceSet::lends_a_short_name_under`] as its doc states it, following
    /// every chain.
    fn reference_lends(entities: &[Marked], within: &[&str], name: &str) -> bool {
        let is_directly_in = |at: &[&str], container: &[&str]| {
            at.len() == container.len() + 1 && at.starts_with(container)
        };
        entities.iter().any(|(lender, auto_open, abbreviation)| {
            let mut lent = entities.iter().filter(|(e, ..)| is_directly_in(e, lender));
            *auto_open
                && is_directly_in(lender, within)
                && (*abbreviation
                    || lent.any(|(e, ..)| e.last() == Some(&name))
                    || reference_lends(entities, lender, name))
        })
    }

    proptest! {
        /// Over small trees of entities, every container lends the names that the
        /// chains of `[<AutoOpen>]` entities in it reach, and the assembly-level
        /// auto-opens lead to those and to what is directly in one.
        #[test]
        fn a_container_lends_what_its_auto_open_chains_reach(
            entities in prop::collection::vec(
                (prop::collection::vec(select(&["A", "B", "C"][..]), 1..=4), any::<bool>(), weighted(0.15)),
                0..=12,
            ),
            bases in prop::collection::vec(
                prop::collection::vec(select(&["A", "B", "C"][..]), 0..=2), 0..=2),
        ) {
            let owned = |path: &[&str]| path.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
            let rows = entities.iter().map(|(path, auto_open, abbreviation)| {
                let kind = match abbreviation {
                    true => PickledEntityKind::Abbreviation,
                    false => PickledEntityKind::Type,
                };
                let (name, enclosing) = path.split_last().expect("a path has a name");
                PickledEntityRow {
                    namespace: Vec::new(),
                    enclosing: owned(enclosing),
                    auto_open: *auto_open,
                    ..pickled("", name, kind)
                }
            });
            let index = ExistenceIndex {
                il: Vec::new(),
                pickle: PickleLayer::Read(rows.collect()),
                extensions: Vec::new(),
            };
            let mut set = ExistenceSet::default();
            set.add(&ExistenceInput::Read(index), &[]);
            for base in &bases {
                set.add_auto_open_base(owned(base));
            }
            let containers = entities.iter().flat_map(|(path, ..)| (0..=path.len()).map(|k| &path[..k]));
            for name in ["A", "B", "C"] {
                for container in containers.clone() {
                    prop_assert_eq!(
                        set.lends_a_short_name_under(&owned(container), name),
                        reference_lends(&entities, container, name),
                        "{:?} under {:?}", name, container
                    );
                }
                let is_directly_in = |base: &[&str]| {
                    entities.iter().any(|(e, ..)| e.starts_with(base) && e.get(base.len()) == Some(&name))
                };
                let leads_to = |base: &Vec<&str>| is_directly_in(base) || reference_lends(&entities, base, name);
                prop_assert_eq!(set.auto_open_bases_lead_to(name), bases.iter().any(leads_to), "{}", name);
            }
        }
    }

    /// F# finds a type that C# did not write by the number of type parameters its name
    /// spells, whatever it has, and the walk by what it has. So either may be another's
    /// where the two differ, and a nested type has its encloser's too.
    #[test]
    fn a_type_is_misread_whose_name_spells_other_parameters_than_it_has() {
        let entity = |name: &str, parameters: usize, nested: Vec<Entity>| Entity {
            metadata_name: Some(name.to_string()),
            generic_parameters: (0..parameters).map(type_parameter).collect(),
            nested_types: nested,
            ..module_entity("Lib", &["Ns"], name.split('`').next().expect("a name"))
        };
        let namespace = || vec!["Ns".to_string()];
        for (name, parameters, is_misread) in [
            ("Held", 0, false),
            ("Held`1", 1, false),
            ("Held`12", 12, false),
            ("Held", 1, true),
            ("Held`1", 0, true),
            ("Held`2", 1, true),
            ("Held`0", 0, true),
            ("Held`01", 1, true),
        ] {
            let index = || {
                ExistenceInput::Read(ExistenceIndex {
                    il: Vec::new(),
                    pickle: PickleLayer::NotFSharp,
                    extensions: Vec::new(),
                })
            };
            let mut set = ExistenceSet::default();
            set.add(&index(), &[entity(name, parameters, Vec::new())]);
            // The same inside a type with two of its own.
            let encloser = entity("Outer`2", 2, vec![entity(name, parameters + 2, Vec::new())]);
            set.add(&index(), &[encloser]);
            let within = || vec!["Ns".to_string(), "Outer".to_string()];
            for generic in [false, true] {
                let misread = |holder: &dyn Fn() -> Vec<String>| {
                    set.may_hold_a_misread_type("Held", generic, holder)
                };
                assert_eq!(misread(&namespace), is_misread, "{name} of {parameters}");
                assert_eq!(
                    misread(&within),
                    is_misread,
                    "{name} of {parameters}, nested"
                );
                assert!(!set.may_hold_a_misread_type("Outer", generic, namespace));
            }
        }
    }

    #[test]
    fn an_unread_assembly_holds_anything() {
        let mut set = set(false);
        set.add(&ExistenceInput::Unread, &[]);
        assert!(set.may_name_a_namespace(&segs("C")));
        assert!(set.may_name_a_module(&segs("C")));
        assert!(!set.holds_nothing_at(&segs("C")));
        assert!(!set.names_namespaces_only(&segs("A.N")));
        assert!(set.lends_a_short_name_under(&segs("A"), "Anything"));
        assert!(set.lends_extensions_through_an_abbreviation(&segs("A")));
    }
}
