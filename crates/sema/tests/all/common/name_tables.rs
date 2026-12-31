//! F#'s own name tables, as `fcs-dump`'s `name-tables-batch` prints them.
//!
//! F# looks a name up in one environment of about a dozen tables, one for each
//! kind of place that a name can stand in. The oracle prints them as they were
//! at each name that F# looked up in a project, so that a model of the tables
//! can be compared with F#'s entry by entry, for every name in scope.
//!
//! What it leaves out is listed with the reasons in `nameTablesLeftOut`
//! (`tools/fcs-dump/Program.fs`): the tables of extension members and of the
//! operators that `open type` brings in, and the type arguments that come with
//! some entries. There are no tables at a name that is being declared, one that a
//! pattern turned out to declare included, nor at one that F# found nothing for.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use borzoi_oracle_harness::fcs_position::LineIndex;
use serde::Deserialize;

use super::{
    BatchPool, DeclSite, FcsRange, FileUses, Oracle, PROJECT_TIMEOUT, batch_error,
    parse_fcs_uses_project,
};

/// Where a table's entry was declared.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// In a file of the project: where its name begins, as a byte offset.
    Project { file: PathBuf, start: usize },
    /// In a referenced assembly: the logical names of what encloses it, and its
    /// own (``List`1``, `ListModule`).
    Referenced { assembly: String, path: Vec<String> },
}

/// What F# has for a name, in the table of expressions or that of patterns.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Item {
    Value(Place),
    /// A case of this union.
    UnionCase(Place),
    Exception(Place),
    /// A case of the active pattern that this value is.
    ActivePatternCase(Place),
    /// A case of the active pattern whose body the name is in.
    ActivePatternResult,
    /// Types that may have a constructor, the newest first.
    Types(Vec<Place>),
    /// What `open type` brought in: members of one name, and for each of them what
    /// declares it. That's the opened type or a base of it, or the module of an
    /// extension member.
    Members(MemberKind, Vec<Place>),
    /// An operation of the computation expression that the name is in.
    CustomOperation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MemberKind {
    Methods,
    Property,
    Event,
    Field,
}

/// The tables at one place. A list has the newest entry first; the tables with
/// one entry for a name have the newest and nothing of the others.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameTables {
    /// Names in expressions (`eUnqualifiedItems`).
    pub unqualified: BTreeMap<String, Item>,
    /// Names in patterns (`ePatItems`). A name that isn't here is one that the
    /// pattern declares.
    pub pattern: BTreeMap<String, Item>,
    /// F# keeps a name whose modules are all private to elsewhere, with no entry.
    pub modules: BTreeMap<String, Vec<Place>>,
    /// The modules and namespaces that a path after `global.` begins with.
    pub root_modules: BTreeMap<String, Vec<Place>>,
    pub types: BTreeMap<String, Vec<Place>>,
    pub root_types: BTreeMap<String, Vec<Place>>,
    /// By name and number of type parameters.
    pub types_by_arity: BTreeMap<(String, usize), Place>,
    pub root_types_by_arity: BTreeMap<(String, usize), Place>,
    /// Record labels, and the records that have them.
    pub labels: BTreeMap<String, Vec<Place>>,
    /// `None` is one that F# made itself, which is declared nowhere.
    pub type_parameters: BTreeMap<String, Option<Place>>,
}

/// A name that F# looked up, and its tables as they were.
#[derive(Debug, Clone)]
pub struct Lookup {
    /// The byte range that F# records the name at. For a path it's what was
    /// read so far, or its last name.
    pub start: usize,
    pub end: usize,
    /// FCS's `ItemOccurrence`: `Use`, `Pattern`, `UseInType`, `Open`, ….
    pub occurrence: String,
    pub tables: NameTables,
}

/// What the oracle says of one file: what `uses-project-batch` does, and its
/// lookups in the order that F# made them.
#[derive(Debug, Clone)]
pub struct FileTables {
    pub uses: FileUses,
    pub lookups: Vec<Lookup>,
    /// The line of each error in the file, for a program that means to have
    /// some. Errors in no file are in [`FileUses::errors`] alone.
    pub error_lines: Vec<u32>,
}

/// Which of the tables to print. All of them at every lookup is a great deal.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wanted<'a> {
    /// The entries for these names only.
    pub names: Option<&'a [&'a str]>,
    /// At no more than this many lookups of each file, spread evenly over it.
    pub uses_per_file: Option<usize>,
}

