//! The **opened-module contest grid** (#1981): what two scopes of a referenced
//! library hold under one name, in a file that opens a project module.
//!
//! Past such an `open` the walk answers a library's name only where nothing
//! else in scope could be what F# reads. `opened_module_head_grid` asks that of
//! what the *project* declares. This grid asks it of the library: every
//! [`Shape`] of thing a namespace can hold under the head `Hd`, with every way
//! that thing can hold, or lack, the leaf `Lf`, beside each of the [`RIVALS`] in
//! another scope, on either side of it. A shape is a namespace of the library's
//! own, so the library holds each once and a pair is a nested module of the
//! probe file that opens two. A module or a namespace that holds two things
//! called `Lf` ([`HELD_TOGETHER`]) is beside an empty scope alone.
//!
//! What a library has open in every file ([`Everywhere`]) is a scope too. That
//! holds its shapes under names of their own, beside each of the rivals.
//!
//! Two properties, over every pair and every probe:
//!
//! - **sound**: whatever we commit to is what FCS binds there;
//! - **transparent**: where only one of the two scopes holds anything, a name
//!   answers as it does in the same file without the project module's `open`.
//!
//! Some shapes are not public ([`INTERNAL`]). Half of the probes are in a project
//! the library makes its friend ([`First::file_name`]), so FCS reads those there.
//!
//! The first property holds too where the reader makes out only part of the
//! library ([`Reading`]), which FCS reads whole. That is asked where what the
//! library has open in every file is beside the file's own namespace.
//!
//! The library is F#'s, which has no protected members, so those are asked about
//! by themselves ([`a_protected_member_withholds_its_namesake`]).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::{
    FileUses, NormalisedProjectUse, ensure_assembly_fixture_built, ensure_fsharp_core_dll,
    ensure_opened_module_rival_built, ensure_system_runtime_dll, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::infer_assembly_extension_grid::DroppingView;
use crate::opened_module_head_grid::{commits, fold, names, rival_library};
use crate::unmodelled_contributor_grid::{env_of, render_fcs};
use borzoi_assembly::{Ecma335Assembly, Entity};
use borzoi_cst::syntax::TextRange;
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject};

/// What a module or a namespace called `Hd` holds.
const HELD: &[(&str, &str)] = &[
    ("Nothing", "type Unrelated() = class end\n"),
    ("Literal", "[<Literal>]\nlet Lf = 1\n"),
    ("Value", "let Lf = {| Th = 1 |}\n"),
    ("Private", "let private Lf = 1\n"),
    ("Class", "type Lf() =\n    static member Th = 1\n"),
    (
        "InternalClass",
        "type internal Lf() =\n    static member Th = 1\n",
    ),
    ("Generic", "type Lf<'a>() =\n    static member Th = 1\n"),
    ("Record", "type Lf = { Th : int }\n"),
    ("Enum", "type Lf =\n    | Th = 1\n    | Spare = 2\n"),
    ("UnionType", "type Lf =\n    | Th\n    | Spare\n"),
    (
        "UnionTypeWithFields",
        "type Lf =\n    | Th of int\n    | Spare of int\n",
    ),
    ("Abbreviation", "type Lf = System.DateTime\n"),
    (
        "Case",
        "type Cases =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
    ),
    (
        "QualifiedCase",
        "[<RequireQualifiedAccess>]\ntype Cases =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
    ),
    ("Exception", "exception Lf of int\n"),
    (
        "Module",
        "module Lf =\n    [<Literal>]\n    let Th = 1\n    type Th() = class end\n",
    ),
    ("ModuleWithoutThird", "module Lf =\n    let Unrelated = 1\n"),
    (
        "TypeBesideModule",
        "type Lf() = class end\n\nmodule Lf =\n    [<Literal>]\n    let Th = 1\n    type Th() = class end\n",
    ),
    (
        "StaticBesideModule",
        "type Lf() =\n    static member Th = 1\n\nmodule Lf =\n    let Th = 1\n    type Th() = class end\n",
    ),
    (
        "GenericBesideModule",
        "type Lf<'a>() =\n    static member Th = 1\n\nmodule Lf =\n    let Th = 1\n    type Th() = class end\n",
    ),
    (
        "AutoOpenValue",
        "[<AutoOpen>]\nmodule Auto =\n    let Lf = 1\n",
    ),
    (
        "AutoOpenClass",
        "[<AutoOpen>]\nmodule Auto =\n    type Lf() =\n        static member Th = 1\n",
    ),
    (
        "ActivePattern",
        "let (|Lf|_|) (x : int) = if x > 2 then Some x else None\n",
    ),
    (
        "PrivateCase",
        "type Cases =\n    private\n    | Lf\n    | Spare\n",
    ),
];

/// Two things called `Lf` in one module or namespace, and whether a namespace
/// can hold them. Each is asked for in both orders, which decides between some.
const HELD_TOGETHER: &[(&str, &str, bool)] = &[
    (
        "Case",
        "type Cases =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
        true,
    ),
    (
        "QualifiedCase",
        "[<RequireQualifiedAccess>]\ntype RqaCases =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
        true,
    ),
    (
        "UnaugmentedCase",
        "[<DefaultAugmentation(false)>]\ntype PlainCases =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
        true,
    ),
    ("Class", "type Lf() =\n    static member Th = 1\n", true),
    (
        "Module",
        "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\nmodule Lf =\n    let Th = 1\n    type Th() = class end\n",
        true,
    ),
    ("Value", "let Lf = {| Th = 1 |}\n", false),
    (
        "InternalCase",
        "type internal HiddenCases =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
        true,
    ),
    (
        "InternalUnaugmentedCase",
        "[<DefaultAugmentation(false)>]\ntype internal PlainHidden =\n    | Lf\n    | Spare of int\n    member _.Th = 1\n",
        true,
    ),
    (
        "PrivateCase",
        "type PrivateCases =\n    private\n    | Lf\n    | Spare\n",
        true,
    ),
    (
        "InternalClass",
        "type internal Lf() =\n    static member Th = 1\n",
        true,
    ),
    (
        "InternalModule",
        "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\nmodule internal Lf =\n    let Th = 1\n    type Th() = class end\n",
        true,
    ),
    ("InternalValue", "let internal Lf = {| Th = 1 |}\n", false),
];

