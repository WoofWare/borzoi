//! The model of F#'s name environment ([`name_env`](crate::name_env)) held to
//! F#'s own tables, entry by entry, over random projects.
//!
//! A project here is two to four files about five names, so that nearly every
//! declaration takes a name that something else has too: a type and a module, a
//! value and a union case, two namespaces of one name in different files. At
//! each name that F# looks up, every table of both sides has to have the same for
//! each of the five names, newest first ([`compare_tables`]).
//!
//! The five names are in no library that the projects reference, which the tables
//! show by themselves: an entry from a reference would be one that the model
//! doesn't have.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode as _, ImplFile};

use crate::common::name_tables::{self, Item, NameTables, Place, Wanted, name_tables};
use crate::common::{env_usize_or, fixture_tree};
use crate::name_env::declared::Mark;
use crate::name_env::environment::{Entries, Entry, Environment, Table};
use crate::name_env::walk::walk_project;
use borzoi_oracle_harness::par_map::par_map;

const NAMES: [&str; 5] = ["X", "Y", "Z", "N", "M"];

// ---- comparing -----------------------------------------------------------------

/// What came of comparing the tables at one place, or at many.
#[derive(Default, Debug, Clone)]
struct Compared {
    /// Entries of the model that were compared with F#'s.
    entries: usize,
    /// Names in tables of which not everything is known.
    unknown: usize,
    /// Where the two sides differ first: the table, the name and what each has.
    difference: Option<String>,
}

