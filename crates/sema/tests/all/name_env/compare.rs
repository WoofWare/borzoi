//! Both sides of a project, F#'s tables and the model's, and their comparison.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use borzoi_cst::parser::parse_with_symbols;
use borzoi_cst::syntax::{AstNode as _, ImplFile};

use super::declared::{Mark, Name};
use super::environment::{Entries, Entry, Environment, Table};
use super::walk::{Site, walk_project};
use crate::common::fixture_tree;
use crate::common::name_tables::{
    FileTables, Item, NameTables, Place, Wanted, name_tables_and_references,
};

/// The names that are contested. The last two are of namespaces above all.
pub const NAMES: [&str; 5] = ["X", "Y", "Z", "N", "M"];

/// Each file's text, and the lines of it whose errors are expected.
pub type Project = Vec<(String, BTreeSet<u32>)>;

// ---- both sides -------------------------------------------------------------------

/// A file of a project as F# has it and as the model does.
pub struct Checked {
    pub path: PathBuf,
    pub text: String,
    pub theirs: FileTables,
    ours: Vec<Site>,
}

impl Checked {
    /// The model's environment at a place of the file.
    pub fn environment(&self, at: usize) -> &Environment {
        let at = u32::try_from(at).unwrap();
        let around = self.ours.iter().filter(|s| s.range.contains(at.into()));
        // The innermost one, and the last if there are two of one place.
        let site = around.rev().min_by_key(|s| s.range.len());
        &site.expect("each place is somewhere").environment
    }
}

/// Both sides of `files`, with F#'s tables for `names`, or with none. `None` if
/// F# rejects something that it should accept.
///
/// The model starts from no library, but knows that the names of [`NAMES`] are in
/// none.
pub fn check(label: &str, files: &Project, names: Option<&[&str]>) -> Option<Vec<Checked>> {
    check_after(label, files, names, |_| {
        // Those and the names of modules that [`project`](super::projects::project) makes.
        let names = ["X", "Y", "Z", "N", "M", "File0", "File1", "File2", "File3"];
        Environment::new(names.map(Name::from))
    })
}

/// The same, where the model starts from what `start` makes of the references.
pub fn check_after(
    label: &str,
    files: &Project,
    names: Option<&[&str]>,
    start: impl FnOnce(&[PathBuf]) -> Environment,
) -> Option<Vec<Checked>> {
    let named: Vec<(String, &str)> = files
        .iter()
        .enumerate()
        .map(|(i, (text, _))| (format!("F{i}.fs"), text.as_str()))
        .collect();
    let tree: Vec<(&str, &str)> = named
        .iter()
        .map(|(name, text)| (name.as_str(), *text))
        .collect();
    let sources = fixture_tree(label, &tree).1;
    let wanted = Wanted {
        names: names.or(Some(&[])),
        uses_per_file: names.is_none().then_some(1),
    };
    let (theirs, references) = name_tables_and_references(&sources, &[], wanted);
    let expected = |file: &FileTables, may_fail: &BTreeSet<u32>| {
        file.error_lines.len() == file.uses.errors.len()
            && file.error_lines.iter().all(|l| may_fail.contains(l))
    };
    if !theirs
        .iter()
        .zip(files)
        .all(|(file, (_, may_fail))| expected(file, may_fail))
    {
        return None;
    }
    let parsed: Vec<(PathBuf, ImplFile)> = sources
        .iter()
        .map(|(path, text)| {
            // F# defines this for whatever it compiles.
            let parsed = parse_with_symbols(text, &HashSet::from(["COMPILED".to_owned()]));
            assert!(
                parsed.errors.is_empty(),
                "{label}: {:?}\n{text}",
                parsed.errors
            );
            (
                path.clone(),
                ImplFile::cast(parsed.root).expect("an implementation file"),
            )
        })
        .collect();
    let ours = walk_project(&parsed, start(&references));
    let files = sources.into_iter().zip(theirs).zip(ours);
    let file = |(((path, text), theirs), ours)| Checked {
        path,
        text,
        theirs,
        ours,
    };
    Some(files.map(file).collect())
}

