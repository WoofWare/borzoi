//! Check whether an assembly could declare a particular name.
//!
//! For example, an F# library might declare an internal type abbreviation
//! `type OrderId = int`. A friend assembly can use `OrderId`, even though the
//! abbreviation has no .NET type definition and may be absent from the list of
//! [`entities`](crate::Entity) used for name resolution.
//!
//! [`crate::EcmaView::existence_index`] lets you check both places a type can
//! appear. [`ExistenceIndex::il`] lists every .NET type definition, including
//! nested types and compiler-generated types. [`ExistenceIndex::pickle`] records
//! the declarations in the assembly's F# signature, including abbreviations, and
//! the names of the values, members and union cases in each.
//! Both include private declarations. Finding a name doesn't tell you whether
//! the caller can use it.
//!
//! If the F# signature is [unreadable](PickleLayer::Unreadable), you can still
//! check the .NET declarations. A missing name may still occur in the signature.
//!
//! For extension members, check [`ExistenceIndex::extensions`]. A member can
//! be an extension even when its enclosing type has no `ExtensionAttribute`.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ImportError;
use crate::ecma335_assembly::MAX_NESTING_DEPTH;
use crate::fsharp_pickle::model::{
    IsType, PickledAttribute, PickledCcu, PickledEntity, PickledExnRepr, PickledMemberKind,
    PickledRecdField, PickledTcRef, PickledTyconRepr, PickledUnionCase, PickledVRef, PickledVal,
    TyparKind,
};
use crate::reader::{Accessibility, Image, TypeDefId};

/// Declarations from one assembly, including those hidden from callers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExistenceIndex {
    /// Every `TypeDef` row.
    pub il: Vec<IlTypeRow>,
    /// The assembly's F# declarations, or why they aren't available.
    pub pickle: PickleLayer,
    /// Possible extension members from both sources. If [`Self::pickle`] is
    /// [`PickleLayer::Unreadable`], this list covers only .NET metadata.
    pub extensions: Vec<ExtensionRow>,
    /// Whether F# may find types in the assembly that nothing in this index
    /// lists. A type provider gives F# types and namespaces while it compiles a
    /// project. And an assembly can have types in other files than its main one,
    /// which is all that the reader reads.
    pub may_have_unlisted_types: bool,
}

/// Which layer of the index a row comes from.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IndexLayer {
    TypeDef,
    Pickle,
}

/// One possible extension member and the names callers can use for it.
/// Includes methods whose attributes the reader could not identify, and
/// the accessors of a property or event marked as an extension.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExtensionRow {
    pub layer: IndexLayer,
    /// The namespace of the declaring entity, or of its outermost encloser.
    pub namespace: Vec<String>,
    /// The path from the outermost type or module to the one declaring
    /// the member, including both. The .NET table uses metadata names and
    /// the F# signature uses logical names. Empty for a value declared
    /// directly in a namespace.
    pub enclosing: Vec<String>,
    /// Possible spellings, sorted with duplicates removed. F# names can
    /// include a logical name, a compiled name and a property accessor
    /// such as `get_Size`.
    pub names: Vec<String>,
    /// `Some(true)` for an F# instance extension and `Some(false)` for a
    /// static one. C#-style extensions and all rows from the .NET table
    /// have `None`. A static .NET method can be called as an instance method.
    pub instance: Option<bool>,
}

/// What the index could read from the assembly's F# signature, also
/// called its *pickle*.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PickleLayer {
    /// The assembly has no `FSharpInterfaceDataVersionAttribute`.
    /// The index uses only the .NET type definitions.
    NotFSharp,
    /// The reader cannot account for all F# declarations. The message
    /// explains why. For example, an assembly built with `fsc --standalone`
    /// can include signatures from other assemblies.
    Unreadable(String),
    /// All declarations in this assembly's own F# signature.
    Read(Vec<PickledEntityRow>),
}

/// How .NET restricts access to a type. The names match the values
/// of `TypeAttributes.VisibilityMask`.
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

/// One entry in the assembly's .NET type definition table.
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
    /// The reader couldn't identify at least one attribute on this type.
    /// If so, a false `auto_open` or `extension` flag is inconclusive.
    pub unreadable_attribute: bool,
}

