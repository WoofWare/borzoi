//! The environment: everything that was added to it, newest first, and its
//! tables, read out of that.
//!
//! F# keeps tables and copies the parts that change. Here an environment is the
//! list of additions itself. What an addition does to one name doesn't depend on
//! any other name, so a table's entries for a name are what the additions give
//! for it, one after another. An environment never changes: adding to one gives
//! another that shares it, so the end of a scope is just the use of the older one.

use std::collections::BTreeSet;
use std::rc::Rc;

use super::declared::{Access, Cause, Entity, Hides, Mark, Name, Value};
use super::walk::GLOBAL;

/// One of F#'s tables (the fields of `NameResolutionEnv`, NameResolution.fs:405).
/// The two that go by a name and a number of type parameters have the newest of
/// each number that [`Table::Types`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Table {
    /// Names in expressions.
    Unqualified,
    /// Names in patterns.
    Pattern,
    Modules,
    /// Modules and namespaces after `global.`.
    RootModules,
    Types,
    RootTypes,
    Labels,
}

/// What a table has for a name.
#[derive(Debug, Clone)]
pub enum Entry {
    Value(Rc<Value>),
    /// A case of the union.
    UnionCase(Rc<Entity>),
    /// A case of the active pattern.
    ActivePatternCase(Rc<Value>),
    Exception(Rc<Entity>),
    /// A type that may have a constructor.
    Constructor(Rc<Entity>),
    /// A case of the active pattern whose body this is.
    ActivePatternResult,
    /// A module, namespace or type; or a record that has the label.
    Entity(Rc<Entity>),
}

/// A table's entries for one name, newest first, as far as they're known.
#[derive(Debug, Clone)]
pub struct Entries {
    pub known: Vec<Entry>,
    /// What else there may be, behind all of those.
    pub mark: Option<Mark>,
}

/// One thing that was added.
#[derive(Debug, Clone)]
enum Addition {
    /// `AddValRefToNameEnv`, 1016.
    Value(Rc<Value>),
    /// A type or an exception (`AddTyconRefsToNameEnv`, 1589, and
    /// `AddExceptionDeclsToNameEnv`, 1611).
    Type {
        entity: Rc<Entity>,
        root: bool,
    },
    /// A type of a group whose definitions are being checked, of which there is
    /// only the name yet.
    TypeName(Rc<Entity>),
    /// The name of a module or namespace (`AddModuleOrNamespaceRefsToNameEnv`,
    /// 1642).
    Module {
        entity: Rc<Entity>,
        root: bool,
    },
    /// All that a module or namespace holds, because of an `open` or of
    /// `[<AutoOpen>]` (`AddModuleOrNamespaceContentsToNameEnv`, 1674).
    Contents(Rc<Entity>),
    /// The same, and it counts as a root too.
    ContentsAsRoot(Rc<Entity>),
    /// `module N = ...` (`AddModuleAbbrevToNameEnv`, 1625), newest first.
    ModuleAbbreviation(Name, Vec<Rc<Entity>>),
    /// The cases of the active pattern whose body this is
    /// (`AddActivePatternResultTagsToNameEnv`, 1029).
    ActivePatternResults(Vec<Name>),
    Unknown(Mark),
}

#[derive(Debug)]
struct Added {
    addition: Addition,
    /// The modules and namespaces around the place that added it, which say what
    /// was private to it.
    from: Rc<[Name]>,
    older: Option<Rc<Added>>,
}

#[derive(Debug, Clone)]
pub struct Environment {
    newest: Option<Rc<Added>>,
    /// The modules and namespaces around this place, outermost first.
    pub inside: Rc<[Name]>,
    /// The names that no library declares, by the word of whoever made this. Any
    /// other name may be a library's. `None` if the libraries are in the
    /// environment themselves.
    in_no_library: Option<Rc<BTreeSet<Name>>>,
}

/// An entry, or the mark that stands where there may be one.
type Found = Result<Entry, Mark>;

