//! What an `open` does with the cases of a referenced library's union, when
//! the library doesn't let other assemblies use them (#2104).
//!
//! F# brings the cases of `type U = private | A | B` into scope all the same.
//! After the `open`, `A` means the private case and no longer an earlier `A`,
//! and F# reports that it isn't accessible. A union that the signature hides
//! (`type U` in the `.fsi`) brings in nothing, and an earlier `A` stays.
//!
//! The grid crosses:
//!
//! - what the library says about the cases ([`Cases`]);
//! - how the program opens them ([`Route`]);
//! - what else had the names first ([`Earlier`]);
//! - how the program uses them ([`Use`]).
//!
//! Wherever we answer, F# must give the same answer, and with no complaint
//! about access. The manifest lists the uses where F# has an answer and we
//! give none. Those where the other `A` is opened or declared after the private
//! case are among them: a private case that is open takes its name's answer away,
//! whichever came last.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::use_grade::{
    FcsVerdict, FileBuilder, OurVerdict, Site, grade_project_with_refs,
};
use crate::common::{ensure_fsharp_core_dll, ensure_private_cases_fixture_built};
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_oracle_harness::manifest::Manifest;

/// What the library says about the union's cases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cases {
    Public,
    Private,
    Internal,
    /// Private, in a union marked `[<RequireQualifiedAccess>]`.
    PrivateQualified,
    /// Private, in a union marked as obsolete, so that a use is an error for
    /// that reason too. F# then gives up on the whole pattern under the case.
    PrivateObsolete,
    /// The signature file has only `type U`.
    Hidden,
    /// The type itself is private.
    PrivateType,
}

impl Cases {
    const ALL: [Cases; 7] = [
        Cases::Public,
        Cases::Private,
        Cases::Internal,
        Cases::PrivateQualified,
        Cases::PrivateObsolete,
        Cases::Hidden,
        Cases::PrivateType,
    ];
}

/// How the program brings the cases into scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// `open` of the union's namespace.
    Namespace,
    /// `open` of the union's module.
    Module,
    /// `open` of a namespace with the union in an `[<AutoOpen>]` module.
    AutoOpenModule,
    /// `open type` of the union.
    Type,
    /// `open` of the union's namespace in a file of that namespace, which has it
    /// open from its start.
    OwnNamespace,
    /// The library says that every program opens the namespace.
    Assembly,
}

impl Route {
    const ALL: [Route; 6] = [
        Route::Namespace,
        Route::Module,
        Route::AutoOpenModule,
        Route::Type,
        Route::OwnNamespace,
        Route::Assembly,
    ];
}

/// What else has the names, before the `open` if not said otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Earlier {
    Nothing,
    /// A public union of the library, opened before.
    LibraryCase,
    /// Values of an `[<AutoOpen>]` module of the library, opened before.
    LibraryValue,
    /// Classes of the library, opened before: the names are constructors.
    LibraryClass,
    /// Exceptions of the library, opened before.
    LibraryException,
    /// Values of the program's file.
    ProjectValue,
    /// A union of the program's file.
    ProjectCase,
    /// A public union of the library, in the same namespace or module, and
    /// declared before the other. One `open` brings in both.
    SiblingBefore,
    /// The same, but declared after it.
    SiblingAfter,
    /// Values of the same module, which an `open` brings in after its types.
    SiblingValue,
    /// Values of the program's file, after the `open`.
    ProjectValueAfter,
    /// A union of the program's file, after the `open`.
    ProjectCaseAfter,
    /// A public union of the library, opened after.
    LibraryCaseAfter,
    /// Classes of the library, opened after.
    LibraryClassAfter,
    /// Values that an earlier file of the program declares in an `[<AutoOpen>]`
    /// module of the union's own namespace. One `open` brings in both.
    ProjectSibling,
}

/// The union of [`Earlier::SiblingBefore`] and [`Earlier::SiblingAfter`].
const SIBLING: &str = "type Sibling@ =\n    | None@\n    | Some@ of int";