/// A project in one text, for a message.
pub fn whole_text(files: &Project) -> String {
    let file = |(i, (text, _)): (usize, &(String, _))| format!("-- F{i}.fs\n{text}");
    files.iter().enumerate().map(file).collect()
}

// ---- the tables ---------------------------------------------------------------------

/// What came of comparing the tables at one place, or at many.
#[derive(Default, Debug, Clone)]
pub struct Compared {
    /// Entries of the model that were compared with F#'s.
    pub entries: usize,
    /// Names in tables of which not everything is known.
    pub unknown: usize,
    /// Those of them at a probe, `let p () = id`.
    pub unknown_at_probes: usize,
    /// Where the two sides differ first: the table, the name and what each has.
    pub difference: Option<String>,
    /// Where only a mark keeps them from differing, as F# has something else first
    /// than what the model knows of.
    pub saved_by_marks: BTreeSet<String>,
}

impl Compared {
    fn add(&mut self, other: Compared) {
        self.entries += other.entries;
        self.unknown += other.unknown;
        self.unknown_at_probes += other.unknown_at_probes;
        self.difference = self.difference.take().or(other.difference);
        self.saved_by_marks.extend(other.saved_by_marks);
    }

    /// `ours` is all that F# has, or the newest of it if there's a mark.
    fn list<T: PartialEq + std::fmt::Debug>(
        &mut self,
        what: &str,
        ours: &[T],
        mark: Option<&Mark>,
        theirs: &[T],
    ) {
        self.entries += ours.len();
        let agrees = match mark {
            None => ours == theirs,
            Some(_) => theirs.starts_with(ours),
        };
        if agrees && mark.is_some() && ours != theirs {
            self.saved_by_marks.insert(what.to_owned());
        }
        if !agrees && self.difference.is_none() {
            self.difference = Some(format!(
                "{what}:\n  F#   {theirs:?}\n  ours {ours:?}, then {mark:?}"
            ));
        }
    }
}

fn place(entry: &Entry) -> Place {
    match entry {
        Entry::Entity(e) | Entry::Constructor(e) | Entry::UnionCase(e) | Entry::Exception(e) => {
            e.place.clone()
        }
        Entry::Value(v) | Entry::ActivePatternCase(v) => v.place.clone(),
        Entry::ActivePatternResult => panic!("a result is declared nowhere"),
    }
}

/// Compare the environment with F#'s tables for each of `names`: all of them but
/// that of type parameters, which the model has nothing of.
pub fn compare_tables<'a>(
    names: impl IntoIterator<Item = &'a str>,
    ours: &Environment,
    theirs: &NameTables,
) -> Compared {
    let mut out = Compared::default();
    // Every table is named here, so that none is forgotten.
    let NameTables {
        unqualified,
        pattern,
        modules,
        root_modules,
        types,
        root_types,
        types_by_arity,
        root_types_by_arity,
        labels,
        type_parameters: _,
    } = theirs;
    for name in names {
        for (table, theirs) in [(Table::Unqualified, unqualified), (Table::Pattern, pattern)] {
            let ours = ours.entries(table, name);
            out.unknown += usize::from(ours.mark.is_some());
            compare_item(
                &mut out,
                &format!("{table:?} {name}"),
                &ours,
                theirs.get(name),
            );
        }
        for (table, lists, by_arity) in [
            (Table::Modules, modules, None),
            (Table::RootModules, root_modules, None),
            (Table::Types, types, Some(types_by_arity)),
            (Table::RootTypes, root_types, Some(root_types_by_arity)),
            (Table::Labels, labels, None),
        ] {
            let what = format!("{table:?} {name}");
            let Entries { known, mark } = ours.entries(table, name);
            out.unknown += usize::from(mark.is_some());
            // F# may keep an empty list for a name, of modules that are private to
            // elsewhere, which is the same as none.
            let theirs = lists.get(name).map_or(&[][..], Vec::as_slice);
            let places: Vec<Place> = known.iter().map(place).collect();
            out.list(&what, &places, mark.as_ref(), theirs);
            let Some(by_arity) = by_arity else {
                continue;
            };
            // Whatever number of parameters either side has.
            let theirs = by_arity.keys().filter(|(n, _)| n == name).map(|(_, a)| *a);
            let ours = known.iter().filter_map(|e| match e {
                Entry::Entity(e) => Some(e.arity),
                _ => None,
            });
            for arity in theirs.chain(ours).collect::<BTreeSet<usize>>() {
                let has = |e: &&Entry| matches!(e, Entry::Entity(e) if e.arity == arity && *e.name == *name);
                let newest: Vec<Place> = known.iter().find(has).map(place).into_iter().collect();
                let theirs = by_arity.get(&(name.to_owned(), arity));
                let mark = mark.as_ref().filter(|_| newest.is_empty());
                let theirs: Vec<Place> = theirs.cloned().into_iter().collect();
                out.list(&format!("{what} by {arity}"), &newest, mark, &theirs);
            }
        }
    }
    out
}

