//! What an assembly shows its **friends** and no one else: the assemblies its
//! `[<assembly: InternalsVisibleTo>]` attributes name, and the names of the
//! declarations a friend can see and an outsider can't.
//!
//! F# lets a referencing assembly see a referenced one's internals when one
//! of those attributes names it (`AddNonLocalCcu`, CheckDeclarations.fs): it
//! reads each argument with `System.Reflection.AssemblyName(arg).Name` and
//! compares that with its own assembly's name, and an argument that doesn't
//! parse names nobody. The arguments come from the manifest's attributes
//! whose type is `System.Runtime.CompilerServices.InternalsVisibleToAttribute`
//! with one string argument (`GetInternalsVisibleToAttributes`,
//! CompilerImports.fs; `TryFindInternalsVisibleToAttr`, which reads nothing
//! from a null one).
//!
//! A friend then sees what is `internal`, but not what is `private`. In an F#
//! signature, a declaration's access is a list of paths it may be used from
//! (`TAccess`): empty for public, the assembly's root for `internal`, and an
//! enclosing module or type for `private`. A friend uses it from the root of
//! the declaring assembly (`addInternalsAccessibility`), which reaches only
//! paths that are empty (`canAccessCompPathFrom`). In .NET metadata, a friend
//! sees `assembly`, `famorassem` and `famandassem` members and the types of
//! those visibilities, as well as public ones.

use std::collections::{BTreeMap, BTreeSet};

use crate::ecma335_assembly::MAX_NESTING_DEPTH;
use crate::fsharp_pickle::model::{
    PickledAccess, PickledCcu, PickledEntity, PickledExnRepr, PickledMemberKind, PickledRecdField,
    PickledTcRef, PickledTyconRepr, PickledUnionCase,
};
use crate::reader::{Accessibility, EnumWidths, FixedArg, Image, MemberAccess, TypeDefId};

/// What an assembly's `InternalsVisibleTo` attributes name, and what its
/// friends see that others don't.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Friends {
    /// One entry for each attribute that is, or may be, an
    /// `InternalsVisibleTo`, in manifest order. Empty when the assembly names
    /// no friend.
    pub declarations: Vec<FriendEntry>,
    /// The names of what a friend sees and an outsider doesn't.
    pub names: FriendOnlyNames,
}

/// One attribute that is, or may be, an `InternalsVisibleTo`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FriendEntry {
    /// An `InternalsVisibleTo` naming this simple assembly name, or naming
    /// nobody (an argument `AssemblyName` refuses), but never another name.
    Named(String),
    /// An attribute that may name any assembly, and why we can't say which.
    Unread(String),
}

/// The names of the declarations a friend sees and an outsider doesn't, each
/// with the ways a use can reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FriendOnlyNames {
    /// Every name such a declaration answers to: types, modules, values,
    /// members, union cases, record and exception fields, and the cases of
    /// active patterns, by their logical and compiled names, each with every
    /// declaration of that name. A name that some public declaration has too
    /// is still here.
    Read(BTreeMap<String, Vec<FriendOnly>>),
    /// We couldn't read them, so they may be any name, reached anywhere.
    Unread(String),
}

impl Default for FriendOnlyNames {
    fn default() -> Self {
        FriendOnlyNames::Read(BTreeMap::new())
    }
}

/// How a use can reach one friend-only declaration.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FriendOnly {
    /// The path a dotted use's qualifier ends with where it names this
    /// declaration: the type of a member, union case or field, else the
    /// module or namespace that holds it. Logical names. Empty for a member
    /// whose type can't be read, which any qualifier reaches.
    pub qualifier: Vec<String>,
    /// The modules and namespaces whose being open, or in scope, lets a use
    /// name it without a qualifier: the one that holds it (the type's holder,
    /// for a union case or a field), and, where that is an `[<AutoOpen>]`
    /// module, what holds that in turn. An empty path is the root, in scope
    /// everywhere. Empty for a member.
    pub opened_by: Vec<Vec<String>>,
    /// A member or a field, which a dotted use may reach through a value of
    /// its type, whatever the qualifier says. Neither is reached by a name
    /// without a qualifier: a record's label is, in a record expression or
    /// pattern, which the resolver doesn't answer for.
    pub through_a_value: bool,
    /// A module, which no type annotation names (though one may qualify a
    /// type there).
    pub module: bool,
}