/// The tables of the project `sources`, in Compile order, with `refs`
/// resolvable beside the SDK's own references.
///
/// # Panics
///
/// If the oracle refuses the project, or answers anything that isn't
/// understood here. Errors in the sources are the caller's to look at
/// ([`FileUses::errors`]).
pub fn name_tables(
    sources: &[(PathBuf, String)],
    refs: &[&Path],
    wanted: Wanted<'_>,
) -> Vec<FileTables> {
    name_tables_and_references(sources, refs, wanted).0
}

/// [`name_tables`], and the files of the project's references in the order that
/// F# imported them.
pub fn name_tables_and_references(
    sources: &[(PathBuf, String)],
    refs: &[&Path],
    wanted: Wanted<'_>,
) -> (Vec<FileTables>, Vec<PathBuf>) {
    let request = serde_json::json!({
        "paths": sources.iter().map(|(p, _)| p).collect::<Vec<_>>(),
        "refs": refs,
        "names": wanted.names.map_or("all".into(), |names| serde_json::json!(names)),
        "usesPerFile": wanted.uses_per_file.map_or("all".into(), serde_json::Value::from),
    });
    let answer = pool().request(&request.to_string());
    if let Some(refusal) = batch_error(&answer) {
        panic!("fcs-dump name-tables-batch refused the project: {refusal}");
    }
    decode(&answer, sources)
}