/// The contents of [`HELD`] a namespace cannot hold: it has no values.
const VALUES: &[&str] = &["Literal", "Value", "Private", "ActivePattern"];

/// A type called `Hd`.
const TYPES: &[(&str, &str)] = &[
    ("Class", "type Hd() = class end\n"),
    (
        "StaticProperty",
        "type Hd() =\n    static member Lf = {| Th = 1 |}\n",
    ),
    (
        "StaticMethods",
        "type Hd() =\n    static member Lf (x : int) = x\n    static member Lf (x : string) = x\n",
    ),
    ("Instance", "type Hd() =\n    member _.Lf = 1\n"),
    (
        "Inherited",
        "type BaseOfHd() =\n    static member Lf = 1\n\ntype Hd() =\n    inherit BaseOfHd()\n",
    ),
    (
        "InheritedFromGeneric",
        "type BaseOfHd<'a>() =\n    static member Lf = 1\n\ntype Hd() =\n    inherit BaseOfHd<int>()\n",
    ),
    (
        "Union",
        "type Hd =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
    ),
    (
        "QualifiedUnion",
        "[<RequireQualifiedAccess>]\ntype Hd =\n    | Lf\n    | Spare\n    member _.Th = 1\n",
    ),
    (
        "UnionWithFields",
        "type Hd =\n    | Lf of int\n    | Spare of int\n    member _.Th = 1\n",
    ),
    ("UnionWithoutLeaf", "type Hd =\n    | Spare\n    | Spare2\n"),
    (
        "PrivateUnion",
        "type Hd =\n    private\n    | Lf\n    | Spare\n",
    ),
    (
        "UnaugmentedUnion",
        "[<DefaultAugmentation(false)>]\ntype Hd =\n    | Lf\n    | Spare of int\n",
    ),
    (
        "AbbreviatedWithoutLeaf",
        "type TargetOfHd() = class end\n\ntype Hd = TargetOfHd\n",
    ),
    ("Record", "type Hd =\n    { Lf : int }\n"),
    (
        "RecordStatic",
        "type Hd =\n    { InHd : int }\n    static member Lf = 1\n",
    ),
    ("Enum", "type Hd =\n    | Lf = 1\n    | Spare = 2\n"),
    (
        "Struct",
        "[<Struct>]\ntype Hd =\n    val InHd : int\n    static member Lf = 1\n",
    ),
    ("Interface", "type Hd =\n    abstract Lf : int\n"),
    ("Delegate", "type Hd = delegate of int -> int\n"),
    (
        "AbbreviatedClass",
        "type TargetOfHd() =\n    static member Lf = 1\n\ntype Hd = TargetOfHd\n",
    ),
    (
        "AbbreviatedGeneric",
        "type TargetOfHd<'a>() =\n    static member Lf = 1\n\ntype Hd = TargetOfHd<int>\n",
    ),
    (
        "AbbreviatedUnion",
        "type TargetOfHd =\n    | Lf\n    | Spare\n\ntype Hd = TargetOfHd\n",
    ),
    ("Exception", "exception Hd of int\n"),
    ("Measure", "[<Measure>]\ntype Hd\n"),
    ("Generic", "type Hd<'a>() = class end\n"),
    (
        "GenericStatic",
        "type Hd<'a>() =\n    static member Lf = 1\n",
    ),
    (
        "Arities",
        "type Hd() = class end\n\ntype Hd<'a>() =\n    static member Lf = 1\n",
    ),
];

/// What a namespace called `Lf` in one called `Hd` holds.
const FURTHER_DOWN: &[(&str, &str)] = &[
    ("Class", "type Th() = class end\n"),
    ("Case", "type Cases =\n    | Th\n    | Spare\n"),
];

/// The types that stand beside a module of their name: one that lacks the leaf,
/// and three that hold it. F# lets no namespace share a type's name in one
/// assembly.
const BESIDE: &[&str] = &["Class", "StaticProperty", "Union", "GenericStatic"];

/// The contents of the module beside a type.
const HELD_BESIDE: &[&str] = &["Nothing", "Literal", "Class", "Case", "Module"];

/// What puts `Hd` into scope as something other than a type or a module.
const NAMES: &[(&str, &str)] = &[
    (
        "Case",
        "type Cases =\n    | Hd\n    | Spare\n    member _.Lf = {| Th = 1 |}\n",
    ),
    (
        "PrivateCase",
        "type Cases =\n    private\n    | Hd\n    | Spare\n",
    ),
    (
        "AutoOpenValue",
        "[<AutoOpen>]\nmodule Auto =\n    let Hd = {| Lf = {| Th = 1 |} |}\n",
    ),
    (
        "AutoOpenClass",
        "[<AutoOpen>]\nmodule Auto =\n    type Hd() =\n        static member Lf = 1\n",
    ),
    (
        "AutoOpenModule",
        "[<AutoOpen>]\nmodule Auto =\n    module Hd =\n        let Lf = 1\n        type Lf() = class end\n",
    ),
    (
        "AutoOpenCase",
        "[<AutoOpen>]\nmodule Auto =\n    type Cases =\n        | Hd\n        | Spare\n        member _.Lf = 1\n",
    ),
    (
        "AutoOpenPrivateCase",
        "[<AutoOpen>]\nmodule Auto =\n    type Cases =\n        private\n        | Hd\n        | Spare\n",
    ),
    (
        "AutoOpenPattern",
        "[<AutoOpen>]\nmodule Auto =\n    let (|Hd|_|) (x : int) = if x > 2 then Some x else None\n",
    ),
    (
        "AutoOpenType",
        "[<AutoOpen>]\ntype Statics =\n    static member Hd = {| Lf = 1 |}\n",
    ),
];

