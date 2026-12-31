//! What the arguments of a pattern are, when an `open` brings in an active
//! pattern and something else of its name (#2104).
//!
//! In `match v with Name x -> x`, F# declares a new `x` if `Name` is a union
//! case. If it's an active pattern with a parameter, `x` is an outer value.
//! Which of the two `Name` is can depend on the order of the references, which
//! we don't model. Then the names in the arguments must have no answer.
//!
//! The grid crosses:
//!
//! - what else has the name ([`Rival`]);
//! - the active pattern ([`Recognizer`]);
//! - where the two are ([`Layout`]), and which library has which;
//! - how the program uses the name ([`USES`]).
//!
//! Wherever we answer, F# must give the same answer. The manifest lists the
//! uses where F# has an answer and we give none.

use std::fmt::Write as _;
use std::path::Path;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::use_grade::{FileBuilder, OurVerdict, Site, grade_project_with_refs};
use crate::common::{ensure_case_beside_pattern_fixtures_built, ensure_fsharp_core_dll};
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_oracle_harness::manifest::Manifest;

/// What has the active pattern's name too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rival {
    Nothing,
    PublicCase,
    PrivateCase,
    InternalCase,
    /// A private case that F# rejects for another reason too.
    ObsoletePrivateCase,
    Exception,
    Value,
    Literal,
    Class,
    /// Another active pattern, without a parameter.
    Recognizer,
}

impl Rival {
    const ALL: [Rival; 10] = [
        Rival::Nothing,
        Rival::PublicCase,
        Rival::PrivateCase,
        Rival::InternalCase,
        Rival::ObsoletePrivateCase,
        Rival::Exception,
        Rival::Value,
        Rival::Literal,
        Rival::Class,
        Rival::Recognizer,
    ];

    fn declaration(self) -> &'static str {
        match self {
            Rival::Nothing => "",
            Rival::PublicCase => "type Union@ =\n    | Name@ of int\n    | Other@",
            Rival::PrivateCase => "type Union@ =\n    private\n    | Name@ of int\n    | Other@",
            Rival::InternalCase => "type Union@ =\n    internal\n    | Name@ of int\n    | Other@",
            Rival::ObsoletePrivateCase => {
                "type Union@ =\n    private\n    | [<System.Obsolete(\"no\", true)>] Name@ of int\n    | Other@"
            }
            Rival::Exception => "exception Name@ of int",
            Rival::Value => "let Name@ = 1",
            Rival::Literal => "[<Literal>]\nlet Name@ = 1",
            Rival::Class => "type Name@(x: int) = class end",
            Rival::Recognizer => "let (|Name@|_|) (x: int) = if x > 0 then Some x else None",
        }
    }

    /// It can't be in a namespace.
    fn needs_module(self) -> bool {
        matches!(self, Rival::Value | Rival::Literal | Rival::Recognizer)
    }
}

/// The active pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recognizer {
    /// Its arguments are all parameters.
    PartialUnit,
    /// The last argument is the result.
    Partial,
    Total,
    WithoutParameter,
    TwoCases,
}

impl Recognizer {
    const ALL: [Recognizer; 5] = [
        Recognizer::PartialUnit,
        Recognizer::Partial,
        Recognizer::Total,
        Recognizer::WithoutParameter,
        Recognizer::TwoCases,
    ];

    fn declaration(self) -> &'static str {
        match self {
            Recognizer::PartialUnit => {
                "let (|Name@|_|) (p: int) (x: int) = if x = p then Some () else None"
            }
            Recognizer::Partial => {
                "let (|Name@|_|) (p: int) (x: int) = if x = p then Some x else None"
            }
            Recognizer::Total => "let (|Name@|) (p: int) (x: int) = x + p",
            Recognizer::WithoutParameter => "let (|Name@|) (x: int) = x",
            Recognizer::TwoCases => {
                "let (|Name@|Else@|) (x: int) = if x > 0 then Name@ x else Else@"
            }
        }
    }
}

/// Where the two are, the rival first. The active pattern is in a module, and
/// so is a rival that can't be in a namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// A namespace of one library, and a module of the other at its path.
    NamespaceAndModule,
    /// The other way round.
    ModuleAndNamespace,
    /// Both libraries have the namespace.
    Namespaces,
    /// Both libraries have the module.
    Modules,
    /// One module, the active pattern last.
    OneModule,
    /// The rival in a module, the active pattern in an `[<AutoOpen>]` one in it.
    NestedModule,
    /// Each in a module of its own, and an `open` for each in this order.
    RivalOpenedFirst,
    RivalOpenedLast,
    /// `open type` of the rival's type after the active pattern's module. The
    /// other library has a class at the type's path, and which of the two F#
    /// opens depends on the order of the references.
    TypeOfTwoLibraries,
}

impl Layout {
    const ALL: [Layout; 9] = [
        Layout::NamespaceAndModule,
        Layout::ModuleAndNamespace,
        Layout::Namespaces,
        Layout::Modules,
        Layout::OneModule,
        Layout::NestedModule,
        Layout::RivalOpenedFirst,
        Layout::RivalOpenedLast,
        Layout::TypeOfTwoLibraries,
    ];
}

