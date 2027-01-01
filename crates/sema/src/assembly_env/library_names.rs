//! What a name can mean in the referenced assemblies, going by the text of a
//! file's `open`s (#1981).
//!
//! Suppose that a file has `open System` and `open Acme.Text`, and uses
//! `Console`. F# looks the name up in a table, to which each `open` has added
//! what it opens. Name resolution has its own model of that table, which has to
//! follow each `open` as F# does, and to know which of two things hides the
//! other.
//!
//! [`LibraryNames::in_reach`] answers an easier question, which needs neither.
//! It lists everything called `Console`, public or not, in any namespace or
//! module that those `open`s could mean. If there is one such thing, F# can
//! read nothing else in the assemblies by that name, whatever the order of the
//! `open`s.
//!
//! The list may have too much in it, but it must not lack anything. For
//! example, `open Text` counts for every namespace and module whose path ends in
//! `Text`, because F# can read the path from whatever was open already.
//! `library_names_diff`, among this crate's tests, compares the list with F#'s
//! own table.
//!
//! The list covers what comes into scope through an `open`, or through an attribute
//! in a library. But an `[<AutoOpen>]` type of the project's can abbreviate a
//! library's type, or inherit from one. Then F# has the static members of that type
//! in scope too. Those aren't listed, so whoever uses the list has to look out for
//! such types.
//!
//! The declarations are those of [`ExistenceIndex`]. For an F# assembly they
//! come from its signature, which is all that F# reads of it, and for any other
//! assembly from its metadata. This relies on both being as a compiler wrote
//! them. In an assembly that somebody has edited by hand, F# may find something
//! that isn't listed.
//!
//! [`ExistenceIndex`]: borzoi_assembly::ExistenceIndex

use std::collections::BTreeSet;
use std::ops::Bound;

use borzoi_assembly::{ExistenceIndex, PickleLayer, PickledEntityKind, PickledEntityRow};

use super::existence::{ExistenceInput, name_key};
use crate::hash::{HashMap, HashSet};

/// What a name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum What {
    Namespace,
    Module,
    /// Any kind of type, including an abbreviation, an exception and a unit of
    /// measure. F# can have types of one name in scope together if they have
    /// different numbers of type parameters.
    Type {
        /// How many type parameters the type has in the metadata, which leaves out
        /// units of measure.
        arity: usize,
    },
    /// A value or a function that a module declares.
    Value,
    UnionCase,
}

/// The path of a namespace or a module, each of its names in the spelling that
/// [`LibraryNames`] compares (`name_key`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct CanonicalPath(Vec<String>);

impl CanonicalPath {
    /// What the tests compare with [`LibraryNames::path_of`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn of<S: AsRef<str>>(path: &[S]) -> Self {
        let names = path.iter().map(|name| name_key(name.as_ref()).to_string());
        CanonicalPath(names.collect())
    }

    /// Its names, outermost first.
    pub(crate) fn into_names(self) -> Vec<String> {
        self.0
    }
}

/// What a file opens, going by its text.
#[derive(Debug, Clone)]
pub struct Reach<'a> {
    /// The path that each `open` in scope writes, without any `global.`. An `open
    /// type` isn't covered, and neither is an `open` that begins with the name of a
    /// module abbreviation.
    pub opens: &'a [Vec<String>],
    /// The namespace that the file declares its contents in.
    pub namespace: &'a [String],
}

/// Something that a name can mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub what: What,
    /// The namespace or module that holds it. A union case is held by the one that
    /// holds the union.
    pub within: HolderId,
    /// The assembly that declares it, by its position in the order that they were
    /// added. `None` for a namespace, which is one thing however many declare it.
    pub assembly: Option<usize>,
    /// Whether F# is certain to have it in scope, if the project can see it. Otherwise
    /// that depends on what the `open`s mean. What isn't directly in a namespace is never
    /// certain here.
    pub is_certain: bool,
}

/// An assembly, by its position in the order that they were added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Assembly(usize);

/// A namespace, a module, or a type that has nested ones, as [`LibraryNames`] numbers them.
/// [`LibraryNames::path_of`] has its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HolderId(usize);