impl Earlier {
    const ALL: [Earlier; 15] = [
        Earlier::Nothing,
        Earlier::LibraryCase,
        Earlier::LibraryValue,
        Earlier::LibraryClass,
        Earlier::LibraryException,
        Earlier::ProjectValue,
        Earlier::ProjectCase,
        Earlier::SiblingBefore,
        Earlier::SiblingAfter,
        Earlier::SiblingValue,
        Earlier::ProjectValueAfter,
        Earlier::ProjectCaseAfter,
        Earlier::LibraryCaseAfter,
        Earlier::LibraryClassAfter,
        Earlier::ProjectSibling,
    ];

    /// Whether the library declares it beside the union.
    fn is_sibling(self) -> bool {
        matches!(
            self,
            Earlier::SiblingBefore | Earlier::SiblingAfter | Earlier::SiblingValue
        )
    }
}

/// How the program uses a case. `None@` is a case without fields and `Some@`
/// has one, with `@` for the cell's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    Expression,
    Applied,
    Pattern,
    PatternWithField,
    /// The name that a pattern under the case binds.
    PatternVariable,
    /// The head of a path.
    DottedHead,
    /// The case through its type, with no `open`.
    TypeQualified,
}

impl Use {
    const ALL: [Use; 7] = [
        Use::Expression,
        Use::Applied,
        Use::Pattern,
        Use::PatternWithField,
        Use::PatternVariable,
        Use::DottedHead,
        Use::TypeQualified,
    ];