/// The table of expressions, or of patterns, has the newest entry for a name; or
/// the types with a constructor that come one after another from there
/// (`AddPartsOfTyconRefToNameEnv`, 1569).
fn compare_item(out: &mut Compared, what: &str, ours: &Entries, theirs: Option<&Item>) {
    let item = |entry: &Entry| match entry {
        Entry::Value(_) => Item::Value(place(entry)),
        Entry::UnionCase(_) => Item::UnionCase(place(entry)),
        Entry::ActivePatternCase(_) => Item::ActivePatternCase(place(entry)),
        Entry::ActivePatternResult => Item::ActivePatternResult,
        Entry::Exception(_) => Item::Exception(place(entry)),
        Entry::Constructor(_) | Entry::Entity(_) => panic!("{entry:?} is no item"),
    };
    let is_type = |e: &&Entry| matches!(e, Entry::Constructor(_));
    let types: Vec<Place> = ours.known.iter().take_while(is_type).map(place).collect();
    let whole = types.len() < ours.known.len();
    let mark = ours.mark.as_ref().filter(|_| !whole);
    match theirs {
        Some(Item::Types(theirs)) if !types.is_empty() => out.list(what, &types, mark, theirs),
        _ if types.is_empty() => {
            let ours: Vec<Item> = ours.known.first().map(item).into_iter().collect();
            let theirs: Vec<Item> = theirs.cloned().into_iter().collect();
            out.list(what, &ours, mark, &theirs);
        }
        other => {
            let types = [Item::Types(types)];
            out.list(
                what,
                &types,
                None,
                &other.cloned().into_iter().collect::<Vec<_>>(),
            );
        }
    }
}

/// Compare the two sides at each name that F# looks up in `files`, or `None` if
/// F# rejects them.
pub fn compare(label: &str, files: &Project) -> Option<Compared> {
    Some(compare_all(&check(label, files, Some(&NAMES))?, &NAMES))
}

/// Compare the two sides for `names` at each name that F# looks up in `files`.
pub fn compare_all(files: &[Checked], names: &[&str]) -> Compared {
    let mut outcome = Compared::default();
    for file in files {
        let (path, text) = (&file.path, &file.text);
        for lookup in &file.theirs.lookups {
            let mut here = compare_tables(
                names.iter().copied(),
                file.environment(lookup.start),
                &lookup.tables,
            );
            here.difference = here.difference.map(|difference| {
                let line = text[..lookup.start].lines().count();
                let file = path.file_name().unwrap().to_string_lossy();
                format!(
                    "{file}:{line} `{}`\n{difference}",
                    &text[lookup.start..lookup.end]
                )
            });
            let line = text[..lookup.start].lines().count();
            let file = path.file_stem().unwrap().to_string_lossy();
            let saved = std::mem::take(&mut here.saved_by_marks);
            here.saved_by_marks = saved
                .into_iter()
                .map(|what| format!("{file}:{line} {what}"))
                .collect();
            if text[lookup.start..].starts_with("id\n") {
                here.unknown_at_probes = here.unknown;
            }
            outcome.add(here);
        }
    }
    outcome
}