/// Each request type-checks a project, as `uses-project-batch`'s do, so it has
/// as long.
fn pool() -> &'static BatchPool {
    static POOL: OnceLock<&'static BatchPool> = OnceLock::new();
    POOL.get_or_init(|| {
        BatchPool::registered(Box::leak(Box::new(BatchPool::new(
            Oracle::Current,
            "name-tables-batch",
            PROJECT_TIMEOUT,
        ))))
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawAnswer {
    files: Vec<RawFile>,
    references: Vec<PathBuf>,
    lookups: Vec<RawLookup>,
    names: Vec<String>,
    entries: Vec<RawEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawFile {
    diagnostics: Vec<RawDiagnostic>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawDiagnostic {
    severity: String,
    range: FcsRange,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawLookup {
    file: PathBuf,
    range: FcsRange,
    occurrence: String,
    tables: RawTables,
}

/// Each row is a name's index in `Names`, then its entries' in `Entries`.
type Rows = Vec<Vec<usize>>;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct RawTables {
    unqualified: Rows,
    pattern: Rows,
    modules: Rows,
    root_modules: Rows,
    types: Rows,
    root_types: Rows,
    types_by_arity: Rows,
    root_types_by_arity: Rows,
    labels: Rows,
    type_parameters: Rows,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct RawEntry {
    kind: String,
    declared: Option<RawDeclared>,
    referenced: Option<RawReferenced>,
    of: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawDeclared {
    file: PathBuf,
    line: u32,
    col: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawReferenced {
    assembly: String,
    path: Vec<String>,
}

fn decode(answer: &str, sources: &[(PathBuf, String)]) -> (Vec<FileTables>, Vec<PathBuf>) {
    let raw: RawAnswer = serde_json::from_str(answer).expect("name-tables-batch's JSON shape");
    let indices: HashMap<&Path, LineIndex<'_>> = sources
        .iter()
        .map(|(path, text)| (path.as_path(), LineIndex::new(text)))
        .collect();
    let pools = Pools {
        names: &raw.names,
        entries: &raw.entries,
        indices: &indices,
    };
    let mut files: Vec<FileTables> = parse_fcs_uses_project(answer, sources)
        .into_iter()
        .zip(&raw.files)
        .map(|(uses, file)| FileTables {
            uses,
            lookups: Vec::new(),
            error_lines: file
                .diagnostics
                .iter()
                .filter(|d| d.severity == "Error")
                .map(|d| d.range.start.line)
                .collect(),
        })
        .collect();
    for lookup in &raw.lookups {
        let index = &indices[lookup.file.as_path()];
        files
            .iter_mut()
            .find(|f| f.uses.path == lookup.file)
            .expect("a lookup is in a file of the project")
            .lookups
            .push(Lookup {
                start: index.offset(lookup.range.start.line, lookup.range.start.col),
                end: index.offset(lookup.range.end.line, lookup.range.end.col),
                occurrence: lookup.occurrence.clone(),
                tables: pools.tables(&lookup.tables),
            });
    }
    (files, raw.references)
}

/// What the rows of an answer refer to.
struct Pools<'a> {
    names: &'a [String],
    entries: &'a [RawEntry],
    indices: &'a HashMap<&'a Path, LineIndex<'a>>,
}

impl Pools<'_> {
    fn tables(&self, raw: &RawTables) -> NameTables {
        NameTables {
            unqualified: self.one(&raw.unqualified, |i| self.item(i)),
            pattern: self.one(&raw.pattern, |i| self.item(i)),
            modules: self.many(&raw.modules),
            root_modules: self.many(&raw.root_modules),
            types: self.many(&raw.types),
            root_types: self.many(&raw.root_types),
            types_by_arity: self.by_arity(&raw.types_by_arity),
            root_types_by_arity: self.by_arity(&raw.root_types_by_arity),
            labels: self.many(&raw.labels),
            type_parameters: self.one(&raw.type_parameters, |i| self.type_parameter(i)),
        }
    }

    fn one<T>(&self, rows: &Rows, read: impl Fn(usize) -> T) -> BTreeMap<String, T> {
        let read = |row: &Vec<usize>| match row.as_slice() {
            [name, entry] => (self.names[*name].clone(), read(*entry)),
            _ => panic!("a row of a table with one entry for a name has one: {row:?}"),
        };
        distinct(rows.iter().map(read))
    }

    fn many(&self, rows: &Rows) -> BTreeMap<String, Vec<Place>> {
        distinct(rows.iter().map(|row| {
            let places = row[1..].iter().map(|i| self.place("entity", *i)).collect();
            (self.names[row[0]].clone(), places)
        }))
    }

    fn by_arity(&self, rows: &Rows) -> BTreeMap<(String, usize), Place> {
        distinct(
            self.one(rows, |i| self.place("entity", i))
                .into_iter()
                .map(|(key, place)| {
                    let (name, arity) = key.rsplit_once('`').expect("a name and an arity");
                    let arity = arity.parse().expect("a number of type parameters");
                    ((name.to_owned(), arity), place)
                }),
        )
    }

    fn type_parameter(&self, i: usize) -> Option<Place> {
        let entry = &self.entries[i];
        let nowhere = entry.declared.is_none() && entry.referenced.is_none();
        (!nowhere).then(|| self.place("typeParameter", i))
    }

    fn place(&self, kind: &str, i: usize) -> Place {
        let entry = &self.entries[i];
        assert_eq!(entry.kind, kind, "the kind of entry {i}");
        match (&entry.declared, &entry.referenced) {
            (Some(at), None) => {
                let index = self
                    .indices
                    .get(at.file.as_path())
                    .unwrap_or_else(|| panic!("{} is no file of the project", at.file.display()));
                Place::Project {
                    file: at.file.clone(),
                    start: index.offset(at.line, at.col),
                }
            }
            (None, Some(at)) => Place::Referenced {
                assembly: at.assembly.clone(),
                path: at.path.clone(),
            },
            _ => panic!("entry {i} is declared in one place"),
        }
    }

    fn item(&self, i: usize) -> Item {
        let entry = &self.entries[i];
        let entities =
            || -> Vec<Place> { entry.of.iter().map(|i| self.place("entity", *i)).collect() };
        let part = |kind: &str| match entry.of.as_slice() {
            [part] => self.place(kind, *part),
            parts => panic!("a {} is of one thing, and not of {parts:?}", entry.kind),
        };
        match entry.kind.as_str() {
            "value" => Item::Value(self.place("value", i)),
            "unionCase" => Item::UnionCase(part("entity")),
            "exception" => Item::Exception(part("entity")),
            "activePatternCase" => Item::ActivePatternCase(part("value")),
            "activePatternResult" => Item::ActivePatternResult,
            "types" => Item::Types(entities()),
            "methods" => Item::Members(MemberKind::Methods, entities()),
            "property" => Item::Members(MemberKind::Property, entities()),
            "event" => Item::Members(MemberKind::Event, entities()),
            "field" => Item::Members(MemberKind::Field, entities()),
            "customOperation" => Item::CustomOperation,
            other => panic!("the oracle has no kind of entry {other:?}"),
        }
    }
}

/// A map of `rows`, each of whose keys is there once.
fn distinct<K: Ord + std::fmt::Debug, V>(rows: impl Iterator<Item = (K, V)>) -> BTreeMap<K, V> {
    let mut map = BTreeMap::new();
    for (key, value) in rows {
        match map.entry(key) {
            std::collections::btree_map::Entry::Vacant(e) => e.insert(value),
            std::collections::btree_map::Entry::Occupied(e) => {
                panic!("a table has {:?} twice", e.key())
            }
        };
    }
    map
}

impl Place {
    /// Whether F#'s record of a use says that `at` declares it.
    pub fn is(&self, at: &DeclSite) -> bool {
        matches!(self, Place::Project { file, start } if *file == at.file && *start == at.start)
    }
}