/// Things that are not public, by the namespace that holds them.
const INTERNAL: &[(&str, &str, &str)] = &[
    (
        "Module",
        "",
        "module internal Hd =\n    let Lf = 1\n    type Lf() = class end\n",
    ),
    (
        "ModuleWithoutLeaf",
        "",
        "module internal Hd =\n    let Unrelated = 1\n",
    ),
    (
        "Class",
        "",
        "type internal Hd() =\n    static member Lf = 1\n",
    ),
    ("ClassWithoutLeaf", "", "type internal Hd() = class end\n"),
    ("Union", "", "type internal Hd =\n    | Lf\n    | Spare\n"),
    (
        "UnaugmentedUnion",
        "",
        "[<DefaultAugmentation(false)>]\ntype internal Hd =\n    | Lf\n    | Spare of int\n",
    ),
    (
        "StructUnion",
        "",
        "[<Struct; DefaultAugmentation(false)>]\ntype internal Hd =\n    | Spare of int\n    | Lf\n",
    ),
    (
        "Representation",
        "",
        "type Hd =\n    internal\n    | Lf\n    | Spare\n",
    ),
    (
        "Abbreviation",
        "",
        "type TargetOfHd() =\n    static member Lf = 1\n\ntype internal Hd = TargetOfHd\n",
    ),
    (
        "Generic",
        "",
        "type internal Hd<'a>() =\n    static member Lf = 1\n",
    ),
    (
        "Member",
        "",
        "type Hd() =\n    static member internal Lf = 1\n",
    ),
    (
        "Overload",
        "",
        "type Hd() =\n    static member Lf (x : int) = x\n    static member internal Lf (x : string) = x\n",
    ),
    ("InModule", "", "module Hd =\n    let internal Lf = 1\n"),
    (
        "AbbreviationInModule",
        "",
        "module Hd =\n    type TargetOfLf() =\n        static member Th = 1\n\n    type internal Lf = TargetOfLf\n",
    ),
    (
        "CaseInModule",
        "",
        "module Hd =\n    type internal Cases =\n        | Lf\n        | Spare\n",
    ),
    (
        "ModuleInModule",
        "",
        "module Hd =\n    module internal Lf =\n        let Th = 1\n        type Th() = class end\n",
    ),
    (
        "InModuleInModule",
        "",
        "module Hd =\n    module Lf =\n        let internal Th = 1\n        type internal Th() = class end\n",
    ),
    (
        "CaseInNamespace",
        ".Hd",
        "type internal Cases =\n    | Lf\n    | Spare\n",
    ),
    (
        "ModuleInNamespace",
        ".Hd",
        "module internal Lf =\n    let Th = 1\n    type Th() = class end\n",
    ),
    (
        "NamespaceInNamespace",
        ".Hd.Lf",
        "type internal Th() = class end\n",
    ),
    (
        "AutoOpenValue",
        "",
        "[<AutoOpen>]\nmodule internal Auto =\n    let Hd = {| Lf = {| Th = 1 |} |}\n",
    ),
    (
        "AutoOpenClass",
        "",
        "[<AutoOpen>]\nmodule internal Auto =\n    type Hd() =\n        static member Lf = 1\n",
    ),
    (
        "AutoOpenModule",
        "",
        "[<AutoOpen>]\nmodule internal Auto =\n    module Hd =\n        let Lf = 1\n        type Lf() = class end\n",
    ),
    (
        "AutoOpenCase",
        "",
        "[<AutoOpen>]\nmodule internal Auto =\n    type Cases =\n        | Hd\n        | Spare\n        member _.Lf = 1\n",
    ),
    (
        "CaseInAutoOpenModule",
        "",
        "[<AutoOpen>]\nmodule Auto =\n    type internal Cases =\n        | Hd\n        | Spare\n        member _.Lf = 1\n",
    ),
    (
        "AbbreviationInAutoOpenModule",
        "",
        "type TargetOfHd() =\n    static member Lf = 1\n\n[<AutoOpen>]\nmodule Auto =\n    type internal Hd = TargetOfHd\n",
    ),
    (
        "InAutoOpenModule",
        "",
        "[<AutoOpen>]\nmodule Auto =\n    module internal Hd =\n        let Lf = 1\n        type Lf() = class end\n",
    ),
    (
        "ValueInAutoOpenModule",
        "",
        "[<AutoOpen>]\nmodule Auto =\n    let internal Hd = {| Lf = {| Th = 1 |} |}\n",
    ),
    (
        "Case",
        "",
        "type internal Cases =\n    | Hd\n    | Spare\n    member _.Lf = {| Th = 1 |}\n",
    ),
    (
        "ModuleBesideClass",
        "",
        "type Hd() =\n    static member Lf = 1\n\nmodule internal Hd =\n    let Lf = 1\n    type Lf() = class end\n",
    ),
    (
        "ClassBesideModule",
        "",
        "type internal Hd() =\n    static member Lf = 1\n\nmodule Hd =\n    let Lf = 1\n    type Lf() = class end\n",
    ),
];

/// The library's friend: FCS names a project it is given no name for by its last
/// file.
const FRIEND: &str = "Probe";

/// The shapes every other is paired with, in both orders: one for each way to
/// hold the leaf, and one for each to lack it. With `BORZOI_CONTEST_ALL_PAIRS`
/// set every shape is.
const RIVALS: &[&str] = &[
    "Nothing",
    "ModuleNothing",
    "ModuleLiteral",
    "ModuleClass",
    "ModuleModule",
    "ModuleTypeBesideModule",
    "NamespaceClass",
    "NamespaceCase",
    "NamespaceModule",
    "NamespaceNamespaceClass",
    "TypeClass",
    "TypeStaticProperty",
    "TypeUnion",
    "TypeAbbreviatedClass",
    "TypeGenericStatic",
    "TypeStaticPropertyBesideModuleClass",
    "NameCase",
    "NamePrivateCase",
    "NameAutoOpenValue",
    "NameAutoOpenClass",
    "NameAutoOpenModule",
    "InternalCase",
];

/// The shapes one in the file's own namespace is paired with, if it is not a rival:
/// nothing, and something that F# reads by each of its orders.
const FEW: &[&str] = &[
    "Nothing",
    "ModuleLiteral",
    "TypeStaticProperty",
    "NameAutoOpenClass",
];

