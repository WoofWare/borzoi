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
//! module that those `open`s could mean. If there is one such thing, and it isn't
//! a namespace, F# can read nothing else in the assemblies by that name, whatever
//! the order of the `open`s.
//!
//! The list doesn't tell how many namespaces a name can mean. It has one entry for
//! all those whose paths are the same but for a `Module` at the end of a name, such
//! as `Acme.Text` and `AcmeModule.Text`.
//!
//! The list may have too much in it, but it must not lack anything. For
//! example, `open Text` counts for every namespace and module whose path ends in
//! `Text`, because F# can read the path from whatever was open already.
//! `library_names_diff`, among this crate's tests, compares the list with F#'s
//! own table.
//!
//! The list covers what comes into scope through an `open`, or through an attribute
//! in a library. At some places in a file, F# can have more open than the `open`s say.
//! Nothing is claimed for those, and nobody can ask about them: a question takes a
//! [`Reach`], which [`Reach::at`] gives for the other places only.
//!
//! An `[<AutoOpen>]` type of the project's can abbreviate a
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
    /// One namespace or more. Their paths differ at most in a `Module` at the end of a name.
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
    #[cfg_attr(
        not(any(test, feature = "test-support")),
        expect(dead_code, reason = "only the tests ask this")
    )]
    pub fn of<S: AsRef<str>>(path: &[S]) -> Self {
        let names = path.iter().map(|name| name_key(name.as_ref()).to_string());
        CanonicalPath(names.collect())
    }
}

/// A place in a file, as the file's text describes it.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    /// The path that each `open` in scope writes, without any `global.`.
    pub opens: &'a [Vec<String>],
    /// The path of the namespace that it is in.
    pub namespace: &'a [String],
    /// Every name that the file gives to a module by an abbreviation (`module X = A.B`).
    pub abbreviations: &'a HashSet<String>,
    /// Whether the text says what namespace or module the file is. If it doesn't, F# goes
    /// by the file's name, and that can have a namespace in it.
    pub has_a_header: bool,
    /// Whether it is in a `rec` block, where F# has an order of its own for the `open`s.
    pub is_in_a_rec_block: bool,
    /// Whether the parser recovered from something before it, and may have passed over an
    /// `open`.
    pub is_past_damaged_text: bool,
    /// Whether it is past a `namespace global` block with an `open`. Those stay in force.
    pub is_past_an_open_of_the_root_block: bool,
    /// Whether an `open type` is in scope.
    pub is_past_an_open_type: bool,
}

/// What a file opens at a [`Place`] where its text says all of that.
#[derive(Debug, Clone, Copy)]
pub struct Reach<'a> {
    opens: &'a [Vec<String>],
    namespace: &'a [String],
    abbreviations: &'a HashSet<String>,
}

impl<'a> Reach<'a> {
    /// `None` if F# may have something from a library open at `place` that no `open` there
    /// says by its path.
    pub fn at(place: Place<'a>) -> Option<Self> {
        // F# reads an abbreviation at the front of a path, also of the file's own namespace.
        let is_plain = |path: &[String]| {
            let first = path.first();
            first.is_none_or(|name| !place.abbreviations.contains(name))
        };
        let says_all = place.has_a_header
            && !place.is_in_a_rec_block
            && !place.is_past_damaged_text
            && !place.is_past_an_open_of_the_root_block
            && !place.is_past_an_open_type
            && is_plain(place.namespace)
            && place.opens.iter().all(|open| is_plain(open));
        says_all.then_some(Reach {
            opens: place.opens,
            namespace: place.namespace,
            abbreviations: place.abbreviations,
        })
    }
}