impl Friends {
    /// Whether the assembly has an `InternalsVisibleTo`, or something that
    /// may be one, whoever it names: F# then lets that assembly see the
    /// friend-only declarations.
    pub fn grants_any(&self) -> bool {
        !self.declarations.is_empty()
    }
}

/// The simple name `AssemblyName(arg).Name` gives `arg`, where `arg` is in a
/// spelling whose name we can be sure of: the text before its first comma is
/// non-empty and made of ASCII letters, digits, `_`, `.` and `-`. Such text
/// holds nothing the parser rewrites (no quote, escape or white space), so
/// the parser either gives that text as the name or refuses the whole
/// argument, whatever follows the comma. Any other spelling is `None`: the
/// parser may read a name from it that the text doesn't show.
pub fn certain_simple_name(arg: &str) -> Option<&str> {
    let token = arg.split_once(',').map_or(arg, |(token, _)| token);
    let plain = !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    plain.then_some(token)
}

/// The attribute's full name, as F# matches it (`classifyILAttrib`).
const IVT: (&str, &str) = (
    "System.Runtime.CompilerServices",
    "InternalsVisibleToAttribute",
);

/// The `InternalsVisibleTo` declarations of `image`'s manifest.
pub(crate) fn declarations(image: &Image) -> Vec<FriendEntry> {
    let widths = EnumWidths::new();
    let mut entries = Vec::new();
    for raw in &image.assembly_attributes {
        let owner = match image.attribute_owning_type(raw) {
            Ok(owner) => owner,
            Err(e) => {
                entries.push(FriendEntry::Unread(format!(
                    "an assembly attribute's type can't be named ({e:?})"
                )));
                continue;
            }
        };
        // F# joins the namespace and the name before it compares them, so
        // where the reader splits them doesn't matter.
        let joined = if owner.namespace.is_empty() {
            owner.name.clone()
        } else {
            format!("{}.{}", owner.namespace, owner.name)
        };
        if joined != format!("{}.{}", IVT.0, IVT.1) {
            continue;
        }
        let decoded = match image.decode_attribute(raw, &widths) {
            Ok(decoded) => decoded,
            Err(e) => {
                entries.push(FriendEntry::Unread(format!(
                    "an InternalsVisibleTo doesn't decode ({e:?})"
                )));
                continue;
            }
        };
        match decoded.fixed_args.as_slice() {
            [FixedArg::String(Some(arg))] => entries.push(match certain_simple_name(arg) {
                Some(name) => FriendEntry::Named(name.to_string()),
                None => FriendEntry::Unread(format!(
                    "an InternalsVisibleTo whose name we can't be sure of ({arg:?})"
                )),
            }),
            // `TryFindInternalsVisibleToAttr` reads nothing from either.
            [] | [FixedArg::String(None)] => {}
            other => entries.push(FriendEntry::Unread(format!(
                "an InternalsVisibleTo with other arguments ({other:?})"
            ))),
        }
    }
    entries
}

/// How far a declaration can be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reach {
    /// A friend can see it.
    friend: bool,
    /// Everyone can see it.
    public: bool,
}

impl Reach {
    const PUBLIC: Reach = Reach {
        friend: true,
        public: true,
    };

    /// The reach of a declaration with `access` inside one of this reach.
    fn within(self, access: &PickledAccess) -> Reach {
        Reach {
            friend: self.friend && access.iter().all(|path| path.path.is_empty()),
            public: self.public && access.is_empty(),
        }
    }

    fn friend_only(self) -> bool {
        self.friend && !self.public
    }
}

/// Add one friend-only declaration under each of `names`.
fn add(out: &mut BTreeMap<String, Vec<FriendOnly>>, names: &[String], reach: &FriendOnly) {
    for name in names {
        out.entry(name.clone()).or_default().push(reach.clone());
    }
}

