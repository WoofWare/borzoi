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

use crate::hash::{HashMap, HashSet};

use borzoi_assembly::{Entity, EntityKind, ExistenceIndex, PickleLayer, PickledEntityKind};

/// How much the assembly reader knows about declarations at every access level.
/// Public declarations alone can't rule out extensions that a friend assembly
/// can see.
#[derive(Debug, Clone)]
pub enum ExistenceInput {
    /// The index of declarations read from the assembly's metadata.
    Read(ExistenceIndex),
    /// No index was available. The assembly could declare additional names.
    Unread,
    /// Use the supplied declarations as the complete list. Only for hand-built
    /// test assemblies.
    Synthetic,
}

/// One entity directly inside a namespace or another entity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Child {
    /// The canonical name.
    name: String,
    /// Opening its container lends its own children short names: an
    /// `[<AutoOpen>]` module, or an entity with an attribute whose owner is
    /// unreadable (which may be that marker).
    lends_children: bool,
    /// Opening its container may lend any short name: an `[<AutoOpen>]`
    /// abbreviation, whose target the index does not record.
    lends_anything: bool,
}

/// Everything the referenced assemblies declare, at every accessibility, as
/// the extension gate's existence questions read it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExistenceSet {
    /// Every prefix of every namespace and of every entity's path.
    prefixes: HashSet<Vec<String>>,
    /// Every entity's path (namespace, enclosing entities, name).
    entities: HashSet<Vec<String>>,
    /// The entities directly inside each namespace or entity path.
    children: HashMap<Vec<String>, Vec<Child>>,
    /// The containers holding, anywhere in their entity tree, an abbreviation
    /// marked `[<Extension>]` or `[<AutoOpen>]` (at any accessibility): its
    /// namespace and each enclosing module's path. Each brings its target's
    /// extensions wherever the container is opened.
    abbreviation_lenders: HashSet<Vec<String>>,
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
    /// Some assembly may declare what isn't here. [`Self::unknowable`] is true as
    /// well then, but that can also be because we don't know which paths an
    /// assembly opens by itself.
    unread: bool,
    /// The F# names of the types that an assembly's index lists and its projection
    /// lacks, such as an abbreviation that isn't public. Without their number of
    /// type parameters.
    unprojected_types: HashSet<String>,
    /// Some assembly may have types that not even its index lists
    /// ([`ExistenceIndex::may_have_unlisted_types`]).
    unlisted_types: bool,
    /// For each F# assembly whose signature data we read (and each synthetic
    /// one), the modules it declares and the names it mentions. Used by
    /// [`Self::a_module_may_take_the_path`].
    module_owners: Vec<ModuleOwner>,
    /// For the last segment of each namespace, in the canonical spelling, the
    /// [keys](name_key) of the types and namespaces directly in it. Used by
    /// [`Self::a_read_library_may_have`].
    namespace_members: HashMap<String, HashSet<String>>,
}

/// One assembly's modules and names, for
/// [`ExistenceSet::a_module_may_take_the_path`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ModuleOwner {
    /// Every name that source could use for a module the assembly declares,
    /// at any depth and any accessibility ([`module_spellings`]).
    modules: HashSet<String>,
    /// Every segment of the namespaces that the assembly declares in.
    namespaces: HashSet<String>,
    /// Every name the assembly mentions: its signature data's string table
    /// (shared with the index), or, for a synthetic assembly, the names of
    /// its entities, members and union cases.
    strings: std::sync::Arc<[String]>,
    /// The pieces of [`Self::strings`], built the first time we're asked.
    pieces: Pieces,
    /// The [keys](name_key) of the names in [`Self::strings`], built the first
    /// time we're asked.
    names: Names,
}

/// The [keys](name_key) of the names that source could write for the entries of
/// a string table ([`written_names`]). Built when first asked for, and shared by
/// the clones of a set, like [`Pieces`].
#[derive(Debug, Clone, Default)]
struct Names(std::sync::Arc<std::sync::OnceLock<HashSet<Box<str>>>>);

