//! What a project's references declare, as F#'s tree of entities, from what
//! `borzoi-assembly` reads of each; and the environment that they give a
//! project's first file.
//!
//! The reader doesn't give everything that F# reads. Each thing that it lacks is
//! a mark here with a [`Cause`] of its own, so that a test can count what each
//! costs, and a mark goes when the reader has the fact.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use borzoi_assembly::{
    AbbreviationTarget, Access as Visibility, Augmentation, Ecma335Assembly, EcmaView,
    Entity as Read, EntityKind, Member, PickleLayer, PickledEntityKind, PickledEntityRow,
    UnionCases,
};

use super::declared::{Access, Cause, Entity, Hides, Kind, Mark, Name, Named, Value};
use super::environment::Environment;
use crate::common::name_tables::Place;

/// The libraries that were read, each once.
#[derive(Default)]
pub struct Libraries {
    read: HashMap<PathBuf, Rc<Library>>,
    /// The causes of the marks to leave out, which is for seeing what those marks
    /// cost: without them the environment may be wrong.
    ignored: BTreeSet<Cause>,
}

impl Libraries {
    pub fn without_marks_of(ignored: impl IntoIterator<Item = Cause>) -> Self {
        Libraries {
            read: HashMap::new(),
            ignored: ignored.into_iter().collect(),
        }
    }

    fn library(&mut self, path: &Path) -> Rc<Library> {
        let ignored = &self.ignored;
        let read = self.read.entry(path.to_owned());
        read.or_insert_with(|| Rc::new(Library::read(path, ignored)))
            .clone()
    }

    /// What the library at `path` declares.
    pub fn root(&mut self, path: &Path) -> Rc<Entity> {
        self.library(path).root.clone()
    }

    /// The environment before a project's first file, whose references are the
    /// files `references` in the order that F# imports them (`CreateInitialTcEnv`,
    /// CheckDeclarations.fs:6105).
    pub fn before_the_first_file(&mut self, references: &[PathBuf]) -> Environment {
        let mut environment = Environment::empty();
        for path in references {
            let library = self.library(path);
            // `AddCcuToTcEnv`, 6065.
            environment.add_root(&library.root);
            if library.name == "FSharp.Core"
                && let Some(microsoft) = library.root.inside("Microsoft")
            {
                // Its namespaces count as roots too.
                environment.open_as_root(&microsoft);
            }
            for opened in &library.opens {
                let step = |at: Option<Rc<Entity>>, name| at?.inside_by_logical_name(name);
                match opened.split('.').fold(Some(library.root.clone()), step) {
                    // It opens the types in a class. One of F#'s has none.
                    Some(entity) if library.is_fsharp && !entity.is_module_or_namespace() => {}
                    Some(entity) if !entity.is_module_or_namespace() => {
                        environment.add_unknown(Mark {
                            cause: Cause::NotCopied,
                            hides: Hides::Anything,
                            name: None,
                        });
                    }
                    Some(entity) => environment.open(&(vec![entity], None)),
                    // It isn't there, as far as is known.
                    None if library.is_whole => {}
                    None => environment.add_unknown(Mark {
                        cause: Cause::NotRead,
                        hides: Hides::Anything,
                        name: None,
                    }),
                }
            }
        }
        environment
    }
}

/// One reference.
struct Library {
    name: String,
    root: Rc<Entity>,
    /// What it opens for every file (`[<assembly: AutoOpen>]`), in order.
    opens: Vec<String>,
    /// It has an F# signature, whatever that is worth.
    is_fsharp: bool,
    ignored: BTreeSet<Cause>,
    /// Where in its F# signature each type and module is, by its path, if that was
    /// read. F# goes by the signature alone, and in its order.
    signature: Option<HashMap<Vec<String>, usize>>,
    /// It shows its internals to some project, which may be ours. The reader doesn't
    /// say which.
    shows_internals: bool,
    /// All that it declares was read.
    is_whole: bool,
}