/// Whether `attribs` carries an attribute named `AutoOpenAttribute`. Any
/// such attribute counts, whichever its namespace: counting one too many
/// only reaches a name from more places.
fn auto_open(
    pickled: &PickledCcu,
    attribs: &[crate::fsharp_pickle::model::PickledAttribute],
) -> bool {
    attribs.iter().any(|a| match &a.tcref {
        PickledTcRef::NonLocal(index) => pickled
            .header
            .nlerefs
            .get(*index as usize)
            .and_then(|nle| nle.path.last())
            .and_then(|&i| pickled.header.strings.get(i as usize))
            .is_some_and(|name| name == "AutoOpenAttribute"),
        PickledTcRef::Local(stamp) => pickled
            .tables
            .tycons
            .get(*stamp)
            .is_ok_and(|e| e.logical_name == "AutoOpenAttribute"),
    })
}

/// One entity of the walk: where it is, how far it can be seen, and what
/// opens bring its contents in.
struct Frame {
    stamp: u32,
    reach: Reach,
    /// Its logical path, the root's empty.
    path: Vec<String>,
    /// The paths whose being open brings in what it holds.
    opened_by: Vec<Vec<String>>,
    depth: usize,
}

/// The names a friend sees in an F# signature and an outsider doesn't, each
/// with how a use can reach it, or why we can't read them.
pub(crate) fn pickled_names(
    pickled: &PickledCcu,
) -> Result<BTreeMap<String, Vec<FriendOnly>>, String> {
    let entity = |stamp: u32| {
        pickled
            .tables
            .tycons
            .get(stamp)
            .map_err(|error| error.to_string())
    };
    // Each entity's reach and path, by stamp, so a member can be read with
    // the type it belongs to.
    let mut seen: Vec<Option<(Reach, Vec<String>)>> = vec![None; pickled.tables.tycons.len()];
    let mut out = BTreeMap::new();
    let mut stack = vec![Frame {
        stamp: pickled.root_entity,
        reach: Reach::PUBLIC,
        path: Vec::new(),
        opened_by: vec![Vec::new()],
        depth: 0,
    }];
    let mut held: Vec<Held<'_>> = Vec::new();
    while let Some(frame) = stack.pop() {
        if frame.depth > MAX_NESTING_DEPTH {
            return Err(format!(
                "the pickle's entity graph is cyclic or deeper than {} at stamp {}",
                MAX_NESTING_DEPTH, frame.stamp
            ));
        }
        let e = entity(frame.stamp)?;
        if let Some(slot) = seen.get_mut(frame.stamp as usize) {
            *slot = Some((frame.reach, frame.path.clone()));
        }
        if !frame.reach.friend {
            // Nothing inside a private entity can be seen by a friend.
            continue;
        }
        // What `e` holds is brought in by opening `e`, or, for an
        // `[<AutoOpen>]` module, by what opens its holder. A type's cases and
        // fields are brought in where the type is.
        let is_module_or_namespace = e.flags & 1 != 0;
        let inner_opened_by = if frame.depth == 0 {
            frame.opened_by.clone()
        } else if is_module_or_namespace {
            let mut opened_by = vec![frame.path.clone()];
            if auto_open(pickled, &e.attribs) {
                opened_by.extend(frame.opened_by.iter().cloned());
            }
            opened_by
        } else {
            frame.opened_by.clone()
        };
        entity_contents(&mut out, e, frame.reach, &frame.path, &frame.opened_by);
        held.push((e, frame.reach, frame.path.clone(), inner_opened_by.clone()));
        for &child in &e.module_type.entities {
            let c = entity(child)?;
            let reach = frame.reach.within(&c.access);
            let mut path = frame.path.clone();
            path.push(without_arity(&c.logical_name));
            if reach.friend_only() {
                add(
                    &mut out,
                    &entity_names(c),
                    &FriendOnly {
                        qualifier: frame.path.clone(),
                        opened_by: inner_opened_by.clone(),
                        through_a_value: false,
                        module: c.flags & 1 != 0,
                    },
                );
            }
            stack.push(Frame {
                stamp: child,
                reach,
                path,
                opened_by: inner_opened_by.clone(),
                depth: frame.depth + 1,
            });
        }
    }
    // A module's values, and the members of the types it holds, which sit in
    // its list of values too. A value is found by its name, so one inside a
    // friend-only module is friend-only. A member is found through a value
    // or a type it belongs to, so it is friend-only only if it is itself:
    // a public member of an internal type (its `Equals`, say) answers only
    // where that type does, whose own name is friend-only.
    for (e, here, path, opened_by) in held {
        for &index in &e.module_type.vals {
            let v = pickled
                .tables
                .vals
                .get(index)
                .map_err(|error| error.to_string())?;
            let (at, reach) = match &v.member_info {
                None => (
                    here.within(&v.access),
                    FriendOnly {
                        qualifier: path.clone(),
                        opened_by: opened_by.clone(),
                        through_a_value: false,
                        module: false,
                    },
                ),
                Some(m) => {
                    // The type it belongs to, by its stamp or by its path. Where
                    // neither reads, its path is left empty, which a use's
                    // qualifier always reaches.
                    let (parent, parent_path) = match &m.apparent_parent {
                        PickledTcRef::Local(stamp) => seen
                            .get(*stamp as usize)
                            .cloned()
                            .flatten()
                            .unwrap_or((here, Vec::new())),
                        PickledTcRef::NonLocal(index) => (
                            here,
                            pickled
                                .header
                                .nlerefs
                                .get(*index as usize)
                                .and_then(|nle| {
                                    nle.path
                                        .iter()
                                        .map(|&i| {
                                            pickled
                                                .header
                                                .strings
                                                .get(i as usize)
                                                .map(|s| without_arity(s))
                                        })
                                        .collect::<Option<Vec<String>>>()
                                })
                                .unwrap_or_default(),
                        ),
                    };
                    let own = Reach::PUBLIC.within(&v.access);
                    (
                        Reach {
                            friend: here.friend && parent.friend && own.friend,
                            public: own.public,
                        },
                        FriendOnly {
                            qualifier: parent_path,
                            opened_by: Vec::new(),
                            through_a_value: true,
                            module: false,
                        },
                    )
                }
            };
            if at.friend_only() {
                let mut names = vec![v.logical_name.clone()];
                names.extend(v.compiled_name.iter().cloned());
                let accessor = v.member_info.as_ref().and_then(|m| match m.flags.kind {
                    PickledMemberKind::PropertyGet => Some("get_"),
                    PickledMemberKind::PropertySet => Some("set_"),
                    _ => None,
                });
                if let Some(prefix) = accessor {
                    names.push(match v.logical_name.strip_prefix(prefix) {
                        Some(bare) => bare.to_string(),
                        None => format!("{prefix}{}", v.logical_name),
                    });
                }
                names.extend(active_pattern_cases(&v.logical_name));
                add(&mut out, &names, &reach);
            }
        }
    }
    Ok(out)
}

