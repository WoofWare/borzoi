//! The programs of the unread-reference table: each a kind of name declared
//! somewhere relative to an `open Ns` that could rebind it, and used one
//! way. The library's `unread_reference` test resolves them against a
//! synthetic assembly declaring `Ns` and without it.
//!
//! What `Ns` must declare for every row to have a rebinding: a value
//! `limit`, a function `twice` and active patterns `|Even|_|` and `|Foo|_|`
//! in an `[<AutoOpen>]` module; a class `Widget` with a static `Make`; a
//! module `Helpers` with a value `go`; a union `Shape` with cases `Foo of
//! int` and `Bar`; an exception `Boom of int`; a module `Shapes` holding a
//! class `Sq` with a static `Side`; and a class `Statics` with statics
//! `limit`, `twice` and `Make`, for `open type`.

use borzoi_cst::syntax::{TextRange, TextSize};

/// One kind of name: how the file declares it, at module level, and the
/// ways of using it, each a module-level `let` holding one `«label:name»`
/// probe (see [`Program::of`]). A qualified name is probed over its whole
/// path, where the resolver records it.
struct Kind {
    id: &'static str,
    /// Whether the declaration may sit directly in a namespace.
    namespace_legal: bool,
    decl: &'static str,
    uses: &'static [(&'static str, &'static str)],
}

/// Every kind of name #1000 names, with each use legal F# for it.
const KINDS: &[Kind] = &[
    Kind {
        id: "value",
        namespace_legal: false,
        decl: "let limit = 2",
        uses: &[
            ("bare", "let probe = «use:limit»"),
            ("dotted_head", "let probe = «use:limit».CompareTo 1"),
        ],
    },
    Kind {
        id: "function",
        namespace_legal: false,
        decl: "let twice x = x * 2",
        uses: &[
            ("bare", "let probe = «use:twice»"),
            ("applied", "let probe = «use:twice» 3"),
        ],
    },
    Kind {
        id: "class",
        namespace_legal: true,
        decl: "type Widget() =\n    static member Make() = 3",
        uses: &[
            ("dotted_head", "let probe = «use:Widget».Make()"),
            ("applied", "let probe = «use:Widget»()"),
            ("annotation", "let probe (w: «use:Widget») = w"),
        ],
    },
    Kind {
        id: "module",
        namespace_legal: true,
        decl: "module Helpers =\n    let go = 1",
        uses: &[("dotted_head", "let probe = «use:Helpers.go»")],
    },
    Kind {
        id: "exception",
        namespace_legal: true,
        decl: "exception Boom of int",
        uses: &[
            ("bare", "let probe = «use:Boom»"),
            ("applied", "let probe = «use:Boom» 1"),
            (
                "applied_pattern",
                "let probe e =\n    match e with\n    | «use:Boom» n -> n\n    | _ -> 0",
            ),
        ],
    },
    Kind {
        id: "union_case",
        namespace_legal: true,
        decl: "type Shape =\n    | Foo of int\n    | Bar",
        uses: &[
            ("bare", "let probe = «use:Bar»"),
            ("applied", "let probe = «use:Foo» 1"),
            (
                "nullary_pattern",
                "let probe v =\n    match v with\n    | «use:Bar» -> 0\n    | _ -> 1",
            ),
            (
                "applied_pattern",
                "let probe v =\n    match v with\n    | «use:Foo» n -> n\n    | _ -> 0",
            ),
        ],
    },
    Kind {
        id: "qualified_union_case",
        namespace_legal: true,
        decl: "type Shape =\n    | Foo of int\n    | Bar",
        uses: &[
            ("applied", "let probe = «use:Shape.Foo» 1"),
            ("dotted_head", "let probe = «use:Shape».Bar"),
            (
                "nullary_pattern",
                "let probe v =\n    match v with\n    | «use:Shape.Bar» -> 0\n    | _ -> 1",
            ),
            (
                "applied_pattern",
                "let probe v =\n    match v with\n    | «use:Shape.Foo» n -> n\n    | _ -> 0",
            ),
        ],
    },
    Kind {
        id: "active_pattern",
        namespace_legal: false,
        decl: "let (|Even|_|) x = if x % 2 = 0 then Some () else None",
        uses: &[(
            "nullary_pattern",
            "let probe v =\n    match v with\n    | «use:Even» -> 0\n    | _ -> 1",
        )],
    },
    Kind {
        id: "nested_type",
        namespace_legal: true,
        decl: "module Shapes =\n    type Sq() =\n        static member Side = 1",
        uses: &[
            ("dotted_head", "let probe = Shapes.«use:Sq».Side"),
            ("annotation", "let probe (s: «use:Shapes.Sq») = s"),
        ],
    },
];