/// Something that a name can mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub what: What,
    /// The namespace or module that holds it. A union case is held by the one that
    /// holds the union.
    pub within: HolderId,
    /// The assembly that declares it, by its position in the order that they were
    /// added. `None` for a namespace, which many can declare.
    pub assembly: Option<usize>,
    /// Whether everyone may use it: it is public, and so is each module and type
    /// around it in the assembly that declares it. One that isn't may be a
    /// friend's (`InternalsVisibleTo`), or nobody's.
    pub public: bool,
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
    /// what others do.
    opened_by: Vec<Assembly>,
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
    /// Whether the assembly declares it public, whatever is around it.
    public: bool,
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
    /// The modules and types, by their holder, that an assembly declares and
    /// doesn't make public: nothing in one is public from that assembly.
    restricted: HashSet<(HolderId, Assembly)>,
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
                holder.opened_by.push(assembly);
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
                    let public = matches!(
                        row.visibility,
                        borzoi_assembly::IlVisibility::Public
                            | borzoi_assembly::IlVisibility::NestedPublic
                    );
                    self.add_type(&row.name, holder, assembly, public);
                    if !public {
                        let own = [
                            &row.namespace[..],
                            &row.enclosing,
                            std::slice::from_ref(&row.name),
                        ];
                        let own = self.holder_at(&own.concat());
                        self.restricted.insert((own, assembly));
                    }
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
        match row.kind {
            PickledEntityKind::Namespace => {
                self.namespace(&own_path, assembly);
            }
            PickledEntityKind::Module => {
                let holder = self.holder_at(&within);
                self.add_thing(name, What::Module, holder, assembly, row.public);
                let module = self.holder_at(&own_path);
                self.holders[module.0].is_auto_open |= row.auto_open;
                if !row.public {
                    self.restricted.insert((module, assembly));
                }
                for value in &row.values {
                    self.add_thing(&value.name, What::Value, module, assembly, value.public);
                    // An active pattern's cases, which a pattern or an expression
                    // names, are as public as its function.
                    for case in active_pattern_cases(&value.name) {
                        self.add_thing(case, What::Value, module, assembly, value.public);
                    }
                }
            }
            PickledEntityKind::Abbreviation
            | PickledEntityKind::Exception
            | PickledEntityKind::Measure
            | PickledEntityKind::Type => {
                let holder = self.holder_at(&within);
                self.add_type(name, holder, assembly, row.public);
                if !row.public {
                    let own = self.holder_at(&own_path);
                    self.restricted.insert((own, assembly));
                }
                // A case is in what holds the union, and F# finds it behind the
                // union's name too (`U.Case`). The union's own access goes with it.
                let in_the_type = match row.union_cases.is_empty() {
                    true => None,
                    false => Some(self.holder_at(&own_path)),
                };
                for case in &row.union_cases {
                    let public = case.public && row.public;
                    self.add_thing(&case.name, What::UnionCase, holder, assembly, public);
                    if let Some(union) = in_the_type {
                        self.add_thing(&case.name, What::UnionCase, union, assembly, public);
                    }
                }
                if row.auto_open {
                    self.auto_open_types.insert((holder, assembly));
                }
            }
        }
    }

    /// Add the type `name`, whose name spells its number of type parameters, as
    /// in `` List`1 ``.
    fn add_type(&mut self, name: &str, holder: HolderId, assembly: Assembly, public: bool) {
        let arity = name.rsplit_once('`').map(|(_, arity)| arity.parse());
        let arity = arity.and_then(Result::ok).unwrap_or(0);
        self.add_thing(name, What::Type { arity }, holder, assembly, public);
    }

    fn add_thing(
        &mut self,
        name: &str,
        what: What,
        holder: HolderId,
        assembly: Assembly,
        public: bool,
    ) {
        let thing = Thing {
            what,
            holder,
            assembly,
            suffixes: suffixes(name),
            public,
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
            self.add_thing(name, What::Namespace, around, assembly, true);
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

    #[cfg_attr(
        not(any(test, feature = "test-support")),
        expect(
            dead_code,
            reason = "only the tests ask this; name resolution asks `along`"
        )
    )]
    /// The path of `holder`.
    pub fn path_of(&self, holder: HolderId) -> CanonicalPath {
        let around = |holder: &&Holder| holder.around.map(|id| &self.holders[id.0]);
        let holders = std::iter::successors(Some(&self.holders[holder.0]), around);
        let named = holders.filter(|holder| holder.around.is_some());
        let mut path: Vec<String> = named.map(|holder| holder.name.clone()).collect();
        path.reverse();
        CanonicalPath(path)
    }

    #[cfg_attr(
        not(any(test, feature = "test-support")),
        expect(
            dead_code,
            reason = "only the tests ask this; name resolution asks `along`"
        )
    )]
    /// Everything that F# can find in the referenced assemblies by `name`, by
    /// itself or at the start of a path, in an expression or a type of a file
    /// that opens `reach`. In no particular order.
    ///
    /// `None` if it could be something that isn't listed: if a reference may have
    /// types that its index doesn't, or couldn't be read, if an `[<AutoOpen>]` type
    /// could be open, which brings its static members into scope, or if the file gives
    /// that name to a module by an abbreviation.
    ///
    /// In a pattern, a name can also be a case of an active pattern. Those are
    /// not listed. Nor is what an `[<AutoOpen>]` type of the project's brings into
    /// scope, in any expression.
    pub fn in_reach(&self, name: &str, reach: &Reach<'_>) -> Option<Vec<Found>> {
        let mut types = self.auto_open_types.iter();
        let a_type_may_be_open = types.any(|&(holder, by)| self.may_be_open(holder, by, reach));
        if self.incomplete || a_type_may_be_open || reach.abbreviations.contains(name) {
            return None;
        }
        Some(self.listed_in_reach(name, Some(reach)))
    }

    /// What [`Self::in_reach`] lists, even where it can't be sure that that is
    /// all; and with no `reach`, everything that F# may call `name`.
    fn listed_in_reach(&self, name: &str, reach: Option<&Reach<'_>>) -> Vec<Found> {
        let mut found = Vec::new();
        let mut namespaces = HashSet::default();
        for thing in self.called(name) {
            let is_a_namespace = thing.what == What::Namespace;
            let may_be_open = |reach| self.may_be_open(thing.holder, thing.assembly, reach);
            if reach.is_none_or(may_be_open) && (!is_a_namespace || namespaces.insert(thing.holder))
            {
                found.push(self.found(thing));
            }
        }
        found
    }

    /// What `thing` is, as [`Found`].
    fn found(&self, thing: &Thing) -> Found {
        let is_a_namespace = thing.what == What::Namespace;
        Found {
            what: thing.what,
            within: thing.holder,
            assembly: (!is_a_namespace).then_some(thing.assembly.0),
            public: is_a_namespace
                || (thing.public && self.unrestricted(thing.holder, thing.assembly)),
        }
    }

    /// Whether no module or type from `holder` out is one that `assembly`
    /// declares and doesn't make public.
    fn unrestricted(&self, holder: HolderId, assembly: Assembly) -> bool {
        let mut id = Some(holder);
        while let Some(at) = id {
            if self.restricted.contains(&(at, assembly)) {
                return false;
            }
            id = self.holders[at.0].around;
        }
        true
    }

    /// What is listed under each name of the dotted `path`, written in a file
    /// that opens `reach`, name by name: its first name as [`Self::in_reach`]
    /// lists it, and each later one in whatever namespace, module or type the
    /// names before it can be. In no particular order within a name.
    ///
    /// With no `reach` (a place where more may be open than its `open`s say,
    /// [`Reach::at`]), the first name is everything that F# may call it.
    ///
    /// Unlike [`Self::in_reach`], this answers where there may be more than is
    /// listed: a type provider's types, or the static members of an
    /// `[<AutoOpen>]` type.
    pub fn along<S: AsRef<str>>(&self, path: &[S], reach: Option<&Reach<'_>>) -> Vec<Vec<Found>> {
        let Some((first, rest)) = path.split_first() else {
            return Vec::new();
        };
        let found = self.listed_in_reach(first.as_ref(), reach);
        let inside = |found: &Found, name: &str| {
            matches!(
                found.what,
                What::Namespace | What::Module | What::Type { .. }
            )
            .then(|| {
                self.holders[found.within.0]
                    .within
                    .get(name_key(name))
                    .copied()
            })
            .flatten()
        };
        let mut holders: HashSet<HolderId> = found
            .iter()
            .filter_map(|f| inside(f, first.as_ref()))
            .collect();
        let mut along = vec![found];
        for name in rest {
            let name = name.as_ref();
            let here: Vec<Found> = self
                .called(name)
                .filter(|thing| holders.contains(&thing.holder))
                .map(|thing| self.found(thing))
                .collect();
            holders = here.iter().filter_map(|f| inside(f, name)).collect();
            along.push(here);
        }
        along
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
                || holder.opened_by.contains(&assembly)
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

    /// Whether the path of `holder` ends in `end`, which has a name in it.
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

/// The cases of the active pattern `name` (`|Even|Odd|`, `|Parsed|_|`), and
/// none for any other value's name.
pub fn active_pattern_cases(name: &str) -> Vec<&str> {
    let cases = name.strip_prefix('|').and_then(|n| n.strip_suffix('|'));
    let cases = cases.into_iter().flat_map(|cases| cases.split('|'));
    cases
        .filter(|case| !case.is_empty() && *case != "_")
        .collect()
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
    use std::sync::LazyLock;

    use super::{CanonicalPath, LibraryNames, Place, Reach, What};
    use crate::assembly_env::existence::ExistenceInput;
    use crate::hash::HashSet;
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

    /// Public values or cases, by their dotted names.
    fn listed(names: &str) -> Vec<borzoi_assembly::Listed> {
        split(names)
            .into_iter()
            .map(|name| borzoi_assembly::Listed { name, public: true })
            .collect()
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

    /// What a file opens in `namespace` past the `opens`, if nothing else bears on it but what
    /// `also` adds.
    fn plain<'a>(
        opens: &'a [Vec<String>],
        namespace: &'a [String],
        also: impl Fn(&mut Place<'a>),
    ) -> Option<Reach<'a>> {
        static NONE: LazyLock<HashSet<String>> = LazyLock::new(HashSet::default);
        let mut place = Place {
            opens,
            namespace,
            abbreviations: &NONE,
            has_a_header: true,
            is_in_a_rec_block: false,
            is_past_damaged_text: false,
            is_past_an_open_of_the_root_block: false,
            is_past_an_open_type: false,
        };
        also(&mut place);
        Reach::at(place)
    }

    /// Each of these alone keeps a place from being asked about.
    #[test]
    fn nobody_can_ask_where_the_text_does_not_say_all() {
        let (opens, namespace) = ([split("A.B"), split("C")], split("Own.Inner"));
        let ask = |also: &dyn Fn(&mut Place<'_>)| plain(&opens, &namespace, also).is_some();
        assert!(ask(&|_| ()));
        assert!(!ask(&|place| place.has_a_header = false));
        assert!(!ask(&|place| place.is_in_a_rec_block = true));
        assert!(!ask(&|place| place.is_past_damaged_text = true));
        assert!(!ask(&|place| place.is_past_an_open_of_the_root_block = true));
        assert!(!ask(&|place| place.is_past_an_open_type = true));
        for (name, may_ask) in [("A", false), ("C", false), ("Own", false), ("B", true)] {
            let names = HashSet::from_iter([name.to_string()]);
            let reach = plain(&opens, &namespace, |place| place.abbreviations = &names);
            assert_eq!(reach.is_some(), may_ask, "{name}");
        }
    }

    /// A file can give a library's module the name of something else that is in scope.
    #[test]
    fn a_name_that_the_file_gives_to_a_module_gets_no_answer() {
        let row = row("", "Console", PickledEntityKind::Type);
        let mut library = LibraryNames::default();
        library.add("Library", &ExistenceInput::Read(fsharp(vec![row])), &[]);
        for (abbreviation, answered) in [("Console", false), ("Another", true)] {
            let names = HashSet::from_iter([abbreviation.to_string()]);
            let reach = plain(&[], &[], |place| place.abbreviations = &names);
            let found = library.in_reach("Console", &reach.expect("the text says all"));
            assert_eq!(found.is_some(), answered, "{abbreviation}");
        }
    }

    /// What `name` can mean past the `opens`, in the namespace `Own`.
    fn found(library: &LibraryNames, name: &str, opens: &[&str]) -> Option<Vec<What>> {
        let opens: Vec<Vec<String>> = opens.iter().map(|open| split(open)).collect();
        let own = split("Own");
        let reach = plain(&opens, &own, |_| ());
        let found = library.in_reach(name, &reach.expect("the text says all"))?;
        Some(found.iter().map(|found| found.what).collect())
    }

    #[test]
    fn a_name_is_found_where_a_file_can_have_it_in_scope() {
        let module = PickledEntityRow {
            values: listed("Value"),
            ..row("N", "M", PickledEntityKind::Module)
        };
        let union = PickledEntityRow {
            union_cases: listed("Case"),
            ..row("N", "U`1", PickledEntityKind::Type)
        };
        let another_union = PickledEntityRow {
            union_cases: listed("Case"),
            ..row("N", "V", PickledEntityKind::Type)
        };
        let auto_open = PickledEntityRow {
            auto_open: true,
            values: listed("Lent"),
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
            values: listed("Log"),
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

    /// Whether everything called `name` along `path` is public, past `open N`.
    fn publics(library: &LibraryNames, path: &[&str]) -> Vec<(What, bool)> {
        let opens = [split("N")];
        let reach = plain(&opens, &[], |_| ()).expect("the text says all");
        let mut found: Vec<(What, bool)> = library
            .along(path, Some(&reach))
            .iter()
            .flatten()
            .map(|found| (found.what, found.public))
            .collect();
        found.sort_by_key(|(what, public)| (format!("{what:?}"), *public));
        found
    }

    #[test]
    fn a_name_is_public_only_if_all_around_it_is() {
        let private = |name: &str| borzoi_assembly::Listed {
            name: name.to_string(),
            public: false,
        };
        let module = PickledEntityRow {
            values: vec![
                private("Hidden"),
                listed("Shown").remove(0),
                private("|Even|Odd|"),
            ],
            ..row("N", "M", PickledEntityKind::Module)
        };
        let internal_module = PickledEntityRow {
            public: false,
            values: listed("Shown"),
            ..row("N", "I", PickledEntityKind::Module)
        };
        let internal_union = PickledEntityRow {
            public: false,
            union_cases: listed("Case"),
            ..row("N", "U", PickledEntityKind::Type)
        };
        let private_cases = PickledEntityRow {
            union_cases: vec![private("Kept")],
            ..row("N", "V", PickledEntityKind::Type)
        };
        let nested = PickledEntityRow {
            enclosing: vec!["I".to_string()],
            ..row("N", "T", PickledEntityKind::Type)
        };
        let il = |name: &str, visibility| IlTypeRow {
            namespace: split("C"),
            enclosing: Vec::new(),
            name: name.to_string(),
            visibility,
            auto_open: false,
            extension: false,
            unreadable_attribute: false,
        };
        let mut library = LibraryNames::default();
        let rows = vec![
            module,
            internal_module,
            internal_union,
            private_cases,
            nested,
        ];
        library.add("F", &ExistenceInput::Read(fsharp(rows)), &[]);
        let csharp = ExistenceIndex {
            il: vec![
                il("Open", IlVisibility::Public),
                il("Shut", IlVisibility::NotPublic),
            ],
            pickle: PickleLayer::NotFSharp,
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        };
        library.add("C", &ExistenceInput::Read(csharp), &[]);

        let module = (What::Module, true);
        assert_eq!(
            publics(&library, &["M", "Hidden"]),
            [module, (What::Value, false)]
        );
        assert_eq!(
            publics(&library, &["M", "Shown"]),
            [module, (What::Value, true)]
        );
        // An active pattern's cases are as public as its function.
        assert_eq!(
            publics(&library, &["M", "Even"]),
            [module, (What::Value, false)]
        );
        // A public value of an internal module isn't public.
        assert_eq!(
            publics(&library, &["I", "Shown"]),
            [(What::Module, false), (What::Value, false)]
        );
        // Nor is a case of an internal union, or a type in an internal module.
        assert_eq!(publics(&library, &["Case"]), [(What::UnionCase, false)]);
        assert_eq!(publics(&library, &["Kept"]), [(What::UnionCase, false)]);
        // A case behind its union's name (`V.Kept`) is what it is in the
        // module: the public union's case whose representation isn't.
        assert_eq!(
            publics(&library, &["V", "Kept"]),
            [(What::Type { arity: 0 }, true), (What::UnionCase, false)]
        );
        assert_eq!(
            publics(&library, &["I", "T"]),
            [(What::Module, false), (What::Type { arity: 0 }, false)]
        );
        assert_eq!(
            publics(&library, &["C", "Shut"]),
            [(What::Namespace, true), (What::Type { arity: 0 }, false)]
        );
        assert_eq!(
            publics(&library, &["C", "Open"]),
            [(What::Namespace, true), (What::Type { arity: 0 }, true)]
        );
        // Where the text can't say all that is open, a name is anything that
        // any assembly calls so, opened or not.
        let hidden = |reach| -> Vec<bool> {
            let found = library.along(&["Hidden"], reach);
            found.iter().flatten().map(|found| found.public).collect()
        };
        let opens = [split("Elsewhere")];
        let reach = plain(&opens, &[], |_| ()).expect("the text says all");
        assert_eq!(hidden(Some(&reach)), Vec::<bool>::new());
        assert_eq!(hidden(None), [false]);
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

            let reach = plain(&written, &namespace, |_| ()).expect("the text says all");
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