/// The kind of declaration the F# compiler reports for an entity.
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

/// One declaration from the assembly's F# signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PickledEntityRow {
    /// The enclosing namespace fragments' names.
    pub namespace: Vec<String>,
    /// The logical names of the enclosing modules and types, outermost first.
    pub enclosing: Vec<String>,
    /// The name the F# compiler uses for this declaration.
    pub logical_name: String,
    /// The name specified by `[<CompiledName>]`, or the logical name by default.
    pub compiled_name: String,
    pub kind: PickledEntityKind,
    /// Whether the declaration itself is public. Its enclosing module
    /// or type can still restrict access.
    pub public: bool,
    pub auto_open: bool,
    pub extension: bool,
    /// The names of its union cases, sorted. F# finds no case that it declares
    /// by any other name.
    pub union_cases: Vec<PickledName>,
    /// The names of the values that it declares, if it is a module, or of its
    /// members and fields, if it is a type. Sorted. F# finds no value, member or
    /// field that it declares by any other name.
    ///
    /// F# doesn't find everything that is here: for example, a member that
    /// implements an interface's is here too. And it finds things in a module or
    /// a type that are in other rows, or in none:
    ///
    /// - in a module, the cases and the fields of the module's types;
    /// - in a type, what it inherits and what extends it;
    /// - in an abbreviation of a type or an exception, what the target has;
    /// - in a module's patterns, the cases of an active pattern, even one that a
    ///   `let` in a class declares. An active pattern is here by its function's
    ///   name alone (`|Even|Odd|`).
    ///
    /// These are F#'s names, not the .NET ones that `[<CompiledName>]` can
    /// give. A property's accessor is here by its own name (`get_Size`) and by
    /// its property's (`Size`).
    pub members: Vec<PickledName>,
}

/// A name that one or more things in a module or a type have.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PickledName {
    pub name: String,
    /// Whether everything there that has the name is public. If not, F# may find
    /// something by it that is hidden from most projects, for example in a
    /// friend assembly. This doesn't say whether the module or the type is
    /// public itself ([`PickledEntityRow::public`]).
    pub all_public: bool,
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
fn may_mark_extension(image: &Image, attributes: &[crate::reader::RawAttribute]) -> bool {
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
        let mut names: Vec<String> = Vec::new();
        for method in &td.methods {
            if may_mark_extension(image, &method.attributes) {
                names.push(method.name.clone());
            }
        }
        let accessor = |id: &Option<crate::reader::MethodId>| {
            id.and_then(|crate::reader::MethodId(i)| td.methods.get(i as usize))
                .map(|m| m.name.clone())
        };
        for property in &td.properties {
            if may_mark_extension(image, &property.attributes) {
                names.extend(
                    [&property.getter, &property.setter]
                        .into_iter()
                        .chain(&property.other_accessors)
                        .filter_map(accessor),
                );
            }
        }
        for event in &td.events {
            if may_mark_extension(image, &event.attributes) {
                names.extend(
                    [&event.add, &event.remove, &event.raise]
                        .into_iter()
                        .chain(&event.other_accessors)
                        .filter_map(accessor),
                );
            }
        }
        for name in names {
            out.push(ExtensionRow {
                layer: IndexLayer::TypeDef,
                namespace: row.namespace.clone(),
                enclosing: enclosing.clone(),
                names: vec![name],
                instance: None,
            });
        }
    }
    out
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
    depth: usize,
}

/// FCS's `ValFlags` bit for an extension member.
const VAL_IS_EXTENSION_MEMBER: i64 = 0b1_0000_0000;