fn sees(from: &[Name], access: &Access) -> bool {
    access.iter().all(|within| from.starts_with(within))
}

impl Environment {
    /// The environment before a project's first file.
    pub fn new(in_no_library: impl IntoIterator<Item = Name>) -> Self {
        Environment {
            newest: None,
            inside: Rc::from([]),
            in_no_library: Some(Rc::new(in_no_library.into_iter().collect())),
        }
    }

    /// One with nothing in it, to which the libraries are added.
    pub fn empty() -> Self {
        Environment {
            newest: None,
            inside: Rc::from([]),
            in_no_library: None,
        }
    }

    /// Open what FSharp.Core has in `Microsoft`, whose namespaces may be named
    /// after `global.` too (`ApplyAssemblyLevelAutoOpenAttributeToTcEnv`).
    pub fn open_as_root(&mut self, entity: &Rc<Entity>) {
        self.add(Addition::ContentsAsRoot(entity.clone()));
    }

    fn add(&mut self, addition: Addition) {
        self.newest = Some(Rc::new(Added {
            addition,
            from: self.inside.clone(),
            older: self.newest.take(),
        }));
    }

    pub fn enter(&mut self, name: &Name) {
        self.inside = self.inside.iter().chain([name]).cloned().collect();
    }

    pub fn add_value(&mut self, value: &Rc<Value>) {
        self.add(Addition::Value(value.clone()));
    }

    pub fn add_type(&mut self, entity: &Rc<Entity>) {
        let entity = entity.clone();
        self.add(Addition::Type {
            entity,
            root: false,
        });
    }

    pub fn add_type_name(&mut self, entity: &Rc<Entity>) {
        self.add(Addition::TypeName(entity.clone()));
    }

    pub fn add_module(&mut self, entity: &Rc<Entity>) {
        self.add_modules(std::slice::from_ref(entity), false);
    }

    /// All the names first, and then what those with `[<AutoOpen>]` hold.
    fn add_modules(&mut self, entities: &[Rc<Entity>], root: bool) {
        let seen = entities.iter().filter(|e| sees(&self.inside, &e.access));
        let seen: Vec<Rc<Entity>> = seen.cloned().collect();
        for entity in &seen {
            let entity = entity.clone();
            self.add(Addition::Module { entity, root });
        }
        for entity in seen.iter().filter(|e| e.auto_open) {
            self.add(Addition::Contents(entity.clone()));
        }
    }

    /// What a file, or a part of it, declares at the root joins the rest
    /// (`AddLocalRootModuleOrNamespace`, CheckDeclarations.fs:350).
    pub fn add_root(&mut self, root: &Entity) {
        let contents = root.contents.borrow();
        let (modules, types): (Vec<_>, Vec<_>) = contents
            .entities
            .iter()
            .cloned()
            .partition(|e| e.is_module_or_namespace());
        self.add_modules(&modules, true);
        for entity in types {
            self.add(Addition::Type { entity, root: true });
        }
        for mark in &contents.marks {
            self.add_unknown(mark.clone());
        }
    }

    pub fn add_module_abbreviation(&mut self, name: &Name, modules: Vec<Rc<Entity>>) {
        self.add(Addition::ModuleAbbreviation(name.clone(), modules));
    }

    pub fn add_active_pattern_results(&mut self, cases: &[Name]) {
        self.add(Addition::ActivePatternResults(cases.to_vec()));
    }

    pub fn add_unknown(&mut self, mark: Mark) {
        self.add(Addition::Unknown(mark));
    }

    /// Open the modules and namespaces that a path names, which are given newest
    /// first. F# folds back over the list
    /// (`AddModuleOrNamespaceRefsContentsToNameEnv`, 1714), so the newest is
    /// opened last; and what the mark stands for is older than all of them.
    pub fn open(&mut self, (found, mark): &(Vec<Rc<Entity>>, Option<Mark>)) {
        if let Some(mark) = mark {
            self.add_unknown(Mark {
                name: None,
                ..mark.clone()
            });
        }
        for entity in found.iter().rev() {
            self.add(Addition::Contents(entity.clone()));
        }
    }

