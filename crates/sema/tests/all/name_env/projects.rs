//! Random projects of two to four files about five names, so that nearly every
//! declaration takes a name that something else has too.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode as _, ImplFile};

use super::environment::Environment;
use super::walk::{Site, walk_project};
use crate::common::fixture_tree;
use crate::common::name_tables::{FileTables, Wanted, name_tables};

/// The names that are contested. The last two are of namespaces above all.
pub const NAMES: [&str; 5] = ["X", "Y", "Z", "N", "M"];

/// Each file's text, and the lines of it whose errors are expected.
pub type Project = Vec<(String, BTreeSet<u32>)>;

/// What a project has beside the declarations that the model follows.
#[derive(Clone, Copy, Default)]
pub struct Forms {
    /// Some of the forms that it doesn't follow.
    pub unfollowed: bool,
    /// Paths of names, each on a line of its own ([`PROBES`]).
    pub paths: bool,
}

/// What a line that reads a path begins with, for an expression, a pattern and a
/// type.
pub const PROBES: [&str; 3] = ["let e", "let m", "let t"];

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
    forms: Forms,
    /// The path of the module or namespace that is being written.
    inside: Vec<String>,
    /// The paths of what was declared, in any file.
    declared: Vec<Vec<String>>,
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
        let depth = if in_module {
            depth
        } else {
            self.line(depth, &format!("module Probe{} =", self.probes));
            depth + 1
        };
        self.line(depth, &format!("let p{} () = id", self.probes));
        if self.forms.paths {
            for _ in 0..self.rng.below(4) + 2 {
                self.read_path(depth);
            }
        }
    }

    /// Mostly the end of the path of something that was declared, and otherwise
    /// any one to four names.
    fn path_to_read(&mut self) -> String {
        let declared = self.declared.len();
        let path = if declared > 0 && !self.rng.one_in(4) {
            let whole = &self.declared[self.rng.below(declared)];
            let from = self.rng.below(whole.len());
            whole[from..].join(".")
        } else {
            let more = self.rng.below(4);
            let names: Vec<&str> = (0..=more).map(|_| self.name()).collect();
            names.join(".")
        };
        if path.contains('.') && self.rng.one_in(6) {
            return format!("global.{path}");
        }
        path
    }

    fn declare(&mut self, name: &str, parts: &[&str]) {
        let path: Vec<String> = self
            .inside
            .iter()
            .map(String::as_str)
            .chain([name])
            .map(str::to_owned)
            .collect();
        for part in parts {
            // By the type's name, and without it.
            let of_type = path.iter().cloned().chain([(*part).to_owned()]).collect();
            let of_module = self
                .inside
                .iter()
                .cloned()
                .chain([(*part).to_owned()])
                .collect();
            self.declared.extend([of_type, of_module]);
        }
        self.declared.push(path);
    }

    /// A line that reads a path of one to four names.
    fn read_path(&mut self, depth: usize) {
        self.probes += 1;
        let number = self.probes;
        let path = self.path_to_read();
        let line = match self.rng.below(3) {
            0 => format!("let e{number} () = ignore ({path})"),
            1 => format!("let m{number} q = match q with {path} -> 0 | _ -> 1"),
            _ => {
                let arguments = self.rng.pick(&["", "", "<int>", "<int, int>"]);
                format!("let t{number} (q: {path}{arguments}) = 0")
            }
        };
        self.may_fail(depth, &line);
    }

    fn declarations(&mut self, depth: usize, in_module: bool, taken: &mut Taken) {
        for _ in 0..self.rng.below(5) + 1 {
            if self.forms.unfollowed && self.rng.one_in(8) {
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
                        self.declare(name, &[]);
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
                        self.inside.push(name.to_owned());
                        self.declarations(depth + 1, true, &mut Taken::default());
                        self.inside.pop();
                    }
                }
                7..14 => {
                    let path = self.path();
                    self.may_fail(depth, &format!("open {path}"));
                }
                14..17 => self.probe(depth, in_module),
                17..22 => self.values(depth, taken),
                _ => {
                    let (name, path) = (self.name(), self.path());
                    self.may_fail(depth, &format!("module {name} = {path}"));
                }
            }
        }
        self.probe(depth, in_module);
    }

    /// One or two values or active patterns, which may be recursive.
    fn values(&mut self, depth: usize, taken: &mut Taken) {
        let mut keyword = if self.rng.one_in(3) { "let rec" } else { "let" };
        let two = keyword == "let rec" && self.rng.one_in(2);
        for _ in 0..=usize::from(two) {
            let private = self.private();
            if self.rng.one_in(4) {
                let cases = self.several();
                let name = cases.join("|");
                if taken.values.insert(name.clone()) {
                    let (last, others) = cases.split_last().unwrap();
                    let others = others.iter().enumerate();
                    let others: String = others
                        .map(|(i, c)| format!("if q = {i} then {c} else "))
                        .collect();
                    let line = format!("{keyword} {private}(|{name}|) q = {others}{last}");
                    self.line(depth, &line);
                    self.declare(last, &[]);
                    keyword = "and";
                }
            } else {
                let name = self.name();
                if taken.values.insert(name.into()) {
                    let literal = if self.rng.one_in(4) {
                        "[<Literal>] "
                    } else {
                        ""
                    };
                    let line = format!("{keyword} {literal}{private}{name} = 1");
                    self.line(depth, &line);
                    self.declare(name, &[]);
                    keyword = "and";
                }
            }
        }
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
            let body = match self.rng.below(18) {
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
                    let of = self.name();
                    let of = match other {
                        12 => "delegate of int -> int",
                        13 => "struct end",
                        14 => self
                            .rng
                            .pick(&["int -> int", "int * int", "(struct (int * int))"]),
                        15 if taken.types.contains(&(of.to_owned(), 1)) => &format!("{of}<int>"),
                        _ => of,
                    };
                    format!(" = {of}")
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
            self.declare(name, &several);
            keyword = "and";
        }
    }
}

/// A project's files, and the lines of each whose errors are expected.
pub fn project(seed: u64, forms: Forms) -> Project {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut namespaces = Namespaces::default();
    let mut files = Vec::new();
    let mut declared = Vec::new();
    for number in 0..rng.below(3) + 2 {
        // The names of the modules that hold the probes differ between files.
        let probes = number * 100;
        let mut w = Writer {
            rng,
            text: String::new(),
            may_fail: BTreeSet::new(),
            probes,
            forms,
            inside: Vec::new(),
            declared: std::mem::take(&mut declared),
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
            let whole = format!("{inside}{dot}{name}");
            w.inside = whole.split('.').map(str::to_owned).collect();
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
                w.inside = key
                    .split('.')
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .collect();
                w.declarations(0, false, taken);
            }
        }
        rng = w.rng;
        declared = w.declared;
        files.push((w.text, w.may_fail));
    }
    files
}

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
pub fn check(label: &str, files: &Project, names: Option<&[&str]>) -> Option<Vec<Checked>> {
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
    let theirs = name_tables(&sources, &[], wanted);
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
    // Those and the names of modules that `project` makes.
    let ours = walk_project(
        &parsed,
        &["X", "Y", "Z", "N", "M", "File0", "File1", "File2", "File3"],
    );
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
