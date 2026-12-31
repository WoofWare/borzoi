//! What an `open` does to the names around it when it opens one of the
//! project's own modules, and that module has a signature file (#2467).
//!
//! Only what the signature declares comes into scope. So every other name
//! still means what it did before: a name that the signature hides, a name
//! that it doesn't mention, and FSharp.Core's `Some` and `|>`.
//!
//! The grid crosses:
//!
//! - the kind of declaration in the signature ([`KINDS`]);
//! - how the program opens the module ([`Route`]), and whether it had opened it
//!   before too ([`Cell::twice`]);
//! - what had the names before the last `open` ([`Earlier`]);
//! - which name the program uses, and how ([`USES`]).
//!
//! Wherever we answer, F# must give the same answer. We must also answer each
//! use of a name that the signature doesn't declare, unless the signature
//! brings in names that it doesn't list ([`Kind::lists_its_names`]). The
//! manifest has the other uses where F# has an answer and we give none.

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::use_grade::{
    FcsVerdict, FileBuilder, OurVerdict, Site, grade_project_with_refs,
};
use crate::common::{NormalisedProjectUse, ensure_fsharp_core_dll};
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_oracle_harness::manifest::Manifest;

/// One kind of declaration. `@` stands for the cell's number, and the
/// declaration brings in `Name@`.
struct Kind {
    label: &'static str,
    signature: &'static str,
    source: &'static str,
    /// Every name that the module brings in is written in the signature.
    lists_its_names: bool,
    /// The names of FSharp.Core that it declares too.
    takes: &'static [&'static str],
}

const fn kind(label: &'static str, signature: &'static str, source: &'static str) -> Kind {
    Kind {
        label,
        signature,
        source,
        lists_its_names: true,
        takes: &[],
    }
}

/// A kind whose signature and source declare the same text.
const fn same(label: &'static str, text: &'static str) -> Kind {
    kind(label, text, text)
}

const fn unlisted(label: &'static str, signature: &'static str, source: &'static str) -> Kind {
    Kind {
        label,
        signature,
        source,
        lists_its_names: false,
        takes: &[],
    }
}

const fn takes(
    label: &'static str,
    takes: &'static [&'static str],
    signature: &'static str,
    source: &'static str,
) -> Kind {
    Kind {
        label,
        signature,
        source,
        lists_its_names: true,
        takes,
    }
}