impl PartialEq for Names {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Names {}

impl Names {
    /// Whether source could write `name` for one of `strings`. It can say yes
    /// where it couldn't, for a name that differs in no more than what
    /// [`name_key`] cuts off.
    fn hold(&self, strings: &[String], name: &str) -> bool {
        let keys = self.0.get_or_init(|| {
            let names = strings.iter().flat_map(|entry| written_names(entry));
            names.map(|name| name_key(name).into()).collect()
        });
        keys.contains(name_key(name))
    }
}

/// Every run of one to four bytes in some string of a table, so that we can
/// tell that a name occurs in no string without reading the table
/// ([`Pieces::may_hold`]). Built when first asked for, and shared by the
/// clones of a set; two are equal whatever they hold, because they are made
/// from the strings beside them.
#[derive(Debug, Clone, Default)]
struct Pieces(std::sync::Arc<std::sync::OnceLock<HashSet<u64>>>);

impl PartialEq for Pieces {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Pieces {}

/// A run of one to four bytes as one number: the bytes, then the length
/// above them, so that runs of different lengths never meet.
fn piece(bytes: &[u8]) -> u64 {
    debug_assert!((1..=4).contains(&bytes.len()));
    let mut out = 0u64;
    for &b in bytes {
        out = (out << 8) | u64::from(b);
    }
    out | ((bytes.len() as u64) << 32)
}

impl Pieces {
    /// The pieces of `strings`, built on the first call.
    fn of(&self, strings: &[String]) -> &HashSet<u64> {
        self.0.get_or_init(|| {
            let mut out = HashSet::default();
            for s in strings {
                let b = s.as_bytes();
                for start in 0..b.len() {
                    for len in 1..=4.min(b.len() - start) {
                        out.insert(piece(&b[start..start + len]));
                    }
                }
            }
            out
        })
    }

    /// Whether one of `strings` may contain `name`. If this says no, none of
    /// them does: each run of up to four bytes in a name that a string
    /// contains is a run of that string. It can say yes when none does, if the
    /// name is longer than four bytes and its runs come from different places.
    /// It costs a few lookups per letter of the name, whatever the size of the
    /// table.
    fn may_hold(&self, strings: &[String], name: &str) -> bool {
        let b = name.as_bytes();
        let pieces = self.of(strings);
        if b.len() < 4 {
            return b.is_empty() || pieces.contains(&piece(b));
        }
        b.windows(4).all(|run| pieces.contains(&piece(run)))
    }
}

/// Where one possible extension is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtensionSite {
    /// The declaring entity's namespace, canonical.
    namespace: Vec<String>,
    /// The namespace followed by the declaring entity and its enclosers.
    container: Vec<String>,
    /// `Some(true)` for an instance extension, `Some(false)` for a static
    /// one, `None` when either.
    instance: Option<bool>,
    /// The type that an F# extension extends, canonical, if the signature says it.
    extends: Option<Vec<String>>,
}

/// A synthetic assembly's [`ModuleOwner`], while we add its entities.
#[derive(Default)]
struct SyntheticOwner {
    modules: HashSet<String>,
    strings: Vec<String>,
}

impl SyntheticOwner {
    /// `entity`, and everything under it.
    fn add_entity(&mut self, entity: &Entity) {
        if entity.kind == EntityKind::Module {
            self.modules.extend(module_spellings(&entity.name));
            if let Some(source) = &entity.source_name {
                self.modules.extend(module_spellings(source));
            }
        }
        self.strings.push(entity.name.clone());
        self.strings.extend(entity.source_name.clone());
        for member in &entity.members {
            self.strings.push(match member {
                borzoi_assembly::Member::Method(m) => {
                    m.source_name.clone().unwrap_or_else(|| m.name.clone())
                }
                borzoi_assembly::Member::Field(f) => f.name.clone(),
                borzoi_assembly::Member::Property(p) => p.name.clone(),
                borzoi_assembly::Member::Event(e) => e.name.clone(),
            });
            if let borzoi_assembly::Member::Method(m) = member {
                self.strings.push(m.name.clone());
            }
        }
        if let borzoi_assembly::UnionCases::Known(cases) = &entity.union_cases {
            self.strings.extend(cases.iter().map(|c| c.name.clone()));
        }
        for nested in &entity.nested_types {
            self.add_entity(nested);
        }
    }
}

/// The names that source could use for a module whose logical or compiled
/// name is `name`: the name itself, and the name without one `Module`
/// suffix. (F# adds that suffix for `[<CompilationRepresentation(ModuleSuffix)>]`,
/// or when a type has the module's name.) We look up a path's segment
/// exactly as the user wrote it.
fn module_spellings(name: &str) -> impl Iterator<Item = String> + '_ {
    std::iter::once(name.to_string()).chain(
        name.strip_suffix("Module")
            .filter(|stem| !stem.is_empty())
            .map(str::to_string),
    )
}