/// The entity layer of `pickled`, which is the pickle of the assembly called
/// `assembly`, and its extension rows, or why it cannot be read. Public so a
/// differential can read a signature that reaches it as raw streams rather than
/// as a DLL (`fcs-dump`'s `referenced` op), in the currency
/// [`Ecma335Assembly::existence_index`](crate::Ecma335Assembly::existence_index)
/// reads a DLL in.
pub fn pickled_rows(
    pickled: &PickledCcu,
    assembly: &str,
) -> Result<(Vec<PickledEntityRow>, Vec<ExtensionRow>), String> {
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
    let mut stack: Vec<Frame> = vec![Frame {
        stamp: pickled.root_entity,
        is_root: true,
        namespace: Vec::new(),
        enclosing: Vec::new(),
        depth: 0,
    }];
    while let Some(Frame {
        stamp,
        is_root,
        namespace,
        enclosing,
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
        if is_misnamed(entity) {
            return Err(format!(
                "F# finds the module {:?} by a name that its own doesn't show",
                entity.logical_name
            ));
        }
        let (child_namespace, child_enclosing) = if is_root {
            (namespace.clone(), enclosing.clone())
        } else {
            let mut full = namespace.clone();
            full.extend(enclosing.iter().cloned());
            full.push(entity.logical_name.clone());
            paths[stamp as usize] = Some(full);
            order.push((entity, namespace.clone(), enclosing.clone()));
            if pickled_entity_kind(entity) == PickledEntityKind::Namespace {
                let mut ns = namespace.clone();
                ns.push(entity.logical_name.clone());
                (ns, enclosing.clone())
            } else {
                let mut chain = enclosing.clone();
                chain.push(entity.logical_name.clone());
                (namespace.clone(), chain)
            }
        };
        for &child in entity.module_type.entities.iter().rev() {
            stack.push(Frame {
                stamp: child,
                is_root: false,
                namespace: child_namespace.clone(),
                enclosing: child_enclosing.clone(),
                depth: depth + 1,
            });
        }
    }
    let holders = std::iter::once(pickled.root_entity).chain(
        (0..pickled.tables.tycons.len() as u32).filter(|&stamp| paths[stamp as usize].is_some()),
    );
    for holder in holders {
        if let Some(name) = twice_named(pickled, holder)? {
            return Err(format!("two declarations in one place are called {name:?}"));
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
        if pickled_entity_kind(entity) != PickledEntityKind::Namespace {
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
    // Whether a reference is to something in this assembly.
    let is_here = |tcref: &PickledTcRef| match tcref {
        PickledTcRef::Local(_) => true,
        PickledTcRef::NonLocal(index) => pickled
            .header
            .nlerefs
            .get(*index as usize)
            .and_then(|nle| pickled.header.ccu_refs.get(nle.ccu as usize))
            .is_some_and(|ccu| ccu.name == assembly),
    };
    // The values of each module, by the module's path.
    let mut values: HashMap<Vec<String>, Vec<&PickledVal>> = HashMap::new();
    // What may be a member of each type, by the type's path. F# looks for a type's member
    // among all the members that the module or namespace around the type holds, and goes by
    // the name of the type that each is a member of. So beside a type `String`, it can take
    // an extension member of another type `String` for one of that type's own.
    let mut members: HashMap<Vec<String>, Vec<&PickledVal>> = HashMap::new();
    // The extension members of other assemblies' types, by the path of the module that holds
    // them. What F# calls such a type is for its own assembly to say, so each of these may
    // be a member of any type beside it.
    let mut of_other_assemblies: HashMap<Vec<String>, Vec<&PickledVal>> = HashMap::new();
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
        } else if pickled_entity_kind(entity) == PickledEntityKind::Namespace {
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
            let mut holder = [&namespace[..], &enclosing].concat();
            if let Some(member) = &v.member_info {
                if is_here(&member.apparent_parent) {
                    let parent = path_of(&member.apparent_parent);
                    let parent = parent.filter(|path| declaring.contains_key(path));
                    let Some(parent) = parent.and_then(|mut path| path.pop()) else {
                        return Err(format!(
                            "the member {:?} is of no type that is declared here",
                            v.logical_name
                        ));
                    };
                    holder.push(parent);
                    members.entry(holder).or_default().push(v);
                } else {
                    of_other_assemblies.entry(holder).or_default().push(v);
                }
            } else if enclosing.is_empty() {
                return Err(format!(
                    "the value {:?} is directly in a namespace",
                    v.logical_name
                ));
            } else {
                values.entry(holder).or_default().push(v);
            }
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
            let parent = v
                .member_info
                .as_ref()
                .filter(|_| !optional)
                .and_then(|m| path_of(&m.apparent_parent))
                .and_then(|path| declaring.get(&path).cloned());
            let (namespace, enclosing) =
                parent.unwrap_or_else(|| (namespace.clone(), enclosing.clone()));
            extensions.push(ExtensionRow {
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
            });
        }
    }
    // F# finds a type's members through a list in the type. Compilers put only the
    // type's own members in it, but a file may have something else there, and F# may find
    // that too. These are the names of all such things in the list of the type `entity`,
    // which is directly in `around` and may have the `members`.
    let foreign_members = |entity: &PickledEntity, around: &[String], members: &[&PickledVal]| {
        let members: HashSet<&str> = members.iter().map(|val| &*val.logical_name).collect();
        let mut names: Vec<String> = Vec::new();
        for (name, listed) in &entity.tcaug.adhoc {
            let own_name = match listed {
                PickledVRef::NonLocal(listed) => {
                    let is_own = listed.logical_name == *name
                        && listed.member_parent_mangled_name.as_ref() == Some(&entity.logical_name)
                        && is_here(&listed.enclosing_entity)
                        && path_of(&listed.enclosing_entity).is_some_and(|path| path == around)
                        && members.contains(name.as_str());
                    if is_own {
                        continue;
                    }
                    Some(&listed.logical_name)
                }
                PickledVRef::Local(index) => {
                    let val = pickled.tables.vals.get(*index).ok();
                    val.map(|val| &val.logical_name)
                }
            };
            names.push(name.clone());
            names.extend(own_name.cloned());
        }
        names
    };
    let entities = order
        .into_iter()
        .map(|(entity, namespace, enclosing)| {
            let kind = pickled_entity_kind(entity);
            let around = [&namespace[..], &enclosing].concat();
            let path = [&around[..], std::slice::from_ref(&entity.logical_name)].concat();
            let vals = match kind {
                PickledEntityKind::Namespace => None,
                PickledEntityKind::Module => values.get(&path),
                _ => members.get(&path),
            };
            // F# starts from the names that the type lists.
            let is_listed = |val: &&&PickledVal| {
                let mut listed = entity.tcaug.adhoc.iter();
                listed.any(|(name, _)| *name == val.logical_name)
            };
            let others = of_other_assemblies.get(&around).into_iter().flatten();
            let others = others.filter(is_listed);
            let vals: Vec<&PickledVal> =
                vals.into_iter().flatten().chain(others).copied().collect();
            let foreign = foreign_members(entity, &around, &vals);
            PickledEntityRow {
                namespace,
                enclosing,
                logical_name: entity.logical_name.clone(),
                compiled_name: entity
                    .compiled_name
                    .clone()
                    .unwrap_or_else(|| entity.logical_name.clone()),
                kind,
                public: entity.access.is_empty(),
                auto_open: carries(&entity.attribs, &AUTO_OPEN),
                extension: carries(&entity.attribs, &EXTENSION),
                union_cases: union_case_names(entity),
                members: member_names(entity, &vals, &foreign),
            }
        })
        .collect();
    Ok((entities, extensions))
}

/// A name that two entities directly in the one at the stamp `holder` have, as a logical
/// or a compiled name. F# looks an entity up by both, and finds only one of the two. No
/// compiler writes entities like this.
fn twice_named(pickled: &PickledCcu, holder: u32) -> Result<Option<&str>, String> {
    let entity = |stamp| {
        let entity = pickled.tables.tycons.get(stamp);
        entity.map_err(|error| error.to_string())
    };
    let mut named: HashMap<&str, u32> = HashMap::new();
    for &child in &entity(holder)?.module_type.entities {
        let entity = entity(child)?;
        for name in std::iter::once(&entity.logical_name).chain(&entity.compiled_name) {
            if *named.entry(name).or_insert(child) != child {
                return Ok(Some(name));
            }
        }
    }
    Ok(None)
}

/// The names of `entity`'s union cases.
fn union_case_names(entity: &PickledEntity) -> Vec<PickledName> {
    let cases: &[PickledUnionCase] = match &entity.repr {
        PickledTyconRepr::Union(cases) => cases,
        PickledTyconRepr::UnionWithStaticFields { cases, .. } => cases,
        _ => &[],
    };
    let shown = entity.repr_access.is_empty();
    let cases = cases.iter();
    each_name_once(cases.map(|c| (&*c.ident.name, shown && c.access.is_empty())))
}

/// The names of the fields of `entity`, and of `vals`: a module's values, or what may be a
/// type's members. `foreign` has the names of whatever else F# may find there, which isn't
/// taken for public.
fn member_names(
    entity: &PickledEntity,
    vals: &[&PickledVal],
    foreign: &[String],
) -> Vec<PickledName> {
    let of_an_exception: &[PickledRecdField] = match &entity.exn_repr {
        PickledExnRepr::Fresh(fields) => fields,
        _ => &[],
    };
    let fields: &[PickledRecdField] = match &entity.repr {
        PickledTyconRepr::Record(fields) => fields,
        PickledTyconRepr::FSharpObjectModel(model) => &model.rfields,
        PickledTyconRepr::UnionWithStaticFields { objmodel, .. } => &objmodel.rfields,
        _ => &[],
    };
    let shown = entity.repr_access.is_empty();
    let fields = of_an_exception.iter().chain(fields);
    let fields = fields.map(|f| (&*f.ident.name, shown && f.access.is_empty()));
    let vals = vals.iter().flat_map(|val| {
        let name = val.logical_name.as_str();
        let is_an_accessor = val.member_info.as_ref().is_some_and(|member| {
            matches!(
                member.flags.kind,
                PickledMemberKind::PropertyGet | PickledMemberKind::PropertySet
            )
        });
        let property = accessed_property(name).filter(|_| is_an_accessor);
        let names = std::iter::once(name).chain(property);
        names.map(|name| (name, val.access.is_empty()))
    });
    // One of these may be a property's accessor.
    let foreign = foreign.iter().flat_map(|name| {
        let names = std::iter::once(name.as_str()).chain(accessed_property(name));
        names.map(|name| (name, false))
    });
    each_name_once(fields.chain(vals).chain(foreign))
}

/// The property that `name` is the name of an accessor of. As F# does
/// (`TryChopPropertyName`), it takes `Size` from `get_Size` and `set_Size`, and from either
/// after a type's name and a dot.
fn accessed_property<'a>(name: &'a str) -> Option<&'a str> {
    let accessed = |name: &'a str| -> Option<&'a str> {
        let prefixes = ["get_", "set_"].into_iter();
        prefixes
            .filter_map(|prefix| name.strip_prefix(prefix))
            .next()
    };
    accessed(name).or_else(|| accessed(name.split_once('.')?.1))
}