/// One thing, or a type and the module beside it, that a namespace holds under
/// `Hd`.
struct Shape {
    name: String,
    /// The declarations, by the namespace that holds them: the shape's own, or
    /// one below it.
    declared: Vec<(&'static str, String)>,
    /// A type and the module beside it both hold the next name, or a public and an
    /// internal member do: past a project module the walk may decline, whatever it
    /// does without one.
    contested: bool,
    /// The module of a contested pair has the leaf as a value, which F# reads
    /// before any type in an expression, and so does the walk.
    module_has_the_value: bool,
    /// One of [`INTERNAL`].
    internal: bool,
    /// Two of [`HELD_TOGETHER`]: what is in question is inside the scope, so it
    /// is paired with one that holds nothing.
    alone: bool,
}

/// The shapes that hold the leaf, or what is in it, where the walk does not see
/// it: as `private`, at an arity, in a module beside a type of the leaf's name,
/// or in what a type inherits from a generic one. Those of [`INTERNAL`] are more.
/// Without a project module open it answers the beginning of such a path, and
/// with one nothing of it.
const UNSEEN: &[&str] = &[
    "ModulePrivate",
    "ModuleInternalClass",
    "ModuleGeneric",
    "ModuleTypeBesideModule",
    "ModulePrivateCase",
    "TypePrivateUnion",
    "TypeInheritedFromGeneric",
];

impl Shape {
    fn is_unseen(&self) -> bool {
        self.internal || UNSEEN.contains(&self.name.as_str())
    }

    fn new(name: String, declared: Vec<(&'static str, String)>) -> Shape {
        Shape {
            name,
            declared,
            contested: false,
            module_has_the_value: false,
            internal: false,
            alone: false,
        }
    }
}

/// `lines`, one level in.
fn indented(lines: &str) -> String {
    lines.lines().fold(String::new(), |mut out, line| {
        if line.is_empty() {
            out.push('\n');
        } else {
            let _ = writeln!(out, "    {line}");
        }
        out
    })
}

/// Every shape. The first holds nothing.
fn shapes() -> Vec<Shape> {
    let mut out = vec![Shape::new("Nothing".to_string(), Vec::new())];
    let find = |of: &'static [(&'static str, &'static str)], name: &str| {
        of.iter()
            .find(|(n, _)| *n == name)
            .map(|(_, source)| *source)
            .expect("a row of the table")
    };
    let module = |held: &str| format!("module Hd =\n{}", indented(held));
    for (name, held) in HELD {
        let contested = ["StaticBesideModule", "GenericBesideModule"].contains(name);
        out.push(Shape {
            contested,
            ..Shape::new(format!("Module{name}"), vec![("", module(held))])
        });
        if !VALUES.contains(name) {
            out.push(Shape {
                contested,
                ..Shape::new(
                    format!("Namespace{name}"),
                    vec![(".Hd", (*held).to_string())],
                )
            });
        }
    }
    for (a, first, first_fits) in HELD_TOGETHER {
        for (b, second, second_fits) in HELD_TOGETHER {
            // F# rejects two types, modules or values under one name.
            let kind = |name: &str| name.trim_start_matches("Internal").to_string();
            if a == b || kind(a) == kind(b) && !kind(a).ends_with("Case") {
                continue;
            }
            let held = format!("{first}\n{second}");
            let internal = a.starts_with("Internal") || b.starts_with("Internal");
            out.push(Shape {
                contested: true,
                internal,
                alone: true,
                ..Shape::new(format!("Module{a}And{b}"), vec![("", module(&held))])
            });
            if *first_fits && *second_fits {
                out.push(Shape {
                    contested: true,
                    internal,
                    alone: true,
                    ..Shape::new(format!("Namespace{a}And{b}"), vec![(".Hd", held)])
                });
            }
        }
    }
    for (name, held) in FURTHER_DOWN {
        out.push(Shape::new(
            format!("NamespaceNamespace{name}"),
            vec![(".Hd.Lf", (*held).to_string())],
        ));
    }
    for (name, declared) in TYPES {
        out.push(Shape::new(
            format!("Type{name}"),
            vec![("", (*declared).to_string())],
        ));
    }
    for ty in BESIDE {
        for held in HELD_BESIDE {
            let source = format!("{}\n{}", find(TYPES, ty), module(find(HELD, held)));
            out.push(Shape {
                contested: *ty != "Class" && *held != "Nothing",
                module_has_the_value: *held == "Literal",
                ..Shape::new(format!("Type{ty}BesideModule{held}"), vec![("", source)])
            });
        }
    }
    for (name, declared) in NAMES {
        out.push(Shape::new(
            format!("Name{name}"),
            vec![("", (*declared).to_string())],
        ));
    }
    for (name, below, declared) in INTERNAL {
        out.push(Shape {
            contested: *name == "Overload" || name.contains("Beside"),
            internal: true,
            ..Shape::new(
                format!("Internal{name}"),
                vec![(*below, (*declared).to_string())],
            )
        });
    }
    out
}

/// `source` with `Hd` called `head`, and the names it gives what stands around
/// `Hd` made its own.
fn under(source: &str, head: &str) -> String {
    if head == "Hd" {
        return source.to_string();
    }
    ["Cases", "Auto", "Statics"]
        .iter()
        .fold(source.replace("Hd", head), |out, name| {
            out.replace(&format!(" {name} "), &format!(" {name}Of{head} "))
        })
}

/// The namespace that holds `shape` under the name `head`.
fn namespace_of(shape: &Shape, head: &str) -> String {
    match head {
        "Hd" => format!("Contest.{}", shape.name),
        _ => format!("Contest.With{head}.{}", shape.name),
    }
}

/// Add to `out` the namespace `namespace` with `shape` in it, under `head`.
fn declare(out: &mut String, namespace: &str, shape: &Shape, head: &str) {
    let _ = write!(
        out,
        "namespace {namespace}\n\ntype Anchor() = class end\n\n"
    );
    for (below, declared) in &shape.declared {
        if !below.is_empty() {
            let _ = write!(out, "namespace {namespace}{}\n\n", under(below, head));
        }
        let _ = writeln!(out, "{}", under(declared, head));
    }
}

/// The library's source: a namespace to a shape, and what is open in every file.
pub(crate) fn library() -> String {
    let shapes = shapes();
    let mut out = format!(
        "namespace Contest.Friends\n\nmodule Grant =\n    \
         [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"{FRIEND}\")>]\n"
    );
    for path in Everywhere::ALL.into_iter().filter_map(Everywhere::path) {
        let _ = writeln!(out, "    [<assembly: AutoOpen(\"{path}\")>]");
    }
    out.push_str("    do ()\n\n");
    for shape in &shapes {
        declare(&mut out, &namespace_of(shape, "Hd"), shape, "Hd");
    }
    let rivals = indices(&shapes, RIVALS);
    for everywhere in Everywhere::ALL {
        let mut held = String::new();
        let mut below_it = String::new();
        for (i, first) in indices(&shapes, EVERYWHERE).into_iter().enumerate() {
            let (shape, head) = (&shapes[first], everywhere.head(i));
            if !everywhere.fits(shape) {
                continue;
            }
            for (below, declared) in &shape.declared {
                let declared = under(declared, &head);
                if below.is_empty() {
                    let _ = writeln!(held, "{declared}");
                } else {
                    let below = under(below, &head);
                    let namespace = match everywhere.path() {
                        Some(path) => format!("{path}{below}"),
                        None => below[1..].to_string(),
                    };
                    let _ = write!(below_it, "namespace {namespace}\n\n{declared}\n");
                }
            }
            for &rival in &rivals {
                let rival = &shapes[rival];
                declare(&mut below_it, &namespace_of(rival, &head), rival, &head);
            }
        }
        let path = everywhere.path().unwrap_or("global");
        match (everywhere, path.rsplit_once('.')) {
            (Everywhere::Module, Some((namespace, module))) => {
                let held = indented(&held);
                let _ = write!(out, "namespace {namespace}\n\nmodule {module} =\n{held}\n");
            }
            _ => {
                let _ = write!(out, "namespace {path}\n\n{held}\n");
            }
        }
        out.push_str(&below_it);
    }
    out
}

/// The uses of `Hd`, whole lines.
const PROBES: &[&str] = &[
    "let e2 () = Hd.Lf\n",
    "let e3 () = Hd.Lf.Th\n",
    "let t2 (x : Hd.Lf) = x\n",
    "let t3 (x : Hd.Lf.Th) = x\n",
    "let p2 x =\n    match x with\n    | Hd.Lf -> 1\n    | _ -> 0\n",
    "let p3 x =\n    match x with\n    | Hd.Lf.Th -> 1\n    | _ -> 0\n",
    "let b1 (x : Hd) = x\n",
    "let g1 (x : Hd<int>) = x\n",
    "let v1 () = Hd\n",
    "let c1 () = Hd ()\n",
    "let a2 () = Hd<int>.Lf\n",
    "let n1 () = new Hd ()\n",
];

/// What of the library is open in every file: the root, and what its
/// `[<assembly: AutoOpen>]` attributes name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Everywhere {
    /// The root namespace.
    Root,
    /// A namespace of the library's alone.
    Namespace,
    /// A module.
    Module,
    /// The library's part of a namespace the core library declares too.
    Shared,
}