    /// Every module and namespace that a path names, newest first
    /// (`ResolveLongIdentAsModuleOrNamespace`, 2847).
    pub fn modules_at(&self, path: &[Name]) -> (Vec<Rc<Entity>>, Option<Mark>) {
        let (table, path) = match path {
            [global, rest @ ..] if &**global == GLOBAL => (Table::RootModules, rest),
            path => (Table::Modules, path),
        };
        let Some((first, rest)) = path.split_first() else {
            return (Vec::new(), None);
        };
        let entries = self.entries(table, first);
        let mut found = Vec::new();
        for entry in entries.known {
            let Entry::Entity(start) = entry else {
                continue;
            };
            match self.within(start, rest) {
                Ok(entity) => found.extend(entity),
                Err(mark) => return (found, Some(mark)),
            }
        }
        (found, entries.mark)
    }

    /// The module or namespace that `path` names in this one, if this place may
    /// see it and everything on the way.
    fn within(&self, start: Rc<Entity>, path: &[Name]) -> Result<Option<Rc<Entity>>, Mark> {
        let mut at = start;
        for name in path {
            if !sees(&self.inside, &at.access) {
                return Ok(None);
            }
            let contents = at.contents.borrow();
            if let Some(mark) = contents
                .marks
                .iter()
                .find(|m| m.may_hide(name, Hides::Anything))
            {
                return Err(mark.clone());
            }
            drop(contents);
            let Some(inner) = at.inside(name) else {
                return Ok(None);
            };
            at = inner;
        }
        Ok(Some(at).filter(|e| sees(&self.inside, &e.access)))
    }

    /// Whether somebody at this place may see what has this access.
    pub fn sees(&self, access: &Access) -> bool {
        sees(&self.inside, access)
    }

    /// Something that may give a type a member of this name, beside the type
    /// itself: an extension in scope, or a class of a library that it derives from.
    pub fn may_extend(&self, name: &str) -> Option<Mark> {
        fn in_contents(entity: &Entity, name: &str) -> Option<Mark> {
            let contents = entity.contents.borrow();
            let mut marks = contents.marks.iter();
            let own = marks.find(|m| m.may_hide(name, Hides::Members)).cloned();
            let mut opened = contents.entities.iter().filter(|e| e.auto_open);
            own.or_else(|| opened.find_map(|e| in_contents(e, name)))
        }
        let mut at = self.newest.as_deref();
        while let Some(added) = at {
            let mark = match &added.addition {
                Addition::Unknown(mark) if mark.may_hide(name, Hides::Members) => {
                    Some(mark.clone())
                }
                Addition::Contents(entity) | Addition::ContentsAsRoot(entity) => {
                    in_contents(entity, name)
                }
                _ => None,
            };
            if mark.is_some() {
                return mark;
            }
            at = added.older.as_deref();
        }
        self.of_library(name)
    }

    fn of_library(&self, name: &str) -> Option<Mark> {
        let names = self.in_no_library.as_ref()?;
        (!names.contains(name)).then(|| Mark {
            cause: Cause::Library,
            hides: Hides::Anything,
            name: Some(name.into()),
        })
    }

