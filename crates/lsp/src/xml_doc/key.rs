//! Find a referenced symbol's documentation ID, the key used in a DLL's XML file.
//!
//! For example, `T:System.String` names a type. Member IDs can also encode
//! parameters. F# can erase information from a member's signature when generating IL,
//! so reconstructing an ID from that IL could lead to another member's documentation.
//! [`doc_key`] reports an error when the available metadata doesn't identify a safe
//! key.
//!
//! Use [`KeyCensus`] to check for duplicate keys in one assembly and [`DocIdIndex`]
//! to resolve references across assemblies.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use borzoi_assembly::Member;
use borzoi_assembly::doc_id::{
    DocIdDialect, TypeDocName, member_doc_id, method_id_head, type_doc_name,
};
use borzoi_sema::{AssemblyEnv, EntityHandle, MemberIndex};

/// A referenced symbol whose documentation we want to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocTarget {
    Entity(EntityHandle),
    Member {
        parent: EntityHandle,
        idx: MemberIndex,
    },
}

impl DocTarget {
    /// The entity whose assembly the symbol belongs to.
    pub fn owner(self) -> EntityHandle {
        match self {
            DocTarget::Entity(handle) => handle,
            DocTarget::Member { parent, .. } => parent,
        }
    }
}

/// Why a symbol has no documentation-comment ID to look up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// The entity is not reachable from any top-level type in the env, so its
    /// enclosing chain — and hence its ID — is unknown.
    Unplaced,
    /// Another target of the same assembly generates the same ID.
    Shared,
    /// A member of an assembly the F# compiler may have written: the doc file
    /// keys it from its F# signature, which the IL-derived ID need not match.
    FSharpMember,
    /// A target of an assembly whose [`DocIdDialect`] the env does not record.
    DialectUnknown,
    /// The entity, or one enclosing it, has no name in the dialect asked
    /// about ([`type_doc_name`] declines it).
    Unnamed,
}

/// Documentation IDs shared by multiple symbols in the same assembly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyCensus {
    shared: HashSet<String>,
}

impl KeyCensus {
    /// The census of the assembly read from `dll`: every target under the
    /// env's top-level types whose [`AssemblyEnv::assembly_path`] is `dll`.
    pub fn of_assembly(env: &AssemblyEnv, dll: &Path) -> KeyCensus {
        let mut seen: HashSet<String> = HashSet::new();
        let mut shared: HashSet<String> = HashSet::new();
        let mut note = |key: String| {
            if !seen.insert(key.clone()) {
                shared.insert(key);
            }
        };
        fn walk(
            env: &AssemblyEnv,
            handle: EntityHandle,
            enclosing: Option<&TypeDocName>,
            dialect: DocIdDialect,
            note: &mut impl FnMut(String),
        ) {
            let entity = env.entity(handle);
            // An entity without a name keys nothing, and nor does anything
            // beneath it: `doc_key` refuses them all.
            let Some(name) = type_doc_name(entity, enclosing, dialect) else {
                return;
            };
            note(name.type_id());
            for member in &entity.members {
                note(member_doc_id(&name, member));
            }
            for &child in env.children(handle) {
                walk(env, child, Some(&name), dialect, note);
            }
        }
        for &root in env.top_level_handles() {
            if env.assembly_path(root) != Some(dll) {
                continue;
            }
            // `doc_key` refuses every target of an assembly of unknown
            // dialect, so its census need count nothing.
            if let Some(dialect) = env.doc_id_dialect(root) {
                walk(env, root, None, dialect, &mut note);
            }
        }
        KeyCensus { shared }
    }

    /// How many keys the assembly generates more than once.
    pub fn shared_keys(&self) -> usize {
        self.shared.len()
    }
}

