//! The **existence index**: everything one assembly declares, at every
//! accessibility, read straight from its `TypeDef` table and its host F#
//! signature pickle, with no projection in between.
//!
//! The [`Entity`](crate::Entity) projection is name resolution's view of an
//! assembly, and it filters: it drops what the reader cannot decode, hides
//! what fsc synthesises, and leaves out pickle-only declarations a
//! referencing assembly cannot name (a non-public abbreviation). A question
//! of *existence* ("may anything, of any accessibility, sit at this path?")
//! cannot be answered from a filtered view, because a friend assembly
//! (`InternalsVisibleTo`) sees what the filter took away. This index is the
//! positive domain such questions read instead: two flat layers, each held
//! to an independent reader of the same metadata.
//!
//! - [`IlTypeRow`]: one per `TypeDef` row, `<Module>` and nested types
//!   included. `assembly_entities_diff` holds the layer to
//!   `System.Reflection.Metadata`'s walk of the same table.
//! - [`PickledEntityRow`]: one per entity of the host pickle, namespace
//!   fragments, modules, types, abbreviations, exceptions and measures, at
//!   every accessibility. Abbreviations exist only here. The same
//!   differential holds the layer to FCS's view of the assembly
//!   (`FSharpAssembly.Contents`), which reads the same pickle.
//!
//! A pickle that exists but cannot be read gives [`PickleLayer::Unreadable`],
//! never an empty layer.
//!
//! Beside the entities, [`ExistenceIndex::extensions`] lists every member
//! that may be an extension, by every name a call may spell it: the
//! *universe* the extension gate's name query reads. FCS takes a member as an
//! extension by the member's own marker, not by its container's, so neither
//! layer asks the container:
//!
//! - the `TypeDef` layer: every method carrying `ExtensionAttribute` (an
//!   attribute whose owner the reader cannot name counts as one), and every
//!   accessor of a property or event carrying it;
//! - the pickle layer: every val flagged `IsExtensionMember` or carrying the
//!   attribute (a polyfill the assembly declares itself included), by its
//!   logical and compiled names, and for a property accessor its
//!   `get_`/`set_` spelling too.

use std::collections::HashMap;

use crate::ImportError;
use crate::ecma335_assembly::MAX_NESTING_DEPTH;
use crate::fsharp_pickle::model::{
    IsType, PickledAttribute, PickledCcu, PickledEntity, PickledExnRepr, PickledMemberKind,
    PickledTcRef, TyparKind,
};
use crate::reader::{Accessibility, Image, TypeDefId};

/// What one assembly declares, at every accessibility.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExistenceIndex {
    /// Every `TypeDef` row.
    pub il: Vec<IlTypeRow>,
    /// Every entity of the host F# signature pickle.
    pub pickle: PickleLayer,
    /// Every member either layer marks as a possible extension. A pickle
    /// that is not [`PickleLayer::Read`] contributes none, and is itself the
    /// unknown.
    pub extensions: Vec<ExtensionRow>,
}

/// Which layer of the index a row comes from.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IndexLayer {
    TypeDef,
    Pickle,
}

/// One member that may be an extension.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExtensionRow {
    pub layer: IndexLayer,
    /// The namespace of the declaring entity, or of its outermost encloser.
    pub namespace: Vec<String>,
    /// The declaring entity and its enclosers, outermost first: metadata
    /// names in the `TypeDef` layer, logical names in the pickle's. Empty for
    /// a val directly in a namespace fragment.
    pub enclosing: Vec<String>,
    /// Every name a call may spell the member by, sorted and deduplicated.
    pub names: Vec<String>,
    /// `Some(true)` for an instance F# extension, `Some(false)` for a static
    /// one, `None` for a C#-style one (a static method a call reaches as an
    /// instance one) and for every `TypeDef` row.
    pub instance: Option<bool>,
    /// Which `TypeDef` declares the member, by handle rather than by any
    /// name, since a module and a type can share a path once suffixes and
    /// arities are dropped. In the `TypeDef` layer, the `MethodDef` token of
    /// each marked method the row names. In the pickle layer, for a member of
    /// its apparent parent (not an optional extension), every `MethodDef`
    /// token of the `TypeDef` that parent compiles to, found by its full
    /// metadata name in the same image; empty for an optional extension, and
    /// where no row of that name is found.
    pub method_tokens: Vec<u32>,
}