const KINDS: &[Kind] = &[
    kind("nothing", "val other@: int", "let other@ = 1"),
    kind("value", "val Name@: int", "let Name@ = 1"),
    kind(
        "function",
        "val Name@: id: int -> string",
        "let Name@ (id: int) = string id",
    ),
    kind("private value", "val private Name@: int", "let Name@ = 1"),
    kind("internal value", "val internal Name@: int", "let Name@ = 1"),
    kind(
        "literal",
        "[<Literal>]\nval Name@: int = 1",
        "[<Literal>]\nlet Name@ = 1",
    ),
    kind(
        "active pattern",
        "val (|Name@|Other@|): int -> Choice<unit, unit>",
        "let (|Name@|Other@|) x = if x > 0 then Name@ else Other@",
    ),
    kind(
        "partial active pattern",
        "val (|Name@|_|): int -> unit option",
        "let (|Name@|_|) x = if x > 0 then Some () else None",
    ),
    kind(
        "active pattern in double backticks",
        "val ``|Name@|Other@|``: int -> Choice<unit, unit>",
        "let (|Name@|Other@|) x = if x > 0 then Name@ else Other@",
    ),
    kind(
        "partial active pattern in double backticks",
        "val ``|Name@|_|``: int -> unit option",
        "let (|Name@|_|) x = if x > 0 then Some () else None",
    ),
    kind(
        "active pattern in double backticks with an attribute",
        "[<CompiledName \"Compiled@\">]\nval ``|Name@|``: int -> int",
        "[<CompiledName \"Compiled@\">]\nlet (|Name@|) (x: int) = x",
    ),
    same("union", "type Union@ =\n    | Name@\n    | Rest@ of int"),
    same("union of one case", "type Union@ = | Name@"),
    same("union without a bar", "type Union@ = Name@"),
    same(
        "union with its own name",
        "type Name@ =\n    | Name@ of int",
    ),
    same(
        "qualified union",
        "[<RequireQualifiedAccess>]\ntype Union@ =\n    | Name@\n    | Rest@",
    ),
    same(
        "private union",
        "type Union@ =\n    private\n    | Name@\n    | Rest@",
    ),
    same(
        "union with an operator for a case",
        "type Union@ =\n    | ([])\n    | (::) of int * Union@",
    ),
    kind(
        "hidden union",
        "type Union@",
        "type Union@ =\n    | Name@\n    | Rest@",
    ),
    same("record", "type Record@ = { Name@: int }"),
    kind(
        "class",
        "type Name@ =\n    new: unit -> Name@\n    member Member@: int",
        "type Name@() =\n    member _.Member@ = 1",
    ),
    kind(
        "struct",
        "[<Struct>]\ntype Name@ =\n    val Field@: int",
        "[<Struct>]\ntype Name@ =\n    val Field@: int",
    ),
    kind(
        "class with only static members",
        "[<Sealed; AbstractClass>]\ntype Class@ =\n    static member Name@: int",
        "[<Sealed; AbstractClass>]\ntype Class@ =\n    static member Name@ = 1",
    ),
    kind(
        "union with an attribute and a static member",
        "[<RequireQualifiedAccess>]\ntype Union@ =\n    | Name@\n    | Rest@\n    static member Static@: int",
        "[<RequireQualifiedAccess>]\ntype Union@ =\n    | Name@\n    | Rest@\n    static member Static@ = 1",
    ),
    same("delegate", "type Name@ = delegate of int -> int"),
    same(
        "interface",
        "type Name@ =\n    abstract Method@: int -> int",
    ),
    same("enum", "type Enum@ =\n    | Name@ = 0\n    | Rest@ = 1"),
    same("exception", "exception Name@ of string"),
    same(
        "exception abbreviation",
        "exception Name@ = System.Exception",
    ),
    same("abbreviation", "type Name@ = System.Object"),
    same(
        "abbreviation with an attribute",
        "[<System.Obsolete \"no\">]\ntype Class@ = Shared.Statics@",
    ),
    same(
        "abbreviation of a union",
        "type Abbreviation@ = Shared.Union@",
    ),
    same("measure", "[<Measure>]\ntype Name@"),
    kind(
        "nested module",
        "module Name@ =\n    val inner@: int",
        "module Name@ =\n    let inner@ = 1",
    ),
    kind(
        "nested module that opens itself",
        "[<AutoOpen>]\nmodule Nested@ =\n    val Name@: int",
        "[<AutoOpen>]\nmodule Nested@ =\n    let Name@ = 1",
    ),
    same(
        "union in a nested module that opens itself",
        "[<AutoOpen>]\nmodule Nested@ =\n    type Union@ =\n        | Name@\n        | Rest@",
    ),
    kind(
        "value, and again in a nested module that opens itself",
        "val Name@: int\n[<AutoOpen>]\nmodule Nested@ =\n    val Name@: int",
        "let Name@ = 1\n[<AutoOpen>]\nmodule Nested@ =\n    let Name@ = 1",
    ),
    kind(
        "union, and its case again in a nested module that opens itself",
        "type Union@ =\n    | Name@\n    | Rest@\n[<AutoOpen>]\nmodule Nested@ =\n    val Name@: int",
        "type Union@ =\n    | Name@\n    | Rest@\n[<AutoOpen>]\nmodule Nested@ =\n    let Name@ = 1",
    ),
    kind(
        "value, and an exception in a module two levels in",
        "val Name@: int\n[<AutoOpen>]\nmodule Nested@ =\n    [<AutoOpen>]\n    module Further@ =\n        exception Name@ of int",
        "let Name@ = 1\n[<AutoOpen>]\nmodule Nested@ =\n    [<AutoOpen>]\n    module Further@ =\n        exception Name@ of int",
    ),
    unlisted(
        "type that opens itself",
        "[<AutoOpen; Class>]\ntype Class@ =\n    static member Name@: int",
        "[<AutoOpen; Class>]\ntype Class@ =\n    static member Name@ = 1",
    ),
    unlisted(
        "value, and a type that opens itself in a module that does",
        "val Name@: int\n[<AutoOpen>]\nmodule Inner@ =\n    [<AutoOpen; Class>]\n    type Class@ =\n        static member Name@: int",
        "let Name@ = 1\n[<AutoOpen>]\nmodule Inner@ =\n    [<AutoOpen; Class>]\n    type Class@ =\n        static member Name@ = 1",
    ),
    unlisted(
        "case, and a type that opens itself in the signature alone",
        "type Union@ =\n    | Name@\n    | Rest@\n[<AutoOpen; Class>]\ntype Class@ =\n    static member Name@: int",
        "type Union@ =\n    | Name@\n    | Rest@\n[<Class>]\ntype Class@ =\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself by its augmentation's attribute",
        "[<Class>]\ntype Class@ =\n    static member Rest@: int\n[<AutoOpen>]\ntype Class@ with\n    static member Name@: int",
        "[<Class>]\ntype Class@ =\n    static member Rest@ = 1\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself by its augmentation's attribute, its static member in the type",
        "[<Class>]\ntype Class@ =\n    static member Name@: int\n[<AutoOpen>]\ntype Class@ with\n    static member Rest@: int",
        "[<Class>]\ntype Class@ =\n    static member Rest@ = 1\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself, its static member in an augmentation",
        "[<AutoOpen; Class>]\ntype Class@ =\n    new: unit -> Class@\ntype Class@ with\n    static member Name@: int",
        "[<AutoOpen; Class>]\ntype Class@() =\n    static member Name@ = 1",
    ),
    unlisted(
        "abbreviation that opens itself",
        "[<AutoOpen>]\ntype Class@ = Shared.Statics@",
        "[<AutoOpen>]\ntype Class@ = Shared.Statics@",
    ),
    unlisted(
        "abbreviation that opens itself, further in",
        "[<AutoOpen>]\nmodule Nested@ =\n    [<AutoOpen>]\n    type Class@ = Shared.Statics@",
        "[<AutoOpen>]\nmodule Nested@ =\n    [<AutoOpen>]\n    type Class@ = Shared.Statics@",
    ),
    kind(
        "module abbreviation",
        "module Name@ = Microsoft.FSharp.Collections.List\nval other@: int",
        "module Name@ = Microsoft.FSharp.Collections.List\nlet other@ = 1",
    ),
    kind(
        "open",
        "open Shared\nval other@: Union@",
        "open Shared\nlet other@ = Unchecked.defaultof<Union@>",
    ),
    kind(
        "extension",
        "type System.String with\n    member Name@: int",
        "type System.String with\n    member _.Name@ = 1",
    ),
    kind(
        "operator",
        "val (|>>>): int -> int -> int",
        "let (|>>>) (a: int) (b: int) = a + b",
    ),
    takes(
        "the pipe",
        &["|>"],
        "val (|>): int -> (int -> int) -> string",
        "let (|>) (a: int) (f: int -> int) = \"library\"",
    ),
    takes(
        "the pipe by its compiled name",
        &["|>"],
        "val op_PipeRight: int -> (int -> int) -> string",
        "let op_PipeRight (a: int) (f: int -> int) = \"library\"",
    ),
    takes("id", &["id"], "val id: int -> int", "let id (x: int) = x"),
    takes(
        "Some",
        &["Some"],
        "type Union@ =\n    | Some of int\n    | None",
        "type Union@ =\n    | Some of int\n    | None",
    ),
];