/// What a [`HolderId`] stands for.
#[derive(Debug, Clone, Default)]
struct Holder {
    /// The last name of its path. Empty for the global namespace.
    name: String,
    /// What it is directly in. The global namespace isn't in anything.
    around: Option<HolderId>,
    /// What is directly in it, by its name.
    within: HashMap<String, HolderId>,
    /// Whether it is an `[<AutoOpen>]` module. F# opens one along with what it
    /// is in.
    is_auto_open: bool,
    /// The assemblies whose assembly-level attributes open it in every file, and
    /// which declare it. F# then opens what that assembly declares in it, and not
    /// what others do. With each, whether the attribute spells the path as this does.
    opened_by: Vec<(Assembly, bool)>,
    /// Whether such an attribute names it in an assembly that doesn't declare it.
    /// That assembly may forward it to another one, and F# then opens it there.
    is_opened_elsewhere: bool,
    /// The last assembly that was found to declare it as a namespace.
    latest_declared_by: Option<Assembly>,
}

/// Something that an assembly declares in a [`Holder`].
#[derive(Debug, Clone, Copy)]
struct Thing {
    what: What,
    holder: HolderId,
    assembly: Assembly,
    /// How often its name ends in `Module` ([`suffixes`]).
    suffixes: usize,
    /// Whether it is directly in a namespace whose path is spelled as the holder's.
    is_in_that_namespace: bool,
}

/// Everything that the referenced assemblies declare in their namespaces and
/// modules, by the name that F# looks it up by.
///
/// Two namespaces or modules count as one if their paths differ only in the
/// number of type parameters or in a `Module` at the end of a name (`name_key`).
#[derive(Debug, Clone, Default)]
pub struct LibraryNames {
    named: HashMap<String, Vec<Thing>>,
    /// The first is the global namespace, once there is any.
    holders: Vec<Holder>,
    /// Where there are `[<AutoOpen>]` types, and which assembly declares them.
    auto_open_types: HashSet<(HolderId, Assembly)>,
    /// How many assemblies there are.
    assemblies: usize,
    /// Some assembly may declare things that we don't know of.
    incomplete: bool,
}

/// The path of F#'s checked operators. F# opens it as if every file wrote it, if the
/// project is compiled with `--checked+`.
const CHECKED_OPERATORS: [&str; 5] = ["Microsoft", "FSharp", "Core", "Operators", "Checked"];

impl LibraryNames {
    /// Add the assembly `name`, which declares `declared`. Its assembly-level
    /// `[<AutoOpen>]` attributes name the paths `auto_opens`.
    pub fn add(&mut self, name: &str, declared: &ExistenceInput, auto_opens: &[String]) {
        let ExistenceInput::Read(index) = declared else {
            self.mark_incomplete();
            return;
        };
        let assembly = Assembly(self.assemblies);
        self.assemblies += 1;
        self.incomplete |= index.may_have_unlisted_types;

        // F# opens this for its core library, which has no attribute to say so.
        let implicit = (name == "FSharp.Core").then_some("Microsoft");
        let named = auto_opens.iter().map(String::as_str);
        let opened: Vec<&str> = implicit.into_iter().chain(named).collect();
        // Most assemblies have no such attribute.
        let declared = match opened.is_empty() {
            true => BTreeSet::new(),
            false => declared_paths(index),
        };
        for path in opened {
            let path: Vec<&str> = path.split('.').collect();
            let holder = self.holder_at(&path);
            let holder = &mut self.holders[holder.0];
            if has_path(&declared, &path) {
                holder.opened_by.push((assembly, is_canonical(&path)));
            } else {
                holder.is_opened_elsewhere = true;
            }
        }

        match &index.pickle {
            PickleLayer::Read { rows, .. } => {
                for row in rows {
                    self.add_pickled(row, assembly);
                }
            }
            PickleLayer::Unreadable(_) => self.mark_incomplete(),
            PickleLayer::NotFSharp => {
                for row in &index.il {
                    let namespace = self.namespace(&row.namespace, assembly);
                    // A nested type can be open too, if one of the attributes names the
                    // type around it.
                    let holder = match row.enclosing.as_slice() {
                        [] => namespace,
                        around => self.holder_at(&[&row.namespace[..], around].concat()),
                    };
                    let in_namespace = row.enclosing.is_empty() && is_canonical(&row.namespace);
                    self.add_type(&row.name, holder, assembly, in_namespace);
                }
            }
        }
    }