/// The pickle layer of an [`ExistenceIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PickleLayer {
    /// The assembly is not F# (it carries no
    /// `FSharpInterfaceDataVersionAttribute`): it declares nothing beyond its
    /// `TypeDef` rows.
    NotFSharp,
    /// The assembly is F#, and its host pickle is missing, failed to decode,
    /// or sits beside foreign CCUs' pickles (`fsc --standalone`): what it
    /// declares beyond its `TypeDef` rows is unknown, and the reason says why.
    Unreadable(String),
    /// Every entity the host pickle declares.
    Read(Vec<PickledEntityRow>),
}

/// The visibility of a `TypeDef` row, by its `TypeAttributes.VisibilityMask`
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum IlVisibility {
    NotPublic,
    Public,
    NestedPublic,
    NestedPrivate,
    NestedFamily,
    NestedAssembly,
    NestedFamAndAssem,
    NestedFamOrAssem,
}

/// One `TypeDef` row.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IlTypeRow {
    /// The namespace of the row, or of its outermost enclosing row.
    pub namespace: Vec<String>,
    /// The metadata names of the enclosing rows, outermost first.
    pub enclosing: Vec<String>,
    /// The metadata name, a generic arity suffix (`` `1 ``) included.
    pub name: String,
    pub visibility: IlVisibility,
    /// The row carries `Microsoft.FSharp.Core.AutoOpenAttribute`.
    pub auto_open: bool,
    /// The row carries `System.Runtime.CompilerServices.ExtensionAttribute`.
    pub extension: bool,
    /// Some attribute of the row names an owner the reader cannot read, so
    /// neither flag above is known false.
    pub unreadable_attribute: bool,
}

/// What kind of entity a pickled entity is, in the order FCS's
/// `FSharpEntity` tests them (`IsFSharpModule`, `IsFSharpAbbreviation`,
/// `IsFSharpExceptionDeclaration`, `IsMeasure`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PickledEntityKind {
    Namespace,
    Module,
    Abbreviation,
    Exception,
    Measure,
    Type,
}

/// One entity of the host pickle.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PickledEntityRow {
    /// The enclosing namespace fragments' names.
    pub namespace: Vec<String>,
    /// The logical names of the enclosing modules and types, outermost first.
    pub enclosing: Vec<String>,
    pub logical_name: String,
    /// The `[<CompiledName>]`, else the logical name.
    pub compiled_name: String,
    pub kind: PickledEntityKind,
    /// The entity's own accessibility is public (an empty `TAccess`).
    pub public: bool,
    pub auto_open: bool,
    pub extension: bool,
}

const AUTO_OPEN: [&str; 4] = ["Microsoft", "FSharp", "Core", "AutoOpenAttribute"];
const EXTENSION: [&str; 4] = [
    "System",
    "Runtime",
    "CompilerServices",
    "ExtensionAttribute",
];

/// Whether `attributes` carries `ExtensionAttribute`, or an attribute whose
/// owner the reader cannot name (which may be it).
fn marked_extension(image: &Image, attributes: &[crate::reader::RawAttribute]) -> bool {
    attributes
        .iter()
        .any(|raw| match image.attribute_owning_type(raw) {
            Ok(owner) => owner.name == EXTENSION[3] && owner.namespace == EXTENSION[..3].join("."),
            Err(_) => true,
        })
}

/// The `TypeDef` layer's extension rows of `image`: every marked method, and
/// every accessor of a marked property or event, of every row. `rows` is
/// [`il_rows`]' output for the same image, whose namespaces and enclosers
/// each row's members share.
pub(crate) fn il_extension_rows(image: &Image, rows: &[IlTypeRow]) -> Vec<ExtensionRow> {
    let mut out = Vec::new();
    for (td, row) in image.type_defs.iter().zip(rows) {
        let mut enclosing = row.enclosing.clone();
        enclosing.push(row.name.clone());
        let mut names: Vec<(String, u32)> = Vec::new();
        for method in &td.methods {
            if marked_extension(image, &method.attributes) {
                names.push((method.name.clone(), method.token));
            }
        }
        let accessor = |id: &Option<crate::reader::MethodId>| {
            id.and_then(|crate::reader::MethodId(i)| td.methods.get(i as usize))
                .map(|m| (m.name.clone(), m.token))
        };
        for property in &td.properties {
            if marked_extension(image, &property.attributes) {
                names.extend(
                    [&property.getter, &property.setter]
                        .into_iter()
                        .chain(&property.other_accessors)
                        .filter_map(accessor),
                );
            }
        }
        for event in &td.events {
            if marked_extension(image, &event.attributes) {
                names.extend(
                    [&event.add, &event.remove, &event.raise]
                        .into_iter()
                        .chain(&event.other_accessors)
                        .filter_map(accessor),
                );
            }
        }
        for (name, token) in names {
            out.push(ExtensionRow {
                layer: IndexLayer::TypeDef,
                namespace: row.namespace.clone(),
                enclosing: enclosing.clone(),
                names: vec![name],
                instance: None,
                method_tokens: vec![token],
            });
        }
    }
    out
}