/// The accessor spellings an F# property or event compiles to.
const ACCESSOR_PREFIXES: [&str; 4] = ["get_", "set_", "add_", "remove_"];

/// The names that source could write for the entry `entry` of a signature's
/// string table, but for what [`name_key`] cuts off: the entry itself; each case
/// of an active pattern (`|Even|Odd|`); a property behind its accessor's prefix.
fn written_names(entry: &str) -> impl Iterator<Item = &str> {
    let cases = entry.split('|').filter(|_| entry.starts_with('|'));
    let properties = ACCESSOR_PREFIXES
        .iter()
        .filter_map(|prefix| entry.strip_prefix(prefix));
    std::iter::once(entry).chain(cases).chain(properties)
}

/// `name` without what a compiler may have added to it: a backtick and the
/// number of type parameters, and `Module` at the end. It loses every `Module`
/// there, unless nothing else is left, since a name can have one of its own.
pub(super) fn name_key(name: &str) -> &str {
    let mut key = name.split('`').next().unwrap_or(name);
    while let Some(shorter) = key.strip_suffix("Module").filter(|s| !s.is_empty()) {
        key = shorter;
    }
    key
}

/// An F# or metadata name without the number of type parameters at its end, and
/// that number.
fn name_and_arity(name: &str) -> (&str, usize) {
    let split = name.rsplit_once('`');
    match split.and_then(|(name, arity)| Some((name, arity.parse().ok()?))) {
        Some(parts) => parts,
        None => (name, 0),
    }
}

/// `name` without the one `Module` that F# adds to the name of some modules. The
/// signature has such a module by its longer name, and the projection by either.
fn without_module_suffix(name: &str) -> &str {
    let stem = name.strip_suffix("Module");
    stem.filter(|stem| !stem.is_empty()).unwrap_or(name)
}

/// `name` in the set's canonical spelling.
pub(super) fn canonical(name: &str) -> String {
    let bare = name.split('`').next().unwrap_or(name);
    match bare.strip_suffix("Module") {
        Some(stem) if !stem.is_empty() => stem.to_string(),
        _ => bare.to_string(),
    }
}

pub(super) fn canonical_path(path: &[String]) -> Vec<String> {
    path.iter().map(|s| canonical(s)).collect()
}

impl ExistenceSet {
    /// Add one assembly's contribution. `roots` is its projection.
    pub(crate) fn add(&mut self, input: &ExistenceInput, roots: &[Entity]) {
        match input {
            ExistenceInput::Read(index) => {
                self.add_index(index);
                self.add_unprojected_types(index, roots);
            }
            ExistenceInput::Unread => self.mark_unknowable(),
            ExistenceInput::Synthetic => {
                self.synthetic = true;
                let mut owner = SyntheticOwner::default();
                for root in roots {
                    let namespace = canonical_path(&root.namespace);
                    self.add_entity(&namespace, &namespace, root);
                    self.add_namespace_member(&namespace, &root.name);
                    owner.add_entity(root);
                }
                self.module_owners.push(ModuleOwner {
                    modules: owner.modules,
                    namespaces: roots.iter().flat_map(|r| r.namespace.clone()).collect(),
                    strings: owner.strings.into(),
                    pieces: Pieces::default(),
                    names: Names::default(),
                });
            }
        }
    }