/// The same with `[<Shared.AO>]`, another name for `[<AutoOpen>]`. A project that has
/// such a name leaves us less sure of every attribute, so these have to be
/// right wherever we answer, and don't have to be answered.
const RENAMED_ATTRIBUTE_KINDS: &[Kind] = &[
    unlisted(
        "module that opens itself",
        "[<Shared.AO>]\nmodule Nested@ =\n    val Name@: int",
        "[<Shared.AO>]\nmodule Nested@ =\n    let Name@ = 1",
    ),
    unlisted(
        "module that opens itself by a common attribute's name, in the signature alone",
        "[<Shared.RequireQualifiedAccess>]\nmodule Nested@ =\n    val Name@: int",
        "module Nested@ =\n    let Name@ = 1",
    ),
    unlisted(
        "value, and a type that opens itself in a module that does",
        "val Name@: int\n[<Shared.AO>]\nmodule Inner@ =\n    [<Shared.AO; Class>]\n    type Class@ =\n        static member Name@: int",
        "let Name@ = 1\n[<Shared.AO>]\nmodule Inner@ =\n    [<Shared.AO; Class>]\n    type Class@ =\n        static member Name@ = 1",
    ),
    unlisted(
        "class with only static members",
        "[<Sealed; AbstractClass>]\ntype Class@ =\n    static member Name@: int",
        "[<Sealed; AbstractClass>]\ntype Class@ =\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself",
        "[<Shared.AO; Class>]\ntype Class@ =\n    static member Name@: int",
        "[<Shared.AO; Class>]\ntype Class@ =\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself, its static member in an augmentation",
        "[<Shared.AO; Class>]\ntype Class@ =\n    new: unit -> Class@\ntype Class@ with\n    static member Name@: int",
        "[<Shared.AO; Class>]\ntype Class@() =\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself, its static member in both",
        "[<Shared.AO; Class>]\ntype Class@ =\n    static member Rest@: int\ntype Class@ with\n    static member Name@: int",
        "[<Shared.AO; Class>]\ntype Class@ =\n    static member Rest@ = 1\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself by its augmentation's attribute",
        "[<Class>]\ntype Class@ =\n    static member Rest@: int\n[<Shared.AO>]\ntype Class@ with\n    static member Name@: int",
        "[<Class>]\ntype Class@ =\n    static member Rest@ = 1\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself by its augmentation's attribute, its static member in the type",
        "[<Class>]\ntype Class@ =\n    static member Name@: int\n[<Shared.AO>]\ntype Class@ with\n    static member Rest@: int",
        "[<Class>]\ntype Class@ =\n    static member Rest@ = 1\n    static member Name@ = 1",
    ),
    unlisted(
        "union that opens itself, its static member in an augmentation",
        "[<Shared.AO>]\ntype Union@ =\n    | First@\n    | Rest@\ntype Union@ with\n    static member Name@: int",
        "[<Shared.AO>]\ntype Union@ =\n    | First@\n    | Rest@\n    static member Name@ = 1",
    ),
    unlisted(
        "abbreviation that opens itself",
        "[<Shared.AO>]\ntype Class@ = Shared.Statics@",
        "[<Shared.AO>]\ntype Class@ = Shared.Statics@",
    ),
    unlisted(
        "type that opens itself, its static member in an augmentation, in the signature alone",
        "[<Shared.AO; Class>]\ntype Class@ =\n    new: unit -> Class@\ntype Class@ with\n    static member Name@: int",
        "[<Class>]\ntype Class@() =\n    static member Name@ = 1",
    ),
    unlisted(
        "type that opens itself by its augmentation's attribute, in the signature alone",
        "[<Class>]\ntype Class@ =\n    static member Rest@: int\n[<Shared.AO>]\ntype Class@ with\n    static member Name@: int",
        "[<Class>]\ntype Class@ =\n    static member Rest@ = 1\n    static member Name@ = 1",
    ),
    unlisted(
        "union that opens itself, its static member in an augmentation, in the signature alone",
        "[<Shared.AO>]\ntype Union@ =\n    | First@\n    | Rest@\ntype Union@ with\n    static member Name@: int",
        "type Union@ =\n    | First@\n    | Rest@\n    static member Name@ = 1",
    ),
    unlisted(
        "abbreviation that opens itself, in the signature alone",
        "[<Shared.AO>]\ntype Class@ = Shared.Statics@",
        "type Class@ = Shared.Statics@",
    ),
];

