//! The **own-module contest grid** (#1981): what two scopes of a referenced
//! library hold under one name, in a file that opens a module of its own
//! project.
//!
//! `own_module_names_grid` asks what the *project* may declare by a library's
//! name. This grid asks it of the library: every [`Shape`] of thing that a
//! namespace can hold under the head `Hd`, with every way that the thing can
//! hold, or lack, the leaf `Lf`, beside each of the [`RIVALS`] in another scope,
//! on either side of it. A shape is a namespace of the library's own, so the
//! library holds each once and a pair is a nested module of the probe file that
//! opens two, some of them by a short name past an `open` of what holds it
//! ([`First::OpenedBeforeShort`]). A module or a namespace that holds two things
//! called `Lf` ([`HELD_TOGETHER`]) is beside an empty scope alone.
//!
//! What a library has open in every file ([`Everywhere`]) is a scope too. That
//! holds its shapes under names of their own, beside each of the rivals. The
//! project may have something at the path of one too
//! ([`First::OpenedBeforeShared`]). And each shape is probed in no scope, by
//! paths written in full ([`First::InFull`]).
//!
//! The metadata does not call everything what F# calls it: a `[<CompiledName>]`
//! renames a thing there alone ([`RENAMED`]), and a property's accessors, a
//! case's constructor and a module beside a type of its name have names there
//! that are not F#'s, or not all ([`METADATA_NAMES`]).
//!
//! Some shapes are not public ([`INTERNAL`]). Half of the probes are in a project
//! that the library makes its friend ([`First::file_name`]), so FCS reads those
//! there.
//!
//! Whatever the walk answers past the module's `open` must be what FCS binds
//! there, for every pair and every probe. That holds too where the reader makes
//! out only part of the library ([`Reading`]), which FCS reads whole: it is asked
//! where what the library has open in every file is beside the file's own
//! namespace.
//!
//! How much the walk answers is pinned in
//! `tests/manifests/own_module_contest_grid.txt`. Where only one of the two scopes
//! holds anything, that says for each pair which probes answer as much as they do
//! in the same file without the `open` ([`Answers`]). For the other pairs it says
//! in how many of them each probe answers something, unless that is none. And it has
//! each pair where the walk takes the wrong value or union case for `Hd` by itself. It
//! does that with or without the `open`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    FileUses, NormalisedProjectUse, ensure_fsharp_core_dll, ensure_own_module_library_built,
    ensure_system_runtime_dll, fixture_tree, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::infer_assembly_extension_grid::DroppingView;
use crate::own_module_names_grid::{
    Answers, Probe, commits, fold, names, names_but_for_parameters, rival_library,
};
use crate::unmodelled_contributor_grid::render_fcs;
use borzoi_assembly::{Ecma335Assembly, Entity, EntityKind, Member};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, EntityHandle, Resolution, ResolvedProject};

/// What a module or a namespace called `Hd` holds.
const HELD: &[(&str, &str)] = &[
    ("Nothing", "type Unrelated() = class end\n"),
    ("Literal", "[<Literal>]\nlet Lf = 1\n"),
    ("Value", "let Lf = {| Th = 1 |}\n"),
    ("Private", "let private Lf = 1\n"),
    (
        "SharedCompiledName",
        "[<CompiledName(\"Shared\")>]\nlet Lf (x : int) = x\n\n[<CompiledName(\"Shared\")>]\nlet Unrelated (x : string) = x\n",
    ),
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
    ("Measure", "[<Measure>]\ntype Lf\n"),
    (
        "MeasureAbbreviation",
        "[<Measure>]\ntype UnitOfLf\n\n[<Measure>]\ntype Lf = UnitOfLf^2\n",
    ),
    (
        "ExceptionAbbreviation",
        "exception TargetOfLf of int\n\nexception Lf = TargetOfLf\n",
    ),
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
        "ExceptionWithMember",
        "exception Lf of int with\n    static member Th = 1\n",
    ),
    ("UnionOfItsName", "type Lf =\n    | Lf\n    | Th\n"),
    (
        "QualifiedUnionOfItsName",
        "[<RequireQualifiedAccess>]\ntype Lf =\n    | Lf\n    | Th\n",
    ),
    (
        "Module",
        "module Lf =\n    [<Literal>]\n    let Th = 1\n    type Th() = class end\n",
    ),
    ("ModuleWithoutThird", "module Lf =\n    let Unrelated = 1\n"),
    ("ClassWithoutThird", "type Lf() = class end\n"),
    ("GenericWithoutThird", "type Lf<'a>() = class end\n"),
    (
        "GenericStruct",
        "[<Struct>]\ntype Lf<'a> =\n    val InLf : 'a\n",
    ),
    (
        "StaticClass",
        "[<AbstractClass; Sealed>]\ntype Lf =\n    static member Th = 1\n",
    ),
    (
        "AbbreviatedStaticClass",
        "[<AbstractClass; Sealed>]\ntype TargetOfLf =\n    static member Th = 1\n\ntype Lf = TargetOfLf\n",
    ),
    (
        "GenericStaticClass",
        "[<AbstractClass; Sealed>]\ntype Lf<'a> =\n    static member Unrelated = 1\n",
    ),
    (
        "PrivateConstructor",
        "type Lf private () =\n    static member Unrelated = 1\n",
    ),
    ("Interface", "type Lf =\n    abstract InLf : int\n"),
    ("Delegate", "type Lf = delegate of int -> int\n"),
    ("GenericDelegate", "type Lf<'a> = delegate of 'a -> int\n"),
    (
        "UnitParameter",
        "type Lf<[<Measure>] 'u>() =\n    static member Th = 1\n",
    ),
    (
        "AbbreviatedUnitParameter",
        "type TargetOfLf<[<Measure>] 'u>() =\n    static member Th = 1\n\ntype Lf<[<Measure>] 'u> = TargetOfLf<'u>\n",
    ),
    (
        "MeasureAnnotated",
        "type TargetOfLf() =\n    static member Th = 1\n\n[<MeasureAnnotatedAbbreviation>]\ntype Lf<[<Measure>] 'u> = TargetOfLf\n",
    ),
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
        "Generic",
        "type Lf<'a>() =\n    static member Th = 1\n",
        true,
    ),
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
    (
        "Exception",
        "exception Lf of int with\n    static member Th = 1\n",
        true,
    ),
    (
        "Abbreviation",
        "type TargetOfLf() =\n    static member Th = 1\n\ntype Lf = TargetOfLf\n",
        true,
    ),
    ("PlainException", "exception Lf of int\n", true),
    (
        "ActivePattern",
        "let (|Lf|_|) (x : int) = if x > 2 then Some x else None\n",
        false,
    ),
    (
        "InternalAbbreviation",
        "type TargetOfLf() =\n    static member Th = 1\n\ntype internal Lf = TargetOfLf\n",
        true,
    ),
    (
        "InternalRepresentationCase",
        "type InternalCases =\n    internal\n    | Lf\n    | Spare\n    member _.Th = 1\n",
        true,
    ),
    (
        "RenamedLiteral",
        "[<Literal; CompiledName(\"ElsewhereOfLf\")>]\nlet Lf = 1\n",
        false,
    ),
];