    /// Every name that something was added for, whether or not it can be seen.
    pub fn names(&self) -> BTreeSet<Name> {
        fn of_entity(entity: &Entity, names: &mut BTreeSet<Name>) {
            names.insert(entity.name.clone());
            names.extend(entity.cases.borrow().iter().map(|c| c.name.clone()));
            names.extend(entity.labels.iter().map(|l| l.name.clone()));
        }
        fn of_value(value: &Value, names: &mut BTreeSet<Name>) {
            names.insert(value.name.clone());
            names.extend(value.cases.iter().cloned());
        }
        fn of_contents(entity: &Entity, names: &mut BTreeSet<Name>) {
            let contents = entity.contents.borrow();
            contents.values.iter().for_each(|v| of_value(v, names));
            for entity in &contents.entities {
                of_entity(entity, names);
                if entity.auto_open {
                    of_contents(entity, names);
                }
            }
        }
        let mut names = BTreeSet::new();
        let mut at = self.newest.as_deref();
        while let Some(added) = at {
            match &added.addition {
                Addition::Value(value) => of_value(value, &mut names),
                Addition::Type { entity, .. }
                | Addition::TypeName(entity)
                | Addition::Module { entity, .. } => of_entity(entity, &mut names),
                Addition::Contents(entity) | Addition::ContentsAsRoot(entity) => {
                    of_contents(entity, &mut names);
                }
                Addition::ModuleAbbreviation(name, _) => {
                    names.insert(name.clone());
                }
                Addition::ActivePatternResults(cases) => names.extend(cases.iter().cloned()),
                Addition::Unknown(_) => {}
            }
            at = added.older.as_deref();
        }
        names
    }

    /// What `table` has for `name`, back to the first thing that isn't known.
    pub fn entries(&self, table: Table, name: &str) -> Entries {
        let mut known = Vec::new();
        let mut at = self.newest.as_deref();
        while let Some(added) = at {
            for found in added.entries(table, name) {
                match found {
                    Ok(entry) => known.push(entry),
                    Err(mark) => {
                        return Entries {
                            known,
                            mark: Some(mark),
                        };
                    }
                }
            }
            at = added.older.as_deref();
        }
        let mark = self.of_library(name);
        Entries { known, mark }
    }
}

/// Whether a mark may stand for an entry of `table` for `name`.
fn hides(mark: &Mark, table: Table, name: &str) -> bool {
    match table {
        Table::Unqualified => {
            let kinds = [Hides::Items, Hides::Expressions, Hides::Constructor];
            kinds.iter().any(|kind| mark.may_hide(name, *kind))
        }
        Table::Pattern => mark.may_hide(name, Hides::Items),
        Table::Labels => mark.may_hide(name, Hides::Labels),
        _ => mark.may_hide(name, Hides::Anything),
    }
}

impl Added {
    /// What this addition gives for `name`, newest first.
    fn entries(&self, table: Table, name: &str) -> Vec<Found> {
        let mut out = Vec::new();
        let of_root = matches!(table, Table::RootModules | Table::RootTypes);
        match &self.addition {
            Addition::Value(value) => value_entries(value, table, name, &mut out),
            Addition::Type { entity, root } if *root || !of_root => {
                // At the root an exception is a type to later files, and no
                // longer a name in expressions or patterns.
                if !root && entity.is_exception() {
                    exception_entries(entity, table, name, &mut out);
                }
                type_entries(entity, table, name, &mut out);
            }
            Addition::TypeName(entity)
                if table == Table::Types
                    && (*entity.name == *name || entity.is_named_in_full(name)) =>
            {
                out.push(Ok(Entry::Entity(entity.clone())));
            }
            Addition::Module { entity, root } => {
                let table_is_it = match table {
                    Table::Modules => true,
                    Table::RootModules => *root,
                    _ => false,
                };
                if table_is_it && *entity.name == *name {
                    out.push(Ok(Entry::Entity(entity.clone())));
                }
            }
            // An `open` adds nothing to what `global.` begins with.
            Addition::Contents(entity) if !of_root => {
                contents_entries(entity, &self.from, table, name, &mut out);
            }
            Addition::ContentsAsRoot(entity) => {
                let table = match table {
                    Table::RootModules => Table::Modules,
                    Table::RootTypes => Table::Types,
                    table => table,
                };
                contents_entries(entity, &self.from, table, name, &mut out);
            }
            Addition::ModuleAbbreviation(short, modules) => {
                if table == Table::Modules && **short == *name {
                    out.extend(modules.iter().map(|m| Ok(Entry::Entity(m.clone()))));
                }
            }
            Addition::ActivePatternResults(cases) => {
                if table == Table::Unqualified && cases.iter().any(|c| **c == *name) {
                    out.push(Ok(Entry::ActivePatternResult));
                }
            }
            Addition::Unknown(mark) if hides(mark, table, name) => out.push(Err(mark.clone())),
            Addition::Type { .. }
            | Addition::TypeName(_)
            | Addition::Contents(_)
            | Addition::Unknown(_) => {}
        }
        out
    }
}