    /// Record what `index` lists and `roots`, the same assembly's projection, lacks.
    fn add_unprojected_types(&mut self, index: &ExistenceIndex, roots: &[Entity]) {
        self.unlisted_types |= index.may_have_unlisted_types;
        // What a type is in, its name, and how many type parameters it has. Two
        // can have the same: a module in F# may have another name in .NET.
        type Declared<'a> = (Vec<&'a str>, &'a str, usize);
        fn listed<'a>(
            namespace: &'a [String],
            enclosing: &'a [String],
            name: &'a str,
        ) -> Declared<'a> {
            let (name, own) = name_and_arity(name);
            let around = enclosing.iter().map(|name| name_and_arity(name));
            let arity = own + around.clone().map(|(_, arity)| arity).sum::<usize>();
            let enclosing = around.map(|(name, _)| without_module_suffix(name));
            let namespace = namespace.iter().map(String::as_str);
            (namespace.chain(enclosing).collect(), name, arity)
        }
        fn take<'a>(
            within: &mut Vec<&'a str>,
            entity: &'a Entity,
            fsharp: bool,
            missing: &mut HashMap<Declared<'a>, usize>,
        ) {
            let source = entity.source_name.as_deref().filter(|_| fsharp);
            let name = source.unwrap_or(&entity.name);
            let declared = (within.clone(), name, entity.generic_parameters.len());
            if let Some(count) = missing.get_mut(&declared) {
                *count = count.saturating_sub(1);
            }
            within.push(without_module_suffix(name));
            for nested in &entity.nested_types {
                take(within, nested, fsharp, missing);
            }
            within.pop();
        }
        // F# goes by the signature alone if there is one.
        let fsharp = matches!(index.pickle, PickleLayer::Read { .. });
        let mut missing: HashMap<Declared<'_>, usize> = HashMap::default();
        match &index.pickle {
            PickleLayer::Read { rows, .. } => {
                for row in rows {
                    if !matches!(
                        row.kind,
                        PickledEntityKind::Module | PickledEntityKind::Namespace
                    ) {
                        let declared = listed(&row.namespace, &row.enclosing, &row.logical_name);
                        *missing.entry(declared).or_default() += 1;
                    }
                }
            }
            PickleLayer::NotFSharp | PickleLayer::Unreadable(_) => {
                for row in &index.il {
                    let declared = listed(&row.namespace, &row.enclosing, &row.name);
                    *missing.entry(declared).or_default() += 1;
                }
            }
        }
        for root in roots {
            let mut within = root.namespace.iter().map(String::as_str).collect();
            take(&mut within, root, fsharp, &mut missing);
        }
        let missing = missing.into_iter().filter(|(_, count)| *count > 0);
        self.unprojected_types
            .extend(missing.map(|((_, name, _), _)| name.to_string()));
    }

    /// Whether F# may have a type called `name`, as source writes it, that isn't in
    /// the projection. Past an assembly whose index we couldn't read, we go by its
    /// projection (#2460).
    pub(crate) fn a_type_may_be_unprojected(&self, name: &str) -> bool {
        self.unlisted_types || self.unprojected_types.contains(name_and_arity(name).0)
    }

    /// Record that some assembly's declarations are unknown.
    pub(crate) fn mark_unknowable(&mut self) {
        self.unknowable = true;
        self.unread = true;
    }

    /// Record that we don't know what some assembly opens by itself, though we
    /// have all that it declares.
    pub(crate) fn mark_auto_opens_unknowable(&mut self) {
        self.unknowable = true;
    }

    /// Record an assembly-level auto-open path (FSharp.Core's implicit
    /// `Microsoft` included).
    pub(crate) fn add_auto_open_base(&mut self, path: Vec<String>) {
        if !self.auto_open_bases.contains(&path) {
            self.auto_open_bases.push(path);
        }
    }

    /// Every assembly-level auto-open path ([`Self::add_auto_open_base`]).
    pub(crate) fn auto_open_bases(&self) -> &[Vec<String>] {
        &self.auto_open_bases
    }

    /// Whether a referenced F# assembly may declare a **module** that F# would
    /// use for the dotted path `path` instead of a type of the file (#1996).
    ///
    /// In an expression, F# looks for modules of the head's name before
    /// types of it (`ResolveExprLongIdentPrim`: `moduleSearch`, then
    /// `tyconSearch`). We can't always tell which modules are in scope
    /// (#2223), so we don't check scope at all. The answer is yes if, for any
    /// segment but the last, some assembly declares a module that source
    /// could call by that segment as written ([`module_spellings`]), at any
    /// depth and any accessibility, and that assembly's string table may
    /// contain the next segment's name ([`Pieces::may_hold`]). We look for it
    /// as part of an entry, because an active pattern is one entry
    /// (`|Even|Odd|`) and compiled names have prefixes. Now and then the answer
    /// is yes for a name that no entry contains, which only costs an answer.
    ///
    /// Only assemblies whose signature data we read count. If we didn't
    /// read an assembly, or couldn't read its index or its signature data,
    /// we don't know which modules it declares, and we still answer with the
    /// file's own type, as we did before this check (#2460).
    pub(crate) fn a_module_may_take_the_path(&self, path: &[&str]) -> bool {
        path.windows(2).any(|pair| {
            let (module, next) = (pair[0], pair[1]);
            self.module_owners.iter().any(|owner| {
                owner.modules.contains(module) && owner.pieces.may_hold(&owner.strings, next)
            })
        })
    }

    /// Whether a referenced assembly may have the dotted path `path` of an
    /// expression, by a module or a namespace of its own (#2476).
    ///
    /// F# reads a path through the modules and namespaces of its first name
    /// that are in scope, newest first, the project's and the libraries'
    /// alike. As in [`Self::a_module_may_take_the_path`], we don't check scope.
    /// The answer is yes if for any segment but the last, some assembly has a
    /// module or a namespace that source could call by that segment, and has
    /// the next segment's name for anything at all. An F# assembly has a name
    /// if source could write it for an entry of its signature data's string
    /// table ([`written_names`]), and another assembly has the types in its
    /// namespaces.
    ///
    /// Past an assembly that we didn't read, we still answer with the project's
    /// value, as with its type (#2460). So we do for a path through a module
    /// abbreviation of the file, whose module has another name (#2541).
    pub(crate) fn a_read_library_may_have(&self, path: &[&str]) -> bool {
        path.windows(2).any(|pair| {
            let (container, next) = (pair[0], pair[1]);
            self.namespace_members
                .get(&canonical(container))
                .is_some_and(|members| members.contains(name_key(next)))
                || self.module_owners.iter().any(|owner| {
                    (owner.modules.contains(container) || owner.namespaces.contains(container))
                        && owner.names.hold(&owner.strings, next)
                })
        })
    }

    /// Record that the namespace `namespace` holds a type `name`.
    fn add_namespace_member(&mut self, namespace: &[String], name: &str) {
        let parents = namespace.iter().cloned();
        let children = namespace.iter().skip(1).map(String::as_str).chain([name]);
        for (parent, child) in parents.zip(children) {
            self.namespace_members
                .entry(parent)
                .or_default()
                .insert(name_key(child).to_string());
        }
    }

    fn add_path(&mut self, path: Vec<String>, child: Option<Child>) {
        // Longest first: every prefix of a held path is held, so the first
        // one already present ends the walk, and a wide tree costs one insert
        // per new prefix rather than one per prefix per path.
        for k in (0..=path.len()).rev() {
            if !self.prefixes.insert(path[..k].to_vec()) {
                break;
            }
        }
        if let Some(child) = child {
            let parent = path[..path.len() - 1].to_vec();
            self.children.entry(parent).or_default().push(child);
            self.entities.insert(path);
        }
    }

    fn add_index(&mut self, index: &ExistenceIndex) {
        for row in &index.extensions {
            let namespace = canonical_path(&row.namespace);
            let mut container = namespace.clone();
            container.extend(row.enclosing.iter().map(|s| canonical(s)));
            for name in &row.names {
                self.extensions
                    .entry(name.clone())
                    .or_default()
                    .push(ExtensionSite {
                        namespace: namespace.clone(),
                        container: container.clone(),
                        instance: row.instance,
                        extends: row.extends.as_deref().map(canonical_path),
                    });
            }
        }
        for row in &index.il {
            let mut path = canonical_path(&row.namespace);
            if row.enclosing.is_empty() {
                self.add_namespace_member(&path, &row.name);
            }
            path.extend(row.enclosing.iter().map(|s| canonical(s)));
            let name = canonical(&row.name);
            path.push(name.clone());
            let child = Child {
                name,
                lends_children: row.auto_open || row.unreadable_attribute,
                lends_anything: false,
            };
            self.add_path(path, Some(child));
        }
        match &index.pickle {
            PickleLayer::NotFSharp => {}
            PickleLayer::Unreadable(_) => self.mark_unknowable(),
            PickleLayer::Read { rows, strings } => {
                self.module_owners.push(ModuleOwner {
                    modules: rows
                        .iter()
                        .filter(|row| row.kind == PickledEntityKind::Module)
                        .flat_map(|row| {
                            module_spellings(&row.logical_name)
                                .chain(module_spellings(&row.compiled_name))
                        })
                        .collect(),
                    namespaces: rows
                        .iter()
                        .flat_map(|row| {
                            let namespace = row.kind == PickledEntityKind::Namespace;
                            let own = namespace.then(|| row.logical_name.clone());
                            row.namespace.iter().cloned().chain(own)
                        })
                        .collect(),
                    strings: std::sync::Arc::clone(strings),
                    pieces: Pieces::default(),
                    names: Names::default(),
                });
                for row in rows {
                    let namespace = canonical_path(&row.namespace);
                    if row.kind == PickledEntityKind::Namespace {
                        let mut path = namespace;
                        path.push(canonical(&row.logical_name));
                        self.add_path(path, None);
                        continue;
                    }
                    let abbreviation = row.kind == PickledEntityKind::Abbreviation;
                    let mut parent = namespace;
                    let namespace_len = parent.len();
                    parent.extend(row.enclosing.iter().map(|s| canonical(s)));
                    if abbreviation && (row.extension || row.auto_open) {
                        for k in namespace_len..=parent.len() {
                            self.abbreviation_lenders.insert(parent[..k].to_vec());
                        }
                    }
                    let mut spellings = vec![canonical(&row.logical_name)];
                    let compiled = canonical(&row.compiled_name);
                    if !spellings.contains(&compiled) {
                        spellings.push(compiled);
                    }
                    for name in spellings {
                        let mut path = parent.clone();
                        path.push(name.clone());
                        let child = Child {
                            name,
                            lends_children: row.auto_open && !abbreviation,
                            lends_anything: row.auto_open && abbreviation,
                        };
                        self.add_path(path, Some(child));
                    }
                }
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
        let mut spellings = vec![canonical(&entity.name)];
        if let Some(source) = &entity.source_name {
            let source = canonical(source);
            if !spellings.contains(&source) {
                spellings.push(source);
            }
        }
        for name in spellings {
            let mut path = parent.to_vec();
            path.push(name.clone());
            let child = Child {
                name,
                lends_children: entity.is_auto_open && !abbreviation,
                lends_anything: entity.is_auto_open && abbreviation,
            };
            self.add_path(path.clone(), Some(child));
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

    /// Whether opening `path` may lend `name` as a short name through an
    /// `[<AutoOpen>]` chain, whatever the chain's accessibility: a child
    /// answering to `name` of an auto-open entity directly inside `path`, or
    /// (transitively) inside such an entity; or an auto-open abbreviation
    /// anywhere on such a chain, whose target may hold anything.
    pub(crate) fn lends_a_short_name_under(&self, path: &[String], name: &str) -> bool {
        if self.unknowable {
            return true;
        }
        let name = canonical(name);
        let mut stack: Vec<Vec<String>> = vec![canonical_path(path)];
        let mut seen: HashSet<Vec<String>> = HashSet::default();
        let mut first = true;
        while let Some(container) = stack.pop() {
            if !seen.insert(container.clone()) {
                continue;
            }
            for child in self.children.get(&container).into_iter().flatten() {
                if !first && child.name == name {
                    return true;
                }
                if child.lends_anything {
                    return true;
                }
                if child.lends_children {
                    let mut next = container.clone();
                    next.push(child.name.clone());
                    stack.push(next);
                }
            }
            first = false;
        }
        false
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

    /// The type that each static F# extension of `name` extends, by its canonical
    /// path, or `None` for one that we don't know. No answer at all if some index
    /// couldn't be read. A synthetic assembly's aren't here: its entities have them
    /// ([`Self::extensions_from_entities`]).
    pub(crate) fn types_with_static_extension(&self, name: &str) -> Option<Vec<Option<&[String]>>> {
        if self.unread {
            return None;
        }
        let sites = self.sites(name, true).into_iter();
        let of_fsharp = sites.filter(|site| site.instance == Some(false));
        Some(of_fsharp.map(|site| site.extends.as_deref()).collect())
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
    use super::{ExistenceInput, ExistenceSet, Names, Pieces};
    use crate::assembly_env::from_views_tests::{module_entity, type_parameter};
    use borzoi_assembly::{
        ExistenceIndex, IlTypeRow, IlVisibility, PickleLayer, PickledEntityKind, PickledEntityRow,
    };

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
            union_cases: Vec::new(),
            values: Vec::new(),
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
            pickle: PickleLayer::Read {
                rows: vec![
                    pickled("", "B", PickledEntityKind::Namespace),
                    alias,
                    nested,
                ],
                strings: Default::default(),
            },
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        };
        let mut set = ExistenceSet::default();
        set.add(&ExistenceInput::Read(index), &[]);
        set
    }

    /// An F# signature with an internal abbreviation `H`, and two types called `T`,
    /// of which the projection has one. F# goes by nothing but the signature there,
    /// so a .NET type that it lacks is no type of F#'s.
    #[test]
    fn a_type_that_the_projection_lacks_is_known_by_its_name() {
        let roots = |names: &[(&str, &str, usize)]| -> Vec<borzoi_assembly::Entity> {
            let root = |&(namespace, name, arity): &(&str, &str, usize)| {
                let mut entity = module_entity("Lib", &[namespace], name);
                entity.kind = borzoi_assembly::EntityKind::Class;
                entity.generic_parameters = vec![type_parameter(0); arity];
                entity
            };
            names.iter().map(root).collect()
        };
        let index = |pickle| ExistenceIndex {
            il: vec![
                il("A", &[], "Ours", false),
                il("A", &[], "List`1", false),
                il("A", &["List`1"], "Enumerator", false),
            ],
            pickle,
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        };
        let rows = vec![
            pickled("A", "H", PickledEntityKind::Abbreviation),
            pickled("A", "T", PickledEntityKind::Type),
            pickled("A", "T`2", PickledEntityKind::Type),
            pickled("A", "MModule", PickledEntityKind::Module),
            pickled("A", "Renamed", PickledEntityKind::Type),
        ];
        let read = PickleLayer::Read {
            rows,
            strings: Default::default(),
        };
        let lacks = |index: &ExistenceIndex, roots: &[borzoi_assembly::Entity]| -> Vec<&str> {
            let mut set = ExistenceSet::default();
            // .NET has another name for one, and the nested type has the type
            // parameter of the one around it.
            let mut roots = roots.to_vec();
            let mut renamed = module_entity("Lib", &["A"], "Compiled");
            renamed.kind = borzoi_assembly::EntityKind::Class;
            renamed.source_name = Some("Renamed".to_string());
            roots.push(renamed);
            for root in roots.iter_mut().filter(|root| root.name == "List") {
                let mut nested = module_entity("Lib", &[], "Enumerator");
                nested.kind = borzoi_assembly::EntityKind::Class;
                nested.generic_parameters = root.generic_parameters.clone();
                root.nested_types = vec![nested];
            }
            set.add(&ExistenceInput::Read(index.clone()), &roots);
            let names = [
                "H",
                "T",
                "M",
                "MModule",
                "Renamed",
                "Ours",
                "List",
                "List`1",
                "Enumerator",
            ];
            names
                .into_iter()
                .filter(|name| set.a_type_may_be_unprojected(name))
                .collect()
        };
        let fsharp = index(read);
        assert_eq!(lacks(&fsharp, &roots(&[("A", "T", 0)])), ["H", "T"]);
        assert_eq!(
            lacks(&fsharp, &roots(&[("A", "T", 0), ("A", "T", 2)])),
            ["H"]
        );
        assert_eq!(
            lacks(&fsharp, &roots(&[("A", "T", 0), ("B", "T", 2)])),
            ["H", "T"]
        );
        let plain = index(PickleLayer::NotFSharp);
        assert_eq!(lacks(&plain, &roots(&[("A", "List", 1)])), ["Ours"]);
        assert_eq!(
            lacks(&plain, &roots(&[("A", "List", 0), ("A", "Ours", 0)])),
            ["List", "List`1", "Enumerator"]
        );
        let provider = ExistenceIndex {
            may_have_unlisted_types: true,
            ..plain
        };
        assert_eq!(lacks(&provider, &roots(&[("A", "List", 1)])).len(), 9);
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
        // A chain of modules each spelled twice alike, ending at the alias.
        let mut inner = alias;
        for depth in (0..24).rev() {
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
        // One child per entity: each spelled-alike module walked once.
        let children: usize = set.children.values().map(Vec::len).sum();
        assert_eq!(children, 26, "the two spellings were walked separately");
    }

    #[test]
    fn an_unread_assembly_holds_anything() {
        let mut set = set(false);
        set.add(&ExistenceInput::Unread, &[]);
        assert!(!set.holds_nothing_at(&segs("C")));
        assert!(!set.names_namespaces_only(&segs("A.N")));
        assert!(set.lends_a_short_name_under(&segs("A"), "Anything"));
        assert!(set.lends_extensions_through_an_abbreviation(&segs("A")));
    }

    /// Which paths an F# assembly and one that isn't F# may have.
    #[test]
    fn a_library_has_the_names_of_its_modules_and_namespaces() {
        let module = pickled("A.Sub", "M", PickledEntityKind::Module);
        let strings = [
            "Leaf",
            "|Even|Odd|",
            "get_Prop",
            "Generic`1",
            "LongName",
            "SuffixedModule",
            "TwiceModule`1",
            "ManyModuleModuleModuleModule",
        ];
        let fsharp = ExistenceIndex {
            il: Vec::new(),
            pickle: PickleLayer::Read {
                rows: vec![module],
                strings: strings.iter().map(|s| (*s).to_string()).collect(),
            },
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        };
        let other = ExistenceIndex {
            il: vec![
                il("System.IO", &[], "Path", false),
                il("System.IO", &["Path"], "Nested", false),
                il("System.IO", &[], "List`1", false),
            ],
            pickle: PickleLayer::NotFSharp,
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        };
        let mut set = ExistenceSet::default();
        set.add(&ExistenceInput::Read(fsharp), &[]);
        set.add(&ExistenceInput::Read(other), &[]);
        let has = |set: &ExistenceSet, path: &str| {
            set.a_read_library_may_have(&path.split('.').collect::<Vec<_>>())
        };
        for path in [
            "M.Leaf",
            "Sub.Leaf",
            "A.Leaf",
            "X.M.Leaf.Y",
            "M.Even",
            "M.Prop",
            "M.Generic",
            "M.Suffixed",
            "M.SuffixedModule",
            "M.Twice",
            "M.TwiceModule",
            "M.Many",
            "M.ManyModule",
            "M.ManyModuleModule",
            "M.ManyModuleModuleModule",
            "M.ManyModuleModuleModuleModule",
            "IO.Path",
            "IO.List",
            "System.IO",
            "IO.Path.Combine",
        ] {
            assert!(has(&set, path), "{path}");
        }
        for path in [
            "Leaf",
            "Other.Leaf",
            "M.Long",
            "M.Name",
            "M.Eve",
            "IO.Leaf",
            "IO.Nested",
            "Path.Combine",
        ] {
            assert!(!has(&set, path), "{path}");
        }
        // Nor does one that we didn't read.
        set.add(&ExistenceInput::Unread, &[]);
        assert!(!has(&set, "Other.Leaf"));
    }

    proptest::proptest! {
        /// Source can write a name for each entry of a string table in all the
        /// ways that this model has, and each is found: as it stands, without
        /// the number of type parameters, and without any of the `Module`s at
        /// its end; for a case of an active pattern and for a property, too. The
        /// keys take no more memory than a few copies of the table.
        #[test]
        fn every_spelling_of_a_name_is_found(
            entries in proptest::collection::vec(
                ("[A-Za-z]{1,4}( [a-z])?", 0usize..6, proptest::option::of(1u8..4), 0usize..3),
                1..6,
            ),
        ) {
            let mut strings = Vec::new();
            let mut spelled = Vec::new();
            for (stem, suffixes, arity, kind) in &entries {
                let arity = arity.map_or(String::new(), |n| format!("`{n}"));
                for left in 0..=*suffixes {
                    let name = format!("{stem}{}", "Module".repeat(left));
                    spelled.push(format!("{name}{arity}"));
                    spelled.push(name);
                }
                let whole = format!("{stem}{}{arity}", "Module".repeat(*suffixes));
                strings.push(match kind {
                    0 => whole,
                    1 => format!("|Other|{whole}|"),
                    _ => format!("get_{whole}"),
                });
            }
            let names = Names::default();
            for name in &spelled {
                proptest::prop_assert!(names.hold(&strings, name), "{name} of {strings:?}");
            }
            proptest::prop_assert!(!names.hold(&strings, "NoSuchName"));
            let held: usize = names.0.get().unwrap().iter().map(|name| name.len()).sum();
            let given: usize = strings.iter().map(String::len).sum();
            proptest::prop_assert!(held <= 3 * given, "{held} for {given}");
        }

        /// The pieces agree with a search of the strings: they never say that
        /// a name that some string contains is absent, and they are exact for
        /// a name of up to four bytes. The alphabet is small so that names
        /// often occur.
        #[test]
        fn the_pieces_never_miss_a_name_the_search_finds(
            strings in proptest::collection::vec("[abcé|`_]{0,9}", 0..6),
            name in "[abcé|`_]{1,7}",
        ) {
            let pieces = Pieces::default();
            let found = strings.iter().any(|s| s.contains(name.as_str()));
            let may = pieces.may_hold(&strings, &name);
            proptest::prop_assert!(may || !found);
            proptest::prop_assert!(!may || found || name.len() > 4);
        }
    }
}