/// How the program opens the module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// `module Cell@`, and `open Cell@`.
    Module,
    /// `namespace Space@` with `module Cell@`, and `open Space@.Cell@`.
    ModuleInNamespace,
    /// `module Outer@` with `module Cell@` in it, and `open Outer@.Cell@`.
    ModuleInModule,
    /// `namespace Space@` with `[<AutoOpen>] module Cell@`, and `open Space@`.
    AutoOpenModule,
    /// The same, used in another file of `namespace Space@`, which opens it
    /// without an `open`.
    SameNamespace,
    /// [`Route::AutoOpenModule`] by another name of the attribute, which only
    /// the signature has.
    RenamedInSignature,
}

impl Route {
    /// The ones that need no other name of `[<AutoOpen>]`.
    const PLAIN: [Route; 5] = [
        Route::Module,
        Route::ModuleInNamespace,
        Route::ModuleInModule,
        Route::AutoOpenModule,
        Route::SameNamespace,
    ];
}

/// What had `Name@`, `Hidden@` and `Own@` before the `open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Earlier {
    /// Values, and a value `other@` too.
    Value,
    Case,
    /// Modules, each with a value `part@`.
    Module,
}

/// Which name a use is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    /// The signature may declare it.
    Declared,
    /// Only the source file does.
    Hidden,
    /// Neither does.
    Unmentioned,
}