    /// The line, and the text in it to look at: its last occurrence.
    fn line(self) -> (&'static str, &'static str) {
        match self {
            Use::Expression => ("let expression = None@", "None@"),
            Use::Applied => ("let applied = Some@ 1", "Some@"),
            Use::Pattern => ("let pattern v = match v with None@ -> 1 | _ -> 0", "None@"),
            Use::PatternWithField => (
                "let field v = match v with Some@ inner -> 1 | _ -> 0",
                "Some@",
            ),
            Use::PatternVariable => (
                "let variable v = match v with Some@ inner -> inner | _ -> 0",
                "inner",
            ),
            Use::DottedHead => ("let dotted = None@.ToString ()", "None@"),
            Use::TypeQualified => ("let qualified = Token@.None@", "Token@.None@"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    index: usize,
    cases: Cases,
    route: Route,
    earlier: Earlier,
}

impl Cell {
    fn all() -> Vec<Cell> {
        let mut out = Vec::new();
        for cases in Cases::ALL {
            for route in Route::ALL {
                // F# rejects an `open type` of a type that it can't see.
                if cases == Cases::PrivateType && route == Route::Type {
                    continue;
                }
                for earlier in Earlier::ALL {
                    // An `open type` doesn't bring in the type's siblings.
                    if earlier.is_sibling() && route == Route::Type {
                        continue;
                    }
                    // The program can only add to a namespace.
                    let of_a_namespace = matches!(
                        route,
                        Route::Namespace | Route::AutoOpenModule | Route::OwnNamespace
                    );
                    if earlier == Earlier::ProjectSibling && !of_a_namespace {
                        continue;
                    }
                    // A namespace has no values.
                    let in_module = matches!(route, Route::Module | Route::AutoOpenModule);
                    if earlier == Earlier::SiblingValue && !in_module {
                        continue;
                    }
                    out.push(Cell {
                        index: out.len(),
                        cases,
                        route,
                        earlier,
                    });
                }
            }
        }
        out
    }

    fn named(self, text: &str) -> String {
        text.replace('@', &self.index.to_string())
    }

    /// The library's text for this cell, in its signature file or its source
    /// file.
    fn library(self, signature: bool) -> String {
        let mut out = String::new();
        let mut add = |indent: &str, text: &str| {
            for line in text.lines() {
                let _ = writeln!(out, "{indent}{}", self.named(line));
            }
        };
        match self.earlier {
            Earlier::LibraryCase | Earlier::LibraryCaseAfter => add(
                "",
                "namespace PrivateCases.Early@\ntype Early@ =\n    | None@\n    | Some@ of int",
            ),
            Earlier::LibraryValue => {
                add(
                    "",
                    "namespace PrivateCases.Early@\n[<AutoOpen>]\nmodule Values@ =",
                );
                add(
                    "    ",
                    match signature {
                        true => "val None@: int\nval Some@: int -> int",
                        false => "let None@ = 1\nlet Some@ (x: int) = x",
                    },
                );
            }
            Earlier::LibraryClass | Earlier::LibraryClassAfter => {
                add("", "namespace PrivateCases.Early@");
                add(
                    "",
                    match signature {
                        true => {
                            "type None@ =\n    new: unit -> None@\n\
                             type Some@ =\n    new: int -> Some@"
                        }
                        false => "type None@() = class end\ntype Some@(x: int) = class end",
                    },
                );
            }
            Earlier::LibraryException => add(
                "",
                "namespace PrivateCases.Early@\nexception None@\nexception Some@ of int",
            ),
            Earlier::Nothing
            | Earlier::ProjectValue
            | Earlier::ProjectCase
            | Earlier::ProjectValueAfter
            | Earlier::ProjectCaseAfter
            | Earlier::ProjectSibling
            | Earlier::SiblingBefore
            | Earlier::SiblingAfter
            | Earlier::SiblingValue => {}
        }
        add("", "namespace PrivateCases.Cell@");
        let indent = match self.route {
            Route::Namespace | Route::Type | Route::OwnNamespace | Route::Assembly => "",
            Route::Module => {
                add("", "module Outer =");
                "    "
            }
            Route::AutoOpenModule => {
                add("", "[<AutoOpen>]\nmodule Outer =");
                "    "
            }
        };
        let access = match self.cases {
            Cases::Private | Cases::PrivateQualified | Cases::PrivateObsolete => "    private\n",
            Cases::Internal => "    internal\n",
            Cases::Public | Cases::Hidden | Cases::PrivateType => "",
        };
        if self.earlier == Earlier::SiblingBefore {
            add(indent, SIBLING);
        }
        match self.cases {
            Cases::PrivateQualified => add(indent, "[<RequireQualifiedAccess>]"),
            Cases::PrivateObsolete => add(indent, "[<System.Obsolete(\"no\", true)>]"),
            _ => {}
        }
        if self.cases == Cases::Hidden && signature {
            add(indent, "type Token@");
        } else {
            let private = match self.cases {
                Cases::PrivateType => "private ",
                _ => "",
            };
            add(
                indent,
                &format!("type {private}Token@ =\n{access}    | None@\n    | Some@ of int"),
            );
        }
        if self.earlier == Earlier::SiblingAfter {
            add(indent, SIBLING);
        }
        if self.earlier == Earlier::SiblingValue {
            add(
                indent,
                match signature {
                    true => "val None@: int\nval Some@: int -> int",
                    false => "let None@ = 1\nlet Some@ (x: int) = x",
                },
            );
        }
        out
    }

    /// Append the cell's `open`s and uses to the program.
    fn uses(self, file: &mut FileBuilder, sites: &mut Vec<Site>) {
        file.line(&self.named("module Use@ ="));
        let values = ["    let None@ = 1", "    let Some@ (x: int) = x"];
        let case = ["    type Own@ = | None@ | Some@ of int"];
        let early = ["    open PrivateCases.Early@"];
        let (before, after): (&[&str], &[&str]) = match self.earlier {
            Earlier::Nothing
            | Earlier::SiblingBefore
            | Earlier::SiblingAfter
            | Earlier::SiblingValue
            | Earlier::ProjectSibling => (&[], &[]),
            Earlier::ProjectValue => (&values, &[]),
            Earlier::ProjectValueAfter => (&[], &values),
            Earlier::ProjectCase => (&case, &[]),
            Earlier::ProjectCaseAfter => (&[], &case),
            Earlier::LibraryCase
            | Earlier::LibraryValue
            | Earlier::LibraryClass
            | Earlier::LibraryException => (&early, &[]),
            Earlier::LibraryCaseAfter | Earlier::LibraryClassAfter => (&[], &early),
        };
        for line in before {
            file.line(&self.named(line));
        }
        let open = match self.route {
            Route::Namespace | Route::AutoOpenModule | Route::OwnNamespace => {
                Some("    open PrivateCases.Cell@")
            }
            Route::Module => Some("    open PrivateCases.Cell@.Outer"),
            Route::Type => Some("    open type PrivateCases.Cell@.Token@"),
            Route::Assembly => None,
        };
        if let Some(open) = open {
            file.line(&self.named(open));
        }
        for line in after {
            file.line(&self.named(line));
        }
        for use_ in Use::ALL {
            let (line, probe) = use_.line();
            let label = format!(
                "{:?} / {:?} / {:?} / {use_:?}",
                self.cases, self.route, self.earlier
            );
            // The type isn't in scope after an `open type` of it.
            if use_ == Use::TypeQualified && self.route == Route::Type {
                continue;
            }
            file.probe(
                &self.named(&format!("    {line}")),
                &self.named(probe),
                label,
                sites,
            );
        }
    }
}

/// A namespace that the program of a [`Pair`] has open. The program is in
/// `namespace Own@`, and writes `open Near@` and `open Shared@`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// `Seed@`, which the library opens by itself.
    Seed,
    /// `Own@`, the program's own.
    Own,
    /// `Shared@`.
    Root,
    /// `Near@.Shared@`, which `open Shared@` finds after `open Near@`.
    Near,
    /// `Own@.Shared@`, which `open Shared@` finds too.
    Inner,
}

impl Place {
    const ALL: [Place; 5] = [
        Place::Seed,
        Place::Own,
        Place::Root,
        Place::Near,
        Place::Inner,
    ];

    fn path(self) -> &'static str {
        match self {
            Place::Seed => "Seed@",
            Place::Own => "Own@",
            Place::Root => "Shared@",
            Place::Near => "Near@.Shared@",
            Place::Inner => "Own@.Shared@",
        }
    }
}

/// What else is called `Ping@`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Other {
    /// A case of a public union of the library.
    Case(Place),
    /// A value of an `[<AutoOpen>]` module of the library.
    Value(Place),
    /// A class of the library.
    Class(Place),
    /// A case of a union in an earlier file of the program.
    ProjectCase(Place),
    /// A value of an `[<AutoOpen>]` module in an earlier file of the program.
    ProjectValue(Place),
    /// A value of an earlier file, which is a module of the place's name.
    ProjectModule(Place),
    /// A case of a union in an earlier `namespace Own@` of the same file.
    EarlierBlock,
    /// A value of an `[<AutoOpen>]` module at the top of an earlier file.
    Top,
}