/// The pickle layer's extension rows with [`ExtensionRow::method_tokens`]
/// filled in: for a row whose val compiles into a `TypeDef`, every
/// `MethodDef` token of the one row of `image` with that full metadata name
/// (unique in an image). A name no row carries, or more than one does,
/// leaves the tokens empty, and the member then counts as no type's own.
pub(crate) fn link_to_type_defs(
    image: &Image,
    rows: &[IlTypeRow],
    pickled: Vec<PickledExtension>,
) -> Vec<ExtensionRow> {
    let mut by_path: HashMap<MetadataPath, Vec<usize>> = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        let mut chain = row.enclosing.clone();
        chain.push(row.name.clone());
        by_path
            .entry((row.namespace.clone(), chain))
            .or_default()
            .push(i);
    }
    pickled
        .into_iter()
        .map(|(mut row, compiled_into)| {
            if let Some(path) = compiled_into
                && let Some([i]) = by_path.get(&path).map(Vec::as_slice)
                && let Some(td) = image.type_defs.get(*i)
            {
                row.method_tokens = td.methods.iter().map(|m| m.token).collect();
            }
            row
        })
        .collect()
}

/// The `TypeDef` layer of `image`, or a refusal when a row's `NestedClass`
/// chain is deeper than [`MAX_NESTING_DEPTH`]: a cycle, or corrupt metadata
/// no compiler writes, whose paths would cost memory cubic in the table.
pub(crate) fn il_rows(image: &Image) -> Result<Vec<IlTypeRow>, ImportError> {
    image
        .type_defs
        .iter()
        .enumerate()
        .map(|(i, td)| {
            let mut enclosing = Vec::new();
            let mut outermost = i;
            while let Some(TypeDefId(parent)) = image.type_defs[outermost].enclosing {
                if enclosing.len() >= MAX_NESTING_DEPTH {
                    return Err(ImportError::UnsupportedEcmaLayout {
                        detail: format!(
                            "TypeDef row {i}'s nesting chain is cyclic or deeper than \
                             {MAX_NESTING_DEPTH}"
                        ),
                    });
                }
                outermost = parent as usize;
                let Some(encloser) = image.type_defs.get(outermost) else {
                    return Err(ImportError::UnsupportedEcmaLayout {
                        detail: format!("TypeDef row {i} is nested in a missing row {outermost}"),
                    });
                };
                enclosing.push(encloser.name.name.clone());
            }
            enclosing.reverse();
            let namespace = &image.type_defs[outermost].name.namespace;
            let nested = td.enclosing.is_some();
            let visibility = match (nested, td.accessibility) {
                (false, Accessibility::Public) => IlVisibility::Public,
                (false, _) => IlVisibility::NotPublic,
                (true, Accessibility::Public) => IlVisibility::NestedPublic,
                (true, Accessibility::Private) => IlVisibility::NestedPrivate,
                (true, Accessibility::Family) => IlVisibility::NestedFamily,
                (true, Accessibility::Assembly) => IlVisibility::NestedAssembly,
                (true, Accessibility::FamAndAssem) => IlVisibility::NestedFamAndAssem,
                (true, Accessibility::FamOrAssem) => IlVisibility::NestedFamOrAssem,
            };
            let mut auto_open = false;
            let mut extension = false;
            let mut unreadable_attribute = false;
            for raw in &td.attributes {
                match image.attribute_owning_type(raw) {
                    Ok(owner) => {
                        let is = |path: &[&str; 4]| {
                            owner.name == path[3] && owner.namespace == path[..3].join(".")
                        };
                        auto_open |= is(&AUTO_OPEN);
                        extension |= is(&EXTENSION);
                    }
                    Err(_) => unreadable_attribute = true,
                }
            }
            Ok(IlTypeRow {
                namespace: split_namespace(namespace),
                enclosing,
                name: td.name.name.clone(),
                visibility,
                auto_open,
                extension,
                unreadable_attribute,
            })
        })
        .collect()
}