/// Each use: its label, the line, the text in it to look at (its last
/// occurrence), and which name that is.
const USES: &[(&str, &str, &str, Of)] = &[
    ("declared", "let a = Name@", "Name@", Of::Declared),
    (
        "declared in a pattern",
        "let b v = match v with Name@ -> 1 | _ -> 0",
        "Name@",
        Of::Declared,
    ),
    (
        "declared before a dot",
        "let c = Name@.ToString ()",
        "Name@",
        Of::Declared,
    ),
    (
        "part of what was declared",
        "let m = Name@.part@",
        "Name@.part@",
        Of::Declared,
    ),
    ("hidden", "let d = Hidden@", "Hidden@", Of::Hidden),
    (
        "hidden in a pattern",
        "let e v = match v with Hidden@ -> 1 | _ -> 0",
        "Hidden@",
        Of::Hidden,
    ),
    ("unmentioned", "let f = Own@", "Own@", Of::Unmentioned),
    (
        "unmentioned in a pattern",
        "let g v = match v with Own@ -> 1 | _ -> 0",
        "Own@",
        Of::Unmentioned,
    ),
    ("Some", "let h = Some 1", "Some", Of::Unmentioned),
    (
        "Some in a pattern",
        "let i v = match v with Some _ -> 1 | _ -> 0",
        "Some",
        Of::Unmentioned,
    ),
    ("the pipe", "let j x = x |> ignore", "|>", Of::Unmentioned),
    ("id", "let k = id", "id", Of::Unmentioned),
    (
        "a parameter",
        "let l (other@: int) = other@",
        "other@",
        Of::Unmentioned,
    ),
];

struct Cell {
    index: usize,
    kind: &'static Kind,
    route: Route,
    /// The module is opened once before anything has the names, and again
    /// after. [`Route::SameNamespace`] has the first one anyway.
    twice: bool,
}

impl Cell {
    fn all(kinds: &'static [Kind], renamed: bool, twice: bool) -> Vec<Cell> {
        kinds
            .iter()
            .flat_map(|kind| {
                let renamed = renamed.then_some(Route::RenamedInSignature);
                let routes = Route::PLAIN.into_iter().chain(renamed);
                routes.map(move |route| (kind, route))
            })
            .enumerate()
            .map(|(index, (kind, route))| Cell {
                index,
                kind,
                route,
                twice,
            })
            .collect()
    }

    fn named(&self, text: &str) -> String {
        text.replace('@', &self.index.to_string())
    }

    /// The module with `body` in it.
    fn module(&self, body: &str, in_signature: bool) -> String {
        let (header, indent) = match self.route {
            Route::Module => ("module Cell@\n", ""),
            Route::ModuleInNamespace => ("namespace Space@\nmodule Cell@ =\n", "    "),
            Route::ModuleInModule => ("module Outer@\nmodule Cell@ =\n", "    "),
            Route::AutoOpenModule | Route::SameNamespace => {
                ("namespace Space@\n[<AutoOpen>]\nmodule Cell@ =\n", "    ")
            }
            Route::RenamedInSignature if in_signature => {
                ("namespace Space@\n[<Shared.AO>]\nmodule Cell@ =\n", "    ")
            }
            Route::RenamedInSignature => ("namespace Space@\nmodule Cell@ =\n", "    "),
        };
        let mut out = String::from(header);
        for line in body.lines() {
            out.push_str(indent);
            out.push_str(line);
            out.push('\n');
        }
        self.named(&out)
    }

    fn files(&self) -> [(String, String); 2] {
        // What the signature hides is a reason of its own for us to be careful
        // with the module, so one route does without.
        let hidden = match self.route {
            Route::ModuleInModule => "",
            _ => "let Hidden@ = \"hidden\"\ntype HiddenUnion@ = | Hidden@",
        };
        [
            (
                self.named("Cell@.fsi"),
                self.module(self.kind.signature, true),
            ),
            (
                self.named("Cell@.fs"),
                self.module(&format!("{}\n{hidden}", self.kind.source), false),
            ),
        ]
    }

    fn uses(&self, file: &mut FileBuilder, sites: &mut Vec<Site>, of: &mut Vec<(bool, Of)>) {
        let open = match self.route {
            Route::Module => "    open Cell@",
            Route::ModuleInNamespace => "    open Space@.Cell@",
            Route::ModuleInModule => "    open Outer@.Cell@",
            Route::AutoOpenModule | Route::SameNamespace | Route::RenamedInSignature => {
                "    open Space@"
            }
        };
        for earlier in [Earlier::Value, Earlier::Case, Earlier::Module] {
            file.line(&self.named(&format!("module Use@{earlier:?} =")));
            if self.twice && self.route != Route::SameNamespace {
                file.line(&self.named(open));
            }
            match earlier {
                Earlier::Value => {
                    for name in ["Name@", "Hidden@", "Own@", "other@"] {
                        file.line(&self.named(&format!("    let {name} = 1")));
                    }
                }
                Earlier::Case => {
                    file.line(&self.named("    type Before@ = | Name@ | Hidden@ | Own@"));
                }
                Earlier::Module => {
                    for name in ["Name@", "Hidden@", "Own@"] {
                        file.line(&self.named(&format!("    module {name} =")));
                        file.line(&self.named("        let part@ = 1"));
                    }
                }
            }
            if self.twice || self.route != Route::SameNamespace {
                file.line(&self.named(open));
            }
            for &(label, line, probe, which) in USES {
                file.probe(
                    &self.named(&format!("    {line}")),
                    &self.named(probe),
                    format!(
                        "{} / {:?}{} / {earlier:?} / {label}",
                        self.kind.label,
                        self.route,
                        if self.twice { ", again" } else { "" }
                    ),
                    sites,
                );
                let which = match self.kind.takes.contains(&probe) {
                    true => Of::Declared,
                    false => which,
                };
                of.push((self.kind.lists_its_names, which));
            }
        }
    }
}