/// The uses: a line, and the name in it to look at, at every place.
const USES: &[(&str, &str, &[&str])] = &[
    (
        "one argument",
        "let one v = match v with Name@ given -> given | _ -> 0",
        &["Name@", "given"],
    ),
    (
        "two arguments",
        "let two v = match v with Name@ given inner -> given + inner | _ -> 0",
        &["Name@", "given", "inner"],
    ),
    (
        "pair",
        "let pair v = match v with Name@ (given, inner) -> given + inner | _ -> 0",
        &["Name@", "given", "inner"],
    ),
    (
        "nested",
        "let nested v = match v with [ Name@ given; other ] -> given + other | _ -> 0",
        &["Name@", "given", "other"],
    ),
    (
        "case or function",
        "let inner v = match v with Name@ (Inner@ given) -> given | _ -> 0",
        &["Name@", "Inner@", "given"],
    ),
    (
        "parameter",
        "let parameter (Name@ given) = given",
        &["Name@", "given"],
    ),
    (
        "lambda",
        "let lambda = fun (Name@ given) -> given",
        &["Name@", "given"],
    ),
    (
        "binding",
        "let binding v = (let (Name@ given) = v in given)",
        &["Name@", "given"],
    ),
    (
        "no argument",
        "let bare v = match v with Name@ -> given | _ -> 0",
        &["Name@", "given"],
    ),
];

#[derive(Clone, Copy, Debug)]
struct Cell {
    index: usize,
    rival: Rival,
    recognizer: Recognizer,
    layout: Layout,
    /// The rival is in the first library that the program references, and the
    /// active pattern in the second, where they are in two.
    rival_first: bool,
}

impl Cell {
    fn all() -> Vec<Cell> {
        let mut out = Vec::new();
        for rival in Rival::ALL {
            for recognizer in Recognizer::ALL {
                for layout in Layout::ALL {
                    for rival_first in [true, false] {
                        let clash = rival == Rival::Recognizer && layout == Layout::OneModule;
                        // A module can't have two active patterns of a name, and
                        // these two compile to different ones only by luck.
                        if clash {
                            continue;
                        }
                        // Only a union has a type to open. F# opens the one of the
                        // last library, and we may take the first one's (a bug of
                        // its own). So this is only right where F# has the class
                        // and we have cases that take answers away.
                        let private = matches!(
                            rival,
                            Rival::PrivateCase | Rival::InternalCase | Rival::ObsoletePrivateCase
                        );
                        if layout == Layout::TypeOfTwoLibraries && !(private && rival_first) {
                            continue;
                        }
                        out.push(Cell {
                            index: out.len(),
                            rival,
                            recognizer,
                            layout,
                            rival_first,
                        });
                    }
                }
            }
        }
        out
    }

    fn named(self, text: &str) -> String {
        text.replace('@', &self.index.to_string())
    }

    /// What the library `first` or the other one has for this cell.
    fn library(self, first: bool) -> String {
        let mut out = String::new();
        let mut add = |indent: usize, text: &str| {
            for line in text.lines() {
                let _ = writeln!(out, "{}{}", "    ".repeat(indent), self.named(line));
            }
        };
        let rival = self.rival.declaration();
        let recognizer = self.recognizer.declaration();
        let has_rival = first == self.rival_first && self.rival != Rival::Nothing;
        let has_recognizer = first != self.rival_first;
        let auto_open = "[<AutoOpen>]";
        match self.layout {
            Layout::NamespaceAndModule | Layout::Namespaces if has_rival => {
                add(0, "namespace Beside.Cell@");
                if self.rival.needs_module() {
                    add(0, auto_open);
                    add(0, "module Rivals@ =");
                    add(1, rival);
                } else {
                    add(0, rival);
                }
            }
            Layout::ModuleAndNamespace | Layout::Modules if has_rival => {
                add(0, "namespace Beside\nmodule Cell@ =");
                add(1, rival);
            }
            Layout::NamespaceAndModule | Layout::Modules if has_recognizer => {
                add(0, "namespace Beside\nmodule Cell@ =");
                add(1, recognizer);
            }
            Layout::ModuleAndNamespace | Layout::Namespaces if has_recognizer => {
                add(0, "namespace Beside.Cell@");
                add(0, auto_open);
                add(0, "module Patterns@ =");
                add(1, recognizer);
            }
            Layout::OneModule if first => {
                add(0, "namespace Beside\nmodule Cell@ =");
                add(1, rival);
                add(1, recognizer);
            }
            Layout::NestedModule if first => {
                add(0, "namespace Beside\nmodule Cell@ =");
                add(1, rival);
                add(1, auto_open);
                add(1, "module Patterns@ =");
                add(2, recognizer);
            }
            Layout::RivalOpenedFirst | Layout::RivalOpenedLast => {
                if first == self.rival_first {
                    add(0, "namespace Beside\nmodule Rival@ =\n    let filler = 1");
                    add(1, rival);
                } else {
                    add(0, "namespace Beside\nmodule Pattern@ =");
                    add(1, recognizer);
                }
            }
            Layout::TypeOfTwoLibraries => {
                add(0, "namespace Beside.Cell@");
                if has_rival {
                    add(0, rival);
                } else {
                    add(0, "type Union@(x: int) = class end");
                    add(0, "namespace Beside\nmodule Pattern@ =");
                    add(1, recognizer);
                }
            }
            _ => {}
        }
        out
    }