impl Compared {
    fn add(&mut self, other: Compared) {
        self.entries += other.entries;
        self.unknown += other.unknown;
        self.difference = self.difference.take().or(other.difference);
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

/// Compare the environment with F#'s tables for each of [`NAMES`].
fn compare_tables(ours: &Environment, theirs: &NameTables) -> Compared {
    let mut out = Compared::default();
    for name in NAMES {
        for (table, theirs) in [
            (Table::Unqualified, &theirs.unqualified),
            (Table::Pattern, &theirs.pattern),
        ] {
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
            (Table::Modules, &theirs.modules, None),
            (Table::RootModules, &theirs.root_modules, None),
            (Table::Types, &theirs.types, Some(&theirs.types_by_arity)),
            (
                Table::RootTypes,
                &theirs.root_types,
                Some(&theirs.root_types_by_arity),
            ),
            (Table::Labels, &theirs.labels, None),
        ] {
            let what = format!("{table:?} {name}");
            let Entries { known, mark } = ours.entries(table, name);
            out.unknown += usize::from(mark.is_some());
            // F# may keep an empty list for a name, of modules that are private to
            // elsewhere, which is the same as none.
            let theirs = lists.get(name).map_or(&[][..], Vec::as_slice);
            let places: Vec<Place> = known.iter().map(place).collect();
            out.list(&what, &places, mark.as_ref(), theirs);
            for arity in (0..3).filter(|_| by_arity.is_some()) {
                let has = |e: &&Entry| matches!(e, Entry::Entity(e) if e.arity == arity);
                let newest: Vec<Place> = known.iter().find(has).map(place).into_iter().collect();
                let theirs = by_arity.unwrap().get(&(name.to_owned(), arity));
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

// ---- random projects ---------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let next = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D);
        usize::try_from(next % n as u64).unwrap()
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<'a>(&mut self, of: &'a [&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

/// Writes one project. It takes some care not to declare a name twice where F#
/// refuses that, and leaves the rest to F#, which rejects some of what comes out.
struct Writer {
    rng: Rng,
    text: String,
    /// The lines whose errors are expected: an `open` of nothing opens nothing.
    may_fail: BTreeSet<u32>,
    probes: usize,
    /// Whether to write some of the forms that the model doesn't follow.
    any_form: bool,
}

/// Names that a module or namespace has already: its types, by their number of
/// parameters (an exception has every number), and its modules.
#[derive(Default)]
struct Taken {
    types: BTreeSet<(String, usize)>,
    modules: BTreeSet<String>,
    values: BTreeSet<String>,
    /// Types and modules of an earlier part of the namespace. A type and a module
    /// of one name have to be in one part.
    earlier_types: BTreeSet<String>,
    earlier_modules: BTreeSet<String>,
}

impl Taken {
    fn next_part(&mut self) {
        self.earlier_types = self.types.iter().map(|(name, _)| name.clone()).collect();
        self.earlier_modules = self.modules.clone();
    }

    fn may_have_module(&self, name: &str) -> bool {
        let exception = self.types.contains(&(name.to_owned(), 2));
        !exception && !self.modules.contains(name) && !self.earlier_types.contains(name)
    }

    fn reserve(&mut self, name: &str) {
        self.types.extend((0..3).map(|n| (name.to_owned(), n)));
        self.modules.insert(name.to_owned());
    }
}

/// What the namespaces of a project have so far, by path.
#[derive(Default)]
struct Namespaces(BTreeMap<String, Taken>);

impl Namespaces {
    /// Make a namespace of the path, unless something has a name of it.
    fn declare(&mut self, path: &str) -> bool {
        let mut parent = String::new();
        for name in path.split('.') {
            let whole = if parent.is_empty() {
                name.to_owned()
            } else {
                format!("{parent}.{name}")
            };
            if !self.0.contains_key(&whole) {
                let of_parent = self.0.entry(parent).or_default();
                let is_type = of_parent.types.iter().any(|(n, _)| n == name);
                if is_type || of_parent.modules.contains(name) {
                    return false;
                }
                of_parent.reserve(name);
                self.0.insert(whole.clone(), Taken::default());
            }
            parent = whole;
        }
        true
    }
}

const CONTESTED: [&str; 3] = ["X", "Y", "Z"];
const PARAMETERS: [&str; 3] = ["", "<'a>", "<'a, 'b>"];

impl Writer {
    fn line(&mut self, depth: usize, line: &str) {
        writeln!(self.text, "{}{line}", "    ".repeat(depth)).unwrap();
    }

    fn name(&mut self) -> &'static str {
        CONTESTED[self.rng.below(3)]
    }

    /// One to three different names.
    fn several(&mut self) -> Vec<&'static str> {
        let (first, count) = (self.rng.below(3), self.rng.below(3) + 1);
        (0..count).map(|i| CONTESTED[(first + i) % 3]).collect()
    }

    fn private(&mut self) -> &'static str {
        if self.rng.one_in(8) { "private " } else { "" }
    }

    fn path(&mut self) -> String {
        let global = if self.rng.one_in(12) { "global." } else { "" };
        let mut path = format!(
            "{global}{}",
            self.rng.pick(&["N", "M", "X", "Y", "Z", "N", "M"])
        );
        while self.rng.one_in(2) && path.len() < 5 {
            path = format!("{path}.{}", self.name());
        }
        path
    }

    fn may_fail(&mut self, depth: usize, line: &str) {
        self.line(depth, line);
        self.may_fail
            .insert(u32::try_from(self.text.lines().count()).unwrap());
    }

    /// A lookup of a name that isn't contested, so that F# has its tables here.
    fn probe(&mut self, depth: usize, in_module: bool) {
        self.probes += 1;
        let probe = format!("p{} () = id", self.probes);
        if in_module {
            self.line(depth, &format!("let {probe}"));
        } else {
            self.line(depth, &format!("module Probe{} =", self.probes));
            self.line(depth + 1, &format!("let {probe}"));
        }
    }

    fn declarations(&mut self, depth: usize, in_module: bool, taken: &mut Taken) {
        for _ in 0..self.rng.below(5) + 1 {
            if self.any_form && self.rng.one_in(8) {
                self.unfollowed(depth, in_module, taken);
            }
            match self.rng.below(if in_module { 24 } else { 17 }) {
                0..6 => self.types(depth, taken),
                6 => {
                    let name = self.name();
                    let new = (0..3).all(|n| !taken.types.contains(&(name.into(), n)));
                    if new && !taken.modules.contains(name) {
                        taken.types.extend((0..3).map(|n| (name.to_owned(), n)));
                        let private = self.private();
                        self.line(depth, &format!("exception {private}{name}"));
                    }
                }
                7..12 if depth < 3 => {
                    let name = self.name();
                    if taken.may_have_module(name) {
                        taken.modules.insert(name.into());
                        if self.rng.one_in(3) {
                            self.line(depth, "[<AutoOpen>]");
                        }
                        let private = self.private();
                        self.line(depth, &format!("module {private}{name} ="));
                        self.declarations(depth + 1, true, &mut Taken::default());
                    }
                }
                7..14 => {
                    let path = self.path();
                    self.may_fail(depth, &format!("open {path}"));
                }
                14..17 => self.probe(depth, in_module),
                17..21 => {
                    let name = self.name();
                    if taken.values.insert(name.into()) {
                        if self.rng.one_in(4) {
                            self.line(depth, "[<Literal>]");
                        }
                        let private = self.private();
                        self.line(depth, &format!("let {private}{name} = 1"));
                    }
                }
                21 => {
                    let cases = self.several();
                    let (name, private) = (cases.join("|"), self.private());
                    if taken.values.insert(name.clone()) {
                        let (last, others) = cases.split_last().unwrap();
                        let others = others.iter().enumerate();
                        let others: String = others
                            .map(|(i, c)| format!("if q = {i} then {c} else "))
                            .collect();
                        self.line(
                            depth,
                            &format!("let {private}(|{name}|) q = {others}{last}"),
                        );
                    }
                }
                _ => {
                    let (name, path) = (self.name(), self.path());
                    self.may_fail(depth, &format!("module {name} = {path}"));
                }
            }
        }
        self.probe(depth, in_module);
    }

    /// One of the forms that the model doesn't follow yet.
    fn unfollowed(&mut self, depth: usize, in_module: bool, taken: &mut Taken) {
        let name = self.name();
        match self.rng.below(if in_module { 6 } else { 4 }) {
            0 => {
                let path = self.path();
                self.may_fail(depth, &format!("open type {path}"));
            }
            1 if taken.may_have_module(name) => {
                taken.modules.insert(name.into());
                if self.rng.one_in(2) {
                    self.line(depth, "[<AutoOpen>]");
                }
                self.line(depth, &format!("module rec {name} ="));
                let [value, union, case] = [(); 3].map(|()| self.name());
                self.line(depth + 1, &format!("let {value} = 1"));
                self.line(depth + 1, &format!("type {union} = | {case}"));
            }
            2 | 3
                if !taken.earlier_modules.contains(name)
                    && taken.types.insert((name.into(), 0)) =>
            {
                self.line(depth, &format!("[<Measure>] type {name}"));
            }
            4 if taken.values.insert(name.into()) => {
                self.line(depth, &format!("let ({name}, _) = 1, 2"));
            }
            5 if taken.types.iter().all(|(n, _)| n != name) && taken.may_have_module(name) => {
                taken.types.extend((0..3).map(|n| (name.to_owned(), n)));
                self.line(
                    depth,
                    &format!("exception {name} = System.ArgumentException"),
                );
            }
            _ => {}
        }
    }

    fn types(&mut self, depth: usize, taken: &mut Taken) {
        let mut keyword = "type";
        for _ in 0..=usize::from(self.rng.one_in(5)) {
            let (name, private) = (self.name(), self.private());
            let mut arity = [0, 0, 0, 1, 1, 2][self.rng.below(6)];
            let several = self.several();
            let mut attribute = "";
            let union = |cases: &[&str]| {
                cases
                    .iter()
                    .map(|c| format!("| {c}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let record = |labels: &[&str]| {
                labels
                    .iter()
                    .map(|l| format!("{l}: int"))
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            // The representation may be private where the type isn't.
            let hidden = self.private();
            let body = match self.rng.below(14) {
                0..3 => "() = class end".to_owned(),
                3 => " = class end".into(),
                4 => " = interface end".into(),
                5..8 => {
                    if self.rng.one_in(4) {
                        attribute = "[<RequireQualifiedAccess>]";
                    }
                    format!(" = {hidden}{}", union(&several))
                }
                8 => {
                    attribute = "[<Struct>]";
                    format!(" = {hidden}{}", union(&several))
                }
                9 => format!(" = {hidden}{{ {} }}", record(&several)),
                10 => {
                    attribute = "[<Struct>]";
                    format!(" = {hidden}{{ {} }}", record(&several))
                }
                11 => {
                    arity = 0;
                    let cases = several
                        .iter()
                        .enumerate()
                        .map(|(i, c)| format!("| {c} = {i}"));
                    format!(" = {}", cases.collect::<Vec<_>>().join(" "))
                }
                other => {
                    arity = 0;
                    let function = other == 12 && self.rng.one_in(2);
                    format!(" = {}", if function { "int -> int" } else { self.name() })
                }
            };
            if taken.earlier_modules.contains(name) || !taken.types.insert((name.into(), arity)) {
                continue;
            }
            let parameters = PARAMETERS[arity];
            if keyword == "and" {
                self.line(
                    depth,
                    &format!("and {attribute} {private}{name}{parameters}{body}"),
                );
            } else {
                if !attribute.is_empty() {
                    self.line(depth, attribute);
                }
                self.line(depth, &format!("type {private}{name}{parameters}{body}"));
            }
            keyword = "and";
        }
    }
}

/// A project's files, and the lines of each whose errors are expected.
fn project(seed: u64, any_form: bool) -> Vec<(String, BTreeSet<u32>)> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut namespaces = Namespaces::default();
    let mut files = Vec::new();
    for number in 0..rng.below(3) + 2 {
        // The names of the modules that hold the probes differ between files.
        let probes = number * 100;
        let mut w = Writer {
            rng,
            text: String::new(),
            may_fail: BTreeSet::new(),
            probes,
            any_form,
        };
        if w.rng.below(5) < 2 {
            if w.rng.one_in(4) {
                w.line(0, "[<AutoOpen>]");
            }
            let mut inside = w.rng.pick(&["", "N", "M", "N.X"]);
            if !inside.is_empty() && !namespaces.declare(inside) {
                inside = "";
            }
            let around = namespaces.0.entry(inside.to_owned()).or_default();
            around.next_part();
            let mut name = w.name().to_owned();
            if !around.may_have_module(&name) {
                name = format!("File{number}");
            }
            around.reserve(&name);
            let dot = if inside.is_empty() { "" } else { "." };
            w.line(0, &format!("module {inside}{dot}{name}"));
            w.declarations(0, true, &mut Taken::default());
        } else {
            for _ in 0..w.rng.below(2) + 1 {
                let mut path = w.rng.pick(&["N", "M", "N", "N.X", "M.N", "Y", "global"]);
                if path != "global" && !namespaces.declare(path) {
                    path = "global";
                }
                let key = if path == "global" { "" } else { path };
                let taken = namespaces.0.entry(key.to_owned()).or_default();
                taken.next_part();
                w.line(0, &format!("namespace {path}"));
                w.declarations(0, false, taken);
            }
        }
        rng = w.rng;
        files.push((w.text, w.may_fail));
    }
    files
}

/// Compare the two sides at each name that F# looks up in `files`, or `None` if
/// F# rejects them.
fn compare(label: &str, files: &[(String, BTreeSet<u32>)]) -> Option<Compared> {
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
        names: Some(&NAMES),
        uses_per_file: None,
    };
    let theirs = name_tables(&sources, &[], wanted);
    let expected = |file: &name_tables::FileTables, may_fail: &BTreeSet<u32>| {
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
            let parsed = parse(text);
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
    let sites = walk_project(&parsed, &NAMES);
    let mut outcome = Compared::default();

    for ((sites, theirs), (path, text)) in sites.iter().zip(&theirs).zip(&sources) {
        for lookup in &theirs.lookups {
            let at = u32::try_from(lookup.start).unwrap();
            let around = sites.iter().filter(|s| s.range.contains(at.into()));
            // The innermost one, and the last if there are two of one place.
            let site = around
                .rev()
                .min_by_key(|s| s.range.len())
                .expect("each lookup is somewhere");
            let mut here = compare_tables(&site.environment, &lookup.tables);
            here.difference = here.difference.map(|difference| {
                let line = text[..lookup.start].lines().count();
                let file = path.file_name().unwrap().to_string_lossy();
                format!(
                    "{file}:{line} `{}`\n{difference}",
                    &text[lookup.start..lookup.end]
                )
            });
            outcome.add(here);
        }
    }
    Some(outcome)
}

fn whole_text(files: &[(String, BTreeSet<u32>)]) -> String {
    let file = |(i, (text, _)): (usize, &(String, _))| format!("-- F{i}.fs\n{text}");
    files.iter().enumerate().map(file).collect()
}

/// What came of comparing `seeds` random projects.
struct Sum {
    accepted: usize,
    compared: usize,
    unknown: usize,
}

/// Compare random projects, side by side, and fail at any difference.
fn compare_projects(label: &str, seeds: usize, any_form: bool) -> Sum {
    let outcomes = par_map(seeds, |seed| {
        let files = project(u64::try_from(seed).unwrap(), any_form);
        let outcome = compare(&format!("{label}_{seed}"), &files)?;
        Some((seed, whole_text(&files), outcome))
    });
    let outcomes: Vec<_> = outcomes.into_iter().flatten().collect();
    let sum = Sum {
        accepted: outcomes.len(),
        compared: outcomes.iter().map(|(_, _, o)| o.entries).sum(),
        unknown: outcomes.iter().map(|(_, _, o)| o.unknown).sum(),
    };
    let Sum {
        accepted,
        compared,
        unknown,
    } = sum;
    eprintln!(
        "{label}: {accepted} of {seeds} projects, {compared} entries compared, {unknown} unknown"
    );
    let different = || {
        outcomes
            .iter()
            .filter_map(|(seed, text, o)| Some((seed, text, o.difference.as_ref()?)))
    };
    if let Some((seed, text, difference)) = different().min_by_key(|(_, text, _)| text.len()) {
        let count = different().count();
        panic!(
            "{count} of {accepted} projects differ. The smallest, of seed {seed}:\n{text}\n{difference}"
        );
    }
    assert!(
        accepted * 2 > seeds,
        "F# accepts {accepted} of {seeds} projects"
    );
    sum
}

/// Over random projects, every table has what F#'s has at every name that F#
/// looks up.
#[test]
fn the_tables_are_f_sharp_s_over_random_projects() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 200);
    let sum = compare_projects("name_env", seeds, false);
    assert_eq!(
        sum.unknown, 0,
        "nothing in these projects should be unknown"
    );
    assert!(
        sum.compared > 50 * sum.accepted,
        "{} entries compared",
        sum.compared
    );
}

/// A declaration that the model doesn't follow leaves a mark, and the marks stand
/// for all that it may have added: what the model still says it knows is right.
#[test]
fn a_declaration_that_is_not_followed_hides_what_it_may_add() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 100);
    let sum = compare_projects("name_env_forms", seeds, true);
    assert!(
        sum.unknown > 0 && sum.compared > 0,
        "some of it is known, and some isn't"
    );
}

/// Programs of one file, in each of which a form that the model doesn't follow
/// gives `X` a newer meaning than the one that the model knows of.
const HIDDEN: &[(&str, &str)] = &[
    (
        "the statics of an opened type",
        "module P\ntype T() =\n    static member X = 1\nlet X = 2\nopen type T\nlet p () = id\n",
    ),
    (
        "a module on a path, which is recursive",
        "module P\nmodule N =\n    module rec M =\n        let X = 1\nlet X = 2\nopen N.M\nlet p () = id\n",
    ),
    (
        "a recursive module that opens itself",
        "module P\nlet X = 2\n[<AutoOpen>]\nmodule rec M =\n    let X = 1\nlet p () = id\n",
    ),
    (
        "what is inside a recursive module",
        "module P\nlet X = 2\nmodule rec M =\n    let X = 1\n    let p () = id\n",
    ),
    (
        "a pattern",
        "module P\nlet X = 2\nmodule M =\n    let (X, _) = 1, 2\nopen M\nlet p () = id\n",
    ),
    (
        "a measure",
        "module P\ntype X = { Y: int }\nmodule M =\n    [<Measure>] type X\nopen M\nlet p () = id\n",
    ),
    (
        "an exception with another name",
        "module P\nlet X = 2\nexception X = System.ArgumentException\nlet p () = id\n",
    ),
    (
        "an external function",
        "module P\nlet X = 2\nmodule M =\n    [<System.Runtime.InteropServices.DllImport(\"c\")>]\n    extern int X()\nopen M\nlet p () = id\n",
    ),
    (
        "a type that opens itself",
        "module P\nlet X = 2\n[<AutoOpen>]\ntype T() =\n    static member X = 1\nlet p () = id\n",
    ),
    (
        "a member's body, which has its parameters",
        "module P\nlet X = 2\ntype T() =\n    member _.M(X: int) = id X\n",
    ),
    (
        "a measure that is another's",
        "module P\n[<Measure>] type N\n[<Measure>] type X = N\nlet p () = id\n",
    ),
    (
        "a module that is no more than an attribute away from opening itself",
        "module P\nmodule Q =\n    type AutoOpenAttribute() =\n        inherit System.Attribute()\nmodule R =\n    open Q\n    [<AutoOpen>]\n    module M =\n        let X = 1\nlet X = 2\nopen R\nlet p () = id\n",
    ),
    (
        "an abbreviation of something unknown",
        "module P\nmodule X = begin end\nmodule rec N = begin end\nmodule X = N\n",
    ),
    (
        "an attribute that isn't FSharp.Core's",
        "module P\nlet X = 2\ntype AutoOpenAttribute() =\n    inherit System.Attribute()\n[<AutoOpen>]\nmodule M =\n    let X = 1\nlet p () = id\n",
    ),
];

/// Each of [`HIDDEN`] leaves a mark that stands for `X`.
#[test]
fn a_mark_stands_for_each_form_that_is_not_followed() {
    for (what, text) in HIDDEN {
        let files = [((*text).to_owned(), BTreeSet::new())];
        let outcome = compare("name_env_hidden", &files);
        let outcome = outcome.unwrap_or_else(|| panic!("F# accepts {what}"));
        assert_eq!(outcome.difference, None, "{what}");
        assert!(outcome.unknown > 0, "{what}");
    }
}
