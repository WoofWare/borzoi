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
//! - how the program opens the module ([`Route`]);
//! - what had the names before the `open` ([`Earlier`]);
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
    unlisted(
        "type that opens itself",
        "[<AutoOpen; Class>]\ntype Class@ =\n    static member Name@: int",
        "[<AutoOpen; Class>]\ntype Class@ =\n    static member Name@ = 1",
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
        "abbreviation that opens itself",
        "[<Shared.AO>]\ntype Class@ = Shared.Statics@",
        "[<Shared.AO>]\ntype Class@ = Shared.Statics@",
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
    /// `namespace Space@` with `[<AutoOpen>] module Cell@`, and `open Space@`.
    AutoOpenModule,
    /// The same, used in another file of `namespace Space@`, which needs no
    /// `open`.
    SameNamespace,
}

impl Route {
    const ALL: [Route; 4] = [
        Route::Module,
        Route::ModuleInNamespace,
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
}

impl Cell {
    fn all(kinds: &'static [Kind]) -> Vec<Cell> {
        kinds
            .iter()
            .flat_map(|kind| Route::ALL.map(|route| (kind, route)))
            .enumerate()
            .map(|(index, (kind, route))| Cell { index, kind, route })
            .collect()
    }

    fn named(&self, text: &str) -> String {
        text.replace('@', &self.index.to_string())
    }

    /// The module with `body` in it.
    fn module(&self, body: &str) -> String {
        let (header, indent) = match self.route {
            Route::Module => ("module Cell@\n", ""),
            Route::ModuleInNamespace => ("namespace Space@\nmodule Cell@ =\n", "    "),
            Route::AutoOpenModule | Route::SameNamespace => {
                ("namespace Space@\n[<AutoOpen>]\nmodule Cell@ =\n", "    ")
            }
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
        let hidden = "let Hidden@ = \"hidden\"\ntype HiddenUnion@ = | Hidden@";
        [
            (self.named("Cell@.fsi"), self.module(self.kind.signature)),
            (
                self.named("Cell@.fs"),
                self.module(&format!("{}\n{hidden}", self.kind.source)),
            ),
        ]
    }

    fn uses(&self, file: &mut FileBuilder, sites: &mut Vec<Site>, of: &mut Vec<(bool, Of)>) {
        for earlier in [Earlier::Value, Earlier::Case, Earlier::Module] {
            file.line(&self.named(&format!("module Use@{earlier:?} =")));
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
            match self.route {
                Route::Module => file.line(&self.named("    open Cell@")),
                Route::ModuleInNamespace => file.line(&self.named("    open Space@.Cell@")),
                Route::AutoOpenModule => file.line(&self.named("    open Space@")),
                Route::SameNamespace => {}
            }
            for &(label, line, probe, which) in USES {
                file.probe(
                    &self.named(&format!("    {line}")),
                    &self.named(probe),
                    format!(
                        "{} / {:?} / {earlier:?} / {label}",
                        self.kind.label, self.route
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
    let Outcome {
        wrong,
        lost,
        unanswered,
    } = outcome("signature_module_open_grid", KINDS, "");
    assert!(
        wrong.is_empty() && lost.is_empty(),
        "{} wrong:\n{}\n{} uses of names that the signature doesn't declare have no answer:\n{}",
        wrong.len(),
        wrong.join("\n"),
        lost.len(),
        lost.join("\n")
    );
    check_manifest(
        "signature_module_open_grid",
        &Manifest::from_entries(unanswered).expect("manifest entries"),
        &regenerate("signature_module_open_grid::"),
    );
}

#[test]
fn an_open_is_right_where_auto_open_has_another_name() {
    let Outcome { wrong, .. } = outcome(
        "signature_module_open_grid_renamed",
        RENAMED_ATTRIBUTE_KINDS,
        "type AO = Microsoft.FSharp.Core.AutoOpenAttribute\n",
    );
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
}

/// Compare every use of `kinds` with F#, in a project whose first file starts
/// with `declarations`.
fn outcome(tag: &str, kinds: &'static [Kind], declarations: &str) -> Outcome {
    let cells = Cell::all(kinds);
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