/// A type whose members, cases and fields are read once every entity has
/// been: the type, its reach, its path and what opens it.
type Held<'a> = (&'a PickledEntity, Reach, Vec<String>, Vec<Vec<String>>);

/// `name` without a generic arity suffix (`` U`1 `` is `U`), as source
/// writes a path through a generic type.
fn without_arity(name: &str) -> String {
    name.split('`').next().unwrap_or(name).to_string()
}

/// The names a type, module or exception answers to: its logical and
/// compiled names, and a module's without its `Module` suffix.
fn entity_names(e: &PickledEntity) -> Vec<String> {
    let mut names = Vec::new();
    for name in std::iter::once(&e.logical_name).chain(e.compiled_name.as_ref()) {
        let bare = name.split('`').next().unwrap_or(name);
        names.push(name.clone());
        names.push(bare.to_string());
        if let Some(stem) = bare.strip_suffix("Module").filter(|s| !s.is_empty()) {
            names.push(stem.to_string());
        }
    }
    names.sort();
    names.dedup();
    names
}

/// The friend-only union cases and fields of the entity `e` at `path`,
/// whose own reach is `here` and whose holder is opened by `opened_by`.
fn entity_contents(
    out: &mut BTreeMap<String, Vec<FriendOnly>>,
    e: &PickledEntity,
    here: Reach,
    path: &[String],
    opened_by: &[Vec<String>],
) {
    let repr = here.within(&e.repr_access);
    let case = FriendOnly {
        qualifier: path.to_vec(),
        opened_by: opened_by.to_vec(),
        through_a_value: false,
        module: false,
    };
    let field = FriendOnly {
        through_a_value: true,
        ..case.clone()
    };
    let fields =
        |out: &mut BTreeMap<String, Vec<FriendOnly>>, fields: &[PickledRecdField], outer: Reach| {
            for f in fields {
                if outer.within(&f.access).friend_only() {
                    add(out, std::slice::from_ref(&f.ident.name), &field);
                }
            }
        };
    let cases = |out: &mut BTreeMap<String, Vec<FriendOnly>>, cases: &[PickledUnionCase]| {
        for c in cases {
            let at = repr.within(&c.access);
            if at.friend_only() {
                add(out, std::slice::from_ref(&c.ident.name), &case);
            }
            fields(out, &c.fields, at);
        }
    };
    match &e.repr {
        PickledTyconRepr::Record(rfields) => fields(out, rfields, repr),
        PickledTyconRepr::Union(union) => cases(out, union),
        PickledTyconRepr::FSharpObjectModel(model) => fields(out, &model.rfields, repr),
        PickledTyconRepr::UnionWithStaticFields {
            cases: union,
            objmodel,
        } => {
            cases(out, union);
            fields(out, &objmodel.rfields, repr);
        }
        PickledTyconRepr::NoRepr
        | PickledTyconRepr::AsmRepr(_)
        | PickledTyconRepr::Measureable(_) => {}
    }
    if let PickledExnRepr::Fresh(exn) = &e.exn_repr {
        fields(out, exn, here);
    }
}