impl Everywhere {
    const ALL: [Everywhere; 4] = [
        Everywhere::Root,
        Everywhere::Namespace,
        Everywhere::Module,
        Everywhere::Shared,
    ];

    /// The path the attribute names, which the root has none of.
    fn path(self) -> Option<&'static str> {
        match self {
            Everywhere::Root => None,
            Everywhere::Namespace => Some("Contest.Everywhere"),
            Everywhere::Module => Some("Contest.EverywhereModule"),
            Everywhere::Shared => Some("System"),
        }
    }

    /// The name [`EVERYWHERE`]'s `i`th shape is declared under here.
    fn head(self, i: usize) -> String {
        format!("Ew{self:?}{i}")
    }

    /// Whether the shape can be declared here: a module holds no namespace.
    fn fits(self, shape: &Shape) -> bool {
        self != Everywhere::Module || shape.declared.iter().all(|(below, _)| below.is_empty())
    }
}

/// The shapes an [`Everywhere`] holds, each under a name of its own.
const EVERYWHERE: &[&str] = &[
    "ModuleNothing",
    "ModuleLiteral",
    "ModuleClass",
    "NamespaceClass",
    "TypeClass",
    "TypeStaticProperty",
    "TypeUnion",
    "NameAutoOpenValue",
    "NameAutoOpenClass",
    "NamePrivateCase",
    "InternalModule",
    "InternalAbbreviation",
    "InternalCase",
    "InternalAutoOpenModule",
];

/// Where a pair's first scope is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum First {
    /// A namespace opened before the second's.
    Opened,
    /// The probe's own namespace.
    Enclosing,
    /// Opened in every file, the second's being opened in this one.
    Everywhere,
    /// The same, the second's being the probe's own namespace.
    EverywhereEnclosing,
}

impl First {
    fn is_a_namespace_of_its_own(self) -> bool {
        matches!(self, First::Enclosing | First::EverywhereEnclosing)
    }

    /// The probe file. The library is a friend of half of them.
    fn file_name(self) -> String {
        match self {
            First::Opened | First::Everywhere => format!("{FRIEND}.fs"),
            First::Enclosing | First::EverywhereEnclosing => "Stranger.fs".to_string(),
        }
    }
}

/// A first scope with the second scopes it is paired with.
struct Row {
    place: First,
    first: usize,
    /// The name both declare their shape under.
    head: String,
    /// Whether each pair is of one namespace twice, or of one that holds nothing
    /// and another.
    one_scope: bool,
    seconds: Vec<usize>,
}

/// The indices in `shapes` of those called `names`.
fn indices(shapes: &[Shape], names: &[&str]) -> Vec<usize> {
    names
        .iter()
        .map(|name| {
            shapes
                .iter()
                .position(|s| s.name == *name)
                .expect("the name of a shape")
        })
        .collect()
}