/// Who may see what is private to a library.
fn nobody_here(name: &str) -> Access {
    Rc::from([Rc::from([Name::from(format!("(inside {name})"))])])
}

fn path_of(row: &PickledEntityRow) -> Vec<String> {
    let names = row.namespace.iter().chain(&row.enclosing);
    names.chain([&row.logical_name]).cloned().collect()
}

/// The cases of an active pattern, by the name of its function.
fn cases_of(name: &str) -> Vec<Name> {
    let inner = name.strip_prefix('|').and_then(|n| n.strip_suffix('|'));
    let cases = inner.into_iter().flat_map(|cases| cases.split('|'));
    cases.filter(|c| *c != "_").map(Name::from).collect()
}

/// The name of a type in F#'s signatures: with the number of its parameters.
fn logical(name: &str, arity: usize) -> String {
    if arity == 0 {
        name.to_owned()
    } else {
        format!("{name}`{arity}")
    }
}

/// Whether F# has a type of the kind among those with a constructor, but only if
/// its library's signature says what it is. A union's cases say that it does.
fn may_have_constructor(kind: EntityKind, is_struct: bool) -> bool {
    match kind {
        EntityKind::Class | EntityKind::Struct => true,
        EntityKind::Record => is_struct,
        _ => false,
    }
}