/// The `open`s of a [`Pair`]'s program, with `%` for the private union.
const OPENS: [&[&str]; 3] = [&[], &["Near@", "Shared@"], &["type %"]];

/// A private case `Ping@`, and something else of the name, each in any of the places
/// that a program can have open.
#[derive(Clone, Copy, Debug)]
struct Pair {
    index: usize,
    private: Place,
    other: Other,
}

impl Pair {
    fn all() -> Vec<Pair> {
        let mut others = vec![Other::EarlierBlock, Other::Top];
        for kind in [
            Other::Case,
            Other::Value,
            Other::Class,
            Other::ProjectCase,
            Other::ProjectValue,
        ] {
            others.extend(Place::ALL.map(kind));
        }
        others.extend([Place::Root, Place::Near, Place::Inner].map(Other::ProjectModule));
        let pairs = Place::ALL
            .iter()
            .flat_map(|&private| others.iter().map(move |&other| (private, other)));
        pairs
            .enumerate()
            .map(|(index, (private, other))| Pair {
                index,
                private,
                other,
            })
            .collect()
    }

    fn named(self, text: &str) -> String {
        text.replace('@', &self.index.to_string())
    }

    fn library(self, signature: bool) -> String {
        let mut out = String::new();
        for path in ["Seed@", "Shared@", "Near@.Shared@"] {
            let _ = writeln!(out, "namespace {path}\ntype Filler@ = | Filler@");
        }
        let _ = writeln!(
            out,
            "namespace {}\ntype Token@ = private | Ping@ of int",
            self.private.path()
        );
        let (place, text) = match (self.other, signature) {
            (Other::Case(place), _) => (place, "type Other@ = | Ping@ of int"),
            (Other::Value(place), true) => (
                place,
                "[<AutoOpen>]\nmodule Values@ =\n    val Ping@: int -> int",
            ),
            (Other::Value(place), false) => (
                place,
                "[<AutoOpen>]\nmodule Values@ =\n    let Ping@ (x: int) = x",
            ),
            (Other::Class(place), true) => (place, "type Ping@ =\n    new: int -> Ping@"),
            (Other::Class(place), false) => (place, "type Ping@(x: int) = class end"),
            _ => return self.named(&out),
        };
        let _ = writeln!(out, "namespace {}\n{text}", place.path());
        self.named(&out)
    }