/// The contents of [`HELD`] a namespace cannot hold: it has no values.
const VALUES: &[&str] = &[
    "Literal",
    "Value",
    "Private",
    "SharedCompiledName",
    "ActivePattern",
];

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
    (
        "UnitParameter",
        "type Hd<[<Measure>] 'u>() =\n    static member Lf = 1\n",
    ),
    (
        "AbbreviatedUnitParameter",
        "type TargetOfHd<[<Measure>] 'u>() =\n    static member Lf = 1\n\ntype Hd<[<Measure>] 'u> = TargetOfHd<'u>\n",
    ),
    (
        "MeasureAnnotated",
        "type TargetOfHd() =\n    static member Lf = 1\n\n[<MeasureAnnotatedAbbreviation>]\ntype Hd<[<Measure>] 'u> = TargetOfHd\n",
    ),
    (
        "MeasureAnnotatedUnion",
        "type TargetOfHd =\n    | Lf\n    | Spare\n\n[<MeasureAnnotatedAbbreviation>]\ntype Hd<[<Measure>] 'u> = TargetOfHd\n",
    ),
    ("Measure", "[<Measure>]\ntype Hd\n"),
    (
        "MeasureAbbreviation",
        "[<Measure>]\ntype UnitOfHd\n\n[<Measure>]\ntype Hd = UnitOfHd^2\n",
    ),
    (
        "ExceptionAbbreviation",
        "exception TargetOfHd of int\n\nexception Hd = TargetOfHd\n",
    ),
    ("Generic", "type Hd<'a>() = class end\n"),
    (
        "GenericStatic",
        "type Hd<'a>() =\n    static member Lf = 1\n",
    ),
    (
        "Arities",
        "type Hd() = class end\n\ntype Hd<'a>() =\n    static member Lf = 1\n",
    ),
    (
        "BesideGeneric",
        "type Hd() =\n    static member Lf = 1\n\ntype Hd<'a>() =\n    static member Lf = 1\n",
    ),
    (
        "InheritedByGeneric",
        "type Hd() =\n    static member Lf = 1\n\ntype Hd<'a>() =\n    inherit Hd()\n",
    ),
    (
        "StaticBesideGeneric",
        "[<AbstractClass; Sealed>]\ntype Hd =\n    static member Lf = 1\n\ntype Hd<'a>() = class end\n",
    ),
    (
        "AbbreviationBesideUnitParameter",
        "type TargetOfHd() =\n    static member Lf = 1\n\ntype Hd = TargetOfHd\n\ntype Hd<[<Measure>] 'u> = int<'u>\n",
    ),
    (
        "Event",
        "type Hd() =\n    static let raised = Event<int>()\n\n    [<CLIEvent>]\n    static member Lf = raised.Publish\n",
    ),
    (
        "UnionEvent",
        "type Hd =\n    | Spare\n    | Spare2\n\n    static let raised = Event<int>()\n\n    [<CLIEvent>]\n    static member Lf = raised.Publish\n",
    ),
    (
        "RecordEvent",
        "type Hd =\n    { InHd : int }\n\n    static let raised = Event<int>()\n\n    [<CLIEvent>]\n    static member Lf = raised.Publish\n",
    ),
    (
        "UnionGenerated",
        "type Hd =\n    | Spare\n    | Spare2\n\n    [<System.Runtime.CompilerServices.CompilerGenerated>]\n    static member Lf () = 1\n",
    ),
];