/// The cases of an active pattern whose logical name is `name`
/// (`|Even|Odd|`, `|Parse|_|`).
fn active_pattern_cases(name: &str) -> Vec<String> {
    match name.strip_prefix('|').and_then(|n| n.strip_suffix('|')) {
        Some(inner) => inner
            .split('|')
            .filter(|c| !c.is_empty() && *c != "_")
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    }
}

/// The names a friend sees in `image`'s .NET metadata and an outsider
/// doesn't: its types, and their methods, fields, properties and events,
/// each with how a use can reach it.
pub(crate) fn il_names(image: &Image) -> Result<BTreeMap<String, Vec<FriendOnly>>, String> {
    let mut out = BTreeMap::new();
    for (i, td) in image.type_defs.iter().enumerate() {
        let mut at = Reach::PUBLIC;
        let mut walk = Some(TypeDefId(i as u32));
        let mut chain = Vec::new();
        let mut namespace = String::new();
        while let Some(TypeDefId(id)) = walk {
            if chain.len() > MAX_NESTING_DEPTH {
                return Err(format!("TypeDef row {i}'s nesting is cyclic or too deep"));
            }
            let t = image
                .type_defs
                .get(id as usize)
                .ok_or_else(|| format!("TypeDef row {i} is nested in a missing row {id}"))?;
            at = il_type_reach(at, t.accessibility);
            chain.push(
                t.name
                    .name
                    .split('`')
                    .next()
                    .unwrap_or(&t.name.name)
                    .to_string(),
            );
            namespace = t.name.namespace.clone();
            walk = t.enclosing;
        }
        if !at.friend {
            continue;
        }
        chain.reverse();
        let mut path: Vec<String> = namespace
            .split('.')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        path.extend(chain);
        let holder = path[..path.len() - 1].to_vec();
        if at.friend_only() {
            let bare = td.name.name.split('`').next().unwrap_or(&td.name.name);
            add(
                &mut out,
                &[td.name.name.clone(), bare.to_string()],
                &FriendOnly {
                    qualifier: holder.clone(),
                    opened_by: vec![holder],
                    through_a_value: false,
                    module: false,
                },
            );
        }
        let member_reach = FriendOnly {
            qualifier: path,
            opened_by: Vec::new(),
            through_a_value: true,
            module: false,
        };
        let member = |access: &Result<MemberAccess, _>| {
            let own = match access {
                Ok(MemberAccess::Public) => Reach::PUBLIC,
                Ok(
                    MemberAccess::Assembly | MemberAccess::FamOrAssem | MemberAccess::FamAndAssem,
                ) => Reach {
                    friend: true,
                    public: false,
                },
                // Not something a friend sees, or not something F# reads.
                Ok(MemberAccess::Private | MemberAccess::Family) | Err(_) => Reach {
                    friend: false,
                    public: false,
                },
            };
            // As for an F# member: friend-only only if it is itself.
            Reach {
                friend: at.friend && own.friend,
                public: own.public,
            }
            .friend_only()
        };
        let mut accessors = BTreeSet::new();
        for m in &td.methods {
            if member(&m.accessibility) {
                add(&mut out, std::slice::from_ref(&m.name), &member_reach);
                accessors.insert(m.name.as_str());
            }
        }
        for f in &td.fields {
            if member(&f.accessibility) {
                add(&mut out, std::slice::from_ref(&f.name), &member_reach);
            }
        }
        // A property or an event is seen as far as an accessor is.
        let through = |prefixes: &[&str], name: &str| {
            prefixes
                .iter()
                .any(|p| accessors.contains(format!("{p}{name}").as_str()))
        };
        for p in &td.properties {
            if through(&["get_", "set_"], &p.name) {
                add(&mut out, std::slice::from_ref(&p.name), &member_reach);
            }
        }
        for e in &td.events {
            if through(&["add_", "remove_", "raise_"], &e.name) {
                add(&mut out, std::slice::from_ref(&e.name), &member_reach);
            }
        }
    }
    Ok(out)
}