impl Library {
    fn read(path: &Path, ignored: &BTreeSet<Cause>) -> Library {
        let failed = |what: &str| format!("{}: {what}", path.display());
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}", failed(&e.to_string())));
        let view =
            Ecma335Assembly::parse(&bytes).unwrap_or_else(|e| panic!("{}", failed(&e.to_string())));
        let (types, skips) = view
            .enumerate_type_defs_with_skips()
            .unwrap_or_else(|e| panic!("{}", failed(&e.to_string())));
        let index = view
            .existence_index()
            .unwrap_or_else(|e| panic!("{}", failed(&e.to_string())));
        let name = view.identity().name.clone();
        let place = Place::Referenced {
            assembly: name.clone(),
            path: Vec::new(),
        };
        let library = Library {
            root: Rc::new(Entity::new(&Name::from(""), place, Kind::Namespace)),
            opens: view
                .assembly_auto_opens()
                .unwrap_or_else(|e| panic!("{}", failed(&e.to_string()))),
            is_fsharp: !matches!(index.pickle, PickleLayer::NotFSharp),
            name,
            ignored: ignored.clone(),
            signature: match &index.pickle {
                PickleLayer::Read { rows, .. } => Some(rows.iter().map(path_of).zip(0..).collect()),
                PickleLayer::NotFSharp | PickleLayer::Unreadable(_) => None,
            },
            is_whole: skips.dropped_types.is_empty()
                && !matches!(index.pickle, PickleLayer::Unreadable(_)),
            shows_internals: {
                let attribute = b"InternalsVisibleToAttribute";
                bytes.windows(attribute.len()).any(|w| w == attribute)
            },
        };
        for read in library.in_order(&types, |read| read.namespace.clone()) {
            let namespace = library.namespace(&read.namespace);
            library.declare(&namespace, &read.namespace, read);
        }
        // Each assembly has this type for what is in none of its own, and the
        // reader leaves it out.
        let module = Some("<Module>".into());
        library.mark(&library.root, Cause::NotRead, Hides::Anything, module);
        // Nor does it give the namespaces that F# makes for its own use, which F# has
        // where the signature doesn't stand for the whole file: there is none, or the
        // file holds FSharp.Core too.
        for of in [library.name.as_str(), "FSharp-Core"] {
            let startup = Some(format!("<StartupCode${of}>").as_str().into());
            library.mark(&library.root, Cause::NotRead, Hides::Anything, startup);
        }
        if let PickleLayer::Read { rows, .. } = &index.pickle {
            for row in rows {
                library.mark_unless_read(row);
            }
        }
        // F# reads a library by its signature, so one that can't be read may declare
        // anything; and a type that the reader dropped may be of any name.
        if !library.is_whole {
            library.mark_everywhere(&library.root);
        }
        library
    }

    fn mark_everywhere(&self, on: &Entity) {
        self.mark(on, Cause::NotRead, Hides::Anything, None);
        for entity in &on.contents.borrow().entities {
            if entity.is_module_or_namespace() {
                self.mark_everywhere(entity);
            }
        }
    }

    /// Something that F# has, or has otherwise, if the project may see the internals
    /// of the library.
    fn mark_internal(&self, on: &Entity, name: &str) {
        if self.shows_internals {
            self.mark(on, Cause::Internal, Hides::Anything, Some(name.into()));
        }
    }

    fn mark(&self, on: &Entity, cause: Cause, hides: Hides, name: Option<Name>) {
        if self.ignored.contains(&cause) {
            return;
        }
        on.contents
            .borrow_mut()
            .marks
            .push(Mark { cause, hides, name });
    }

    fn place(&self, on: &[String], name: String) -> Place {
        let path = on.iter().cloned().chain([name]).collect();
        Place::Referenced {
            assembly: self.name.clone(),
            path,
        }
    }

    fn namespace(&self, path: &[String]) -> Rc<Entity> {
        let mut at = self.root.clone();
        for (i, name) in path.iter().enumerate() {
            let name: Name = name.as_str().into();
            let next = at.inside(&name).unwrap_or_else(|| {
                let place = self.place(&path[..i], name.to_string());
                let namespace = Rc::new(Entity::new(&name, place, Kind::Namespace));
                at.contents.borrow_mut().entities.push(namespace.clone());
                namespace
            });
            at = next;
        }
        at
    }

    /// The name of a type or module in F#'s signatures.
    fn logical_name(&self, read: &Read) -> String {
        let source = read.source_name.as_deref().unwrap_or(&read.name);
        match (&read.metadata_name, read.kind) {
            (Some(name), _) if !self.is_fsharp => name.clone(),
            (Some(name), EntityKind::Module) => name.clone(),
            _ => logical(source, read.generic_parameters.len()),
        }
    }

    /// Where in the library's signature the type or module is, or `None` if it has
    /// none. Without a signature they are as they come.
    fn position(&self, on: &[String], name: &String) -> Option<usize> {
        let whole: Vec<String> = on.iter().chain([name]).cloned().collect();
        match &self.signature {
            Some(signature) => signature.get(&whole).copied(),
            None => Some(0),
        }
    }

    /// Those of the types that the signature has, in its order. `on` is the path of
    /// what one is in.
    fn in_order<'a>(&self, all: &'a [Read], on: impl Fn(&Read) -> Vec<String>) -> Vec<&'a Read> {
        let place = |read: &'a Read| {
            let place = self.position(&on(read), &self.logical_name(read))?;
            Some((place, read))
        };
        let mut all: Vec<(usize, &Read)> = all.iter().filter_map(place).collect();
        all.sort_by_key(|(place, _)| *place);
        all.into_iter().map(|(_, read)| read).collect()
    }

    /// Declare a type or module, and what is in it, in `into`, whose path is `on`.
    fn declare(&self, into: &Rc<Entity>, on: &[String], read: &Read) {
        let source = read.source_name.as_deref().unwrap_or(&read.name);
        let name: Name = source.into();
        let arity = read.generic_parameters.len();
        let own = self.logical_name(read);
        let public = read.access == Visibility::Public;
        let auto_open = read.is_auto_open;
        if auto_open && self.is_fsharp && read.kind != EntityKind::Module {
            // It opens its static members.
            self.mark(into, Cause::NotCopied, Hides::Anything, None);
        }
        if read.access == Visibility::Internal {
            self.mark_internal(into, source);
            if auto_open && self.shows_internals {
                self.mark(into, Cause::Internal, Hides::Anything, None);
            }
        }
        if read.kind != EntityKind::Module && self.is_fsharp {
            // F# has the active patterns that a class binds for itself among those of
            // what it's in (`AddValRefsToActivePatternsNameEnv`).
            for member in &read.members {
                if let Member::Method(method) = member {
                    let name = method.source_name.as_deref().unwrap_or(&method.name);
                    for case in cases_of(name) {
                        self.mark(into, Cause::NotCopied, Hides::Items, Some(case));
                    }
                }
            }
        }
        let place = self.place(on, own.clone());
        // What is in a private module is private too.
        let access: Access = into
            .access
            .iter()
            .cloned()
            .chain(self.access(public).iter().cloned())
            .collect();
        let mut cases = Vec::new();
        if read.kind == EntityKind::Union {
            match &read.union_cases {
                UnionCases::Known(all) if !all.is_empty() => {
                    cases.extend(all.iter().map(|c| Named {
                        name: c.name.as_str().into(),
                        place: place.clone(),
                    }));
                }
                // It may have some that F# knows of (`Cause::HiddenCases`).
                _ if public || self.shows_internals => {
                    self.mark(into, Cause::HiddenCases, Hides::Items, None);
                }
                // One that nobody here sees opens nothing.
                _ => {}
            }
        }
        let labels = read.members.iter().filter_map(|m| match m {
            Member::Field(f) if read.kind == EntityKind::Record && !f.is_static => {
                Some(f.name.as_str())
            }
            _ => None,
        });
        let labels: Vec<Named> = labels
            .map(|l| Named {
                name: l.into(),
                place: place.clone(),
            })
            .collect();
        if read.access == Visibility::Internal {
            for within in cases.iter().chain(&labels) {
                self.mark_internal(into, &within.name);
            }
        }
        let may_be_hidden = self.is_fsharp && !self.ignored.contains(&Cause::HiddenRepresentation);
        for label in labels.iter().filter(|_| may_be_hidden && access.is_empty()) {
            let name = Some(label.name.clone());
            self.mark(into, Cause::HiddenRepresentation, Hides::Labels, name);
        }
        let kind = match read.kind {
            EntityKind::Module => Kind::Module,
            kind if may_be_hidden && may_have_constructor(kind, read.is_struct) => {
                Kind::PerhapsConstructed(Mark {
                    cause: Cause::HiddenRepresentation,
                    hides: Hides::Constructor,
                    name: Some(name.clone()),
                })
            }
            EntityKind::Class | EntityKind::Struct | EntityKind::Enum | EntityKind::Delegate => {
                Kind::Constructed
            }
            EntityKind::Interface => Kind::Plain,
            // F# has a measure for a class.
            EntityKind::Measure => Kind::Constructed,
            EntityKind::Union | EntityKind::Record if read.is_struct => Kind::Constructed,
            EntityKind::Union | EntityKind::Record => Kind::Plain,
            EntityKind::Exception => Kind::Exception,
            EntityKind::Abbreviation => match &read.abbreviation_target {
                Some(AbbreviationTarget::Tuple { struct_kind, .. }) => Kind::AbbreviatesTuple {
                    is_struct: *struct_kind,
                },
                Some(AbbreviationTarget::Fun(..) | AbbreviationTarget::Var(_)) => {
                    Kind::AbbreviatesNoClass
                }
                _ if self.ignored.contains(&Cause::Abbreviation) => Kind::AbbreviatesNoClass,
                Some(AbbreviationTarget::Named { .. }) | None => Kind::AbbreviatesUnknown(Mark {
                    cause: Cause::Abbreviation,
                    hides: Hides::Constructor,
                    name: Some(name.clone()),
                }),
            },
        };
        let entity = Rc::new(Entity {
            arity,
            inner_access: access.clone(),
            access,
            constructor: None,
            auto_open,
            require_qualified_access: read.is_require_qualified_access,
            cases: cases.into(),
            labels,
            ..Entity::new(&name, place, kind)
        });
        if read.kind != EntityKind::Module {
            // Its members and the types in it aren't followed.
            entity.contents.borrow_mut().marks.push(Mark {
                cause: Cause::NotCopied,
                hides: Hides::Anything,
                name: None,
            });
        }
        if read.kind == EntityKind::Module {
            let path: Vec<String> = on.iter().cloned().chain([own]).collect();
            for nested in self.in_order(&read.nested_types, |_| path.clone()) {
                self.declare(&entity, &path, nested);
            }
            self.values(&entity, &path, read);
        }
        into.contents.borrow_mut().entities.push(entity);
    }

    /// The signature has a type or module that the reader gave no entity for.
    fn mark_unless_read(&self, row: &PickledEntityRow) {
        if row.kind == PickledEntityKind::Namespace {
            self.namespace(&path_of(row));
            return;
        }
        let mut at = Some(self.namespace(&row.namespace));
        for name in &row.enclosing {
            at = at.and_then(|e| e.inside_by_logical_name(name));
        }
        // What is in a type is in none of the tables.
        let Some(at) = at.filter(|e| e.is_module_or_namespace()) else {
            return;
        };
        if at.inside_by_logical_name(&row.logical_name).is_none() {
            // F# has a generic one by both of its names.
            let short = row.logical_name.split('`').next().unwrap_or_default();
            for name in BTreeSet::from([short, &row.logical_name]) {
                let name = Some(name.into());
                self.mark(&at, Cause::OnlyInSignature, Hides::Anything, name);
            }
        }
    }

    fn access(&self, public: bool) -> Access {
        if public {
            Rc::from([])
        } else {
            nobody_here(&self.name)
        }
    }

    fn values(&self, module: &Rc<Entity>, path: &[String], read: &Read) {
        for skipped in &read.skipped_members {
            // It's by its compiled name, which needn't be the one in F#.
            let name = (!self.is_fsharp).then(|| skipped.name.as_str().into());
            self.mark(module, Cause::NotRead, Hides::Items, name);
        }
        // Where two functions are compiled to one name, with as many parameters, the
        // reader can't tell which is which, and gives neither its own name.
        let mut compiled: HashSet<(&str, usize)> = HashSet::new();
        let mut unnamed = read.members.iter().filter_map(|member| match member {
            Member::Method(m) if m.source_name.is_none() => {
                Some((m.name.as_str(), m.signature.parameters.len()))
            }
            _ => None,
        });
        if !unnamed.all(|m| compiled.insert(m)) {
            self.mark(module, Cause::NotRead, Hides::Items, None);
        }
        for member in &read.members {
            let (name, visibility, literal) = match member {
                Member::Method(m) => {
                    let name = m.source_name.as_deref().unwrap_or(&m.name);
                    match m.augmentation {
                        Augmentation::No => (name, m.access, false),
                        Augmentation::Certain { .. } => continue,
                        Augmentation::Possible => {
                            self.mark(module, Cause::NotRead, Hides::Items, Some(name.into()));
                            continue;
                        }
                    }
                }
                Member::Property(p) => (p.name.as_str(), p.access, false),
                // A literal of type `decimal` is no constant in the metadata. It's the
                // only value of a module that F# compiles to such a field.
                Member::Field(f) => (
                    f.name.as_str(),
                    f.access,
                    f.is_literal || f.is_static && f.is_init_only,
                ),
                Member::Event(_) => continue,
            };
            if visibility == Visibility::Internal {
                self.mark_internal(module, name);
                for case in cases_of(name) {
                    self.mark_internal(module, &case);
                }
            }
            let cases = cases_of(name);
            let value = Rc::new(Value {
                name: name.into(),
                place: self.place(path, name.to_owned()),
                access: module
                    .access
                    .iter()
                    .cloned()
                    .chain(
                        self.access(visibility == Visibility::Public)
                            .iter()
                            .cloned(),
                    )
                    .collect(),
                literal,
                cases,
            });
            module.contents.borrow_mut().values.push(value);
        }
    }
}