    /// Record that a reference may declare things that no index lists.
    pub fn mark_incomplete(&mut self) {
        self.incomplete = true;
    }

    fn add_pickled(&mut self, row: &PickledEntityRow, assembly: Assembly) {
        let name = &row.logical_name;
        let within = [&row.namespace[..], &row.enclosing].concat();
        let own_path = [&within[..], std::slice::from_ref(name)].concat();
        let in_namespace = row.enclosing.is_empty() && is_canonical(&row.namespace);
        match row.kind {
            PickledEntityKind::Namespace => {
                self.namespace(&own_path, assembly);
            }
            PickledEntityKind::Module => {
                let holder = self.holder_at(&within);
                self.add_thing(name, What::Module, holder, assembly, in_namespace);
                let module = self.holder_at(&own_path);
                self.holders[module.0].is_auto_open |= row.auto_open;
                for value in &row.values {
                    self.add_thing(value, What::Value, module, assembly, false);
                }
            }
            PickledEntityKind::Abbreviation
            | PickledEntityKind::Exception
            | PickledEntityKind::Measure
            | PickledEntityKind::Type => {
                let holder = self.holder_at(&within);
                self.add_type(name, holder, assembly, in_namespace);
                for case in &row.union_cases {
                    self.add_thing(case, What::UnionCase, holder, assembly, in_namespace);
                }
                if row.auto_open {
                    self.auto_open_types.insert((holder, assembly));
                }
            }
        }
    }

    /// Add the type `name`, whose name spells its number of type parameters, as
    /// in `` List`1 ``.
    fn add_type(&mut self, name: &str, holder: HolderId, assembly: Assembly, in_namespace: bool) {
        let arity = name.rsplit_once('`').map(|(_, arity)| arity.parse());
        let arity = arity.and_then(Result::ok).unwrap_or(0);
        self.add_thing(name, What::Type { arity }, holder, assembly, in_namespace);
    }

    fn add_thing(
        &mut self,
        name: &str,
        what: What,
        holder: HolderId,
        assembly: Assembly,
        in_namespace: bool,
    ) {
        let thing = Thing {
            what,
            holder,
            assembly,
            suffixes: suffixes(name),
            is_in_that_namespace: in_namespace,
        };
        let key = name_key(name).to_string();
        self.named.entry(key).or_default().push(thing);
    }

    /// The namespace `path`, which `assembly` declares.
    fn namespace(&mut self, path: &[String], assembly: Assembly) -> HolderId {
        let id = self.holder_at(path);
        // It declares those around it too.
        let mut inner = id;
        for name in path.iter().rev() {
            let holder = &mut self.holders[inner.0];
            if holder.latest_declared_by == Some(assembly) {
                break;
            }
            holder.latest_declared_by = Some(assembly);
            let around = holder.around.expect("a namespace with a name is in one");
            self.add_thing(name, What::Namespace, around, assembly, false);
            inner = around;
        }
        id
    }

    /// The namespace or module `path`.
    fn holder_at<S: AsRef<str>>(&mut self, path: &[S]) -> HolderId {
        if self.holders.is_empty() {
            self.holders.push(Holder::default());
        }
        let mut id = HolderId(0);
        for name in path {
            let name = name_key(name.as_ref()).to_string();
            let next = HolderId(self.holders.len());
            let within = &mut self.holders[id.0].within;
            let inner = *within.entry(name.clone()).or_insert(next);
            if inner == next {
                self.holders.push(Holder {
                    name,
                    around: Some(id),
                    ..Holder::default()
                });
            }
            id = inner;
        }
        id
    }

    /// The path of `holder`.
    pub fn path_of(&self, holder: HolderId) -> CanonicalPath {
        let around = |holder: &&Holder| holder.around.map(|id| &self.holders[id.0]);
        let holders = std::iter::successors(Some(&self.holders[holder.0]), around);
        let named = holders.filter(|holder| holder.around.is_some());
        let mut path: Vec<String> = named.map(|holder| holder.name.clone()).collect();
        path.reverse();
        CanonicalPath(path)
    }