/// The reach of a type of `accessibility` inside one of reach `outer`.
fn il_type_reach(outer: Reach, accessibility: Accessibility) -> Reach {
    let own = match accessibility {
        Accessibility::Public => Reach::PUBLIC,
        Accessibility::Assembly | Accessibility::FamOrAssem | Accessibility::FamAndAssem => Reach {
            friend: true,
            public: false,
        },
        Accessibility::Private | Accessibility::Family => Reach {
            friend: false,
            public: false,
        },
    };
    Reach {
        friend: outer.friend && own.friend,
        public: outer.public && own.public,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_certain_only_in_the_plain_spelling() {
        assert_eq!(certain_simple_name("Lib.Tests"), Some("Lib.Tests"));
        assert_eq!(
            certain_simple_name("Lib.Tests, PublicKey=0024000004800000"),
            Some("Lib.Tests")
        );
        assert_eq!(certain_simple_name("a-b_c.9"), Some("a-b_c.9"));
        for other in [
            "",
            ",PublicKey=00",
            " Lib",
            "Lib ",
            "\"Lib\"",
            "Li\\,b",
            "Lib\t",
            "Lïb",
            "Lib=1",
        ] {
            assert_eq!(certain_simple_name(other), None, "{other:?}");
        }
    }

    #[test]
    fn any_declaration_is_a_grant() {
        assert!(!Friends::default().grants_any());
        for entry in [
            FriendEntry::Named("App".into()),
            FriendEntry::Unread("?".into()),
        ] {
            let friends = Friends {
                declarations: vec![entry],
                names: FriendOnlyNames::default(),
            };
            assert!(friends.grants_any());
        }
    }

    #[test]
    fn active_pattern_cases_are_names() {
        assert_eq!(active_pattern_cases("|Even|Odd|"), ["Even", "Odd"]);
        assert_eq!(active_pattern_cases("|Parse|_|"), ["Parse"]);
        assert!(active_pattern_cases("plain").is_empty());
    }
}