    /// The earlier file of the program.
    fn project(self) -> Option<String> {
        let text = match self.other {
            Other::ProjectCase(place) => {
                format!("namespace {}\ntype Mine@ = | Ping@ of int\n", place.path())
            }
            Other::ProjectValue(place) => format!(
                "namespace {}\n[<AutoOpen>]\nmodule Mine@ =\n    let Ping@ (x: int) = x\n",
                place.path()
            ),
            Other::ProjectModule(place) => {
                format!("module {}\nlet Ping@ (x: int) = x\n", place.path())
            }
            Other::Top => "[<AutoOpen>]\nmodule Top@\nlet Ping@ (x: int) = x\n".to_string(),
            _ => return None,
        };
        Some(self.named(&text))
    }
}

#[test]
fn a_private_case_counts_wherever_it_is_open() {
    let mut files: Vec<(String, String)> = Vec::new();
    for pair in Pair::all() {
        files.extend(pair.project().map(|text| (pair.named("Mine@.fs"), text)));
    }
    let mut sites = Vec::new();
    // A file that uses a name as a pattern has no answer for a class of it, so each
    // kind of use has a file.
    for (kind, line) in [
        ("applied", "let used = Ping@ 1"),
        ("pattern", "let used v = match v with Ping@ _ -> 1 | _ -> 0"),
    ] {
        let mut file = FileBuilder::new(files.len());
        for pair in Pair::all() {
            file.line(&pair.named("namespace Own@"));
            if pair.other == Other::EarlierBlock {
                file.line(&pair.named(&format!("type {kind}@ = | Ping@ of int")));
                file.line(&pair.named("namespace Own@"));
            }
            for (i, opens) in OPENS.iter().enumerate() {
                file.line(&format!("module {kind}{i} ="));
                for open in *opens {
                    let token = format!("{}.Token@", pair.private.path());
                    file.line(&pair.named(&format!("    open {}", open.replace('%', &token))));
                }
                let (line, ping) = (pair.named(&format!("    {line}")), pair.named("Ping@"));
                let (private, other) = (pair.private, pair.other);
                let label = format!("{private:?} / {other:?} / {} / {kind}", opens.join(", "));
                file.probe(&line, &ping, label, &mut sites);
            }
        }
        files.push((format!("{kind}.fs"), file.text));
    }
    grade("private_case_places_grid", &files, &sites, 20);
}

/// The library, built.
pub(crate) fn fixture() -> &'static Path {
    let text = |signature| -> String {
        let cells = Cell::all();
        let mut text: String = cells.iter().map(|cell| cell.library(signature)).collect();
        let pairs = Pair::all();
        text.extend(pairs.iter().map(|pair| pair.library(signature)));
        if !signature {
            let opened = cells.iter().filter(|cell| cell.route == Route::Assembly);
            let opened = opened.map(|cell| cell.named("PrivateCases.Cell@"));
            let seeds = pairs.iter().map(|pair| pair.named("Seed@"));
            text.push_str("namespace PrivateCases.Opened\n");
            for namespace in opened.chain(seeds) {
                let _ = writeln!(text, "[<assembly: AutoOpen(\"{namespace}\")>]");
            }
            text.push_str("do ()\n");
        }
        text
    };
    ensure_private_cases_fixture_built(&text(true), &text(false))
}