    /// Everything that F# can find in the referenced assemblies by `name`, by
    /// itself or at the start of a path, in an expression or a type of a file
    /// that opens `reach`. In no particular order.
    ///
    /// `None` if it could be something that isn't listed: if a reference may have
    /// types that its index doesn't, or couldn't be read, or if an `[<AutoOpen>]`
    /// type could be open, which brings its static members into scope.
    ///
    /// In a pattern, a name can also be a case of an active pattern. Those are
    /// not listed. Nor is what an `[<AutoOpen>]` type of the project's brings into
    /// scope, in any expression.
    pub fn in_reach(&self, name: &str, reach: &Reach<'_>) -> Option<Vec<Found>> {
        let mut types = self.auto_open_types.iter();
        let a_type_may_be_open = types.any(|&(holder, by)| self.may_be_open(holder, by, reach));
        if self.incomplete || a_type_may_be_open {
            return None;
        }
        let mut found = Vec::new();
        let mut namespaces = HashSet::default();
        for thing in self.called(name) {
            let is_a_namespace = thing.what == What::Namespace;
            if self.may_be_open(thing.holder, thing.assembly, reach)
                && (!is_a_namespace || namespaces.insert(thing.holder))
            {
                found.push(Found {
                    what: thing.what,
                    within: thing.holder,
                    assembly: (!is_a_namespace).then_some(thing.assembly.0),
                    is_certain: self.is_open(thing, reach),
                });
            }
        }
        Some(found)
    }

    /// The namespace, module or type `name` that is directly in `holder`.
    pub(crate) fn holder_in(&self, holder: HolderId, name: &str) -> Option<HolderId> {
        self.holders[holder.0].within.get(name_key(name)).copied()
    }

    /// What is directly in any of `holders` by `name`, whatever a file opens; and in which.
    pub(crate) fn held_in(
        &self,
        holders: &HashSet<HolderId>,
        name: &str,
    ) -> impl Iterator<Item = (HolderId, What)> {
        let held = self.called(name);
        let held = held.filter(|thing| holders.contains(&thing.holder));
        held.map(|thing| (thing.holder, thing.what))
    }

    /// Everything that F# may call `name`.
    fn called(&self, name: &str) -> impl Iterator<Item = &Thing> {
        let asked = suffixes(name);
        let named = self.named.get(name_key(name)).into_iter().flatten();
        // F# may have added the suffix to a module's name, but adds none to any other.
        named.filter(move |thing| {
            matches!(thing.what, What::Namespace | What::Module) || thing.suffixes == asked
        })
    }

    /// Whether a file that opens `reach` can have open what `assembly` declares
    /// in the namespace or module `holder`.
    fn may_be_open(&self, holder: HolderId, assembly: Assembly, reach: &Reach<'_>) -> bool {
        let mut id = holder;
        loop {
            let holder = &self.holders[id.0];
            let Some(around) = holder.around else {
                return true;
            };
            if self.ends_in(id, reach.namespace)
                || reach.opens.iter().any(|open| self.ends_in(id, open))
                || self.ends_in(id, &CHECKED_OPERATORS)
                || holder.opened_by.iter().any(|&(by, _)| by == assembly)
                || holder.is_opened_elsewhere
            {
                return true;
            }
            if !holder.is_auto_open {
                return false;
            }
            id = around;
        }
    }

    /// Whether F# is certain to have open the namespace that `thing` is directly in, in a file
    /// that opens `reach`. This goes by the exact spelling.
    ///
    /// An `open` can write a part of a module's path, if something that is open already has
    /// the rest. But F# reports one that does that with a namespace (FS0893), other than with
    /// one of FSharp.Core's. So this counts only an `open` that writes the whole path, the
    /// file's own namespace, and an attribute of the assembly that declares `thing`.
    fn is_open(&self, thing: &Thing, reach: &Reach<'_>) -> bool {
        let opened_by = &self.holders[thing.holder.0].opened_by;
        let path = || self.path_of(thing.holder).0;
        let is_written = |path: Vec<String>| {
            path.is_empty() || path == reach.namespace || reach.opens.contains(&path)
        };
        thing.is_in_that_namespace
            && (opened_by.contains(&(thing.assembly, true)) || is_written(path()))
    }