fn value_entries(value: &Rc<Value>, table: Table, name: &str, out: &mut Vec<Found>) {
    let is_it = *value.name == *name;
    match table {
        Table::Unqualified if is_it => out.push(Ok(Entry::Value(value.clone()))),
        Table::Pattern if is_it && value.literal => out.push(Ok(Entry::Value(value.clone()))),
        Table::Pattern if value.cases.iter().any(|c| **c == *name) => {
            out.push(Ok(Entry::ActivePatternCase(value.clone())));
        }
        _ => {}
    }
}

fn exception_entries(entity: &Rc<Entity>, table: Table, name: &str, out: &mut Vec<Found>) {
    if matches!(table, Table::Unqualified | Table::Pattern) && *entity.name == *name {
        out.push(Ok(Entry::Exception(entity.clone())));
    }
}

/// `AddPartsOfTyconRefToNameEnv`, 1546: the constructor, then the cases and the
/// labels.
fn type_entries(entity: &Rc<Entity>, table: Table, name: &str, out: &mut Vec<Found>) {
    let is_it = *entity.name == *name;
    let bare = !entity.require_qualified_access;
    match table {
        Table::Types | Table::RootTypes if is_it || entity.is_named_in_full(name) => {
            out.push(Ok(Entry::Entity(entity.clone())))
        }
        Table::Unqualified | Table::Pattern => {
            if bare && entity.cases.borrow().iter().any(|c| *c.name == *name) {
                out.push(Ok(Entry::UnionCase(entity.clone())));
            }
            if table == Table::Unqualified && is_it && entity.is_named_plainly() {
                match entity.constructed() {
                    Ok(true) => out.push(Ok(Entry::Constructor(entity.clone()))),
                    Ok(false) => {}
                    Err(mark) => out.push(Err(mark)),
                }
            }
        }
        Table::Labels if bare && entity.labels.iter().any(|l| *l.name == *name) => {
            out.push(Ok(Entry::Entity(entity.clone())));
        }
        _ => {}
    }
}

/// `AddModuleOrNamespaceContentsToNameEnv`, 1674, read backwards: it adds the
/// exceptions, the types, the values and the modules, and then what the modules
/// with `[<AutoOpen>]` hold. What is private to where the reader isn't stays out.
fn contents_entries(
    entity: &Entity,
    from: &[Name],
    table: Table,
    name: &str,
    out: &mut Vec<Found>,
) {
    let contents = entity.contents.borrow();
    let entities = || {
        contents
            .entities
            .iter()
            .rev()
            .filter(|e| sees(from, &e.access))
    };
    let modules = || entities().filter(|e| e.is_module_or_namespace());
    // Where in the container it would stand isn't known, so it's the newest.
    let marks = contents.marks.iter().filter(|m| hides(m, table, name));
    out.extend(marks.map(|m| Err(m.clone())));
    for module in modules().filter(|m| m.auto_open) {
        contents_entries(module, from, table, name, out);
    }
    if table == Table::Modules {
        let named = modules().filter(|m| *m.name == *name);
        out.extend(named.map(|m| Ok(Entry::Entity(m.clone()))));
        return;
    }
    for value in contents
        .values
        .iter()
        .rev()
        .filter(|v| sees(from, &v.access))
    {
        value_entries(value, table, name, out);
    }
    for entity in entities().filter(|e| !e.is_module_or_namespace()) {
        type_entries(entity, table, name, out);
    }
    for exception in entities().filter(|e| e.is_exception()) {
        exception_entries(exception, table, name, out);
    }
}