/// The pairs, by their first scope: each opened shape with each rival, and each
/// rival with each shape, in the order of the `open`s; the rivals with each other
/// where the first is the file's own namespace, and every other shape there with a
/// [`FEW`]; and what is open in every file with each rival.
fn rows(shapes: &[Shape]) -> Vec<Row> {
    let rivals = indices(shapes, RIVALS);
    let few = indices(shapes, FEW);
    let all_pairs = std::env::var_os("BORZOI_CONTEST_ALL_PAIRS").is_some();
    let mut out = Vec::new();
    let mut add = |place: First, first: usize, head: &str, seconds: Vec<usize>| {
        let (one, two): (Vec<usize>, Vec<usize>) = seconds
            .into_iter()
            .partition(|&second| first == 0 || second == 0 || first == second && head == "Hd");
        for (one_scope, seconds) in [(true, one), (false, two)] {
            if !seconds.is_empty() {
                out.push(Row {
                    place,
                    first,
                    head: head.to_string(),
                    one_scope,
                    seconds,
                });
            }
        }
    };
    let paired: Vec<usize> = (0..shapes.len()).filter(|&i| !shapes[i].alone).collect();
    for place in [First::Opened, First::Enclosing] {
        for (first, shape) in shapes.iter().enumerate() {
            let is_a_rival = rivals.contains(&first);
            let seconds = if shape.alone {
                vec![0]
            } else if all_pairs || place == First::Opened && is_a_rival {
                paired.clone()
            } else if place == First::Opened || is_a_rival {
                rivals.clone()
            } else {
                few.clone()
            };
            add(place, first, "Hd", seconds);
        }
    }
    for place in [First::Everywhere, First::EverywhereEnclosing] {
        for everywhere in Everywhere::ALL {
            for (i, first) in indices(shapes, EVERYWHERE).into_iter().enumerate() {
                if everywhere.fits(&shapes[first]) {
                    add(place, first, &everywhere.head(i), rivals.clone());
                }
            }
        }
    }
    out.sort_by_key(|row| (row.place, row.one_scope));
    out
}

/// The rows, by the file they are probed in: a few hundred pairs, all with their
/// first scopes at one place. F#'s time grows faster than a file.
fn jobs(rows: &[Row]) -> Vec<&[Row]> {
    let mut jobs = Vec::new();
    for mut rest in rows.chunk_by(|a, b| (a.place, a.one_scope) == (b.place, b.one_scope)) {
        while !rest.is_empty() {
            let mut pairs = 0;
            let end = rest
                .iter()
                .position(|row| {
                    pairs += row.seconds.len();
                    pairs > 250
                })
                .map_or(rest.len(), |i| i.max(1));
            let (job, left) = rest.split_at(end);
            jobs.push(job);
            rest = left;
        }
    }
    jobs
}

/// One pair in a probe file.
struct Pair {
    /// Where its probes start.
    at: usize,
    first: usize,
    second: usize,
    head: String,
}

/// A file of probes: `rows`, all with their first scope at one place.
struct ProbeFile {
    source: String,
    /// The `open`s of the project module.
    module_opens: Vec<(usize, usize)>,
    pairs: Vec<Pair>,
}

const MODULE_OPEN: &str = "open Contest.Lib\n";

fn probe_file(shapes: &[Shape], rows: &[Row]) -> ProbeFile {
    let mut source = String::new();
    let mut module_opens = Vec::new();
    let mut pairs = Vec::new();
    let mut open_module = |source: &mut String| {
        module_opens.push((source.len(), source.len() + MODULE_OPEN.len() - 1));
        source.push_str(MODULE_OPEN);
    };
    let place = rows[0].place;
    if !place.is_a_namespace_of_its_own() {
        source.push_str("module Contest.Probe\n\n");
        open_module(&mut source);
    }
    for row in rows {
        assert_eq!(row.place, place, "one place to a file");
        let first = namespace_of(&shapes[row.first], "Hd");
        if place == First::Enclosing {
            let _ = write!(source, "\nnamespace {first}\n\n");
            open_module(&mut source);
        }
        for &second in &row.seconds {
            let namespace = namespace_of(&shapes[second], &row.head);
            if place == First::EverywhereEnclosing {
                let _ = write!(source, "\nnamespace {namespace}\n\n");
                open_module(&mut source);
            }
            let _ = write!(source, "\nmodule P{}x{second}{} =\n", row.first, row.head);
            if place == First::Opened {
                let _ = writeln!(source, "    open {first}");
            }
            if place != First::EverywhereEnclosing {
                let _ = writeln!(source, "    open {namespace}");
            }
            pairs.push(Pair {
                at: source.len(),
                first: row.first,
                second,
                head: row.head.clone(),
            });
            for probe in PROBES {
                source.push_str(&indented(&under(probe, &row.head)));
            }
        }
    }
    ProbeFile {
        source,
        module_opens,
        pairs,
    }
}

/// FCS's record `u` of something in a module nested in a module `Hd` that stands
/// beside a type `Hd`, named as the source names it: FCS gives the outer module
/// its compiled name there (#1002).
fn source_named(u: &NormalisedProjectUse, head: &str) -> NormalisedProjectUse {
    let renamed = |name: &str| name.replace(&format!(".{head}Module."), &format!(".{head}."));
    NormalisedProjectUse {
        full_name: u.full_name.as_deref().map(renamed),
        ..u.clone()
    }
}

/// Whether F# has the second scope take the name `Hd` from the union case or the
/// value `res` of the first, where the walk leaves it: a measure does that
/// (#2097), and a private case (#2104), and what is internal does to a friend
/// (#999), and so does a type in the file's own namespace to a value opened in
/// every file (#2101).
fn loses_its_name(place: First, first: &Shape, second: &Shape, res: Resolution) -> bool {
    matches!(
        res,
        Resolution::UnionCase { .. } | Resolution::Member { .. }
    ) && ["NameCase", "NameAutoOpenValue", "NameAutoOpenCase"].contains(&first.name.as_str())
        && (second.name == "TypeMeasure"
            || second.name.ends_with("PrivateCase")
            || second.internal
            || place == First::EverywhereEnclosing)
}