    /// Whether the path of `holder` ends in `end`, which has a name in it. This goes by the
    /// spelling of a [`CanonicalPath`], and takes some paths for one that aren't.
    fn ends_in<S: AsRef<str>>(&self, holder: HolderId, end: &[S]) -> bool {
        let mut at = &self.holders[holder.0];
        !end.is_empty()
            && end.iter().rev().all(|name| {
                let Some(around) = at.around else {
                    return false;
                };
                let name = name.as_ref();
                // A key is how the name begins, which settles most of these without it.
                let is_it = name.starts_with(&at.name) && name_key(name) == at.name;
                at = &self.holders[around.0];
                is_it
            })
    }
}

/// Whether a [`CanonicalPath`] spells `path` as it is.
fn is_canonical<S: AsRef<str>>(path: &[S]) -> bool {
    let mut names = path.iter().map(AsRef::as_ref);
    names.all(|name| name_key(name) == name)
}

/// How often `name` ends in `Module`. [`name_key`] takes all of those off.
fn suffixes(name: &str) -> usize {
    let bare = name.split('`').next().unwrap_or(name);
    (bare.len() - name_key(name).len()) / "Module".len()
}

/// The paths of the modules and types that the assembly of `index` declares, by the names that F#
/// goes by when it reads a path from an attribute.
fn declared_paths(index: &ExistenceIndex) -> BTreeSet<Vec<&str>> {
    fn path<'a>(namespace: &'a [String], enclosing: &'a [String], name: &'a str) -> Vec<&'a str> {
        let around = namespace.iter().chain(enclosing).map(String::as_str);
        around.chain([name]).collect()
    }
    match &index.pickle {
        PickleLayer::Read { rows, .. } => {
            let paths = rows.iter().flat_map(|row| {
                let names = [&row.logical_name, &row.compiled_name];
                names.map(|name| path(&row.namespace, &row.enclosing, name))
            });
            paths.collect()
        }
        PickleLayer::NotFSharp | PickleLayer::Unreadable(_) => {
            let rows = index.il.iter();
            rows.map(|row| path(&row.namespace, &row.enclosing, &row.name))
                .collect()
        }
    }
}