/// Where a [`Kind`]'s declaration sits relative to the `open` that could
/// rebind it.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// Before `open Ns`, the use after both.
    BeforeOpen,
    /// After `open Ns`.
    AfterOpen,
    /// With no `open` at all.
    NoOpen,
    /// Before a nested module that opens `Ns`, the use inside it.
    NestedOpenUseInside,
    /// The same, the use after the nested module closes.
    NestedOpenUseAfter,
    /// Before `open type Ns.Statics`.
    BeforeOpenType,
    /// In an earlier `namespace global` block that opens `Ns` after it.
    GlobalBlock,
    /// In an earlier file the use file opens, before `open Ns`.
    EarlierFileWithOpen,
    /// In an earlier file the use file opens, with no `open Ns`.
    EarlierFileNoOpen,
}

const PLACES: &[Place] = &[
    Place::BeforeOpen,
    Place::AfterOpen,
    Place::NoOpen,
    Place::NestedOpenUseInside,
    Place::NestedOpenUseAfter,
    Place::BeforeOpenType,
    Place::GlobalBlock,
    Place::EarlierFileWithOpen,
    Place::EarlierFileNoOpen,
];

fn indent(text: &str, by: &str) -> String {
    text.lines()
        .map(|l| format!("{by}{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Place {
    fn id(self) -> &'static str {
        match self {
            Place::BeforeOpen => "before_open",
            Place::AfterOpen => "after_open",
            Place::NoOpen => "no_open",
            Place::NestedOpenUseInside => "nested_open_use_inside",
            Place::NestedOpenUseAfter => "nested_open_use_after",
            Place::BeforeOpenType => "before_open_type",
            Place::GlobalBlock => "global_block",
            Place::EarlierFileWithOpen => "earlier_file_with_open",
            Place::EarlierFileNoOpen => "earlier_file_no_open",
        }
    }

    /// The files of the program declaring `kind` here and using it by `used`,
    /// in Compile order, with their probe markers still in.
    fn files(self, kind: &Kind, used: &str) -> Vec<String> {
        let decl = kind.decl;
        match self {
            Place::BeforeOpen => vec![format!("module P\n{decl}\nopen Ns\n{used}\n")],
            Place::AfterOpen => vec![format!("module P\nopen Ns\n{decl}\n{used}\n")],
            Place::NoOpen => vec![format!("module P\n{decl}\n{used}\n")],
            Place::NestedOpenUseInside => vec![format!(
                "module P\n{decl}\nmodule Inner =\n    open Ns\n{}\n",
                indent(used, "    ")
            )],
            Place::NestedOpenUseAfter => vec![format!(
                "module P\n{decl}\nmodule Inner =\n    open Ns\n    let inner = 0\n{used}\n"
            )],
            Place::BeforeOpenType => {
                vec![format!("module P\n{decl}\nopen type Ns.Statics\n{used}\n")]
            }
            Place::GlobalBlock => {
                let decl = if kind.namespace_legal {
                    decl.to_string()
                } else {
                    format!("[<AutoOpen>]\nmodule Decls =\n{}", indent(decl, "    "))
                };
                vec![format!(
                    "namespace global\n{decl}\nopen Ns\nnamespace Q\nmodule Use =\n{}\n",
                    indent(used, "    ")
                )]
            }
            Place::EarlierFileWithOpen => vec![
                format!("module A\n{decl}\n"),
                format!("module B\nopen A\nopen Ns\n{used}\n"),
            ],
            Place::EarlierFileNoOpen => vec![
                format!("module A\n{decl}\n"),
                format!("module B\nopen A\n{used}\n"),
            ],
        }
    }
}

/// What to compare at a marked position in a program.
#[derive(Clone, Copy, Debug)]
pub enum ProbeKind {
    /// How a reference written `«label:name»` resolves.
    Use,
    /// Whether the resolver records a definition for a pattern written
    /// `‹label:name›`.
    Binder,
}

/// One position to check in a generated program.
pub struct Probe {
    /// Name of this check within the program.
    pub label: String,
    /// File index in compilation order.
    pub file: usize,
    /// Range in the source after removing the markers.
    pub range: TextRange,
    /// Which result to compare at this range.
    pub kind: ProbeKind,
}

/// A test program and the positions at which to compare results.
pub struct Program {
    /// Identifier for the combination of declaration, position and use, or
    /// `extra/<name>` for a hand-written example.
    pub id: String,
    /// Source files in compilation order, with markers removed.
    pub files: Vec<String>,
    /// Checks to make in these files.
    pub probes: Vec<Probe>,
}

impl Program {
    /// `files` with each `«label:name»` and `‹label:name›` replaced by `name`
    /// and recorded as a probe.
    fn of(id: String, files: Vec<String>) -> Program {
        let mut probes = Vec::new();
        let files = files
            .into_iter()
            .enumerate()
            .map(|(file, marked)| {
                let mut out = String::new();
                let mut rest = marked.as_str();
                while let Some(open) = rest.find(['«', '‹']) {
                    out.push_str(&rest[..open]);
                    let opener = rest[open..].chars().next().expect("an opener");
                    let (closer, kind) = if opener == '«' {
                        ('»', ProbeKind::Use)
                    } else {
                        ('›', ProbeKind::Binder)
                    };
                    let body_start = open + opener.len_utf8();
                    let close =
                        rest[body_start..].find(closer).expect("a closed probe") + body_start;
                    let (label, name) =
                        rest[body_start..close].split_once(':').expect("label:name");
                    let start = TextSize::try_from(out.len()).expect("a short program");
                    out.push_str(name);
                    let end = TextSize::try_from(out.len()).expect("a short program");
                    probes.push(Probe {
                        label: label.to_string(),
                        file,
                        range: TextRange::new(start, end),
                        kind,
                    });
                    rest = &rest[close + closer.len_utf8()..];
                }
                out.push_str(rest);
                out
            })
            .collect();
        Program { id, files, probes }
    }
}

/// Rows beyond the grid: applied pattern heads whose arguments may or may
/// not be binders, the parameter of the file's own active pattern under a
/// head an `open` withdraws, a nullary pattern head that may or may not be a
/// binder, attributes (before an `open`, and after a `namespace global`
/// block's), and names an `open` of the file's own module brings in.
fn extra_rows() -> Vec<Program> {
    let applied =
        "let probe v =\n    match v with\n    | «head:Foo» ‹binder:x› -> «body:x»\n    | _ -> 0";
    [
        (
            "applied_case_before_open",
            format!("module P\ntype Shape =\n    | Foo of int\n    | Bar\nopen Ns\n{applied}\n"),
        ),
        (
            "applied_active_pattern_before_open",
            format!("module P\nlet (|Foo|_|) x = Some x\nopen Ns\n{applied}\n"),
        ),
        (
            "applied_undeclared_head_after_open",
            format!("module P\nopen Ns\n{applied}\n"),
        ),
        (
            "applied_undeclared_head_no_open",
            format!("module P\n{applied}\n"),
        ),
        // `Ns` declares no `Near`, so the file's own takes its argument and
        // the names under it mean what they do with every reference read.
        (
            "own_parameter_deconstruction",
            "module P\nlet (|Near|_|) x v = if v = x then Some () else None\nopen Ns\nlet x = 3\nlet («head:Near» «argument:x») = 3\nlet probe = «after:x»\n"
                .to_string(),
        ),
        (
            "own_parameter_applied",
            "module P\nlet (|Near|_|) x v = if v = x then Some () else None\nopen Ns\ntype U =\n    | A of int\nlet A x = x + 1\nlet probe v =\n    match v with\n    | «head:Near» («argument:A» 1) -> 1\n    | _ -> 0\n"
                .to_string(),
        ),
        (
            "own_parameter_or_pattern",
            "module P\nlet (|Near|_|) x v = if v = x then Some () else None\nopen Ns\nlet probe x v =\n    match v with\n    | (0, x) | («head:Near» «argument:x», x) -> «body:x»\n    | _ -> 0\n"
                .to_string(),
        ),
        (
            "nullary_case_before_open",
            "module P\ntype Shape =\n    | Foo of int\n    | Bar\nopen Ns\nlet probe v =\n    match v with\n    | ‹head:Bar› -> 0\n    | _ -> 1\n"
                .to_string(),
        ),
        (
            "attribute_before_open",
            "module P\ntype MyAttribute() =\n    inherit System.Attribute()\nopen Ns\n[<«use:My»>]\nlet probe = 1\n"
                .to_string(),
        ),
        (
            "attribute_after_global_block_open",
            "namespace global\ntype MyAttribute() =\n    inherit System.Attribute()\nopen Ns\nnamespace global\n[<«use:My»>]\ntype T() =\n    member _.F() = 1\n"
                .to_string(),
        ),
        (
            "own_module_opened",
            "module P\nmodule M =\n    let limit = 2\nopen M\nlet probe = «use:limit»\n"
                .to_string(),
        ),
        (
            "own_module_opened_after_open_ns",
            "module P\nmodule M =\n    let limit = 2\nopen Ns\nopen M\nlet probe = «use:limit»\n"
                .to_string(),
        ),
    ]
    .into_iter()
    .map(|(id, text)| Program::of(format!("extra/{id}"), vec![text]))
    .collect()
}

/// Generate the programs used to check the effect of an unreadable reference.
pub fn programs() -> Vec<Program> {
    let mut rows = Vec::new();
    for kind in KINDS {
        for &(use_id, used) in kind.uses {
            for &place in PLACES {
                rows.push(Program::of(
                    format!("{}/{}/{use_id}", kind.id, place.id()),
                    place.files(kind, used),
                ));
            }
        }
    }
    rows.extend(extra_rows());
    rows
}