/// Look up symbols by documentation ID. Several symbols can have the same ID,
/// especially across assemblies.
#[derive(Debug, Clone, Default)]
pub struct DocIdIndex {
    by_key: HashMap<String, Vec<DocTarget>>,
    /// [`method_id_head`] of every accessor.
    accessor_heads: HashSet<String>,
    /// The `T:` IDs of the types some accessor of which has no recorded
    /// name, so that any method ID of the type may be an accessor's.
    unnamed_accessor_types: HashSet<String>,
    /// The namespaces (dotted) of the top-level types read in F#'s source
    /// view, or for one in the global namespace its name (with its arity
    /// suffix, and without): that view does not show every metadata type
    /// beneath them.
    fsharp_prefixes: HashSet<String>,
    /// Whether some indexed type is a No-PIA local type
    /// ([`borzoi_assembly::Entity::is_no_pia_local`]), which Roslyn's
    /// importer hides from name lookup.
    has_no_pia_local_type: bool,
}

impl DocIdIndex {
    /// The index of every target under every top-level type of `env`.
    pub fn of_env(env: &AssemblyEnv) -> DocIdIndex {
        Self::of_roots(env, |_| true)
    }

    /// The index of the targets of one assembly of `env`: those under the
    /// top-level types read from `dll`.
    pub fn of_assembly(env: &AssemblyEnv, dll: &Path) -> DocIdIndex {
        Self::of_roots(env, |root| env.assembly_path(root) == Some(dll))
    }

    fn of_roots(env: &AssemblyEnv, include: impl Fn(EntityHandle) -> bool) -> DocIdIndex {
        fn walk(
            env: &AssemblyEnv,
            handle: EntityHandle,
            enclosing: Option<&TypeDocName>,
            index: &mut DocIdIndex,
        ) {
            let entity = env.entity(handle);
            index.has_no_pia_local_type |= entity.is_no_pia_local;
            let Some(name) = type_doc_name(entity, enclosing, DocIdDialect::Metadata) else {
                return;
            };
            index
                .by_key
                .entry(name.type_id())
                .or_default()
                .push(DocTarget::Entity(handle));
            for idx in env.member_indices(handle) {
                let member = env.member_at(handle, idx);
                index
                    .by_key
                    .entry(member_doc_id(&name, member))
                    .or_default()
                    .push(DocTarget::Member {
                        parent: handle,
                        idx,
                    });
                let (slots, accessors) = match member {
                    Member::Property(p) => (
                        &p.accessor_slots,
                        usize::from(p.has_getter) + usize::from(p.has_setter),
                    ),
                    // An event has `add` and `remove`, and perhaps `fire`.
                    Member::Event(e) => (&e.accessor_slots, 2),
                    Member::Method(_) | Member::Field(_) => continue,
                };
                if slots.len() < accessors || slots.iter().any(|s| s.name.is_empty()) {
                    index.unnamed_accessor_types.insert(name.type_id());
                }
                for slot in slots.iter().filter(|s| !s.name.is_empty()) {
                    index
                        .accessor_heads
                        .insert(method_id_head(&name, &slot.name));
                }
            }
            for &child in env.children(handle) {
                walk(env, child, Some(&name), index);
            }
        }
        let mut index = DocIdIndex::default();
        for &root in env.top_level_handles() {
            if include(root) {
                walk(env, root, None, &mut index);
                if env.has_authoritative_fsharp_signature(root) {
                    let entity = env.entity(root);
                    if entity.namespace.is_empty() {
                        // As either dialect's ID spells it (`` G`1 ``), and as
                        // bare.
                        for dialect in [DocIdDialect::Metadata, DocIdDialect::FSharp] {
                            if let Some(name) = type_doc_name(entity, None, dialect) {
                                index.fsharp_prefixes.insert(name.full().to_string());
                            }
                        }
                        index.fsharp_prefixes.insert(entity.name.clone());
                    } else {
                        index.fsharp_prefixes.insert(entity.namespace.join("."));
                    }
                }
            }
        }
        index
    }