fn split_namespace(namespace: &str) -> Vec<String> {
    if namespace.is_empty() {
        Vec::new()
    } else {
        namespace.split('.').map(str::to_owned).collect()
    }
}

/// One entity the pickle walk has yet to visit.
struct Frame {
    stamp: u32,
    is_root: bool,
    namespace: Vec<String>,
    enclosing: Vec<String>,
    /// `enclosing`, by each entity's compiled name: the metadata names of
    /// the `TypeDef`s they compile to.
    compiled: Vec<String>,
    depth: usize,
}

/// The full metadata name of a `TypeDef`: its namespace, and its enclosing
/// rows' names with its own, outermost first.
pub type MetadataPath = (Vec<String>, Vec<String>);

/// A pickle-layer [`ExtensionRow`], with the `TypeDef` its val compiles into
/// when it is a member of its apparent parent rather than an optional
/// extension: [`ExtensionRow::method_tokens`] is filled from that row.
pub type PickledExtension = (ExtensionRow, Option<MetadataPath>);

/// The compiled name of a pickled entity: the name of the `TypeDef` it
/// compiles to.
fn compiled_name_of(entity: &PickledEntity) -> String {
    entity
        .compiled_name
        .clone()
        .unwrap_or_else(|| entity.logical_name.clone())
}

/// FCS's `ValFlags` bit for an extension member.
const VAL_IS_EXTENSION_MEMBER: i64 = 0b1_0000_0000;