/// Each name in `declared` once. That has the name of each of some things, and
/// whether the thing is public.
fn each_name_once<'a>(declared: impl Iterator<Item = (&'a str, bool)>) -> Vec<PickledName> {
    let mut all_public: BTreeMap<&str, bool> = BTreeMap::new();
    for (name, public) in declared {
        *all_public.entry(name).or_insert(true) &= public;
    }
    let names = all_public.into_iter();
    names
        .map(|(name, all_public)| PickledName {
            name: name.to_owned(),
            all_public,
        })
        .collect()
}

/// FCS's `EntityFlags.IsModuleOrNamespace` bit.
const MODULE_OR_NAMESPACE: i64 = 0b1;

/// Whether `entity` is a module or a namespace that F# can find by a name which its logical
/// name doesn't show. F# finds one by its compiled name too, and it drops six letters from
/// the name of a module that is marked as having the suffix `Module`. No compiler writes a
/// module with another compiled name, or with the mark and without the suffix.
fn is_misnamed(entity: &PickledEntity) -> bool {
    let name = &entity.logical_name;
    let is_renamed = entity.compiled_name.as_ref().is_some_and(|n| n != name);
    let is_marked = entity.module_type.is_type == IsType::FSharpModuleWithSuffix;
    entity.flags & MODULE_OR_NAMESPACE != 0
        && (is_renamed || is_marked && !name.ends_with("Module"))
}

fn pickled_entity_kind(entity: &PickledEntity) -> PickledEntityKind {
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