/// Things to which `[<CompiledName>]` gives a name in the metadata that is not
/// F#'s, by the one it renames and the namespace that holds it. In the source `$`
/// is the name F# knows and `@` the other. Each is two shapes: `$` is the probed
/// name in one, and `@` in the other, where F# finds nothing.
const RENAMED: &[(&str, &str, &str, &str)] = &[
    (
        "Class",
        "Hd",
        "",
        "[<CompiledName(\"@\")>]\ntype $() =\n    static member Lf = 1\n",
    ),
    (
        "Union",
        "Hd",
        "",
        "[<CompiledName(\"@\")>]\ntype $ =\n    | Lf\n    | Spare\n",
    ),
    (
        "Generic",
        "Hd",
        "",
        "[<CompiledName(\"@\")>]\ntype $<'a>() =\n    static member Lf = 1\n",
    ),
    (
        "Abbreviation",
        "Hd",
        "",
        "type TargetOfHd() =\n    static member Lf = 1\n\n[<CompiledName(\"@\")>]\ntype $ = TargetOfHd\n",
    ),
    (
        "AutoOpenClass",
        "Hd",
        "",
        "[<AutoOpen>]\nmodule Auto =\n    [<CompiledName(\"@\")>]\n    type $() =\n        static member Lf = 1\n",
    ),
    (
        "AutoOpenValue",
        "Hd",
        "",
        "[<AutoOpen>]\nmodule Auto =\n    [<CompiledName(\"@\")>]\n    let $ = {| Lf = {| Th = 1 |} |}\n",
    ),
    (
        "AutoOpenLiteral",
        "Hd",
        "",
        "[<AutoOpen>]\nmodule Auto =\n    [<Literal; CompiledName(\"@\")>]\n    let $ = 1\n",
    ),
    (
        "AutoOpenFunction",
        "Hd",
        "",
        "[<AutoOpen>]\nmodule Auto =\n    [<CompiledName(\"@\")>]\n    let $ (x : int) = x\n",
    ),
    (
        "AutoOpenType",
        "Hd",
        "",
        "[<AutoOpen>]\ntype Statics =\n    [<CompiledName(\"@\")>]\n    static member $ = {| Lf = 1 |}\n",
    ),
    (
        "Property",
        "Lf",
        "",
        "type Hd() =\n    [<CompiledName(\"@\")>]\n    static member $ = {| Th = 1 |}\n",
    ),
    (
        "Getter",
        "Lf",
        "",
        "type Hd() =\n    static member $\n        with [<CompiledName(\"@\")>] get () = 1\n",
    ),
    (
        "AutoProperty",
        "Lf",
        "",
        "type Hd() =\n    [<CompiledName(\"@\")>]\n    static member val $ = 1 with get, set\n",
    ),
    (
        "Method",
        "Lf",
        "",
        "type Hd() =\n    [<CompiledName(\"@\")>]\n    static member $ (x : int) = x\n",
    ),
    (
        "Event",
        "Lf",
        "",
        "type Hd() =\n    static let raised = Event<int>()\n\n    [<CLIEvent; CompiledName(\"@\")>]\n    static member $ = raised.Publish\n",
    ),
    (
        "Inherited",
        "Lf",
        "",
        "type BaseOfHd() =\n    [<CompiledName(\"@\")>]\n    static member $ = 1\n\ntype Hd() =\n    inherit BaseOfHd()\n",
    ),
    (
        "UnionProperty",
        "Lf",
        "",
        "type Hd =\n    | Spare\n    | Spare2\n\n    [<CompiledName(\"@\")>]\n    static member $ = 1\n",
    ),
    (
        "RecordProperty",
        "Lf",
        "",
        "type Hd =\n    { InHd : int }\n\n    [<CompiledName(\"@\")>]\n    static member $ = 1\n",
    ),
    (
        "ExceptionProperty",
        "Lf",
        "",
        "exception Hd of int with\n    [<CompiledName(\"@\")>]\n    static member $ = 1\n",
    ),
    (
        "Value",
        "Lf",
        "",
        "module Hd =\n    [<CompiledName(\"@\")>]\n    let $ = {| Th = 1 |}\n",
    ),
    (
        "Mutable",
        "Lf",
        "",
        "module Hd =\n    [<CompiledName(\"@\")>]\n    let mutable $ = 1\n",
    ),
    (
        "Literal",
        "Lf",
        "",
        "module Hd =\n    [<Literal; CompiledName(\"@\")>]\n    let $ = 1\n",
    ),
    (
        "Function",
        "Lf",
        "",
        "module Hd =\n    [<CompiledName(\"@\")>]\n    let $ (x : int) = x\n",
    ),
    (
        "ActivePattern",
        "Lf",
        "",
        "module Hd =\n    [<CompiledName(\"@\")>]\n    let (|$|_|) (x : int) = if x > 2 then Some x else None\n",
    ),
    (
        "ClassInModule",
        "Lf",
        "",
        "module Hd =\n    [<CompiledName(\"@\")>]\n    type $() =\n        static member Th = 1\n",
    ),
    (
        "ClassInNamespace",
        "Lf",
        ".Hd",
        "[<CompiledName(\"@\")>]\ntype $() =\n    static member Th = 1\n",
    ),
];

/// The names under which the metadata shows what F# calls `Hd` or `Lf`, or does
/// not name at all, held by types that F# does call so. Its own [`METADATA_PROBES`]
/// use them.
const METADATA_NAMES: &str = "type Hd() =\n    static member get_Lf () = 1\n    \
     static member set_Lf () = 1\n    static member add_Lf () = 1\n    \
     static member NewLf = 1\n    static member IsLf = 1\n    static member Tag = 1\n    \
     static member Tags = 1\n    static member LfModule = 1\n    \
     static member LfException = 1\n    static member Invoke = 1\n    \
     static member CompareTo = 1\n\n\
     type HdModule() =\n    static member Lf = 1\n\n\
     type HdException() =\n    static member Lf = 1\n";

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

/// What a type called `Hd` holds as the leaf, one of two things of the name in one
/// namespace. `$` is its type parameters, and `#` tells it from the other of the two.
const HELD_BY_A_TYPE: &[(&str, &str)] = &[
    ("Nothing", "type Hd$() = class end\n"),
    ("Property", "type Hd$() =\n    static member Lf = 1\n"),
    (
        "InternalProperty",
        "type Hd$() =\n    static member internal Lf = 1\n",
    ),
    (
        "PrivateProperty",
        "type Hd$() =\n    static member private Lf = 1\n",
    ),
    (
        "InternalOverload",
        "type Hd$() =\n    static member Lf (x : int) = x\n    static member internal Lf (x : string) = x\n",
    ),
    (
        "Inherited",
        "type BaseOfHd#() =\n    static member Lf = 1\n\ntype Hd$() =\n    inherit BaseOfHd#()\n",
    ),
    (
        "InheritedInternal",
        "type BaseOfHd#() =\n    static member internal Lf = 1\n\ntype Hd$() =\n    inherit BaseOfHd#()\n",
    ),
    (
        "AccessorsMethod",
        "type Hd$() =\n    static member get_Lf () = 1\n",
    ),
    (
        "RenamedProperty",
        "type Hd$() =\n    [<CompiledName(\"ElsewhereOfLf\")>]\n    static member Lf = 1\n",
    ),
    (
        "PropertyRenamedToIt",
        "type Hd$() =\n    [<CompiledName(\"Lf\")>]\n    static member ElsewhereOfLf = 1\n",
    ),
    (
        "SwappedProperties",
        "type Hd$() =\n    [<CompiledName(\"ElsewhereOfLf\")>]\n    static member Lf = 1\n\n    [<CompiledName(\"Lf\")>]\n    static member ElsewhereOfLf = 1\n",
    ),
    (
        "InternalType",
        "type internal Hd$() =\n    static member Lf = 1\n",
    ),
    ("Case", "type Hd$ =\n    | Lf\n    | Spare\n"),
    (
        "InternalCase",
        "type Hd$ =\n    internal\n    | Lf\n    | Spare\n",
    ),
];