/// FS0491, FS1092 and FS1093: a use of something that isn't accessible.
fn is_accessibility_error(number: &i64) -> bool {
    matches!(number, 491 | 1092 | 1093)
}

#[test]
fn an_open_brings_in_private_cases() {
    let mut sites = Vec::new();
    let (inside, outside): (Vec<Cell>, Vec<Cell>) = Cell::all()
        .into_iter()
        .partition(|cell| cell.route == Route::OwnNamespace);
    let mut files: Vec<(String, String)> = Vec::new();
    for cell in Cell::all()
        .into_iter()
        .filter(|c| c.earlier == Earlier::ProjectSibling)
    {
        let text = "namespace PrivateCases.Cell@\n[<AutoOpen>]\nmodule Sibling@ =\n    \
                    let None@ = 1\n    let Some@ (x: int) = x\n";
        files.push((cell.named("Sibling@.fs"), cell.named(text)));
    }
    for cell in inside {
        let mut file = FileBuilder::new(files.len());
        file.line(&cell.named("namespace PrivateCases.Cell@"));
        cell.uses(&mut file, &mut sites);
        files.push((cell.named("Use@.fs"), file.text));
    }
    let mut file = FileBuilder::new(files.len());
    file.line("module App");
    for cell in outside {
        cell.uses(&mut file, &mut sites);
    }
    files.push(("App.fs".to_string(), file.text));
    grade("private_case_open_grid", &files, &sites, 1_000);
}

/// Hold our answer to each of `sites` to F#'s, and the ones we don't have to the
/// manifest `name`. We have to answer more than `least`.
fn grade(name: &str, files: &[(String, String)], sites: &[Site], least: usize) {
    let fixture = fixture();
    let files: Vec<(&str, String)> = files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let graded = grade_project_with_refs(name, &files, sites, &[], &env, &[fixture]);
    assert!(
        graded.completeness_failures.is_empty(),
        "{}",
        graded.completeness_failures.join("\n")
    );

    // F# may give up on a whole pattern whose head it refuses. The names under
    // the head are then answered by what the head was before the `open`, which
    // is wrong, and only the head is graded.
    let refused_heads: HashSet<&str> = graded
        .sites
        .iter()
        .filter(|site| !site.errors.is_empty())
        .filter_map(|site| site.label.strip_suffix("PatternWithField"))
        .collect();

    let mut wrong = Vec::new();
    let mut unanswered = Vec::new();
    let (mut answered, mut inaccessible) = (0, 0);
    for (site, at) in graded.sites.iter().zip(sites) {
        let theirs = site.record_use.as_ref();
        let cell = site.label.strip_suffix("PatternVariable");
        if theirs.is_none() && cell.is_some_and(|cell| refused_heads.contains(cell)) {
            continue;
        }
        let refused = site.errors.iter().any(is_accessibility_error);
        inaccessible += usize::from(refused);
        let right = match &site.ours {
            OurVerdict::Declined => {
                if matches!(site.fcs, FcsVerdict::Resolved(..)) || (theirs.is_some() && !refused) {
                    unanswered.push(format!("{} | {}", site.label, render_fcs(theirs)));
                }
                continue;
            }
            OurVerdict::Committed(file, range) => site.record == Some((*file, *range)),
            OurVerdict::Assembly(res) => {
                theirs.is_some_and(|u| agrees(&env, &graded.proj, &graded.paths, at.file, *res, u))
            }
        };
        answered += 1;
        if refused || !right {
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
        "{} uses: {answered} answered, {inaccessible} not accessible, {} without our answer",
        graded.sites.len(),
        unanswered.len()
    );
    assert!(
        wrong.is_empty(),
        "{} of {} uses are wrong:\n{}",
        wrong.len(),
        graded.sites.len(),
        wrong.join("\n")
    );
    assert!(answered > least, "only {answered} uses answered");
    assert!(inaccessible > 200, "only {inaccessible} not accessible");
    check_manifest(
        name,
        &Manifest::from_entries(unanswered).expect("manifest entries"),
        &regenerate("private_case_open_grid::"),
    );
}
