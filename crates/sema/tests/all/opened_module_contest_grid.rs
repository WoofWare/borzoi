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
//! probe file that opens two, some of them by a short name past an `open` of what
//! holds it ([`First::OpenedBeforeShort`]). A module or a namespace that holds two things
//! called `Lf` ([`HELD_TOGETHER`]) is beside an empty scope alone.
//!
//! What a library has open in every file ([`Everywhere`]) is a scope too. That
//! holds its shapes under names of their own, beside each of the rivals. The project
//! may have something at the path of one too ([`First::OpenedBeforeShared`]). And
//! each shape is probed in no scope, by paths written in full ([`First::InFull`]).
//!
//! The metadata does not call everything what F# calls it: a `[<CompiledName>]`
//! renames a thing there alone ([`RENAMED`]), and a property's accessors, a case's
//! constructor and a module beside a type of its name have names there that are
//! not F#'s, or not all ([`METADATA_NAMES`]).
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
//! by themselves ([`a_protected_member_withholds_its_namesake`]). And each scope here
//! is one by the path that the file writes, so the other ways for F# to have
//! something open are too ([`what_a_path_does_not_say_is_open_withholds_a_name`]).

use std::collections::{BTreeMap, BTreeSet, HashSet};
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
use borzoi_assembly::{Access, Ecma335Assembly, Entity, Member};
use borzoi_cst::syntax::TextRange;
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
    /// More than one thing may be what F# reads, or it is not what it seems: a type
    /// and the module beside it both hold the next name, or a public and an internal
    /// member do; or a unit of measure is among a type's parameters. Past a project
    /// module the walk may decline, whatever it does without one.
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
/// in what a type inherits from a generic one, as something the reader leaves
/// out, or as a type that F# passes over in most expressions. Those of [`INTERNAL`]
/// and [`RENAMED`] are more.
/// Without a project module open it answers the beginning of such a path, and
/// with one nothing of it.
const UNSEEN: &[&str] = &[
    "ModulePrivate",
    "ModuleSharedCompiledName",
    "ModuleMeasureAbbreviation",
    "ModuleAbbreviatedUnitParameter",
    "ModuleMeasureAnnotated",
    "ModuleInternalClass",
    "ModuleGeneric",
    "ModuleGenericWithoutThird",
    "ModuleGenericStruct",
    "ModuleGenericStaticClass",
    "ModuleGenericDelegate",
    "ModuleTypeBesideModule",
    "ModuleAbbreviatedStaticClass",
    "ModulePrivateCase",
    "TypePrivateUnion",
    "TypeInheritedFromGeneric",
    "TypeUnionEvent",
    "TypeRecordEvent",
    "TypeUnionGenerated",
    "ObsoleteModuleInModule",
    "MessageModuleInModule",
];