/// The entity layer of the host pickle `pickled` and its extension rows, or
/// why it cannot be read. Public so a differential can read a signature that
/// reaches it as raw streams rather than as a DLL (`fcs-dump`'s `referenced`
/// op), in the currency [`Ecma335Assembly::existence_index`](crate::Ecma335Assembly::existence_index) reads a DLL in.
pub fn pickled_rows(
    pickled: &PickledCcu,
) -> Result<(Vec<PickledEntityRow>, Vec<PickledExtension>), String> {
    // An unlinked tycon slot is an attribute's class (the decoder refuses one
    // any other reference names), whose path this scan cannot give. Rather
    // than tell which rows' facts would need that path, the whole layer
    // declines. That is more than it must: FCS's census lists every entity of
    // an assembly whose only unlinked class is an assembly-level attribute's
    // (the F# fact matrix's DLL) without error. #1365 tracks the narrowing.
    if let Some(index) =
        (0..pickled.tables.tycons.len() as u32).find(|&i| pickled.tables.tycons.get(i).is_err())
    {
        return Err(format!(
            "the pickle's tycon slot {index} is an attribute class no declaration links"
        ));
    }
    // Every entity's full logical path, so an attribute whose type the
    // assembly itself declares (a `Local` tcref, as FSharp.Core's own
    // `[<AutoOpen>]` is) is read as surely as a non-local one.
    let mut paths: Vec<Option<Vec<String>>> = vec![None; pickled.tables.tycons.len()];
    // (entity, namespace, enclosing) of each entity, depth first, the root
    // excluded.
    let mut order: Vec<(&PickledEntity, Vec<String>, Vec<String>)> = Vec::new();
    // Each non-namespace entity's metadata path, by its full logical path.
    let mut metadata: HashMap<Vec<String>, MetadataPath> = HashMap::new();
    let mut stack: Vec<Frame> = vec![Frame {
        stamp: pickled.root_entity,
        is_root: true,
        namespace: Vec::new(),
        enclosing: Vec::new(),
        compiled: Vec::new(),
        depth: 0,
    }];
    while let Some(Frame {
        stamp,
        is_root,
        namespace,
        enclosing,
        compiled,
        depth,
    }) = stack.pop()
    {
        // A valid entity graph is a tree whose depth the tycon table bounds;
        // deeper is a cycle.
        // A valid entity graph is a tree whose depth no compiler takes past
        // the projector's own bound; deeper is a cycle or corrupt, and its
        // paths would cost memory cubic in the depth.
        if depth > MAX_NESTING_DEPTH {
            return Err(format!(
                "the pickle's entity graph is cyclic or deeper than {MAX_NESTING_DEPTH} at stamp {stamp}"
            ));
        }
        // The walker links every entity of the tree before recording its
        // stamp, so a stamp that does not read is a malformed pickle.
        let entity = pickled
            .tables
            .tycons
            .get(stamp)
            .map_err(|error| error.to_string())?;
        let (child_namespace, child_enclosing, child_compiled) = if is_root {
            (namespace.clone(), enclosing.clone(), compiled.clone())
        } else {
            let mut full = namespace.clone();
            full.extend(enclosing.iter().cloned());
            full.push(entity.logical_name.clone());
            paths[stamp as usize] = Some(full.clone());
            order.push((entity, namespace.clone(), enclosing.clone()));
            if kind_of(entity) == PickledEntityKind::Namespace {
                let mut ns = namespace.clone();
                ns.push(entity.logical_name.clone());
                (ns, enclosing.clone(), compiled.clone())
            } else {
                let mut chain = enclosing.clone();
                chain.push(entity.logical_name.clone());
                let mut compiled_chain = compiled.clone();
                compiled_chain.push(compiled_name_of(entity));
                metadata.insert(full, (namespace.clone(), compiled_chain.clone()));
                (namespace.clone(), chain, compiled_chain)
            }
        };
        for &child in entity.module_type.entities.iter().rev() {
            stack.push(Frame {
                stamp: child,
                is_root: false,
                namespace: child_namespace.clone(),
                enclosing: child_enclosing.clone(),
                compiled: child_compiled.clone(),
                depth: depth + 1,
            });
        }
    }
    let carries = |attribs: &[PickledAttribute], target: &[&str; 4]| {
        attribs.iter().any(|a| {
            let path: Option<Vec<&str>> = match &a.tcref {
                PickledTcRef::NonLocal(index) => {
                    pickled.header.nlerefs.get(*index as usize).map(|nle| {
                        nle.path
                            .iter()
                            .filter_map(|&i| {
                                pickled.header.strings.get(i as usize).map(String::as_str)
                            })
                            .collect()
                    })
                }
                PickledTcRef::Local(stamp) => paths
                    .get(*stamp as usize)
                    .and_then(Option::as_ref)
                    .map(|p| p.iter().map(String::as_str).collect()),
            };
            path.is_some_and(|p| p == target)
        })
    };
    // Each module's or type's place as a declaring entity, by its full
    // logical path: its namespace, and its enclosers with itself.
    let mut declaring: HashMap<Vec<String>, (Vec<String>, Vec<String>)> = HashMap::new();
    for (entity, namespace, enclosing) in &order {
        if kind_of(entity) != PickledEntityKind::Namespace {
            let mut chain = enclosing.clone();
            chain.push(entity.logical_name.clone());
            let mut full = namespace.clone();
            full.extend(chain.iter().cloned());
            declaring.insert(full, (namespace.clone(), chain));
        }
    }
    // A reference to one of this CCU's entities, local or by path.
    let path_of = |tcref: &PickledTcRef| -> Option<Vec<String>> {
        match tcref {
            PickledTcRef::Local(stamp) => paths.get(*stamp as usize).cloned().flatten(),
            PickledTcRef::NonLocal(index) => {
                pickled.header.nlerefs.get(*index as usize).map(|nle| {
                    nle.path
                        .iter()
                        .filter_map(|&i| pickled.header.strings.get(i as usize).cloned())
                        .collect()
                })
            }
        }
    };
    let mut extensions = Vec::new();
    // The CCU root holds the vals declared under `namespace global`; the
    // walk's `order` leaves the root out, so it is read here first (the walk
    // already read it once).
    let root = pickled
        .tables
        .tycons
        .get(pickled.root_entity)
        .map_err(|error| error.to_string())?;
    let root_vals = std::iter::once((root, Vec::new(), Vec::new(), true));
    let entities_vals = order.iter().map(|(entity, namespace, enclosing)| {
        (*entity, namespace.clone(), enclosing.clone(), false)
    });
    for (entity, namespace, enclosing, is_root) in root_vals.chain(entities_vals) {
        let (namespace, enclosing) = (&namespace, &enclosing);
        // The vals of a namespace fragment sit in it; a module's or a type's
        // inside the entity.
        let (namespace, enclosing) = if is_root {
            (Vec::new(), Vec::new())
        } else if kind_of(entity) == PickledEntityKind::Namespace {
            let mut ns = namespace.clone();
            ns.push(entity.logical_name.clone());
            (ns, Vec::new())
        } else {
            let mut chain = enclosing.clone();
            chain.push(entity.logical_name.clone());
            (namespace.clone(), chain)
        };
        for &index in &entity.module_type.vals {
            let v = pickled
                .tables
                .vals
                .get(index)
                .map_err(|error| error.to_string())?;
            let optional = v.flags & VAL_IS_EXTENSION_MEMBER != 0;
            if !optional && !carries(&v.attribs, &EXTENSION) {
                continue;
            }
            let mut names = vec![v.logical_name.clone()];
            if let Some(compiled) = &v.compiled_name {
                names.push(compiled.clone());
            }
            let kind = v.member_info.as_ref().map(|m| m.flags.kind);
            let accessor = match kind {
                Some(PickledMemberKind::PropertyGet) => Some("get_"),
                Some(PickledMemberKind::PropertySet) => Some("set_"),
                _ => None,
            };
            // A property accessor answers to its property's name and to its
            // `get_`/`set_` spelling, whichever the val carries.
            if let Some(prefix) = accessor {
                match v.logical_name.strip_prefix(prefix) {
                    Some(bare) => names.push(bare.to_string()),
                    None => names.push(format!("{prefix}{}", v.logical_name)),
                }
            }
            names.sort();
            names.dedup();
            // An optional extension is declared by the module holding it; any
            // other member by the type it belongs to (its apparent parent),
            // though its val sits in the enclosing module's list.
            let parent_path = v
                .member_info
                .as_ref()
                .filter(|_| !optional)
                .and_then(|m| path_of(&m.apparent_parent));
            let parent = parent_path
                .as_ref()
                .and_then(|path| declaring.get(path).cloned());
            // The `TypeDef` a member of its apparent parent compiles into.
            let compiled_into = parent_path.and_then(|path| metadata.get(&path).cloned());
            let (namespace, enclosing) =
                parent.unwrap_or_else(|| (namespace.clone(), enclosing.clone()));
            let row = ExtensionRow {
                layer: IndexLayer::Pickle,
                namespace,
                enclosing,
                names,
                // An optional extension is called as its member is declared;
                // a C#-style one is a static method called as an instance
                // one, so either call may reach it.
                instance: if optional {
                    v.member_info.as_ref().map(|m| m.flags.is_instance)
                } else {
                    None
                },
                method_tokens: Vec::new(),
            };
            extensions.push((row, compiled_into));
        }
    }
    let entities = order
        .into_iter()
        .map(|(entity, namespace, enclosing)| PickledEntityRow {
            namespace,
            enclosing,
            logical_name: entity.logical_name.clone(),
            compiled_name: entity
                .compiled_name
                .clone()
                .unwrap_or_else(|| entity.logical_name.clone()),
            kind: kind_of(entity),
            public: entity.access.is_empty(),
            auto_open: carries(&entity.attribs, &AUTO_OPEN),
            extension: carries(&entity.attribs, &EXTENSION),
        })
        .collect();
    Ok((entities, extensions))
}

/// FCS's `EntityFlags.IsModuleOrNamespace` bit.
const MODULE_OR_NAMESPACE: i64 = 0b1;

fn kind_of(entity: &PickledEntity) -> PickledEntityKind {
    if entity.flags & MODULE_OR_NAMESPACE != 0 {
        if entity.module_type.is_type == IsType::Namespace {
            PickledEntityKind::Namespace
        } else {
            PickledEntityKind::Module
        }
    } else if entity.type_abbrev.is_some() {
        PickledEntityKind::Abbreviation
    } else if !matches!(entity.exn_repr, PickledExnRepr::None) {
        PickledEntityKind::Exception
    } else if entity.typar_kind == TyparKind::Measure {
        PickledEntityKind::Measure
    } else {
        PickledEntityKind::Type
    }
}