/// What a module called `Hd` holds as the leaf, the other of the two things.
const HELD_BY_A_MODULE: &[(&str, &str)] = &[
    ("Nothing", "module Hd =\n    let Unrelated = 1\n"),
    ("Value", "module Hd =\n    let Lf = 1\n"),
    ("InternalValue", "module Hd =\n    let internal Lf = 1\n"),
    ("HiddenValue", "module internal Hd =\n    let Lf = 1\n"),
    ("Class", "module Hd =\n    type Lf() = class end\n"),
    (
        "InternalClass",
        "module Hd =\n    type internal Lf() = class end\n",
    ),
];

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
        "AutoOpenSharedCompiledName",
        "[<AutoOpen>]\nmodule Auto =\n    [<CompiledName(\"Shared\")>]\n    let Hd (x : int) = x\n\n    [<CompiledName(\"Shared\")>]\n    let Unrelated (x : string) = x\n",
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
    // `[<Hd>]` is one of these first, whatever is called `Hd`.
    (
        "Attribute",
        "type HdAttribute() =\n    inherit System.Attribute()\n",
    ),
    (
        "AutoOpenAttribute",
        "[<AutoOpen>]\nmodule Auto =\n    type HdAttribute() =\n        inherit System.Attribute()\n",
    ),
];

/// Things that F# rejects a use of, by an attribute they have, in a source where `!`
/// stands for the attribute.
const REFUSED: &[(&str, &str)] = &[
    ("Class", "!\ntype Hd() =\n    static member Lf = 1\n"),
    ("Generic", "!\ntype Hd<'a>() =\n    static member Lf = 1\n"),
    (
        "Abbreviation",
        "type TargetOfHd() =\n    static member Lf = 1\n\n!\ntype Hd = TargetOfHd\n",
    ),
    ("Union", "!\ntype Hd =\n    | Lf\n    | Spare\n"),
    ("Enum", "!\ntype Hd =\n    | Lf = 1\n    | Spare = 2\n"),
    (
        "Module",
        "!\nmodule Hd =\n    let Lf = 1\n    type Lf() = class end\n",
    ),
    (
        "StaticProperty",
        "type Hd() =\n    !\n    static member Lf = 1\n",
    ),
    ("UnionCase", "type Hd =\n    | ! Lf\n    | Spare\n"),
    ("Value", "module Hd =\n    !\n    let Lf = 1\n"),
    (
        "ClassInModule",
        "module Hd =\n    !\n    type Lf() =\n        static member Th = 1\n",
    ),
    (
        "AbbreviationInModule",
        "module Hd =\n    type TargetOfLf() =\n        static member Th = 1\n\n    !\n    type Lf = TargetOfLf\n",
    ),
    (
        "ModuleInModule",
        "module Hd =\n    !\n    module Lf =\n        let Th = 1\n        type Th() = class end\n",
    ),
    ("Case", "type Cases =\n    | ! Hd\n    | Spare\n"),
    ("CaseOfUnion", "!\ntype Cases =\n    | Hd\n    | Spare\n"),
    ("Exception", "!\nexception Hd of int\n"),
    (
        "AutoOpenValue",
        "[<AutoOpen>]\nmodule Auto =\n    !\n    let Hd = {| Lf = {| Th = 1 |} |}\n",
    ),
];

/// The attributes by which F# rejects a use of what has one.
const REFUSALS: &[(&str, &str)] = &[
    ("Obsolete", "[<System.Obsolete(\"\", true)>]"),
    (
        "Message",
        "[<CompilerMessage(\"\", 10001, IsError = true)>]",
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
        "GenericAbbreviation",
        "",
        "type TargetOfHd<'a>() =\n    static member Lf = 1\n\ntype internal Hd<'a> = TargetOfHd<'a>\n",
    ),
    (
        "GenericAbbreviationInModule",
        "",
        "module Hd =\n    type TargetOfLf<'a>() =\n        static member Th = 1\n\n    type internal Lf<'a> = TargetOfLf<'a>\n",
    ),
    (
        "PublicAbbreviationInModule",
        "",
        "module internal Hd =\n    type TargetOfLf() =\n        static member Th = 1\n\n    type Lf = TargetOfLf\n",
    ),
    (
        "PublicAbbreviationInAutoOpenModule",
        "",
        "type TargetOfHd() =\n    static member Lf = 1\n\n[<AutoOpen>]\nmodule internal Auto =\n    type Hd = TargetOfHd\n",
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
        "Attribute",
        "",
        "type internal HdAttribute() =\n    inherit System.Attribute()\n",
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
/// hold the leaf, and one for each to lack it.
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
    "MetadataNames",
];

/// The shapes one in the file's own namespace is paired with, if it is not a rival,
/// and one that is [`Shape::is_a_question_of_sight`] anywhere: nothing, something
/// that F# reads by each of its orders, and what the metadata's names are F#'s for.
const FEW: &[&str] = &[
    "Nothing",
    "ModuleLiteral",
    "TypeStaticProperty",
    "NameAutoOpenClass",
    "MetadataNames",
];

/// What a [`Shape`]'s scope is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scope {
    /// A namespace, which has a public type of another name.
    Namespace,
    /// A namespace with nothing in it but the shape.
    BareNamespace,
    /// A module.
    Module,
    /// A module that is not public, though what it holds would be.
    InternalModule,
}

/// One thing, or a type and the module beside it, that a scope holds under `Hd`.
struct Shape {
    name: String,
    scope: Scope,
    /// The declarations, by the namespace that holds them: the shape's own, or
    /// one below it.
    declared: Vec<(&'static str, String)>,
    /// Two of [`HELD_TOGETHER`]: what is in question is inside the scope, so it
    /// is paired with one that holds nothing.
    alone: bool,
}

impl Shape {
    /// Whether it has a type with a unit of measure among its parameters.
    fn has_a_unit_parameter(&self) -> bool {
        self.declared
            .iter()
            .any(|(_, source)| source.contains("<[<Measure>] 'u>"))
    }

    /// Whether what is in question is that the thing is seen at all. Anything
    /// beside it shows that, so it is paired with a [`FEW`] alone.
    fn is_a_question_of_sight(&self) -> bool {
        self.name.starts_with("Renamed") || self.scope != Scope::Namespace
    }