/// What the reader makes out of the library, which FCS always reads whole.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reading {
    Whole,
    /// All but its F# signature, without which what is a module, a union or an
    /// abbreviation is a guess.
    NoSignature,
    /// All but the types and the modules the [`RIVALS`] hold.
    NoRival,
    /// All but what is nested in those.
    NoLeaf,
}

impl Reading {
    const ALL: [Reading; 4] = [
        Reading::Whole,
        Reading::NoSignature,
        Reading::NoRival,
        Reading::NoLeaf,
    ];

    /// The env of a project that references the library.
    fn env(self, library: &Path) -> AssemblyEnv {
        let mut dlls = [
            ensure_fsharp_core_dll(),
            ensure_system_runtime_dll(),
            library.to_path_buf(),
        ]
        .map(|path| std::fs::read(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}")));
        if self == Reading::NoSignature {
            // The reader knows it by the name of its resource.
            const NAME: &[u8] = b"FSharpSignature";
            let dll = &mut dlls[2];
            let named: Vec<usize> = (0..dll.len() - NAME.len())
                .filter(|&at| dll[at..].starts_with(NAME))
                .collect();
            assert!(!named.is_empty(), "the library has a signature");
            named.into_iter().for_each(|at| dll[at] = b'X');
        }
        let drops = |within: &[&Entity], e: &Entity| {
            let outermost = within.first().unwrap_or(&e);
            let depth = match self {
                Reading::Whole | Reading::NoSignature => return false,
                Reading::NoRival => 0,
                Reading::NoLeaf => 1,
            };
            let is_a_rivals = |name: &String| RIVALS.contains(&name.as_str());
            within.len() == depth
                && outermost.name != "Anchor"
                && outermost.namespace.iter().any(is_a_rivals)
        };
        let dlls = dlls
            .each_ref()
            .map(|dll| Ecma335Assembly::parse(dll).expect("parse a reference"));
        let views = dlls.each_ref().map(|inner| DroppingView {
            inner,
            drops: &drops,
        });
        AssemblyEnv::from_views(&views).expect("build AssemblyEnv")
    }
}

struct Graded {
    committed: usize,
    failures: Vec<String>,
}

fn grade(
    shapes: &[Shape],
    rows: &[Row],
    library: &Path,
    envs: &[(Reading, AssemblyEnv)],
) -> Graded {
    let (place, one_scope) = (rows[0].place, rows[0].one_scope);
    let probe = probe_file(shapes, rows);
    let files = vec![
        (
            "Lib.fs".to_string(),
            "module Contest.Lib\n\nlet libAnchor = 1\n".to_string(),
        ),
        (place.file_name(), probe.source.clone()),
    ];
    let tree: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    let (_, written) = fixture_tree("opened_module_contest_grid", &tree);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let json = invoke_fcs_dump_project_with_refs(
        &paths.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        &[library],
    );
    let fcs = parse_fcs_uses_project(&json, &written);
    let uses: &FileUses = fcs
        .iter()
        .find(|f| f.path.file_name() == paths[1].file_name())
        .expect("FCS reports the probe file");
    // The same file without the module's `open`s, its bytes kept in place. FCS
    // reads the two alike, as the module holds nothing of the names.
    let mut without = files.clone();
    for &(start, end) in &probe.module_opens {
        without[1]
            .1
            .replace_range(start..end, &" ".repeat(end - start));
    }

    let pair_at = |at: usize| -> &Pair {
        let i = probe.pairs.partition_point(|pair| pair.at <= at);
        &probe.pairs[i.checked_sub(1).expect("a pair before every probe")]
    };
    let line_at = |at: usize| {
        let start = probe.source[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = probe.source[start..].lines().next().unwrap_or_default();
        line.trim()
    };
    let text_at =
        |range: TextRange| &probe.source[usize::from(range.start())..usize::from(range.end())];
    let commits_of = |proj: &ResolvedProject| -> Vec<(TextRange, Resolution)> {
        commits(proj, 1, probe.pairs[0].at)
            .into_iter()
            // FCS says nothing of the arguments of a type it does not find.
            .filter(|(range, _)| text_at(*range) != "int")
            .collect()
    };
    let mut by_end: BTreeMap<usize, Vec<&NormalisedProjectUse>> = BTreeMap::new();
    for u in &uses.uses {
        by_end.entry(u.end).or_default().push(u);
    }
    let records_at = |range: TextRange| -> Vec<&NormalisedProjectUse> {
        by_end
            .get(&usize::from(range.end()))
            .into_iter()
            .flatten()
            .copied()
            .filter(|u| {
                u.start <= usize::from(range.start())
                    && !probe.source[u.start..u.end].contains(char::is_whitespace)
            })
            .collect()
    };
    // The bounds of the path holding the byte `at`.
    let path_at = |at: usize| {
        let text = probe.source.as_bytes();
        let in_path = |b: &u8| b.is_ascii_alphanumeric() || *b == b'.';
        let before = text[..at].iter().rev().take_while(|b| in_path(b)).count();
        let after = text[at..].iter().take_while(|b| in_path(b)).count();
        (at - before, at + after)
    };
    // Whether FCS reads a path to its last name.
    let fcs_reads = |(start, end): (usize, usize)| {
        by_end
            .get(&end)
            .is_some_and(|records| records.iter().any(|u| u.start >= start))
    };

    let mut committed = 0;
    let mut failures = Vec::new();
    for (reading, env) in envs {
        // Each reading makes out what is open in every file, and an `open` of a
        // namespace that some type of was not made out hides every name.
        if *reading != Reading::Whole && place != First::EverywhereEnclosing {
            continue;
        }
        let proj = fold(&files, env);
        let ours = commits_of(&proj);
        let fcs_agrees = |range: TextRange, res: Resolution| {
            let head = &pair_at(usize::from(range.start())).head;
            records_at(range).into_iter().any(|u| {
                names(env, &proj, &paths, res, u)
                    || names(env, &proj, &paths, res, &source_named(u, head))
            })
        };
        let wrong: Vec<(TextRange, Resolution)> = ours
            .iter()
            .copied()
            .filter(|&(range, res)| !fcs_agrees(range, res))
            .collect();
        let is_compared = *reading == Reading::Whole && one_scope;
        let alone = match is_compared || !wrong.is_empty() {
            true => commits_of(&fold(&without, env)),
            false => Vec::new(),
        };
        for (range, res) in wrong {
            let at = usize::from(range.start());
            let pair = pair_at(at);
            let (first, second) = (&shapes[pair.first], &shapes[pair.second]);
            let is_the_walks = alone.contains(&(range, res));
            if is_the_walks
                && text_at(range) == pair.head
                && loses_its_name(place, first, second, res)
            {
                continue;
            }
            failures.push(format!(
                "{reading:?} {place:?} {} then {}: `{}` in `{}`: we commit {res:?} ({} without the open), FCS binds [{}]",
                first.name,
                second.name,
                text_at(range),
                line_at(at),
                if is_the_walks { "and" } else { "not" },
                records_at(range)
                    .into_iter()
                    .map(|u| render_fcs(Some(u)))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }
        if *reading == Reading::Whole {
            committed += ours.len();
            failures.extend(unmodelled_project_binder_failures(
                &format!("{place:?}"),
                &proj,
                &written,
                &fcs,
            ));
        }
        if !is_compared {
            continue;
        }

        // Whether the walk reads a path to its last name without the module open,
        // or to a member or a case that what follows is member access on.
        let walk_reads = |(start, end): (usize, usize)| {
            alone.iter().any(|(range, res)| {
                let to = usize::from(range.end());
                let is_a_value = matches!(
                    res,
                    Resolution::Member { .. } | Resolution::UnionCase { .. }
                );
                usize::from(range.start()) >= start && (to == end || to < end && is_a_value)
            })
        };
        for &(range, res) in &alone {
            let at = usize::from(range.start());
            let pair = pair_at(at);
            let (first, second) = (&shapes[pair.first], &shapes[pair.second]);
            let is_expression = line_at(at).starts_with("let e");
            let excused =
                |shape: &Shape| shape.contested && !(is_expression && shape.module_has_the_value);
            let path = path_at(at);
            if !excused(first)
                && !excused(second)
                && (walk_reads(path)
                    || fcs_reads(path) && !first.is_unseen() && !second.is_unseen())
                && fcs_agrees(range, res)
                && !ours.iter().any(|(r, _)| *r == range)
            {
                failures.push(format!(
                    "{place:?} {} then {}: `{}` in `{}`: {res:?} without the open, and declined with it at {:?}",
                    first.name,
                    second.name,
                    text_at(range),
                    line_at(at),
                    proj.file(1).decline_site(range),
                ));
            }
        }
    }
    Graded {
        committed,
        failures,
    }
}

/// Each pair of scopes, held to FCS, and where one of them holds nothing to the
/// same file without the `open`.
#[test]
fn a_name_two_library_scopes_may_supply_is_fcs_answer() {
    let shapes = shapes();
    let library = ensure_opened_module_rival_built(&rival_library());
    let envs = Reading::ALL.map(|reading| (reading, reading.env(library)));
    let rows = rows(&shapes);
    let jobs = jobs(&rows);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let graded = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    let g = grade(&shapes, job, library, &envs);
                    graded.lock().expect("no grader panicked").push((i, g));
                }
            });
        }
    });
    let mut graded = graded.into_inner().expect("no grader panicked");
    graded.sort_by_key(|(i, _)| *i);
    assert_eq!(graded.len(), jobs.len());
    let committed: usize = graded.iter().map(|(_, g)| g.committed).sum();
    let failures: Vec<&String> = graded.iter().flat_map(|(_, g)| &g.failures).collect();
    eprintln!(
        "opened_module_contest_grid: {} shapes, {} pairs, {committed} names committed",
        shapes.len(),
        rows.iter().map(|row| row.seconds.len()).sum::<usize>(),
    );
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// F# reads a protected member in a class derived from the one that holds it, and
/// passes over it anywhere else. Which of the two a use is in is not asked, so past
/// an opened module the member withholds another class's of its name in both.
#[test]
fn a_protected_member_withholds_its_namesake() {
    let library = ensure_assembly_fixture_built();
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let shown = "open Guarded.Shown\n";
    let kept = "open Guarded.Kept\n";
    for (opens, derived_reads, is_answered) in [
        (shown.to_string(), "Guarded.Shown.Hd.Lf", true),
        (format!("{shown}{kept}"), "Guarded.Kept.Hd.Lf", false),
        (format!("{kept}{shown}"), "Guarded.Shown.Hd.Lf", false),
    ] {
        let tree = [
            ("Mine.fs", "module Mine\n\nlet mine = 1\n"),
            (
                "Probe.fs",
                &format!(
                    "module Probe\n\n{opens}open Mine\n\ntype Derived() =\n    \
                     inherit Guarded.Kept.Hd()\n    member _.Inside = Hd.Lf\n\n\
                     let outside () = Hd.Lf\n"
                ),
            ),
        ];
        let (_, written) = fixture_tree("protected_member", &tree);
        let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
        let json = invoke_fcs_dump_project_with_refs(
            &paths.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
            &[library],
        );
        let fcs = parse_fcs_uses_project(&json, &written);
        let files = tree.map(|(name, source)| (name.to_string(), source.to_string()));
        let proj = fold(&files, &env);
        let ours = commits(&proj, 1, 0);
        for (at, reads) in tree[1]
            .1
            .match_indices("Hd.Lf")
            .map(|(at, _)| at)
            .zip([derived_reads, "Guarded.Shown.Hd.Lf"])
        {
            let end = at + "Hd.Lf".len();
            let theirs = fcs[1].uses.iter().find(|u| u.end == end);
            assert_eq!(
                theirs.and_then(|u| u.full_name.as_deref()),
                Some(reads),
                "FCS past {opens:?}"
            );
            let answer = ours
                .iter()
                .find(|(range, _)| usize::from(range.end()) == end)
                .map(|&(_, res)| res);
            assert_eq!(answer.is_some(), is_answered, "past {opens:?}: {answer:?}");
            if let (Some(res), Some(u)) = (answer, theirs) {
                assert!(
                    names(&env, &proj, &paths, res, u),
                    "past {opens:?}: {res:?}"
                );
            }
        }
    }
}