/// Whose the name is that F# found.
fn whose(found: &NormalisedProjectUse) -> &'static str {
    let Some(decl) = &found.decl else {
        return "a library's";
    };
    let file = decl.file.file_name().unwrap_or_default().to_string_lossy();
    match file.starts_with("Cell") {
        true => "the module's",
        false if file == "Shared.fs" => "the shared file's",
        false => "the program's",
    }
}

/// The uses that we answer wrongly, those of a name that the signature doesn't
/// declare and that have no answer, and the others without one.
struct Outcome {
    wrong: Vec<String>,
    lost: Vec<String>,
    unanswered: Vec<String>,
}

#[test]
fn an_open_of_a_signatured_module_hides_only_what_it_declares() {
    check_open("signature_module_open_grid", false);
}

#[test]
fn a_second_open_of_a_signatured_module_hides_only_what_it_declares() {
    check_open("signature_module_open_again_grid", true);
}

fn check_open(manifest: &str, twice: bool) {
    let Outcome {
        wrong,
        lost,
        unanswered,
    } = outcome(manifest, KINDS, "", twice);
    assert!(
        wrong.is_empty() && lost.is_empty(),
        "{} wrong:\n{}\n{} uses of names that the signature doesn't declare have no answer:\n{}",
        wrong.len(),
        wrong.join("\n"),
        lost.len(),
        lost.join("\n")
    );
    check_manifest(
        manifest,
        &Manifest::from_entries(unanswered).expect("manifest entries"),
        &regenerate("signature_module_open_grid::"),
    );
}

/// A module of a signature that only holds an `[<AutoOpen>]` one, opened by its
/// path. Nothing but the signature says that it brings in a name.
#[test]
fn an_open_brings_in_the_names_of_a_module_in_the_module() {
    let mut files: Vec<(&str, String)> = vec![
        (
            "Outer.fsi",
            "module Outer\nmodule Middle =\n    [<AutoOpen>]\n    module Deep =\n        val taken: int -> int\n        \
             val ignore: int -> int\n"
                .to_string(),
        ),
        (
            "Outer.fs",
            "module Outer\nmodule Middle =\n    [<AutoOpen>]\n    module Deep =\n        let taken (x: int) = x\n        \
             let ignore (x: int) = x\n"
                .to_string(),
        ),
    ];
    let mut program = FileBuilder::new(files.len());
    let mut sites = Vec::new();
    program.line("module App");
    program.line("let taken (x: string) = x");
    program.line("let kept (x: string) = x");
    program.line("open Outer.Middle");
    for (i, name) in ["taken", "ignore", "kept"].iter().enumerate() {
        program.probe(
            &format!("let use{i} = {name}"),
            name,
            name.to_string(),
            &mut sites,
        );
    }
    files.push(("App.fs", program.text));
    let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let graded = grade_project_with_refs("signature_middle_module", &files, &sites, &[], &env, &[]);
    let whose_and_ours: Vec<(&str, &str, bool)> = graded
        .sites
        .iter()
        .map(|site| {
            let found = site.record_use.as_ref().expect("F# has an answer");
            let decl = found.decl.as_ref().expect("a declaration of the project");
            let theirs = match decl.file.ends_with("App.fs") {
                true => "the program's",
                false => "the module's",
            };
            // An answer has to be F#'s own declaration.
            let ours = match &site.ours {
                OurVerdict::Declined => false,
                OurVerdict::Committed(file, range) => {
                    assert_eq!(site.fcs, FcsVerdict::Resolved(*file, *range));
                    true
                }
                OurVerdict::Assembly(res) => panic!("{}: {res:?}", site.label),
            };
            (site.label.as_str(), theirs, ours)
        })
        .collect();
    assert_eq!(
        whose_and_ours,
        [
            ("taken", "the module's", false),
            ("ignore", "the module's", false),
            ("kept", "the program's", true),
        ]
    );
}