/// Whether `path` is one of the paths `declared`, or that of a namespace around one.
fn has_path(declared: &BTreeSet<Vec<&str>>, path: &[&str]) -> bool {
    // Those that begin with `path` come first among the ones that aren't before it.
    let from = (Bound::Included(path), Bound::Unbounded);
    let mut from = declared.range::<[&str], _>(from);
    from.next().is_some_and(|first| first.starts_with(path))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{CanonicalPath, LibraryNames, Reach, What};
    use crate::assembly_env::existence::ExistenceInput;
    use borzoi_assembly::{
        ExistenceIndex, IlTypeRow, IlVisibility, PickleLayer, PickledEntityKind, PickledEntityRow,
    };
    use proptest::bool::weighted;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::sample::select;

    fn split(path: &str) -> Vec<String> {
        let names = path.split('.').filter(|name| !name.is_empty());
        names.map(str::to_string).collect()
    }

    fn row(within: &str, name: &str, kind: PickledEntityKind) -> PickledEntityRow {
        PickledEntityRow {
            namespace: split(within),
            enclosing: Vec::new(),
            logical_name: name.to_string(),
            compiled_name: name.to_string(),
            kind,
            public: true,
            auto_open: false,
            extension: false,
            union_cases: Vec::new(),
            values: Vec::new(),
        }
    }

    fn fsharp(rows: Vec<PickledEntityRow>) -> ExistenceIndex {
        ExistenceIndex {
            il: Vec::new(),
            pickle: PickleLayer::Read {
                rows,
                strings: Default::default(),
            },
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        }
    }

    /// What `name` can mean past the `opens`, in the namespace `Own`.
    fn found(library: &LibraryNames, name: &str, opens: &[&str]) -> Option<Vec<What>> {
        let opens: Vec<Vec<String>> = opens.iter().map(|open| split(open)).collect();
        let reach = Reach {
            opens: &opens,
            namespace: &["Own".to_string()],
        };
        let found = library.in_reach(name, &reach)?;
        Some(found.iter().map(|found| found.what).collect())
    }

    #[test]
    fn a_name_is_found_where_a_file_can_have_it_in_scope() {
        let module = PickledEntityRow {
            values: split("Value"),
            ..row("N", "M", PickledEntityKind::Module)
        };
        let union = PickledEntityRow {
            union_cases: split("Case"),
            ..row("N", "U`1", PickledEntityKind::Type)
        };
        let another_union = PickledEntityRow {
            union_cases: split("Case"),
            ..row("N", "V", PickledEntityKind::Type)
        };
        let auto_open = PickledEntityRow {
            auto_open: true,
            values: split("Lent"),
            ..row("N", "Auto", PickledEntityKind::Module)
        };
        let il = IlTypeRow {
            namespace: split("N"),
            enclosing: Vec::new(),
            name: "OnlyInTheMetadata".to_string(),
            visibility: IlVisibility::Public,
            auto_open: false,
            extension: false,
            unreadable_attribute: false,
        };
        let suffixed = PickledEntityRow {
            values: split("Log"),
            ..row("N", "LoggingModuleModule", PickledEntityKind::Module)
        };
        let library = ExistenceIndex {
            il: vec![il.clone()],
            ..fsharp(vec![module, union, another_union, auto_open, suffixed])
        };
        let class = |name: &str| IlTypeRow {
            name: name.to_string(),
            ..il.clone()
        };
        let not_fsharp = ExistenceIndex {
            il: ["Class", "Process", "ProcessModule`1"].map(class).to_vec(),
            pickle: PickleLayer::NotFSharp,
            ..fsharp(Vec::new())
        };
        let part = |name| fsharp(vec![row("Shared.Part", name, PickledEntityKind::Type)]);
        let mut all = LibraryNames::default();
        for (index, auto_opens) in [
            (library, &[][..]),
            (not_fsharp, &[]),
            (part("Opened"), &["Shared.Part".to_string()]),
            (part("Closed"), &[]),
            (
                fsharp(vec![row("Target", "Forwarded", PickledEntityKind::Type)]),
                &[],
            ),
            // It has only a type whose name F# doesn't take for that one.
            (
                fsharp(vec![row("", "Target`1", PickledEntityKind::Type)]),
                &["Target".to_string()],
            ),
        ] {
            all.add("Library", &ExistenceInput::Read(index), auto_opens);
        }

        let a_type = [What::Type { arity: 0 }];
        for (name, opens, what) in [
            ("U", &["N"][..], &[What::Type { arity: 1 }][..]),
            ("U", &["Z.N"], &[]),
            ("U", &[], &[]),
            ("M", &["N"], &[What::Module]),
            ("Value", &["N"], &[]),
            ("Value", &["N.M"], &[What::Value]),
            ("Value", &["M"], &[What::Value]),
            ("Lent", &["N"], &[What::Value]),
            ("Case", &["N"], &[What::UnionCase, What::UnionCase]),
            ("OnlyInTheMetadata", &["N"], &[]),
            ("Class", &["N"], &a_type),
            ("N", &[], &[What::Namespace]),
            // An assembly's attribute opens its own part of the namespace.
            ("Opened", &[], &a_type),
            ("Closed", &[], &[]),
            ("Closed", &["Part"], &a_type),
            // An assembly that doesn't declare what its attribute names may forward it.
            ("Forwarded", &[], &a_type),
            // F# adds a `Module` to the name of some modules, also after another.
            ("LoggingModule", &["N"], &[What::Module]),
            ("Log", &["N.LoggingModule"], &[What::Value]),
            // It adds none to a type's.
            ("Process", &["N"], &a_type),
            ("ProcessModule", &["N"], &[What::Type { arity: 1 }]),
        ] {
            let found = found(&all, name, opens).expect("every declaration is known");
            assert_eq!(found, what, "{name} past {opens:?}");
        }
    }

    /// A thing is certain to be in scope if it is directly in a namespace that the file must have
    /// open, going by the exact spelling of its path. What else is in reach may be in scope.
    #[test]
    fn what_a_file_must_have_open_is_certain() {
        let a_type = |within, name| row(within, name, PickledEntityKind::Type);
        let in_a_module = PickledEntityRow {
            enclosing: split("M"),
            ..a_type("N", "InAModule")
        };
        let mut library = LibraryNames::default();
        for (rows, auto_opens) in [
            (
                vec![
                    a_type("", "InRoot"),
                    a_type("Own", "InOwn"),
                    a_type("Own.Inner", "InInner"),
                    a_type("N", "InN"),
                    a_type("N.Short", "InShort"),
                    a_type("N.ShortModule", "InLong"),
                    row("N", "M", PickledEntityKind::Module),
                    in_a_module,
                    a_type("Lent", "Opened"),
                    a_type("Lent.Short", "BesideOpened"),
                    a_type("Lent.ShortModule", "OpenedByLongName"),
                ],
                vec!["Lent".to_string(), "Lent.ShortModule".to_string()],
            ),
            (vec![a_type("Lent", "Closed")], Vec::new()),
        ] {
            let index = ExistenceInput::Read(fsharp(rows));
            library.add("Library", &index, &auto_opens);
        }
        for (name, opens, is_certain) in [
            ("InRoot", &[][..], true),
            ("InOwn", &[], true),
            ("InInner", &["Inner"], false),
            ("InInner", &["Own.Inner"], true),
            ("InN", &["N"], true),
            ("InN", &["N", "Other"], true),
            ("InShort", &["N.Short"], true),
            ("InShort", &["N.ShortModule"], false),
            ("InLong", &["N.Short"], false),
            ("InAModule", &["N.M"], false),
            ("Opened", &[], true),
            ("BesideOpened", &[], false),
            ("Closed", &["Lent"], true),
            ("Closed", &["Elsewhere.Lent", "Lent.Short"], false),
        ] {
            let opens: Vec<Vec<String>> = opens.iter().map(|open| split(open)).collect();
            let reach = Reach {
                opens: &opens,
                namespace: &["Own".to_string()],
            };
            let found = library.in_reach(name, &reach).expect("everything is known");
            // Not in reach, and so not in scope for certain.
            let found = found.first().is_some_and(|found| found.is_certain);
            assert_eq!(found, is_certain, "{name} past {opens:?}");
        }
    }

    /// For a project that is compiled with `--checked+`, F# opens the path of its checked
    /// operators, as if each file wrote that. So it finds what any assembly has there.
    #[test]
    fn the_path_of_the_checked_operators_may_be_open() {
        let checked = "Microsoft.FSharp.Core.Operators.Checked";
        let lent = format!("Outer.{checked}");
        let mut library = LibraryNames::default();
        for (name, within) in [
            ("FSharp.Core", checked),
            ("Another", checked),
            ("Lending", lent.as_str()),
        ] {
            let index = fsharp(vec![row(within, "T", PickledEntityKind::Type)]);
            library.add(name, &ExistenceInput::Read(index), &[]);
        }
        let a_type = What::Type { arity: 0 };
        assert_eq!(found(&library, "T", &[]), Some(vec![a_type; 3]));
    }

    /// A namespace can have as many names in its path as a metadata string can hold.
    #[test]
    fn a_namespace_may_be_very_deep() {
        let deep = vec!["Deep"; 100_000].join(".");
        let mut library = LibraryNames::default();
        let index = fsharp(vec![row(&deep, "T", PickledEntityKind::Type)]);
        library.add("L", &ExistenceInput::Read(index), &[]);
        let a_type = What::Type { arity: 0 };
        assert_eq!(found(&library, "T", &["Deep.Deep"]), Some(vec![a_type]));
        assert_eq!(found(&library, "T", &["Other.Deep"]), Some(Vec::new()));
    }

    /// An assembly can have as many types, and as many attributes that open a path.
    #[test]
    fn a_library_may_open_many_namespaces() {
        let namespaces: Vec<String> = (0..50_000).map(|i| format!("N{i}")).collect();
        let types = namespaces
            .iter()
            .map(|n| row(n, "T", PickledEntityKind::Type));
        let index = ExistenceInput::Read(fsharp(types.collect()));
        let mut library = LibraryNames::default();
        library.add("L", &index, &namespaces);
        let found = found(&library, "T", &[]).expect("every declaration is known");
        assert_eq!(found.len(), namespaces.len());
    }

    /// Nothing can be said of a name if some reference may hold what it doesn't
    /// list, or if an `[<AutoOpen>]` type can be open.
    #[test]
    fn a_name_can_be_anything_where_the_index_is_incomplete() {
        let lender = PickledEntityRow {
            auto_open: true,
            ..row("N", "Lender", PickledEntityKind::Type)
        };
        let mut library = LibraryNames::default();
        library.add("L", &ExistenceInput::Read(fsharp(vec![lender])), &[]);
        assert_eq!(found(&library, "Any", &["N"]), None);
        assert_eq!(found(&library, "Any", &["Elsewhere"]), Some(Vec::new()));

        let provider = ExistenceIndex {
            may_have_unlisted_types: true,
            ..fsharp(Vec::new())
        };
        let unreadable = ExistenceIndex {
            pickle: PickleLayer::Unreadable("for the test".to_string()),
            ..fsharp(Vec::new())
        };
        for input in [
            ExistenceInput::Read(provider),
            ExistenceInput::Read(unreadable),
            ExistenceInput::Unread,
        ] {
            let mut library = library.clone();
            library.add("L", &input, &[]);
            assert_eq!(found(&library, "Any", &[]), None, "{input:?}");
        }
    }

    /// A path of a few names, so that one often ends as another does.
    fn path(len: std::ops::RangeInclusive<usize>) -> impl Strategy<Value = Vec<String>> {
        vec(select(&["A", "B", "C"][..]).prop_map(str::to_string), len)
    }

    /// The namespaces and modules that F# can have open, whatever the order of
    /// the file's `open`s: what is open `at_first`, each `[<AutoOpen>]` module
    /// directly in something open, and what each of `written` names from
    /// something open.
    fn opened(
        at_first: Vec<Vec<String>>,
        written: &[Vec<String>],
        auto_open_modules: &BTreeSet<Vec<String>>,
        holders: &BTreeSet<Vec<String>>,
    ) -> BTreeSet<Vec<String>> {
        let mut open: BTreeSet<Vec<String>> = at_first.into_iter().collect();
        loop {
            let mut more = BTreeSet::new();
            for holder in &open {
                let inside = auto_open_modules.iter().filter(|m| m.starts_with(holder));
                more.extend(inside.filter(|m| m.len() == holder.len() + 1).cloned());
                let named = written
                    .iter()
                    .map(|path| [holder.as_slice(), path].concat());
                more.extend(named.filter(|path| holders.contains(path)));
            }
            let before = open.len();
            open.extend(more);
            if open.len() == before {
                return open;
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4000))]

        /// Each thing of a library is in a namespace, or in a module that is in one or in
        /// another module. Whatever F# can have open, what that holds is in reach.
        #[test]
        fn whatever_a_file_can_open_is_in_reach(
            holders in vec((path(0..=2), path(0..=2), weighted(0.5)), 1..6),
            written in vec(path(1..=2), 0..4),
            attributes in vec(path(1..=2), 0..2),
            namespace in path(0..=2),
        ) {
            let mut rows = Vec::new();
            let mut auto_open_modules = BTreeSet::new();
            let mut existing = BTreeSet::new();
            for (namespace, modules, is_auto_open) in &holders {
                let entity = |enclosing: &[String], name: &str, kind| PickledEntityRow {
                    namespace: namespace.clone(),
                    enclosing: enclosing.to_vec(),
                    ..row("", name, kind)
                };
                let whole = [namespace.as_slice(), modules].concat();
                existing.extend((1..=whole.len()).map(|k| whole[..k].to_vec()));
                if let Some((last, around)) = modules.split_last() {
                    let mut module = entity(around, last, PickledEntityKind::Module);
                    module.auto_open = *is_auto_open;
                    rows.push(module);
                    if *is_auto_open {
                        auto_open_modules.insert(whole);
                    }
                }
                rows.push(entity(modules, "T", PickledEntityKind::Type));
            }
            let mut library = LibraryNames::default();
            let attributes: Vec<String> = attributes.iter().map(|path| path.join(".")).collect();
            library.add("L", &ExistenceInput::Read(fsharp(rows)), &attributes);

            let reach = Reach { opens: &written, namespace: &namespace };
            let found = library.in_reach("T", &reach).expect("every declaration is known");
            let found: Vec<CanonicalPath> =
                found.iter().map(|found| library.path_of(found.within)).collect();

            let by_attribute = attributes.iter().map(|path| split(path));
            let at_first = by_attribute.chain([Vec::new(), namespace]).collect();
            let open = opened(at_first, &written, &auto_open_modules, &existing);
            for (namespace, modules, _) in &holders {
                let holder = [namespace.as_slice(), modules].concat();
                let is_found = found.contains(&CanonicalPath::of(&holder));
                prop_assert!(!open.contains(&holder) || is_found, "{holder:?}");
            }
        }
    }
}