impl Shape {
    fn is_unseen(&self) -> bool {
        self.internal
            || self.name.starts_with("Renamed")
            || self.scope != Scope::Namespace
            || UNSEEN.contains(&self.name.as_str())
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
    // Two of them hold the next name, or F# counts the parameters otherwise.
    let is_contested =
        |name: &str| ["StaticBesideModule", "GenericBesideModule", "UnitParameter"].contains(&name);
    for (name, held) in HELD {
        let contested = is_contested(name);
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
            let kind = |name: &'static str| match name.trim_start_matches("Internal") {
                "Class" | "Exception" | "PlainException" | "Abbreviation" => "Type",
                "RenamedLiteral" => "Value",
                other => other,
            };
            if a == b || kind(a) == kind(b) && !a.ends_with("Case") {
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
        // F# lets no namespace share a type's or a module's name in one assembly,
        // but it may share a case's.
        for (case, beside, _) in HELD_TOGETHER.iter().filter(|(n, ..)| n.ends_with("Case")) {
            out.push(Shape {
                contested: true,
                internal: case.starts_with("Internal"),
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
        out.push(Shape {
            contested: *name == "UnitParameter",
            ..Shape::new(format!("Type{name}"), vec![("", (*declared).to_string())])
        });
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
            contested: is_contested(name),
            ..Shape::new(format!("Opened{name}"), vec![("", declared)])
        });
    }
    for name in ["Nothing", "Literal", "Class", "Case", "Module"] {
        let declared = find(HELD, name).replace("Lf", "Hd").replace("Th", "Lf");
        out.push(Shape {
            scope: Scope::InternalModule,
            internal: true,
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
                contested: *name == "Overload" || name.contains("Beside"),
                internal: true,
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

/// What the library holds for the tests beside the grid's.
const LENT: &str = "\
namespace global

type InRoot() =
    static member Lf = 1

[<AutoOpen>]
module ContestLender =
    module LentByTheRoot =
        module Held =
            module String =
                let length = 1

namespace Contest.Everywhere.LentByAttribute.Held

module String =
    let length = 1

namespace Control

type Async<'a>() = class end

namespace Contest.BesideCore

type Var() = class end

type SpecialFolder =
    | Desktop = 1

module Shown =
    type InShown() = class end

namespace Contest

module internal HiddenHeld =
    module String =
        let length = 1

namespace Guarded

module Shown =
    type InShown() = class end

namespace Contest.WithUnit

type Anchor() = class end

[<MeasureAnnotatedAbbreviation>]
type Environment<[<Measure>] 'u> = System.DateTime
";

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
    out.push_str(LENT);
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

/// What of a library's each probe names, somewhere among the opened pairs. A pattern
/// of three names is answered nowhere.
const ANSWERED: &[(&str, &[&str])] = &[
    ("let e2 () = Hd.Lf", &["case", "member", "type"]),
    ("let e3 () = Hd.Lf.Th", &["case", "member", "type"]),
    ("let t2 (x : Hd.Lf) = x", &["type"]),
    ("let t3 (x : Hd.Lf.Th) = x", &["type"]),
    ("| Hd.Lf -> 1", &["case", "type"]),
    ("let b1 (x : Hd) = x", &["type"]),
    ("let g1 (x : Hd<int>) = x", &["type"]),
    ("let v1 () = Hd", &["case", "member", "type"]),
    ("let c1 () = Hd ()", &["case", "member", "type"]),
    ("let a2 () = Hd<int>.Lf", &["case", "member", "type"]),
    ("let a3 () = Hd.Lf<int>.Th", &["case", "member", "type"]),
    ("let q2 () = nameof Hd.Lf", &["case", "member", "type"]),
    ("let n1 () = new Hd ()", &["type"]),
    ("[<Hd>]", &["type"]),
    ("let o1 () = Hd.Lf 1", &["case", "member", "type"]),
    ("let o2 () = Hd.Lf \"\"", &["case", "member", "type"]),
    ("let m1 () = Hd.get_Lf", &["member", "type"]),
    ("let m2 () = Hd.set_Lf", &["member", "type"]),
    ("let m3 () = Hd.add_Lf", &["member", "type"]),
    ("let m4 () = Hd.NewLf", &["member", "type"]),
    ("let m5 () = Hd.IsLf", &["member", "type"]),
    ("let m6 () = Hd.Tag", &["member", "type"]),
    ("let m7 () = Hd.Tags", &["member", "type"]),
    ("let m8 () = Hd.LfModule", &["member", "type"]),
    ("let m9 () = Hd.LfException", &["member", "type"]),
    ("let m10 () = Hd.Invoke", &["member", "type"]),
    ("let m11 () = Hd.CompareTo", &["member", "type"]),
    ("let m12 () = HdModule.Lf", &["member", "type"]),
    ("let m13 () = HdException.Lf", &["member", "type"]),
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
    let all_pairs = std::env::var_os("BORZOI_CONTEST_ALL_PAIRS").is_some();
    let mut out = Vec::new();
    let is_one_too_many = |shape: usize, other: usize| {
        shapes[shape].is_a_question_of_sight() && !few.contains(&other)
    };
    let mut add = |place: First, first: usize, head: &str, seconds: Vec<usize>| {
        let (one, two): (Vec<usize>, Vec<usize>) = seconds
            .into_iter()
            .filter(|&second| {
                all_pairs || !is_one_too_many(first, second) && !is_one_too_many(second, first)
            })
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
    let shared = paired.iter().copied();
    let shared = shared.filter(|&i| few.contains(&i) || shapes[i].scope != Scope::Namespace);
    let shared: Vec<usize> = shared.collect();
    for with_a_namespace in [false, true] {
        for &first in &few {
            let place = First::OpenedBeforeShared { with_a_namespace };
            add(place, first, "Hd", shared.clone());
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
            pairs.push(Pair {
                at: source.len(),
                first: row.first,
                second,
                head: row.head.clone(),
            });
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
            for probe in probes {
                source.push_str(&indented(&under(probe, &written)));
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
/// (#2097), and a private case (#2104), a function that shares its compiled name
/// (#2171), and what is internal does to a friend (#999), and so does a type in
/// the file's own namespace to a value opened in every file (#2101).
fn loses_its_name(place: First, first: &Shape, second: &Shape, res: Resolution) -> bool {
    matches!(
        res,
        Resolution::UnionCase { .. } | Resolution::Member { .. }
    ) && [
        "NameCase",
        "NameAutoOpenValue",
        "NameAutoOpenCase",
        "RenamedFromAutoOpenValue",
        "RenamedFromAutoOpenFunction",
        "ObsoleteCase",
        "MessageCase",
        "ObsoleteAutoOpenValue",
        "MessageAutoOpenValue",
    ]
    .contains(&first.name.as_str())
        && (second.name == "TypeMeasure"
            || second.name == "NameAutoOpenSharedCompiledName"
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

/// Whether the metadata shows a public constructor of `ty`.
fn has_a_constructor(env: &AssemblyEnv, ty: EntityHandle) -> bool {
    env.entity(ty).members.iter().any(|member| {
        matches!(member, Member::Method(m) if m.is_constructor && m.access == Access::Public)
    })
}

struct Graded {
    committed: usize,
    /// The lines of the probes that name something of a library, with what kind of
    /// thing.
    answered: BTreeSet<(String, &'static str)>,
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
    let mut answered = BTreeSet::new();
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
            // The walk takes what a library adds to a namespace of FSharp.Core's to
            // be open in every file, and answers a bare value there with a project
            // module open or not (#2205).
            let is_a_value_of_cores =
                pair.head.starts_with("EwCore") && matches!(res, Resolution::Member { .. });
            if is_the_walks
                && text_at(range) == pair.head
                && (is_a_value_of_cores || loses_its_name(place, first, second, res))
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
            for &(range, res) in &ours {
                let kind = match res {
                    Resolution::Entity(_) => "type",
                    Resolution::Member { .. } => "member",
                    Resolution::UnionCase { .. } => "case",
                    _ => continue,
                };
                committed += 1;
                if place == First::Opened {
                    let line = line_at(usize::from(range.start()));
                    answered.insert((line.to_string(), kind));
                }
            }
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

        // What the walk answers without the module open, by the path it is in.
        let answered: HashSet<TextRange> = ours.iter().map(|&(range, _)| range).collect();
        let mut paths: BTreeMap<(usize, usize), Vec<(TextRange, Resolution)>> = BTreeMap::new();
        for (range, res) in alone {
            let path = path_at(usize::from(range.start()));
            paths.entry(path).or_default().push((range, res));
        }
        for (path, answers) in paths {
            let pair = pair_at(path.0);
            let (first, second) = (&shapes[pair.first], &shapes[pair.second]);
            let line = line_at(path.0);
            let is_expression = line.contains("() = ") && !line.contains("new ");
            let excused =
                |shape: &Shape| shape.contested && !(is_expression && shape.module_has_the_value);
            let ends = |range: TextRange| usize::from(range.end()) == path.1;
            // To its last name, or to a member or a case that what follows is
            // member access on.
            let walk_reads = answers.iter().any(|&(range, res)| {
                let is_a_value = matches!(
                    res,
                    Resolution::Member { .. } | Resolution::UnionCase { .. }
                );
                ends(range) || is_a_value
            });
            // F# rejects an expression that ends at a type without a constructor,
            // unless it reads the path otherwise. (It constructs a struct, whose
            // constructor may not be in the metadata. The walk doesn't.)
            let is_rejected = is_expression
                && answers.iter().any(|&(range, res)| {
                    ends(range)
                        && matches!(res, Resolution::Entity(ty) if !has_a_constructor(env, ty))
                });
            let is_seen = !first.is_unseen() && !second.is_unseen();
            if excused(first)
                || excused(second)
                || is_rejected
                || !(walk_reads || fcs_reads(path) && is_seen)
            {
                continue;
            }
            for (range, res) in answers {
                if fcs_agrees(range, res) && !answered.contains(&range) {
                    failures.push(format!(
                        "{place:?} {} then {}: `{}` in `{line}`: {res:?} without the open, and declined with it at {:?}",
                        first.name,
                        second.name,
                        text_at(range),
                        proj.file(1).decline_site(range),
                    ));
                }
            }
        }
    }
    Graded {
        committed,
        answered,
        failures,
    }
}

/// Each pair of scopes, held to FCS, and where one of them holds nothing to the
/// same file without the `open`. And each probe answers something of each kind that
/// it can ([`ANSWERED`]), so none asks nothing.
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
        "opened_module_contest_grid: {} shapes, {} pairs, {committed} library names committed",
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
    let answered: BTreeSet<(&str, &str)> = graded
        .iter()
        .flat_map(|(_, g)| g.answered.iter().map(|(line, kind)| (line.as_str(), *kind)))
        .collect();
    let expected: BTreeSet<(&str, &str)> = ANSWERED
        .iter()
        .flat_map(|(line, kinds)| kinds.iter().map(|kind| (*line, *kind)))
        .collect();
    assert_eq!(answered, expected, "what the probes answer has moved");
}

/// What F# reads at each `used` of the file `probe`, which comes after the project's
/// module `Mine.Lib`, by its full name; and whether what the walk answers there is
/// that, `None` where it answers nothing.
fn readings(
    probe: &str,
    used: &str,
    env: &AssemblyEnv,
    refs: &[&Path],
) -> Vec<(Option<String>, Option<bool>)> {
    let files = [
        (
            "Lib.fs",
            "namespace Mine\n\nmodule Lib =\n    let libAnchor = 1\n",
        ),
        ("Probe.fs", probe),
    ];
    let (_, written) = fixture_tree("opened_module_readings", &files);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let json = invoke_fcs_dump_project_with_refs(
        &paths.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        refs,
    );
    let fcs = parse_fcs_uses_project(&json, &written);
    let files = files.map(|(name, source)| (name.to_string(), source.to_string()));
    let proj = fold(&files, env);
    let ours = commits(&proj, 1, 0);
    let ends = probe.match_indices(used).map(|(at, _)| at + used.len());
    ends.map(|end| {
        let theirs = fcs[1].uses.iter().find(|u| u.end == end);
        let answer = ours
            .iter()
            .find(|(range, _)| usize::from(range.end()) == end)
            .map(|&(_, res)| theirs.is_some_and(|u| names(env, &proj, &paths, res, u)));
        (theirs.and_then(|u| u.full_name.clone()), answer)
    })
    .collect()
}

/// F# opens more than what is at the path that a file writes, or its own namespace's:
/// what an `[<AutoOpen>]` module of the root or an `[<assembly: AutoOpen>]` namespace
/// holds under that path, or something an earlier `open` names; at the root what is in
/// `Microsoft`; and in a `rec` block a module that comes after the `open`. Each row has
/// one of these, or two libraries' things at one path, and F# reads the used name there
/// or records it otherwise than the walk. And without it, as the row's replacement has
/// it, both read the same.
#[test]
fn what_a_path_does_not_say_is_open_withholds_a_name() {
    let library = ensure_opened_module_rival_built(&rival_library());
    let guarded = ensure_assembly_fixture_built();
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
        guarded,
    ]);
    let length = "String.length";
    let core_length = "Microsoft.FSharp.Core.String.length";
    let rows = [
        (
            "module LentByTheRoot.Held.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "ContestLender.LentByTheRoot.Held.String.length",
            ("LentByTheRoot", "Kept"),
            core_length,
        ),
        (
            "module LentByAttribute.Held.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "Contest.Everywhere.LentByAttribute.Held.String.length",
            (".Held", ".Kept"),
            core_length,
        ),
        (
            "module Probe\n\nopen LentByTheRoot.Held\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "ContestLender.LentByTheRoot.Held.String.length",
            ("open LentByTheRoot.Held\n", ""),
            core_length,
        ),
        (
            "module Probe\n\nopen LentByAttribute.Held\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "Contest.Everywhere.LentByAttribute.Held.String.length",
            ("open LentByAttribute.Held\n", ""),
            core_length,
        ),
        (
            "module Probe\n\nopen Contest.BesideCore\nopen global.FSharp.Quotations\nopen Mine.Lib\n\n\
             let use1 (x : Var) = x\n",
            "Var",
            "Microsoft.FSharp.Quotations.Var",
            ("open global.FSharp.Quotations\n", ""),
            "Contest.BesideCore.Var",
        ),
        // What an earlier `open` holds, and only the library's friends see.
        (
            "module Probe\n\nopen Contest\nopen HiddenHeld\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "Contest.HiddenHeld.String.length",
            ("open HiddenHeld\n", ""),
            core_length,
        ),
        // One `open` of two namespaces: the library's and FSharp.Core's.
        (
            "module Probe\n\nopen Control\nopen Mine.Lib\n\nlet use1 (x : Async<int>) = x\n",
            "Async",
            "Control.Async",
            ("open Control\n", ""),
            "Microsoft.FSharp.Control.Async",
        ),
        (
            "module rec Probe\n\nopen Later\n\nlet use1 () = String.length\n\n\
             module Later =\n    module String =\n        let length = 1\n",
            length,
            "Probe.Later.String.length",
            ("open Later\n", ""),
            core_length,
        ),
        (
            "module Probe\n\nmodule rec Block =\n    open Later\n\n    let use1 () = String.length\n\n    \
             module Later =\n        module String =\n            let length = 1\n",
            length,
            "Probe.Block.Later.String.length",
            ("    open Later\n", ""),
            core_length,
        ),
        (
            "namespace rec Probe\n\nopen Later\n\nmodule Block =\n    let use1 () = String.length\n\n\
             module Later =\n    module String =\n        let length = 1\n",
            length,
            "Probe.Later.String.length",
            ("open Later\n", ""),
            core_length,
        ),
        // A type that another holds, and an `open type` brings.
        (
            "module Probe\n\nopen type Guarded.Outer\nopen Mine.Lib\n\nlet use1 () = InRoot.Lf\n",
            "InRoot.Lf",
            "Guarded.Outer.InRoot.Lf",
            ("open type Guarded.Outer\n", ""),
            "InRoot.Lf",
        ),
        (
            "module Probe\n\nopen Contest.BesideCore\nopen type System.Environment\nopen Mine.Lib\n\n\
             let use1 (x : SpecialFolder) = x\n",
            "SpecialFolder",
            "System.Environment.SpecialFolder",
            ("open type System.Environment\n", ""),
            "Contest.BesideCore.SpecialFolder",
        ),
        // A module of the library's at the path of another's namespace.
        (
            "module Probe\n\nopen Mine.Lib\n\nlet use1 (x : Guarded.Shown.InShown) = x\n",
            ".Shown",
            "Guarded.Shown",
            ("Guarded", "Contest.BesideCore"),
            "Contest.BesideCore.Shown",
        ),
    ];
    for (probe, used, reads, (what, instead), then_reads) in rows {
        let read = |probe: &str| readings(probe, used, &env, &[library, guarded]);
        assert_eq!(read(probe), [(Some(reads.to_string()), None)], "{probe}");
        assert_eq!(probe.matches(what).count(), 1, "{what:?} in {probe}");
        let without = probe.replace(what, instead);
        let expected = [(Some(then_reads.to_string()), Some(true))];
        assert_eq!(read(&without), expected, "{without}");
    }
}

/// In an expression F# reads a type that has no parameters before those of its name
/// that have. So `Environment<'u>`, an abbreviation as a library of units has them,
/// does not withhold it, though the metadata has nothing of that.
#[test]
fn an_abbreviation_with_a_unit_leaves_its_namesake_answered() {
    let library = ensure_opened_module_rival_built(&rival_library());
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let probe = "module Probe\n\nopen System\nopen Contest.WithUnit\nopen Mine.Lib\n\n\
                 let use1 () = Environment.NewLine\n";
    let read = readings(probe, "Environment.NewLine", &env, &[library]);
    let system = "System.Environment.NewLine".to_string();
    assert_eq!(read, [(Some(system), Some(true))]);
}

/// F# reads an active pattern's own parameters as expressions, and the walk does not
/// know of every pattern which they are: not of one that a parameter binds (#2136),
/// one whose definition returns a function, or one that is some function by another
/// name. So past an opened module what is among the arguments of these is not read as
/// a pattern, as what is among a case's is.
#[test]
fn an_active_pattern_of_unknown_parameters_withholds_its_arguments() {
    let env = env_of(&[&ensure_fsharp_core_dll(), &ensure_system_runtime_dll()]);
    let read = |probe: &str| readings(probe, " Option", &env, &[]);
    for (defined, bound) in [
        ("", "((|Given|_|) : int -> int -> unit option) "),
        ("let (|Given|_|) (y : int) = fun (x : int) -> x = y\n", ""),
        (
            "let equals (y : int) (x : int) = (x = y)\nlet (|Given|_|) = equals\n",
            "",
        ),
    ] {
        let probe = format!(
            "module Probe\n\nopen Mine.Lib\n\n{defined}\
             let use1 {bound}(Option : {{| None : int |}}) x =\n    \
             match x with\n    | Given Option.None -> 1\n    | _ -> 0\n"
        );
        let value = Some("Option".to_string());
        assert_eq!(read(&probe), [(value, None)], "{probe}");
        let of_a_case = probe.replace("| Given", "| Some");
        let core = Some("Microsoft.FSharp.Core.Option".to_string());
        assert_eq!(read(&of_a_case), [(core, Some(true))], "{of_a_case}");
    }
}

/// `type W = X` abbreviates the type `X`, or declares a case of that name where there
/// is no such type, and the walk may not know which (#2143). A case does not head a
/// path, so where there may be none F# may read the value that stands before it.
#[test]
fn an_abbreviation_that_may_be_a_case_withholds_the_value_before_it() {
    let library = ensure_opened_module_rival_built(&rival_library());
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let probe = "module Probe\n\nopen Contest.TypeStaticProperty\nopen Mine.Lib\n\n\
                 let Hd = {| Lf = 1 |}\n\n[<AutoOpen>]\nmodule rec Block =\n    type W = Hd\n\n\
                 let use1 () = Hd.Lf\n";
    let read = |probe: &str| readings(probe, "() = Hd", &env, &[library]);
    let value = || Some("Probe.Hd".to_string());
    assert_eq!(read(probe), [(value(), None)]);
    let abbreviates_another = probe.replace("type W = Hd", "type W = int");
    assert_eq!(read(&abbreviates_another), [(value(), Some(true))]);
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
        let probe = format!(
            "module Probe\n\n{opens}open Mine.Lib\n\ntype Derived() =\n    \
             inherit Guarded.Kept.Hd()\n    member _.Inside = Hd.Lf\n\n\
             let outside () = Hd.Lf\n"
        );
        let expected = [derived_reads, "Guarded.Shown.Hd.Lf"]
            .map(|reads| (Some(reads.to_string()), is_answered.then_some(true)));
        let read = readings(&probe, "Hd.Lf", &env, &[library]);
        assert_eq!(read, expected, "past {opens:?}");
    }
}