/// An active pattern is a function too, and an `open` brings that in by the
/// pattern's whole name.
#[test]
fn an_open_brings_in_an_active_patterns_function() {
    let files = [
        (
            "Patterns.fsi",
            "module Patterns\nval (|Test|_|): int -> unit option\nval ``|Quoted|_|``: int -> unit option\n",
        ),
        (
            "Patterns.fs",
            "module Patterns\nlet (|Test|_|) x = if x > 0 then Some () else None\n\
             let (|Quoted|_|) x = if x > 0 then Some () else None\n",
        ),
    ];
    let mut files: Vec<(&str, String)> = files.map(|(p, s)| (p, s.to_string())).into();
    let mut program = FileBuilder::new(files.len());
    let mut sites = Vec::new();
    program.line("module App");
    let names = ["``|Test|_|``", "``|Quoted|_|``", "``|Other|_|``"];
    for name in names {
        program.line(&format!(
            "let {name} (x: int) = if x > 1 then Some () else None"
        ));
    }
    program.line("open Patterns");
    for (i, name) in names.iter().enumerate() {
        program.probe(
            &format!("let use{i} = {name} 1"),
            name,
            name.to_string(),
            &mut sites,
        );
    }
    files.push(("App.fs", program.text));
    let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let graded =
        grade_project_with_refs("signature_pattern_function", &files, &sites, &[], &env, &[]);
    let answers: Vec<(&str, Option<&'static str>, bool)> = graded
        .sites
        .iter()
        .map(|site| {
            let theirs = site.record_use.as_ref().map(|found| {
                let decl = found.decl.as_ref().expect("a declaration of the project");
                match decl.file.ends_with("App.fs") {
                    true => "the program's",
                    false => "the module's",
                }
            });
            let ours = match &site.ours {
                OurVerdict::Declined => false,
                OurVerdict::Committed(file, range) => {
                    assert_eq!(site.record, Some((*file, *range)), "{}", site.label);
                    true
                }
                OurVerdict::Assembly(res) => panic!("{}: {res:?}", site.label),
            };
            (site.label.as_str(), theirs, ours)
        })
        .collect();
    assert_eq!(
        answers,
        [
            ("``|Test|_|``", Some("the module's"), false),
            ("``|Quoted|_|``", Some("the module's"), true),
            ("``|Other|_|``", Some("the program's"), true),
        ]
    );
}

/// What a signature declares keeps its answer after the `open` that brings it in,
/// however the namespace is opened.
#[test]
fn a_signatures_own_values_and_cases_are_answered() {
    let library = [
        (
            "Library.fsi",
            "namespace Space\n[<AutoOpen>]\nmodule Library =\n    type Class =\n        static member Shared: int\n    \
             module Inner =\n        val value: int\n    type Union =\n        | First\n        | Second\n    \
             val direct: int\n",
        ),
        (
            "Library.fs",
            "namespace Space\n[<AutoOpen>]\nmodule Library =\n    type Class() =\n        static member Shared = 1\n    \
             module Inner =\n        let value = 1\n    type Union =\n        | First\n        | Second\n    \
             let direct = 1\n",
        ),
    ];
    let mut files: Vec<(&str, String)> = library.map(|(p, s)| (p, s.to_string())).into();
    let mut sites = Vec::new();
    for (path, header) in [
        ("App.fs", "module App\nopen Space\n"),
        (
            "Same.fs",
            "namespace Space\nmodule Same =\n    let unrelated = 1\n",
        ),
        (
            "Again.fs",
            "namespace Space\nmodule Again =\n    open Space\n",
        ),
    ] {
        let mut program = FileBuilder::new(files.len());
        let indent = if path == "App.fs" { "" } else { "    " };
        header.lines().for_each(|line| program.line(line));
        for (i, use_) in [
            "Class.Shared",
            "Inner.value",
            "Union.First",
            "First",
            "direct",
            "Class",
        ]
        .iter()
        .enumerate()
        {
            let line = match *use_ {
                "Class" => format!("{indent}let use{i} (x: Class) = x"),
                _ => format!("{indent}let use{i} = {use_}"),
            };
            program.probe(&line, use_, format!("{path}: {use_}"), &mut sites);
        }
        files.push((path, program.text));
    }
    let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let graded = grade_project_with_refs("signature_path_starts", &files, &sites, &[], &env, &[]);
    let answered: Vec<&str> = graded
        .sites
        .iter()
        .filter(|site| match &site.ours {
            OurVerdict::Declined => false,
            OurVerdict::Committed(file, range) => {
                assert_eq!(site.record, Some((*file, *range)), "{}", site.label);
                true
            }
            OurVerdict::Assembly(res) => panic!("{}: {res:?}", site.label),
        })
        .map(|site| site.label.as_str())
        .collect();
    // A path through a module or type with a signature has no answer (#1981).
    assert_eq!(
        answered,
        [
            "App.fs: First",
            "App.fs: direct",
            "Same.fs: First",
            "Same.fs: direct",
            "Again.fs: First",
            "Again.fs: direct",
        ]
    );
}

#[test]
fn an_open_is_right_where_auto_open_has_another_name() {
    for twice in [false, true] {
        let Outcome { wrong, .. } = outcome(
            "signature_module_open_grid_renamed",
            RENAMED_ATTRIBUTE_KINDS,
            "type AO = Microsoft.FSharp.Core.AutoOpenAttribute\n\
             type RequireQualifiedAccessAttribute = Microsoft.FSharp.Core.AutoOpenAttribute\n",
            twice,
        );
        assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
    }
}

/// Compare every use of `kinds` with F#, in a project whose first file starts
/// with `declarations`.
fn outcome(tag: &str, kinds: &'static [Kind], declarations: &str, twice: bool) -> Outcome {
    let cells = Cell::all(kinds, !declarations.is_empty(), twice);
    // What some of the signatures name. A `Statics@` has the program's `Own@`.
    let mut shared = format!("module Shared\n{declarations}");
    for cell in &cells {
        shared.push_str(&cell.named(
            "type Union@ =\n    | Own@\n    | Rest@\n\
             type Statics@ =\n    static member Own@ = \"borrowed\"\n",
        ));
    }
    let mut files = vec![("Shared.fs".to_string(), shared)];
    files.extend(cells.iter().flat_map(Cell::files));
    let (mut sites, mut of) = (Vec::new(), Vec::new());
    let (inside, outside): (Vec<&Cell>, Vec<&Cell>) = cells
        .iter()
        .partition(|cell| cell.route == Route::SameNamespace);
    for cell in inside {
        let mut program = FileBuilder::new(files.len());
        program.line(&cell.named("namespace Space@"));
        cell.uses(&mut program, &mut sites, &mut of);
        files.push((cell.named("Use@.fs"), program.text));
    }
    let mut program = FileBuilder::new(files.len());
    program.line("module App");
    for cell in outside {
        cell.uses(&mut program, &mut sites, &mut of);
    }
    files.push(("App.fs".to_string(), program.text));

    let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let files: Vec<(&str, String)> = files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
    let graded = grade_project_with_refs(tag, &files, &sites, &[], &env, &[]);
    assert!(
        graded.completeness_failures.is_empty(),
        "{}",
        graded.completeness_failures.join("\n")
    );

    let (mut wrong, mut lost, mut unanswered) = (Vec::new(), Vec::new(), Vec::new());
    let mut answered = 0;
    for ((site, at), (lists_its_names, which)) in graded.sites.iter().zip(&sites).zip(of) {
        let theirs = site.record_use.as_ref();
        let right = match &site.ours {
            OurVerdict::Declined => {
                // F# reads the name as a new one in a pattern, or not at all.
                if theirs.is_none_or(|u| u.is_from_definition) {
                    continue;
                }
                let line = format!("{} | {}", site.label, theirs.map_or("-", whose));
                if lists_its_names && which != Of::Declared {
                    lost.push(line);
                } else {
                    unanswered.push(line);
                }
                continue;
            }
            OurVerdict::Committed(file, range) => {
                !matches!(site.fcs, FcsVerdict::Inaccessible)
                    && site.record == Some((*file, *range))
            }
            OurVerdict::Assembly(res) => {
                theirs.is_some_and(|u| {
                    // F# shows an operator, and our name is the compiled one.
                    let mut u = u.clone();
                    u.full_name = u.full_name.map(|n| n.replace("(|>)", "op_PipeRight"));
                    agrees(&env, &graded.proj, &graded.paths, at.file, *res, &u)
                })
            }
        };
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
        "{} uses: {answered} answered, {} wrong, {} lost, {} others without our answer",
        graded.sites.len(),
        wrong.len(),
        lost.len(),
        unanswered.len()
    );
    Outcome {
        wrong,
        lost,
        unanswered,
    }
}