    fn new(name: String, declared: Vec<(&'static str, String)>) -> Shape {
        Shape {
            name,
            scope: Scope::Namespace,
            declared,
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
        out.push(Shape::new(
            format!("Module{name}"),
            vec![("", module(held))],
        ));
        if !VALUES.contains(name) {
            out.push(Shape::new(
                format!("Namespace{name}"),
                vec![(".Hd", (*held).to_string())],
            ));
        }
    }
    for (a, first, first_fits) in HELD_TOGETHER {
        for (b, second, second_fits) in HELD_TOGETHER {
            // F# rejects two types, modules or values under one name.
            let kind = |name: &'static str| match name.trim_start_matches("Internal") {
                "Class" | "Exception" | "PlainException" | "Abbreviation" => "Type",
                "RenamedLiteral" => "Value",
                other => other,
            };
            if a == b || kind(a) == kind(b) && !a.ends_with("Case") {
                continue;
            }
            let held = format!("{first}\n{second}");
            out.push(Shape {
                alone: true,
                ..Shape::new(format!("Module{a}And{b}"), vec![("", module(&held))])
            });
            if *first_fits && *second_fits {
                out.push(Shape {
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
        // F# lets no namespace share a type's or a module's name in one assembly,
        // but it may share a case's.
        for (case, beside, _) in HELD_TOGETHER.iter().filter(|(n, ..)| n.ends_with("Case")) {
            out.push(Shape {
                alone: true,
                ..Shape::new(
                    format!("Namespace{case}AndNamespace{name}"),
                    vec![
                        (".Hd", (*beside).to_string()),
                        (".Hd.Lf", (*held).to_string()),
                    ],
                )
            });
        }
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
            out.push(Shape::new(
                format!("Type{ty}BesideModule{held}"),
                vec![("", source)],
            ));
        }
    }
    // Two things of the name in one namespace: a type and one with a parameter, or either
    // beside a module.
    let types = |which: &'static str, parameters: &'static str| {
        HELD_BY_A_TYPE.iter().map(move |(name, source)| {
            let source = source.replace('$', parameters).replace('#', which);
            (format!("{which}{name}"), source)
        })
    };
    let modules = HELD_BY_A_MODULE
        .iter()
        .map(|(name, source)| (format!("Module{name}"), (*source).to_string()));
    let modules: Vec<(String, String)> = modules.collect();
    let plain: Vec<(String, String)> = types("Plain", "").collect();
    let generic: Vec<(String, String)> = types("Generic", "<'a>").collect();
    for (firsts, seconds) in [(&plain, &generic), (&plain, &modules), (&generic, &modules)] {
        for (a, first) in firsts {
            for (b, second) in seconds {
                out.push(Shape {
                    alone: true,
                    ..Shape::new(
                        format!("Together{a}And{b}"),
                        vec![("", format!("{first}\n{second}"))],
                    )
                });
            }
        }
    }
    for (name, declared) in NAMES {
        out.push(Shape::new(
            format!("Name{name}"),
            vec![("", (*declared).to_string())],
        ));
    }
    for (name, declared) in REFUSED {
        for (refusal, attribute) in REFUSALS {
            let declared = declared.replace('!', attribute);
            out.push(Shape::new(format!("{refusal}{name}"), vec![("", declared)]));
        }
    }
    for (name, renamed, below, declared) in RENAMED {
        for (which, known, compiled) in [
            ("From", *renamed, "ElsewhereOfHd"),
            ("To", "ElsewhereOfHd", *renamed),
        ] {
            let declared = declared.replace('$', known).replace('@', compiled);
            out.push(Shape::new(
                format!("Renamed{which}{name}"),
                vec![(*below, declared)],
            ));
        }
    }
    out.push(Shape::new(
        "MetadataNames".to_string(),
        vec![("", METADATA_NAMES.to_string())],
    ));
    // What a module called `Hd` holds as `Lf` in the tables, one that is opened
    // holds as `Hd`.
    let together = HELD_TOGETHER.iter().map(|(name, held, _)| (name, held));
    let together = together.filter(|(name, _)| HELD.iter().all(|(n, _)| n != *name));
    for (name, held) in HELD.iter().map(|(name, held)| (name, held)).chain(together) {
        let declared = held.replace("Lf", "Hd").replace("Th", "Lf");
        out.push(Shape {
            scope: Scope::Module,
            ..Shape::new(format!("Opened{name}"), vec![("", declared)])
        });
    }
    for name in ["Nothing", "Literal", "Class", "Case", "Module"] {
        let declared = find(HELD, name).replace("Lf", "Hd").replace("Th", "Lf");
        out.push(Shape {
            scope: Scope::InternalModule,
            ..Shape::new(format!("OpenedHidden{name}"), vec![("", declared)])
        });
    }
    for (name, below, declared) in INTERNAL {
        for (scope, prefix) in [
            (Scope::Namespace, "Internal"),
            (Scope::BareNamespace, "BareInternal"),
        ] {
            out.push(Shape {
                scope,
                ..Shape::new(
                    format!("{prefix}{name}"),
                    vec![(*below, (*declared).to_string())],
                )
            });
        }
    }
    for name in ["Measure", "MeasureAbbreviation"] {
        out.push(Shape {
            scope: Scope::BareNamespace,
            ..Shape::new(
                format!("Bare{name}"),
                vec![("", find(TYPES, name).to_string())],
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

/// Add to `out` the namespace or the module `namespace` with `shape` in it, under
/// `head`.
fn declare(out: &mut String, namespace: &str, shape: &Shape, head: &str) {
    let anchor = match shape.scope {
        Scope::Namespace => "type Anchor() = class end\n\n",
        Scope::BareNamespace => "",
        Scope::Module | Scope::InternalModule => {
            let (within, module) = namespace.rsplit_once('.').expect("a module's path");
            let internal = match shape.scope {
                Scope::InternalModule => "internal ",
                _ => "",
            };
            let held: String = shape
                .declared
                .iter()
                .map(|(_, held)| held.as_str())
                .collect();
            let held = indented(&format!("let anchor = 1\n{}", under(&held, head)));
            let _ = write!(
                out,
                "namespace {within}\n\nmodule {internal}{module} =\n{held}\n"
            );
            return;
        }
    };
    let _ = write!(out, "namespace {namespace}\n\n{anchor}");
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
    let opened = Everywhere::ALL
        .into_iter()
        .filter(|&e| e != Everywhere::Core);
    for path in opened.filter_map(Everywhere::path) {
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

/// The uses of `Hd`, whole lines. None may bind `Hd`, as a pattern of that name
/// alone would where there is no such case: the file's own `Hd` then answers for
/// every other probe in it.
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
    "let a3 () = Hd.Lf<int>.Th\n",
    "let q2 () = nameof Hd.Lf\n",
    "let n1 () = new Hd ()\n",
    "[<Hd>]\nlet h1 = 1\n",
    "let o1 () = Hd.Lf 1\n",
    "let o2 () = Hd.Lf \"\"\n",
];

/// The uses of the names in [`METADATA_NAMES`], whole lines.
const METADATA_PROBES: &[&str] = &[
    "let m1 () = Hd.get_Lf\n",
    "let m2 () = Hd.set_Lf\n",
    "let m3 () = Hd.add_Lf\n",
    "let m4 () = Hd.NewLf\n",
    "let m5 () = Hd.IsLf\n",
    "let m6 () = Hd.Tag\n",
    "let m7 () = Hd.Tags\n",
    "let m8 () = Hd.LfModule\n",
    "let m9 () = Hd.LfException\n",
    "let m10 () = Hd.Invoke\n",
    "let m11 () = Hd.CompareTo\n",
    "let m12 () = HdModule.Lf\n",
    "let m13 () = HdException.Lf\n",
];

/// What of the library is open in every file: the root, and what its
/// `[<assembly: AutoOpen>]` attributes name; and what looks as if it were.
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
    /// Its part of a namespace that is open in every file, but only as FSharp.Core
    /// declares it: no attribute of the library's names it.
    Core,
}

impl Everywhere {
    const ALL: [Everywhere; 5] = [
        Everywhere::Root,
        Everywhere::Namespace,
        Everywhere::Module,
        Everywhere::Shared,
        Everywhere::Core,
    ];

    /// The path the attribute names, which the root has none of.
    fn path(self) -> Option<&'static str> {
        match self {
            Everywhere::Root => None,
            Everywhere::Namespace => Some("Contest.Everywhere"),
            Everywhere::Module => Some("Contest.EverywhereModule"),
            Everywhere::Shared => Some("System"),
            Everywhere::Core => Some("Microsoft.FSharp.Collections"),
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
    "NameAttribute",
    "NamespaceNamespaceClass",
    "InternalModule",
    "InternalAbbreviation",
    "InternalCase",
    "InternalAutoOpenModule",
    "RenamedFromClass",
    "RenamedFromProperty",
    "RenamedFromValue",
    "RenamedFromAutoOpenClass",
    "RenamedFromAutoOpenValue",
    "RenamedToClass",
    "RenamedToProperty",
    "NamespaceCaseAndNamespaceClass",
];

/// Where a pair's first scope is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum First {
    /// A namespace opened before the second's.
    Opened,
    /// The same, and the project has something of its own at the second's path: a
    /// namespace or a module.
    OpenedBeforeShared { with_a_namespace: bool },
    /// The same, the second's being opened by the last name of its path, past an
    /// `open` of what holds it.
    OpenedBeforeShort,
    /// The probe's own namespace.
    Enclosing,
    /// Opened in every file, the second's being opened in this one.
    Everywhere,
    /// The same, the second's being the probe's own namespace.
    EverywhereEnclosing,
    /// Not in scope: the paths into it are written in full.
    InFull,
}

impl First {
    /// Its name in the manifest.
    fn label(self) -> &'static str {
        match self {
            First::Opened => "Opened",
            First::OpenedBeforeShared {
                with_a_namespace: true,
            } => "OpenedBeforeSharedWithANamespace",
            First::OpenedBeforeShared {
                with_a_namespace: false,
            } => "OpenedBeforeSharedWithAModule",
            First::OpenedBeforeShort => "OpenedBeforeShort",
            First::Enclosing => "Enclosing",
            First::Everywhere => "Everywhere",
            First::EverywhereEnclosing => "EverywhereEnclosing",
            First::InFull => "InFull",
        }
    }

    fn is_a_namespace_of_its_own(self) -> bool {
        matches!(self, First::Enclosing | First::EverywhereEnclosing)
    }

    /// The probe file. The library is a friend of half of them.
    fn file_name(self) -> String {
        match self {
            First::Enclosing | First::EverywhereEnclosing => "Stranger.fs".to_string(),
            _ => format!("{FRIEND}.fs"),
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
/// [`FEW`]; those and what may have nothing public in it, where the project has
/// something too, and with the rivals where they are opened by a short name; what is
/// open in every file with each rival; and each shape alone where paths are written in
/// full.
fn rows(shapes: &[Shape]) -> Vec<Row> {
    let rivals = indices(shapes, RIVALS);
    let few = indices(shapes, FEW);
    let mut out = Vec::new();
    let is_one_too_many = |shape: usize, other: usize| {
        shapes[shape].is_a_question_of_sight() && !few.contains(&other)
    };
    let mut add = |place: First, first: usize, head: &str, seconds: Vec<usize>| {
        let (one, two): (Vec<usize>, Vec<usize>) = seconds
            .into_iter()
            .filter(|&second| !is_one_too_many(first, second) && !is_one_too_many(second, first))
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
            } else if place == First::Opened && is_a_rival {
                paired.clone()
            } else if place == First::Opened || is_a_rival {
                rivals.clone()
            } else {
                few.clone()
            };
            add(place, first, "Hd", seconds);
        }
    }
    let shared = paired.iter().copied();
    let shared = shared.filter(|&i| few.contains(&i) || shapes[i].scope != Scope::Namespace);
    let shared: Vec<usize> = shared.collect();
    for with_a_namespace in [false, true] {
        for &first in &few {
            let place = First::OpenedBeforeShared { with_a_namespace };
            let others = shared.iter().copied().filter(|&second| second != first);
            add(place, first, "Hd", others.collect());
        }
    }
    let short: Vec<usize> = (0..shapes.len())
        .filter(|i| shared.contains(i) || rivals.contains(i))
        .collect();
    for &first in &few {
        add(First::OpenedBeforeShort, first, "Hd", short.clone());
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
    for first in 0..shapes.len() {
        add(First::InFull, first, "Hd", vec![0]);
    }
    out.sort_by_key(|row| (row.place, row.one_scope));
    out
}

/// The rows, by the file they are probed in: a few hundred pairs, all with their
/// first scopes at one place. F#'s time grows faster than a file.
///
/// Where the project has something at the paths of the second scopes, one file has one
/// first scope. That would otherwise be the second of another row, and shared too.
fn jobs(rows: &[Row]) -> Vec<&[Row]> {
    let is_one_file = |a: &Row, b: &Row| {
        let shares = matches!(a.place, First::OpenedBeforeShared { .. });
        (a.place, a.one_scope) == (b.place, b.one_scope) && (!shares || a.first == b.first)
    };
    let mut jobs = Vec::new();
    for mut rest in rows.chunk_by(is_one_file) {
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
    probes: Vec<Probe>,
    first: usize,
    second: usize,
    head: String,
}

impl Pair {
    /// Its key in the manifest.
    fn label(&self, place: First, shapes: &[Shape]) -> String {
        let (first, second) = (&shapes[self.first].name, &shapes[self.second].name);
        let everywhere = Everywhere::ALL.into_iter();
        let mut everywhere = everywhere.filter(|e| self.head.starts_with(&format!("Ew{e:?}")));
        match everywhere.next() {
            Some(e) => format!("{}, {e:?}: {first} then {second}", place.label()),
            None => format!("{}: {first} then {second}", place.label()),
        }
    }
}

/// A file of probes: `rows`, all with their first scope at one place.
struct ProbeFile {
    source: String,
    /// The `open`s of the project module.
    module_opens: Vec<(usize, usize)>,
    pairs: Vec<Pair>,
}

const MODULE_OPEN: &str = "open Mine.Lib\n";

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
        source.push_str("module Mine.Probe\n\n");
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
            if matches!(
                place,
                First::Opened | First::OpenedBeforeShared { .. } | First::OpenedBeforeShort
            ) {
                let _ = writeln!(source, "    open {first}");
            }
            if place == First::OpenedBeforeShort {
                let (within, last) = namespace.rsplit_once('.').expect("a path");
                let _ = writeln!(source, "    open {within}\n    open {last}");
            } else if !matches!(place, First::EverywhereEnclosing | First::InFull) {
                let _ = writeln!(source, "    open {namespace}");
            }
            // The metadata's names are used beside the shape that holds them, and
            // where a shape is alone. (FCS says nothing of a path that ends in an
            // instance method with overloads, which `CompareTo` alone would be.)
            let is_beside = [row.first, second]
                .into_iter()
                .any(|shape| shapes[shape].name == "MetadataNames");
            let mut probes: Vec<&str> = Vec::new();
            if !is_beside {
                probes.extend(PROBES);
            }
            if is_beside || row.one_scope {
                probes.extend(METADATA_PROBES);
                probes.retain(|probe| is_beside || !probe.contains("CompareTo"));
            }
            let written = match place {
                First::InFull => format!("{first}.Hd"),
                _ => row.head.clone(),
            };
            let probes = probes.into_iter().map(|probe| {
                let at = source.len();
                source.push_str(&indented(&under(probe, &written)));
                Probe {
                    name: Probe::all_in(probe).remove(0).name,
                    at: at..source.len(),
                }
            });
            pairs.push(Pair {
                probes: probes.collect(),
                first: row.first,
                second,
                head: row.head.clone(),
            });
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

/// Whether `ty` has two properties, each called in the metadata what F# calls the other,
/// as `SwappedProperties` of [`HELD_BY_A_TYPE`] does. The walk finds a property by its
/// name in the metadata, so there it takes one for the other (#2197). FCS gives a
/// property's documentation comment id by its F# name, so comparing those doesn't show
/// that.
fn swaps_names(env: &AssemblyEnv, ty: EntityHandle) -> bool {
    let has = |name: &str| {
        let mut members = env.entity(ty).members.iter();
        members.any(|member| matches!(member, Member::Property(p) if p.name == name))
    };
    has("Lf") && has("ElsewhereOfLf")
}

/// The full name of the member or the union case `res`.
fn full_name(env: &AssemblyEnv, res: Resolution) -> String {
    let (holder, name) = match res {
        Resolution::Member { parent, idx } => {
            let name = match env.member_at(parent, idx) {
                Member::Method(m) => &m.name,
                Member::Property(p) => &p.name,
                Member::Field(f) => &f.name,
                Member::Event(e) => &e.name,
            };
            (parent, name.as_str())
        }
        Resolution::UnionCase { union, case } => (union, env.union_case_name(union, case)),
        _ => panic!("neither a member nor a union case: {res:?}"),
    };
    let chain = env.enclosing_chain(holder);
    let namespace = &env.entity(chain[0]).namespace;
    let holders = chain.iter().map(|&ty| &env.entity(ty).name);
    let path: Vec<&str> = namespace
        .iter()
        .chain(holders)
        .map(String::as_str)
        .collect();
    format!("{}.{name}", path.join("."))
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

/// What one file of probes gave.
struct Graded {
    /// How many names of a library's are answered past the `open`.
    committed: usize,
    /// For each pair that has a scope with nothing in it, what it answers.
    answers: Vec<(String, Answers)>,
    /// For each probe of the other pairs, the pairs in which it answers something, and all
    /// that it is in.
    contested: BTreeMap<String, (usize, usize)>,
    /// For each pair in which the walk takes the wrong value or case for `Hd` itself: that
    /// and what F# takes, with the probes where they do. The walk does so without the `open`
    /// too.
    known: BTreeMap<String, BTreeMap<String, Vec<String>>>,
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
    let mut own = "namespace Mine\n\nmodule Lib =\n    let libAnchor = 1\n".to_string();
    if let First::OpenedBeforeShared { with_a_namespace } = place {
        let shared: BTreeSet<usize> = rows.iter().flat_map(|row| &row.seconds).copied().collect();
        let mut firsts = rows.iter().map(|row| row.first);
        assert!(
            firsts.all(|first| !shared.contains(&first)),
            "a first scope is shared"
        );
        for second in shared {
            let path = namespace_of(&shapes[second], "Hd");
            let _ = if with_a_namespace {
                write!(own, "\nnamespace {path}\n\ntype SharedAnchor = class end\n")
            } else {
                let (within, module) = path.rsplit_once('.').expect("a module's path");
                write!(
                    own,
                    "\nnamespace {within}\n\nmodule {module} =\n    let sharedAnchor = 1\n"
                )
            };
        }
    }
    let files = vec![
        ("Lib.fs".to_string(), own),
        (place.file_name(), probe.source.clone()),
    ];
    let tree: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    let (_, written) = fixture_tree("own_module_contest_grid", &tree);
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
        let i = probe
            .pairs
            .partition_point(|pair| pair.probes[0].at.start <= at);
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
        commits(proj, 1, probe.pairs[0].probes[0].at.start)
            .into_iter()
            // FCS says nothing of the arguments of a type it does not find.
            .filter(|(range, _)| text_at(*range) != "int")
            .collect()
    };
    // The answers about the library: not what a probe binds, nor `nameof`.
    let ranges_of_the_librarys = |answers: &[(TextRange, Resolution)]| -> Vec<TextRange> {
        let is_the_librarys = |res: &Resolution| {
            matches!(
                res,
                Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
            )
        };
        let answers = answers.iter().filter(|(_, res)| is_the_librarys(res));
        let ranges = answers.map(|&(range, _)| range);
        ranges.filter(|&range| text_at(range) != "nameof").collect()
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
    let mut committed = 0;
    let mut answers = Vec::new();
    let mut contested = BTreeMap::new();
    let mut known: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    let mut failures = Vec::new();
    for (reading, env) in envs {
        // Where the reader left out a type of a namespace, no name is answered past an
        // `open` of that. So the partial readings are asked only about what is open in
        // every file.
        if *reading != Reading::Whole && place != First::EverywhereEnclosing {
            continue;
        }
        let proj = fold(&files, env);
        let ours = commits_of(&proj);
        let fcs_agrees = |range: TextRange, res: Resolution| {
            let pair = pair_at(usize::from(range.start()));
            let pair_has = |holds: fn(&Shape) -> bool| {
                holds(&shapes[pair.first]) || holds(&shapes[pair.second])
            };
            // F# counts a unit of measure among a type's parameters. The metadata has nothing
            // for one, but the signature of an abbreviation does.
            let ty = match res {
                Resolution::Entity(ty) | Resolution::UnionCase { union: ty, .. } => Some(ty),
                _ => None,
            };
            let is_erased = ty.is_some_and(|ty| env.entity(ty).kind != EntityKind::Abbreviation);
            let counts_a_unit = is_erased && pair_has(Shape::has_a_unit_parameter);
            if matches!(res, Resolution::Member { parent, .. } if swaps_names(env, parent)) {
                return false;
            }
            let agrees = |u: &NormalisedProjectUse| {
                if counts_a_unit {
                    names_but_for_parameters(env, &proj, &paths, res, u)
                } else {
                    names(env, &proj, &paths, res, u)
                }
            };
            let mut records = records_at(range).into_iter();
            if res == Resolution::Unresolved {
                return records.next().is_none();
            }
            records.any(|u| agrees(u) || agrees(&source_named(u, &pair.head)))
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
            // Which value or case has a name by itself doesn't depend on the `open` of a
            // project module, and the walk has it wrong in some of these pairs (#999,
            // #2097, #2101, #2104, #2171, #2205). The manifest has each of those.
            let is_a_value = matches!(
                res,
                Resolution::Member { .. } | Resolution::UnionCase { .. }
            );
            if is_the_walks && is_a_value && text_at(range) == pair.head {
                let theirs = records_at(range);
                let theirs = theirs.into_iter().map(|u| render_fcs(Some(u)));
                let theirs: BTreeSet<String> = theirs.collect();
                let theirs: Vec<String> = theirs.into_iter().collect();
                let theirs = match theirs.as_slice() {
                    [] => "nothing".to_string(),
                    theirs => theirs.join(" or "),
                };
                let key = format!(
                    "{reading:?} {}: {} is wrong",
                    pair.label(place, shapes),
                    pair.head
                );
                let mut probes = pair.probes.iter();
                let probe = probes.find(|probe| probe.at.contains(&at));
                let probe = probe.expect("an answer in a probe").name.clone();
                let answer = format!("{}, not {theirs}", full_name(env, res));
                let answers = known.entry(key).or_default();
                answers.entry(answer).or_default().push(probe);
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
        failures.extend(unmodelled_project_binder_failures(
            &format!("{reading:?} {place:?}"),
            &proj,
            &written,
            &fcs,
        ));
        if *reading != Reading::Whole {
            continue;
        }
        let (with, without) = (
            ranges_of_the_librarys(&ours),
            ranges_of_the_librarys(&alone),
        );
        committed += with.len();
        for pair in &probe.pairs {
            if one_scope {
                let answers_of_it = Answers::of(&pair.probes, &with, &without);
                answers.push((pair.label(place, shapes), answers_of_it));
                continue;
            }
            for p in &pair.probes {
                let (answered, all) = contested.entry(p.name.clone()).or_insert((0, 0));
                *answered += usize::from(!p.those_in(&with).is_empty());
                *all += 1;
            }
        }
    }
    Graded {
        committed,
        answers,
        contested,
        known,
        failures,
    }
}

/// Every pair held to FCS, and what it answers to the manifest.
#[test]
fn a_name_two_library_scopes_may_supply_is_fcs_answer() {
    let shapes = shapes();
    let library = ensure_own_module_library_built(&rival_library());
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
    let mut failures: Vec<&String> = graded.iter().flat_map(|(_, g)| &g.failures).collect();
    // The wrong answers first.
    failures.sort_by_key(|failure| !failure.contains("we commit"));
    eprintln!(
        "own_module_contest_grid: {} shapes, {} pairs, {committed} names answered",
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
    let mut contested: BTreeMap<(First, String), (usize, usize)> = BTreeMap::new();
    for (i, g) in &graded {
        for (probe, (answered, all)) in &g.contested {
            let place = jobs[*i][0].place;
            let of_both = contested.entry((place, probe.clone())).or_default();
            of_both.0 += answered;
            of_both.1 += all;
        }
    }
    let contested = contested
        .into_iter()
        .filter(|(_, (answered, _))| *answered > 0)
        .map(|((place, probe), (answered, all))| {
            (
                format!("{}, contested: the probe {probe}", place.label()),
                format!("answers in {answered} of {all}"),
            )
        });
    let answers = graded.iter().flat_map(|(_, g)| &g.answers);
    let answers = answers.map(|(pair, answers)| (pair.clone(), answers.of_few()));
    let known = graded.iter().flat_map(|(_, g)| &g.known);
    let known = known.map(|(pair, wrong)| {
        let wrong = wrong.iter();
        let wrong = wrong.map(|(answer, probes)| format!("{answer}, in {}", probes.join(" ")));
        (pair.clone(), wrong.collect::<Vec<_>>().join("; "))
    });
    let entries = answers.chain(contested).chain(known);
    let manifest = Manifest::from_keyed(entries).expect("manifest entries");
    check_manifest(
        "own_module_contest_grid",
        &manifest,
        &regenerate("own_module_contest_grid::"),
    );
}