    /// Whether `key` may be the ID of some property's or event's accessor:
    /// a method ID whose head an accessor carries, or any method ID of a type
    /// with an accessor whose name was not recorded.
    pub fn may_name_an_accessor(&self, key: &str) -> bool {
        let Some(rest) = key.strip_prefix("M:") else {
            return false;
        };
        // The declaring type is a generic definition, whose name may carry
        // `` `n `` but never `(` or `~`; those start the parameters and a
        // conversion's return type. A method's own arity is the `` ``n ``
        // ending what remains.
        let head = &key[..2 + rest.find(['(', '~']).unwrap_or(rest.len())];
        let head = match head.rfind("``") {
            Some(at) if head[at + 2..].bytes().all(|b| b.is_ascii_digit()) => &head[..at],
            _ => head,
        };
        if self.accessor_heads.contains(head) {
            return true;
        }
        // Member names escape `.` to `#`, so the last `.` ends the type.
        head.rfind('.').is_some_and(|dot| {
            self.unnamed_accessor_types
                .contains(&format!("T:{}", &head[2..dot]))
        })
    }

    /// Whether some proper dotted prefix of `key`'s path (after its `X:`, up
    /// to any parameters) is a namespace a type read in F#'s source view
    /// occupies — or, for one in the global namespace, that type's name.
    pub fn under_an_fsharp_prefix(&self, key: &str) -> bool {
        let Some((_, rest)) = key.split_once(':') else {
            return false;
        };
        let path = rest.split(['(', '~']).next().unwrap_or(rest);
        path.match_indices('.')
            .any(|(dot, _)| self.fsharp_prefixes.contains(&path[..dot]))
    }

    /// Whether some indexed type is a No-PIA local type.
    pub fn has_no_pia_local_type(&self) -> bool {
        self.has_no_pia_local_type
    }

    /// Every target whose ID is `key`.
    pub fn targets(&self, key: &str) -> &[DocTarget] {
        self.by_key.get(key).map_or(&[], Vec::as_slice)
    }
}

/// The documentation-comment ID of `target` in its assembly's doc file,
/// refused when `census` (the census of `target`'s assembly) records it as
/// generated more than once, when the env does not record the assembly's
/// dialect, and for a member unless its assembly's doc file is keyed in the
/// [`DocIdDialect::Metadata`] dialect.
pub fn doc_key(
    env: &AssemblyEnv,
    census: &KeyCensus,
    target: DocTarget,
) -> Result<String, KeyError> {
    let dialect = env
        .doc_id_dialect(target.owner())
        .ok_or(KeyError::DialectUnknown)?;
    let key = match (target, dialect) {
        (DocTarget::Entity(handle), _) => type_name(env, handle, dialect)?.type_id(),
        (DocTarget::Member { parent, idx }, DocIdDialect::Metadata) => member_doc_id(
            &type_name(env, parent, dialect)?,
            env.member_at(parent, idx),
        ),
        (DocTarget::Member { .. }, DocIdDialect::FSharp) => return Err(KeyError::FSharpMember),
    };
    if census.shared.contains(&key) {
        Err(KeyError::Shared)
    } else {
        Ok(key)
    }
}

/// The doc-ID type name of `handle` in `dialect`, threaded down its enclosing
/// chain.
pub fn type_name(
    env: &AssemblyEnv,
    handle: EntityHandle,
    dialect: DocIdDialect,
) -> Result<TypeDocName, KeyError> {
    let chain = env
        .enclosing_chain_from_root(handle)
        .ok_or(KeyError::Unplaced)?;
    let mut name: Option<TypeDocName> = None;
    for link in chain {
        name =
            Some(type_doc_name(env.entity(link), name.as_ref(), dialect).ok_or(KeyError::Unnamed)?);
    }
    // A chain from a root is never empty: it ends at `handle`.
    name.ok_or(KeyError::Unplaced)
}

/// The doc-ID type name of `handle` as Roslyn spells it — what a cref names,
/// and what [`DocIdIndex`] is keyed by.
pub fn roslyn_type_name(env: &AssemblyEnv, handle: EntityHandle) -> Result<TypeDocName, KeyError> {
    type_name(env, handle, DocIdDialect::Metadata)
}