    fn label(self) -> String {
        format!(
            "{:?} / {:?} / {:?} / {}",
            self.rival,
            self.recognizer,
            self.layout,
            if self.rival_first {
                "rival's library first"
            } else {
                "rival's library last"
            }
        )
    }

    fn uses(self, file: &mut FileBuilder, sites: &mut Vec<Site>) {
        file.line(&self.named("module Use@ ="));
        file.line("    let given = 1");
        // As a pattern this name is the case, and as an expression the function.
        file.line(&self.named("    type Local@ = | Inner@ of int"));
        file.line(&self.named("    let Inner@ (x: int) = x"));
        let opens: &[&str] = match self.layout {
            Layout::RivalOpenedFirst => &["Beside.Rival@", "Beside.Pattern@"],
            Layout::RivalOpenedLast => &["Beside.Pattern@", "Beside.Rival@"],
            Layout::TypeOfTwoLibraries => &["Beside.Pattern@", "type Beside.Cell@.Union@"],
            _ => &["Beside.Cell@"],
        };
        for open in opens {
            file.line(&self.named(&format!("    open {open}")));
        }
        for (use_, line, names) in USES {
            // F# rejects a second argument if the active pattern that it finds
            // has no parameter.
            let without_parameter = matches!(
                self.recognizer,
                Recognizer::WithoutParameter | Recognizer::TwoCases
            ) || self.rival == Rival::Recognizer
                && self.layout == Layout::RivalOpenedLast;
            if *use_ == "two arguments" && without_parameter {
                continue;
            }
            let line = self.named(&format!("    {line}"));
            for name in *names {
                let name = self.named(name);
                for (nth, (at, _)) in line.match_indices(&name).enumerate() {
                    let what = name.trim_end_matches(|c: char| c.is_ascii_digit());
                    let label = format!("{} / {use_} / {what} {}", self.label(), nth + 1);
                    sites.push(file.site_in_next(&line[..at + name.len()], &name, label));
                }
            }
            file.line(&line);
        }
    }
}

/// F# rejects the number of a pattern's arguments: FS0722 and FS3868.
const WRONG_ARGUMENTS: &[i64] = &[722, 3868];

#[test]
fn arguments_have_no_answer_where_the_pattern_is_unknown() {
    let cells = Cell::all();
    let library = |first| -> String { cells.iter().map(|cell| cell.library(first)).collect() };
    let (first, second) =
        ensure_case_beside_pattern_fixtures_built(&library(true), &library(false));
    let refs: [&Path; 2] = [first, second];
    let mut file = FileBuilder::new(0);
    let mut sites = Vec::new();
    file.line("module App");
    for cell in &cells {
        cell.uses(&mut file, &mut sites);
    }
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), first, second]);
    let graded = grade_project_with_refs(
        "case_beside_pattern_grid",
        &[("App.fs", file.text.clone())],
        &sites,
        &[],
        &env,
        &refs,
    );
    let mut wrong = graded.completeness_failures;
    let mut unanswered: Vec<String> = Vec::new();
    let (mut answered, mut abandoned) = (0, 0);
    for site in &graded.sites {
        let theirs = site.record_use.as_ref();
        let right = match &site.ours {
            OurVerdict::Declined => {
                if theirs.is_some() {
                    unanswered.push(site.label.clone());
                }
                continue;
            }
            OurVerdict::Committed(file, range) => site.record == Some((*file, *range)),
            OurVerdict::Assembly(res) => {
                theirs.is_some_and(|u| agrees(&env, &graded.proj, &graded.paths, 0, *res, u))
            }
        };
        // F# gives up on an active pattern with too few or too many arguments,
        // whatever else has its name.
        if theirs.is_none() && site.errors.iter().any(|n| WRONG_ARGUMENTS.contains(n)) {
            abandoned += 1;
            continue;
        }
        answered += 1;
        if !right {
            wrong.push(format!(
                "{}: F# says {} (errors {:?}), ours {:?}",
                site.label,
                render_fcs(theirs),
                site.errors,
                site.ours
            ));
        }
    }
    eprintln!(
        "{} uses: {answered} answered, {} wrong, {} without our answer, {abandoned} under a pattern \
         with the wrong arguments",
        graded.sites.len(),
        wrong.len(),
        unanswered.len()
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // One line for each use, with the names that have no answer, in order.
    let mut lines: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
    for label in &unanswered {
        let (use_, name) = label.rsplit_once(" / ").expect("a use and a name");
        lines.entry(use_).or_default().push(name);
    }
    let entries: Vec<String> = lines
        .iter()
        .map(|(use_, names)| format!("{use_} | {}", names.join(", ")))
        .collect();
    check_manifest(
        "case_beside_pattern_grid",
        &Manifest::from_entries(entries).expect("manifest entries"),
        &regenerate("case_beside_pattern_grid::"),
    );
}
