//! Random projects of two to four files about five names, so that nearly every
//! declaration takes a name that something else has too, and in some of them a
//! library.
//!
//! They hold no case with a field, no function or active pattern with more than its one
//! argument, no name that an expression binds, and no `rec` module or namespace.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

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
    probes: usize,
    /// The modules and namespaces around the line that comes next.
    inside: Vec<String>,
    /// The whole paths of the modules and namespaces that the project has so far, each
    /// with the number of the file's or namespace's part that it stands in.
    known: Vec<(String, usize)>,
    /// The number of the part that is being written.
    part: usize,
    /// Whether the files share one namespace, where more of the modules are
    /// `[<AutoOpen>]`.
    shared: bool,
}

/// Names that a module or namespace has already: its types, by their number of
/// parameters (an exception has every number), and its modules.
#[derive(Default)]
struct Taken {
    types: BTreeSet<(String, usize)>,
    modules: BTreeSet<String>,
    /// No module may have the name of one.
    exceptions: BTreeSet<String>,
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
        !self.exceptions.contains(name)
            && !self.modules.contains(name)
            && !self.earlier_types.contains(name)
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

/// What a line begins with, after its indentation, where a module may ask about
/// names. A number that no other such line of the project has follows.
pub const PROBE: &str = "// probe ";

/// The names of types, modules and values. A namespace has one of these, `N` or `M`.
pub const CONTESTED: [&str; 3] = ["X", "Y", "Z"];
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

    /// A path for an `open` or a module abbreviation: mostly one that names something.
    /// F# finds a module of this very part only by the path from here, as what is around
    /// it isn't finished. One of an earlier part it finds by its whole path too.
    fn path(&mut self) -> String {
        let global = if self.rng.one_in(12) { "global." } else { "" };
        if !self.known.is_empty() && !self.rng.one_in(8) {
            let (path, part) = self.known[self.rng.below(self.known.len())].clone();
            let names: Vec<&str> = path.split('.').collect();
            let around = names.iter().zip(&self.inside).take_while(|(a, b)| a == b);
            // The last name has to stay.
            let around = around.count().min(names.len() - 1);
            if part == self.part {
                return names[around..].join(".");
            }
            let dropped = match global {
                "" => self.rng.below(around + 1),
                _ => 0,
            };
            return format!("{global}{}", names[dropped..].join("."));
        }
        let mut path = self
            .rng
            .pick(&["N", "M", "X", "Y", "Z", "N", "M"])
            .to_owned();
        while self.rng.one_in(2) && path.len() < 5 {
            path = format!("{path}.{}", self.name());
        }
        format!("{global}{path}")
    }

    /// The declarations of a module or namespace, whose path is known from then on.
    fn enclosed(&mut self, name: &str, depth: usize, in_module: bool, taken: &mut Taken) {
        let around = self.inside.len();
        self.inside.extend(name.split('.').map(str::to_owned));
        self.declarations(depth, in_module, taken);
        self.known.push((self.inside.join("."), self.part));
        self.inside.truncate(around);
    }

    /// A place to ask about names: a [`PROBE`] line in a module.
    fn probe(&mut self, depth: usize, in_module: bool) {
        self.probes += 1;
        let depth = if in_module {
            depth
        } else {
            self.line(depth, &format!("module Probe{} =", self.probes));
            depth + 1
        };
        self.line(depth, &format!("{PROBE}{}", self.probes));
    }

    fn declarations(&mut self, depth: usize, in_module: bool, taken: &mut Taken) {
        for _ in 0..self.rng.below(5) + 1 {
            match self.rng.below(if in_module { 24 } else { 17 }) {
                0..6 => self.types(depth, taken),
                6 => {
                    let name = self.name();
                    let new = (0..3).all(|n| !taken.types.contains(&(name.into(), n)));
                    if new && !taken.modules.contains(name) {
                        taken.types.extend((0..3).map(|n| (name.to_owned(), n)));
                        taken.exceptions.insert(name.into());
                        let private = self.private();
                        self.line(depth, &format!("exception {private}{name}"));
                    }
                }
                7..12 if depth < 3 => {
                    let name = self.name();
                    if taken.may_have_module(name) {
                        taken.modules.insert(name.into());
                        if self.rng.one_in(if self.shared { 2 } else { 3 }) {
                            self.line(depth, "[<AutoOpen>]");
                        }
                        let private = self.private();
                        self.line(depth, &format!("module {private}{name} ="));
                        self.enclosed(name, depth + 1, true, &mut Taken::default());
                    }
                }
                7..14 => {
                    let path = self.path();
                    self.line(depth, &format!("open {path}"));
                }
                14..17 => self.probe(depth, in_module),
                17..22 => self.values(depth, taken),
                _ => {
                    let (name, path) = (self.name(), self.path());
                    self.line(depth, &format!("module {name} = {path}"));
                }
            }
        }
        self.probe(depth, in_module);
    }

    /// One or two values or active patterns, which may be recursive.
    fn values(&mut self, depth: usize, taken: &mut Taken) {
        let mut keyword = if self.rng.one_in(3) { "let rec" } else { "let" };
        let two = keyword == "let rec" && !self.rng.one_in(4);
        for _ in 0..=usize::from(two) {
            let private = self.private();
            // Two active patterns of one group mostly share a case.
            if self.rng.one_in(if two { 2 } else { 4 }) {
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
                    keyword = "and";
                }
            }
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
            keyword = "and";
        }
    }
}

/// A project's files in Compile order. Some of their `open`s and module abbreviations
/// name nothing, and F# rejects a few other declarations. A line that begins with
/// [`PROBE`] is for the caller to replace.
pub fn project(seed: u64) -> Vec<String> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut namespaces = Namespaces::default();
    let mut known = Vec::new();
    let mut part = 0;
    let shared = seed % 4 == 3;
    let mut files = Vec::new();
    for number in 0..rng.below(3) + 2 {
        // The names of the modules that hold the probes differ between files.
        let probes = number * 100;
        let mut w = Writer {
            rng,
            text: String::new(),
            probes,
            inside: Vec::new(),
            known,
            part,
            shared,
        };
        if w.rng.below(5) < 2 {
            if w.rng.one_in(4) {
                w.line(0, "[<AutoOpen>]");
            }
            let mut inside = w.rng.pick(&["", "N", "M", "N.X"]);
            if shared {
                inside = "N";
            }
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
            let path = format!("{inside}{dot}{name}");
            w.line(0, &format!("module {path}"));
            w.enclosed(&path, 0, true, &mut Taken::default());
        } else {
            for _ in 0..w.rng.below(2) + 1 {
                let mut path = w.rng.pick(&["N", "M", "N", "N.X", "M.N", "Y", "global"]);
                if shared {
                    path = "N";
                }
                if path != "global" && !namespaces.declare(path) {
                    path = "global";
                }
                let key = if path == "global" { "" } else { path };
                let taken = namespaces.0.entry(key.to_owned()).or_default();
                taken.next_part();
                w.part += 1;
                w.line(0, &format!("namespace {path}"));
                match path {
                    "global" => w.declarations(0, false, taken),
                    path => w.enclosed(path, 0, false, taken),
                }
            }
        }
        rng = w.rng;
        known = w.known;
        part = w.part + 1;
        files.push(w.text);
    }
    files
}
