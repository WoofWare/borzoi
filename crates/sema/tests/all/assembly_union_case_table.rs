//! The **assembly union-case table**: every spelling F# allows for reaching —
//! or shadowing — a union case of a referenced assembly, each probe graded
//! against FCS.
//!
//! `Some`, `None`, `Ok`, `Error` and their siblings are FSharp.Core union cases
//! that reach every file through an `open` nobody writes: FSharp.Core's
//! `[<assembly: AutoOpen("Microsoft.FSharp.Core")>]`, which folds the
//! namespace's non-`[<RequireQualifiedAccess>]` union cases into bare scope at
//! position 0, below everything the file itself declares or opens. The same
//! cases arrive through an explicit `open` of a referenced namespace or module,
//! and through a qualified path (`Option.Some`, `Result.Ok`).
//!
//! The shadowing rules are FCS's, not a precedence ladder:
//!
//! - **expression position** reads FCS's `eUnqualifiedItems`, latest write
//!   wins — a later union case, exception, value or `open type` static of the
//!   name takes it, and so does a **constructible type** (class, struct,
//!   delegate), whose name enters the same table for construction. A record,
//!   union, interface or abbreviation does not.
//! - **pattern position** reads `ePatItems`: union cases, exceptions,
//!   active-pattern cases and literals. A type or a plain value never shadows
//!   a case there.
//!
//! Each row is one file — plus, for the project-half rows, the Compile-order
//! files before it — and each probe is one written name in it. Every probe
//! asserts two things:
//!
//! - **certain-implies-exact**: when we commit, FCS's record at the same span
//!   names the same symbol — the same union case of the same union in the same
//!   assembly, or the same project declaration;
//! - **its pinned verdict**, in both directions: [`Ours::Commit`] must commit
//!   (the must-commit obligation on the shapes this slice exists to answer),
//!   and [`Ours::Defer`] must not, so a guard that starts committing a shape we
//!   chose to decline is as visible as one that stops committing.
//!
//! FCS's own answer is **pinned** per probe too ([`Probe::fcs`]): agreement
//! between the two sides cannot catch a row whose premise is wrong — a shadower
//! that does not in fact shadow — and the pin can.
//!
//! The referenced-assembly shadowers live in
//! `tests/fixtures/union_case_shadow_env`; each namespace there is opened only
//! by the rows written against it.

use borzoi_sema::test_support::missing::{Gap, lacking};
use std::path::{Path, PathBuf};

use crate::common::{
    FileUses, NormalisedProjectUse, ensure_abbrev_fixture_built,
    ensure_active_pattern_fixture_built, ensure_autoopen_fixture_built,
    ensure_case_pattern_autoopen_fixture_built, ensure_fsharp_core_dll,
    ensure_union_case_autoopen_fixture_built, ensure_union_case_shadow_fixture_built, fixture_file,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::test_support::{DeclaringEntity, StructuralName, certified_expected};
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject, resolve_project};

/// Our pinned verdict for a probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ours {
    /// We must commit, and to exactly FCS's symbol.
    Commit,
    /// We must not commit. The reason is the guard that declines it.
    Defer(&'static str),
}

/// One written name in a row.
struct Probe {
    /// The exact text of the name as written — a dotted path when FCS reports
    /// the use over the whole path (`Option.Some`), and a name with a `.` after
    /// it for the head of a dotted path alone (`Option.`).
    at: &'static str,
    /// Which occurrence of [`Self::at`] (0-based), matched at identifier
    /// boundaries.
    nth: usize,
    /// FCS's answer, pinned: `{assembly}:{full name}:{kind}` for a symbol of a
    /// referenced assembly, `proj:{full name}:{kind}` for one declared in the
    /// project, `-` for no symbol at this span. A constructor use renders its
    /// kind as `ctor`.
    fcs: &'static str,
    ours: Ours,
}

/// One row: a file, the Compile-order files before it, and its probes.
struct Row {
    label: &'static str,
    /// Labels of [`DECLS`] entries that precede the row in Compile order.
    decls: &'static [&'static str],
    src: &'static str,
    probes: &'static [Probe],
}

const SOME: &str = "FSharp.Core:Microsoft.FSharp.Core.Option<_>.Some:unioncase";
const NONE: &str = "FSharp.Core:Microsoft.FSharp.Core.Option<_>.None:unioncase";
const VSOME: &str = "FSharp.Core:Microsoft.FSharp.Core.ValueOption<_>.ValueSome:unioncase";
const VNONE: &str = "FSharp.Core:Microsoft.FSharp.Core.ValueOption<_>.ValueNone:unioncase";
const OK: &str = "FSharp.Core:Microsoft.FSharp.Core.Result<_,_>.Ok:unioncase";
const ERROR: &str = "FSharp.Core:Microsoft.FSharp.Core.Result<_,_>.Error:unioncase";
const CHOICE1OF2: &str = "FSharp.Core:Microsoft.FSharp.Core.Choice<_,_>.Choice1Of2:unioncase";
const CHOICE1OF3: &str = "FSharp.Core:Microsoft.FSharp.Core.Choice<_,_,_>.Choice1Of3:unioncase";

const fn commit(at: &'static str, nth: usize, fcs: &'static str) -> Probe {
    Probe {
        at,
        nth,
        fcs,
        ours: Ours::Commit,
    }
}

const fn defer(at: &'static str, nth: usize, fcs: &'static str, why: &'static str) -> Probe {
    Probe {
        at,
        nth,
        fcs,
        ours: Ours::Defer(why),
    }
}

/// Files that precede a row in Compile order, by label.
const DECLS: &[(&str, &str)] = &[
    (
        "ns_class",
        "namespace UcTable.NsClass\ntype Error(x: string) = member _.X = x\n",
    ),
    (
        "ns_union",
        "namespace UcTable.NsUnion\ntype U = Ok of int | Nope\n",
    ),
    (
        "other_class",
        "module UcTable.OtherClass\ntype Error(x: string) = member _.X = x\n",
    ),
    (
        "alias_auto_open",
        "namespace UcTable.Alias\ntype AO = AutoOpenAttribute\n[<AO>]\nmodule A =\n    let Some (x: int) = x + 1\n",
    ),
    (
        "hdr_alias",
        "namespace UcTable.Hdr\ntype AO = AutoOpenAttribute\n",
    ),
    (
        "hdr_module",
        "[<UcTable.Hdr.AO>]\nmodule UcTable.Hdr.Helpers\nlet Some (x: int) = x + 1\n",
    ),
    (
        "root_auto_open",
        "[<AutoOpen>]\nmodule UcRootAuto\nlet ValueSome (x: int) = x + 1\n",
    ),
    (
        "auto_open_union",
        "namespace UcTable.AoUnion\n[<AutoOpen>]\nmodule A =\n    type U = Some of int | None\n",
    ),
    (
        "auto_open_recognisers",
        "[<AutoOpen>]\n\
              module UcAutoRecognisers\n\
              let (|Past|) (d: int) (v: int) = v - d\n\
              let (|Between|_|) (d: int) (e: int) (v: int) = if v > d && v < e then Some v else None\n\
              let (|Near|_|) (d: int * int, e: int list) (v: int) = if v > fst d + e.Length then Some v else None\n\
              let (|Above|_|) (d: int option) (v: int) = if Some v > d then Some v else None\n",
    ),
    (
        "namespace_recogniser",
        "namespace UcTable.Own\n\
              [<AutoOpen>]\n\
              module A =\n\
              \x20   let (|Inner|_|) (d: int) (v: int) = if v > d then Some v else None\n",
    ),
    (
        "recogniser_and_possible_case",
        "module UcTable.Beside\n\
              let (|Close|_|) (d: int) (v: int) = if v < d then Some v else None\n\
              type OfClose = Close\n",
    ),
    (
        "rejected_case",
        "module UcTable.Rejected\n\
              type U = | [<System.Obsolete(\"\", true)>] Scale of int\n",
    ),
    (
        "low_and_left",
        "module UcTable.Others\n\
              let low = 7\n\
              let left = 7\n",
    ),
    (
        "unsettled_values",
        "module UcTable.Unsettled\n\
              open UcTable.Others\n\
              let (Past low hit) = 5\n\
              type Both = (int * int) option\n\
              let (Both.Some (left, right)) = Some (2, 3)\n",
    ),
    (
        "unsettled_values_of_a_namespace",
        "namespace UcTable.UnsettledSpace\n\
              open UcTable.Others\n\
              [<AutoOpen>]\n\
              module Held =\n\
              \x20   let (Past low hit) = 5\n",
    ),
    (
        "levels",
        "module UcTable.Levels\ntype Level = Full | Empty\n",
    ),
    (
        "unlisted",
        "module UcTable.Unlisted\n\
              [<AutoOpen>]\n\
              type Statics =\n\
              \x20   static member Anchor = 1\n",
    ),
    (
        "unsettled_case",
        "module UcTable.UnsettledCase\n\
              open UcTable.Levels\n\
              open UcTable.Unlisted\n\
              type Leveled = (Level * int) option\n\
              let (Leveled.Some (Full, count)) = Some (UcTable.Levels.Full, 5)\n",
    ),
    (
        "extern",
        "module UcTable.Native\n\
              [<System.Runtime.InteropServices.DllImport \"native\">]\n\
              extern int call(int x)\n",
    ),
];

const ROWS: &[Row] = &[
    // ---------------- the implicit fold, unshadowed ----------------
    Row {
        label: "base expression",
        decls: &[],
        src: "module UcR01\n\
              let a = Some 1\n\
              let b = None\n\
              let c = ValueSome 1\n\
              let d = ValueNone\n\
              let e : Result<int,string> = Ok 1\n\
              let f : Result<int,string> = Error \"x\"\n\
              let g : Choice<int,string> = Choice1Of2 1\n\
              let h = List.map Some [1]\n\
              let l = Some (Some 1)\n\
              let m : Choice<int,int,int> = Choice1Of3 1\n",
        probes: &[
            commit("Some", 0, SOME),
            commit("None", 0, NONE),
            commit("ValueSome", 0, VSOME),
            commit("ValueNone", 0, VNONE),
            commit("Ok", 0, OK),
            commit("Error", 0, ERROR),
            commit("Choice1Of2", 0, CHOICE1OF2),
            commit("Some", 1, SOME),
            commit("Some", 2, SOME),
            commit("Some", 3, SOME),
            commit("Choice1Of3", 0, CHOICE1OF3),
        ],
    },
    Row {
        label: "base qualified",
        decls: &[],
        src: "module UcR02\n\
              let i = Option.Some 2\n\
              let j : Result<int,string> = Result.Ok 3\n\
              let k = Option.None\n\
              let n = Option<int>.None\n",
        probes: &[
            commit("Option.Some", 0, SOME),
            commit("Result.Ok", 0, OK),
            commit("Option.None", 0, NONE),
            defer(
                "Option<int>.None",
                0,
                NONE,
                "a type-applied qualifier is not walked as a case path",
            ),
        ],
    },
    Row {
        label: "base qualified, then a member",
        decls: &[],
        src: "module UcR02Member\n\
              let a = Option.None.IsSome\n\
              let b = Option.Some.ToString\n",
        probes: &[
            commit("Option.None.", 0, NONE),
            commit("Option.Some.", 0, SOME),
        ],
    },
    Row {
        label: "base patterns",
        decls: &[],
        src: "module UcR03\n\
              let f x =\n    match x with\n    | Some (Some y) -> y\n    | Some None -> 0\n    | None -> 1\n\
              let g x = match x with Option.Some y -> y | Option.None -> 0\n\
              let h x = match x with | Some _ as s -> s | None -> None\n\
              let (Some z) = Some 1\n\
              let k (Some x) = x\n\
              let m = fun (Some x) -> x\n\
              let n = function Ok x -> x | Error (_: string) -> 0\n\
              let o x = match x with Some 1 | None -> 0 | Some _ -> 1\n\
              let p x = match x with ValueSome y -> y | ValueNone -> 0\n\
              let q (x: Choice<int,string>) = match x with Choice1Of2 a -> a | Choice2Of2 _ -> 0\n",
        probes: &[
            commit("Some", 0, SOME),
            commit("Some", 1, SOME),
            commit("Some", 2, SOME),
            commit("None", 0, NONE),
            commit("None", 1, NONE),
            commit("Option.Some", 0, SOME),
            commit("Option.None", 0, NONE),
            commit("Some", 3, SOME),
            commit("None", 2, NONE),
            commit("None", 3, NONE),
            commit("Some", 4, SOME),
            commit("Some", 5, SOME),
            commit("Some", 6, SOME),
            commit("Some", 7, SOME),
            commit("Ok", 0, OK),
            commit("Error", 0, ERROR),
            commit("Some", 8, SOME),
            commit("None", 4, NONE),
            commit("ValueSome", 0, VSOME),
            commit("ValueNone", 0, VNONE),
            commit("Choice1Of2", 0, CHOICE1OF2),
        ],
    },
    // ---------------- shadowed by this file ----------------
    Row {
        label: "local union before",
        decls: &[],
        src: "module UcR04\n\
              type U = Some of int | Nope\n\
              let a = Some 1\n\
              let f x = match x with Some y -> y | Nope -> 0\n\
              let b = None\n",
        probes: &[
            commit("Some", 1, "proj:UcR04.U.Some:unioncase"),
            commit("Some", 2, "proj:UcR04.U.Some:unioncase"),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "local union after",
        decls: &[],
        src: "module UcR05\n\
              let a = Some 1\n\
              type U = Some of int | Nope\n\
              let b = Some 2\n",
        probes: &[
            commit("Some", 0, SOME),
            commit("Some", 2, "proj:UcR05.U.Some:unioncase"),
        ],
    },
    Row {
        label: "local active pattern",
        decls: &[],
        src: "module UcR06\n\
              let (|Some|_|) (x: int) = if x > 0 then Option.Some x else Option.None\n\
              let f (x: int) = match x with Some y -> y | _ -> 0\n\
              let a = Some 1\n",
        probes: &[
            commit("Some", 1, "proj:UcR06.(|Some|_|).Some:activepatterncase"),
            commit("Some", 2, SOME),
        ],
    },
    Row {
        label: "local class evicts in expression only",
        decls: &[],
        src: "module UcR07\n\
              let before : Result<int,string> = Error \"x\"\n\
              type Error(x: string) = member _.X = x\n\
              let a = Error \"x\"\n\
              let f (x: Result<int,string>) = match x with Ok y -> y | Error _ -> 0\n\
              let b : Result<int,string> = Ok 1\n",
        probes: &[
            commit("Error", 0, ERROR),
            defer(
                "Error",
                2,
                "proj:UcR07.Error:ctor",
                "a constructible type takes the bare constructor slot",
            ),
            commit("Error", 3, ERROR),
            commit("Ok", 0, OK),
            commit("Ok", 1, OK),
        ],
    },
    Row {
        label: "local struct and record",
        decls: &[],
        src: "module UcR08\n\
              [<Struct>]\n\
              type Some = val V: int\n\
              type Ok = { V: int }\n\
              let a = Some\n\
              let b : Result<int,string> = Ok 1\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:UcR08.Some:ctor",
                "a struct takes the bare constructor slot",
            ),
            commit("Ok", 1, OK),
        ],
    },
    Row {
        label: "nested module scope",
        decls: &[],
        src: "module UcR09\n\
              module Inner =\n    type Error(x: string) = member _.X = x\n    type U = Some of int | Nope\n\
              let a : Result<int,string> = Error \"x\"\n\
              let b = Some 1\n\
              open Inner\n\
              let c = Error \"y\"\n\
              let d = Some 2\n",
        probes: &[
            commit("Error", 1, ERROR),
            commit("Some", 1, SOME),
            defer(
                "Error",
                2,
                "proj:UcR09.Inner.Error:ctor",
                "a constructible type takes the bare constructor slot",
            ),
            commit("Some", 2, "proj:UcR09.Inner.U.Some:unioncase"),
        ],
    },
    Row {
        label: "local exception",
        decls: &[],
        src: "module UcR10\n\
              exception Error of string\n\
              let a = Error \"x\"\n\
              let f x = match x with Error s -> s | _ -> \"\"\n\
              let b = Ok 1\n",
        probes: &[
            commit("Error", 1, "proj:UcR10.Error:type"),
            commit("Error", 2, "proj:UcR10.Error:type"),
            commit("Ok", 0, OK),
        ],
    },
    Row {
        label: "local rqa union",
        decls: &[],
        src: "module UcR11\n\
              [<RequireQualifiedAccess>]\n\
              type U = Some of int | None\n\
              let a = Some 1\n\
              let b = U.Some 1\n\
              let f x = match x with Some y -> y | None -> 0\n",
        probes: &[
            commit("Some", 1, SOME),
            commit("U.Some", 0, "proj:UcR11.U.Some:unioncase"),
            commit("Some", 2, SOME),
            commit("None", 1, NONE),
        ],
    },
    Row {
        label: "record fields of the name",
        decls: &[],
        src: "module UcR12\n\
              type R = { Some: int; None: string }\n\
              let a = Some 1\n",
        probes: &[commit("Some", 1, SOME)],
    },
    Row {
        label: "same-file auto-open module",
        decls: &[],
        src: "namespace UcR13\n\
              [<AutoOpen>]\n\
              module A =\n    type T = Some of int | Nope\n\
              module Use =\n    let a = Some 1\n    let b = None\n",
        probes: &[
            commit("Some", 1, "proj:UcR13.A.T.Some:unioncase"),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "same-file auto-open module after an explicit open",
        decls: &[],
        src: "namespace UcR13b\n\
              open Shadow.Plain\n\
              [<AutoOpen>]\n\
              module A =\n    type T = Circle of int | Square\n\
              module Use =\n    let a = Circle 1\n    let b = Empty\n",
        probes: &[
            commit("Circle", 1, "proj:UcR13b.A.T.Circle:unioncase"),
            commit(
                "Empty",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Plain.Shape.Empty:unioncase",
            ),
        ],
    },
    Row {
        label: "same-file auto-open type",
        decls: &[],
        src: "namespace UcR13c\n\
              [<AutoOpen>]\n\
              type Helpers =\n    static member Ok = 1\n\
              module Use =\n    let a = Ok\n    let b = None\n",
        probes: &[
            defer(
                "Ok",
                1,
                "proj:UcR13c.Helpers.Ok:member",
                "the walk does not fold a same-file auto-open type's statics",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "same-file auto-open module only using the name",
        decls: &[],
        src: "namespace UcR13h\n\
              [<AutoOpen>]\n\
              module A =\n    let bump x = match x with Some y -> Some (y + 1) | None -> None\n\
              module Use =\n    let a = Some 1\n    let f x = match x with None -> 0 | Some y -> y\n",
        probes: &[
            commit("Some", 2, SOME),
            commit("None", 2, NONE),
            commit("Some", 3, SOME),
        ],
    },
    Row {
        label: "same-file auto-open module declaring an exception",
        decls: &[],
        src: "namespace UcR13i\n\
              [<AutoOpen>]\n\
              module A =\n    exception Error of string\n\
              module Use =\n    let a = Error \"x\"\n    let b = Ok 1\n",
        probes: &[
            commit("Error", 1, "proj:UcR13i.A.Error:type"),
            commit("Ok", 0, OK),
        ],
    },
    Row {
        label: "same-file auto-open module declaring an active pattern",
        decls: &[],
        src: "namespace UcR13j\n\
              [<AutoOpen>]\n\
              module A =\n    let (|Some|_|) (x: int) = if x > 0 then Option.Some x else Option.None\n\
              module Use =\n    let f (x: int) = match x with Some y -> y | _ -> 0\n    let b = None\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:UcR13j.A.(|Some|_|).Some:activepatterncase",
                "the walk does not fold a same-file auto-open module's active patterns",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "recursive module declares the case later",
        decls: &[],
        src: "module rec UcR13d\n\
              let a = Some 1\n\
              let b = None\n\
              type U = Some of int | Other\n",
        probes: &[
            defer(
                "Some",
                0,
                "proj:UcR13d.U.Some:unioncase",
                "a rec block's cases are in scope before their declaration",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "recursive module binds a function of the name later",
        decls: &[],
        src: "module rec UcR13k\n\
              let f () = Some 1\n\
              let Some x = x + 1\n\
              let g () = None\n",
        probes: &[
            defer(
                "Some",
                0,
                "proj:UcR13k.Some:member",
                "a rec block's bindings are in scope before their declaration",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "a function head spelled like a case, then used",
        decls: &[],
        src: "module UcR13l\n\
              let Some x = x + 1\n\
              let a = Some 1\n\
              let b = None\n",
        probes: &[
            commit("Some", 1, "proj:UcR13l.Some:member"),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "recursive type group",
        decls: &[],
        src: "module UcR13e\n\
              type C() =\n    member _.M() = Some 1\n    member _.N() = None\n\
              and U = Some of int | Other\n\
              type V =\n    | Ok of int\n    | Fail\n    member this.Next = Ok 2\n",
        probes: &[
            commit("Some", 0, "proj:UcR13e.U.Some:unioncase"),
            commit("None", 0, NONE),
            commit("Ok", 1, "proj:UcR13e.V.Ok:unioncase"),
        ],
    },
    Row {
        label: "function head spelled like a case",
        decls: &[],
        src: "module UcR13f\n\
              let a : Result<int,string> = Error \"x\"\n\
              let f (x: int) = Some x\n",
        probes: &[commit("Error", 0, ERROR), commit("Some", 0, SOME)],
    },
    Row {
        label: "dotted heads spelled like a case",
        decls: &[],
        src: "module UcR13g\n\
              module Error =\n    let x = 1\n\
              type Ok =\n    static member Make = 2\n\
              let a = Error.x\n\
              let b = Ok.Make\n\
              let c : Result<int,string> = Error \"e\"\n",
        probes: &[
            commit("Error.x", 0, "proj:UcR13g.Error.x:member"),
            commit("Ok.Make", 0, "proj:UcR13g.Ok.Make:member"),
            commit("Error", 1, ERROR),
        ],
    },
    Row {
        label: "union case in a closed nested module",
        decls: &[],
        src: "module UcR14\n\
              module Inner =\n    type U = None | Other\n    let x = None\n\
              let y = None\n",
        probes: &[
            commit("None", 1, "proj:UcR14.Inner.U.None:unioncase"),
            commit("None", 2, NONE),
        ],
    },
    Row {
        label: "project module open",
        decls: &[],
        src: "module UcR15\n\
              module M =\n    type R = Ok of int | Bad\n\
              open M\n\
              let a = Ok 1\n\
              let f x = match x with Ok y -> y | Bad -> 0\n\
              let b : Result<int,string> = Error \"x\"\n",
        probes: &[
            commit("Ok", 1, "proj:UcR15.M.R.Ok:unioncase"),
            commit("Ok", 2, "proj:UcR15.M.R.Ok:unioncase"),
            commit("Error", 0, ERROR),
        ],
    },
    // ---------------- shadowed by an earlier file ----------------
    Row {
        label: "earlier file's class in the enclosing namespace",
        decls: &["ns_class"],
        src: "namespace UcTable.NsClass\n\
              module Use =\n    let a = Error \"x\"\n    let b = Ok 1\n",
        probes: &[
            defer(
                "Error",
                0,
                "proj:UcTable.NsClass.Error:ctor",
                "a constructible type takes the bare constructor slot",
            ),
            commit("Ok", 0, OK),
        ],
    },
    Row {
        label: "earlier file's union in the enclosing namespace",
        decls: &["ns_union"],
        src: "namespace UcTable.NsUnion\n\
              module Use =\n    let a = Ok 1\n    let f x = match x with Ok y -> y | Nope -> 0\n",
        probes: &[
            commit("Ok", 0, "proj:UcTable.NsUnion.U.Ok:unioncase"),
            commit("Ok", 1, "proj:UcTable.NsUnion.U.Ok:unioncase"),
        ],
    },
    Row {
        label: "earlier file's auto-open module spelled through an abbreviation",
        decls: &["alias_auto_open"],
        src: "namespace UcTable.Alias\n\
              module Use =\n    let a = Some 1\n    let b = None\n",
        probes: &[
            defer(
                "Some",
                0,
                "proj:UcTable.Alias.A.Some:member",
                "an earlier file's container only an abbreviation marks auto-open",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "earlier file's module header auto-opened through an abbreviation",
        decls: &["hdr_alias", "hdr_module"],
        src: "module UcTable.Hdr.Consumer\n\
              let a = Some 1\n\
              let b = None\n",
        probes: &[
            defer(
                "Some",
                0,
                "proj:UcTable.Hdr.Helpers.Some:member",
                "an earlier file declares a binder of the name",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "earlier file's auto-open module union in the namespace",
        decls: &["auto_open_union"],
        src: "namespace UcTable.AoUnion\n\
              module Use =\n    let f x = match x with Some v -> v | None -> 0\n    let a = Some 1\n",
        probes: &[
            commit("Some", 0, "proj:UcTable.AoUnion.A.U.Some:unioncase"),
            commit("None", 0, "proj:UcTable.AoUnion.A.U.None:unioncase"),
            commit("Some", 1, "proj:UcTable.AoUnion.A.U.Some:unioncase"),
        ],
    },
    Row {
        label: "earlier file's class, opened later",
        decls: &["other_class"],
        src: "module UcR18\n\
              let a : Result<int,string> = Error \"x\"\n\
              open UcTable.OtherClass\n\
              let b = Error \"x\"\n",
        probes: &[
            commit("Error", 0, ERROR),
            defer(
                "Error",
                1,
                "proj:UcTable.OtherClass.Error:ctor",
                "a constructible type takes the bare constructor slot",
            ),
        ],
    },
    // ---------------- shadowed by a referenced assembly ----------------
    Row {
        label: "assembly namespace union open",
        decls: &[],
        src: "module UcR19\n\
              open Shadow.Cases\n\
              let a = Ok 1\n\
              let b = Error \"x\"\n\
              let c = Some 1\n\
              let d = None\n\
              let f x = match x with Ok y -> y | Error _ -> 0\n\
              let g = Maybe.Some 1\n\
              let h = Option.Some 1\n",
        probes: &[
            commit(
                "Ok",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Alt.Ok:unioncase",
            ),
            commit(
                "Error",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Alt.Error:unioncase",
            ),
            commit(
                "Some",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Maybe<_>.Some:unioncase",
            ),
            commit(
                "None",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Maybe<_>.None:unioncase",
            ),
            commit(
                "Ok",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Alt.Ok:unioncase",
            ),
            commit(
                "Error",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Alt.Error:unioncase",
            ),
            commit(
                "Maybe.Some",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Maybe<_>.Some:unioncase",
            ),
            commit("Option.Some", 0, SOME),
        ],
    },
    Row {
        label: "assembly rqa union open",
        decls: &[],
        src: "module UcR20\n\
              open Shadow.Rqa\n\
              let a : Result<int,string> = Ok 1\n\
              let b = Alt.Ok 1\n",
        probes: &[
            commit("Ok", 0, OK),
            commit(
                "Alt.Ok",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Rqa.Alt.Ok:unioncase",
            ),
        ],
    },
    Row {
        label: "assembly class open",
        decls: &[],
        src: "module UcR21\n\
              let before : Result<int,string> = Error \"x\"\n\
              open Shadow.Classes\n\
              let a = Error \"x\"\n\
              let b = Ok 1\n\
              let c = None\n\
              let f (x: Result<int,string>) = match x with Ok y -> y | Error _ -> 0\n",
        probes: &[
            commit("Error", 0, ERROR),
            defer(
                "Error",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Classes.Error:ctor",
                "a constructible type takes the bare constructor slot",
            ),
            defer(
                "Ok",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Classes.Ok:ctor",
                "a struct takes the bare constructor slot",
            ),
            commit("None", 0, NONE),
            commit("Ok", 1, OK),
            commit("Error", 2, ERROR),
        ],
    },
    Row {
        label: "assembly auto-open module in an opened namespace",
        decls: &[],
        src: "module UcR22\n\
              open Shadow.AutoNs\n\
              let a = Choice1Of2 1\n\
              let b : Choice<int,int,int> = Choice1Of3 1\n",
        probes: &[
            commit(
                "Choice1Of2",
                0,
                "SemaUnionCaseShadowFixture:Shadow.AutoNs.Auto.Choice.Choice1Of2:unioncase",
            ),
            commit("Choice1Of3", 0, CHOICE1OF3),
        ],
    },
    Row {
        label: "assembly module open",
        decls: &[],
        src: "module UcR23\n\
              open Shadow.Modules.Inner\n\
              let a = Some 1\n\
              let b = None\n\
              let c = Ok 1\n\
              let f x = match x with Some y -> y | None -> 0\n",
        probes: &[
            commit(
                "Some",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Inner.Opt.Some:unioncase",
            ),
            commit(
                "None",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Inner.Opt.None:unioncase",
            ),
            commit("Ok", 0, OK),
            commit(
                "Some",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Inner.Opt.Some:unioncase",
            ),
            commit(
                "None",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Inner.Opt.None:unioncase",
            ),
        ],
    },
    Row {
        label: "an opened module's class beside a local case of the name",
        decls: &[],
        src: "module UcR40\n\
              type U = Error of int | Other\n\
              open Shadow.Modules.WithClass\n\
              let f x = match x with Error y -> y | _ -> 0\n",
        probes: &[commit("Error", 1, "proj:UcR40.U.Error:unioncase")],
    },
    Row {
        label: "two assembly module opens",
        decls: &[],
        src: "module UcR24\n\
              open Shadow.Modules.Inner\n\
              open Shadow.Modules.Other\n\
              let a = Some \"x\"\n\
              let b = None\n\
              let c = ValueNone\n",
        probes: &[
            commit(
                "Some",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Other.Opt2.Some:unioncase",
            ),
            commit(
                "None",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Inner.Opt.None:unioncase",
            ),
            commit(
                "ValueNone",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Other.Opt2.ValueNone:unioncase",
            ),
        ],
    },
    Row {
        label: "an opened module's two unions sharing a case",
        decls: &[],
        src: "module UcR24b\n\
              open Shadow.Modules.Dup\n\
              let a = Twice \"s\"\n\
              let f x = match x with Twice _ -> 1 | _ -> 0\n\
              let b = OnlySecond\n",
        probes: &[
            defer(
                "Twice",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Dup.Second.Twice:unioncase",
                "the fold cannot vouch for the two unions' declaration order",
            ),
            defer(
                "Twice",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Dup.Second.Twice:unioncase",
                "the fold cannot vouch for the two unions' declaration order",
            ),
            commit(
                "OnlySecond",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Modules.Dup.Second.OnlySecond:unioncase",
            ),
        ],
    },
    Row {
        label: "assembly plain union open",
        decls: &[],
        src: "module UcR25\n\
              open Shadow.Plain\n\
              let a = Circle 1.0\n\
              let b = Empty\n\
              let f x = match x with Circle r -> r | Empty -> 0.0\n\
              let c = Shape.Circle 2.0\n",
        probes: &[
            commit(
                "Circle",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Plain.Shape.Circle:unioncase",
            ),
            commit(
                "Empty",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Plain.Shape.Empty:unioncase",
            ),
            commit(
                "Circle",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Plain.Shape.Circle:unioncase",
            ),
            commit(
                "Empty",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Plain.Shape.Empty:unioncase",
            ),
            commit(
                "Shape.Circle",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Plain.Shape.Circle:unioncase",
            ),
        ],
    },
    Row {
        label: "open type of a union",
        decls: &[],
        src: "module UcR27\n\
              open type Shadow.Cases.Alt\n\
              let a = Ok 1\n\
              let f x = match x with Ok y -> y | Error _ -> 0\n\
              let b = Some 1\n",
        probes: &[
            defer(
                "Ok",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Alt.Ok:unioncase",
                "an `open type` brings names nothing lists",
            ),
            commit(
                "Ok",
                1,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Alt.Ok:unioncase",
            ),
            commit(
                "Error",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Cases.Alt.Error:unioncase",
            ),
            commit("Some", 0, SOME),
        ],
    },
    Row {
        label: "open type of a type a source extension augments",
        decls: &[],
        src: "module UcR27b\n\
              open System\n\
              type String with\n    static member Some = 42\n\
              open type String\n\
              let answer = Some\n\
              let f x = match x with None -> 0 | _ -> 1\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:UcR27b.Some:member",
                "an `open type` brings names nothing lists",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "open type of an rqa union",
        decls: &[],
        src: "module UcR28\n\
              open type Shadow.Rqa.Alt\n\
              let a : Result<int,string> = Ok 1\n\
              let f (x: Result<int,string>) = match x with Ok y -> y | Error _ -> 0\n",
        probes: &[
            defer("Ok", 0, OK, "an `open type` brings names nothing lists"),
            commit("Ok", 1, OK),
            commit("Error", 0, ERROR),
        ],
    },
    Row {
        label: "an extern prototype named like a case",
        decls: &[],
        src: "module UcR29\n\
              open System.Runtime.InteropServices\n\
              [<DllImport(\"probe\")>]\n\
              extern int Some(int x)\n\
              let a = Some 1\n\
              let b = None\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:UcR29.Some:member",
                "an extern prototype is a value binder the walk does not intern",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "a join range variable named like a case",
        decls: &[],
        src: "module UcR30\n\
              let q =\n    query {\n        for x in [ 1 ] do\n        join Ok in [ 2 ] on (x = Ok)\n        select Ok\n    }\n\
              let b = Some 1\n",
        probes: &[
            defer(
                "Ok",
                1,
                "proj:Ok:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            defer(
                "Ok",
                2,
                "proj:Ok:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            commit("Some", 0, SOME),
        ],
    },
    Row {
        label: "join range variables named like implicit values",
        decls: &[],
        src: "module UcR30b\n\
              let q =\n    query {\n        for x in [ 1 ] do\n        join id in [ 2 ] on (x = id)\n        groupJoin y in [ 3 ] on (x = y) into ignore\n        select (id, ignore)\n    }\n\
              let b = id 1\n",
        probes: &[
            defer(
                "id",
                1,
                "proj:id:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            defer(
                "id",
                2,
                "proj:id:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            defer(
                "ignore",
                1,
                "proj:ignore:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            commit(
                "id",
                3,
                "FSharp.Core:Microsoft.FSharp.Core.Operators.id:member",
            ),
        ],
    },
    Row {
        label: "a join's range variables bound by a tuple",
        decls: &[],
        src: "module UcR30c\n\
              let q =\n    query {\n        for i in [ 1 ] do\n        join (Some, y) in [ (1, 1) ] on (i = y)\n        select Some\n    }\n\
              let s = Some 1\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:Some:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            commit("Some", 2, SOME),
        ],
    },
    Row {
        label: "an auto-open type abbreviation borrowing statics",
        decls: &[],
        src: "namespace UcR31\n\
              [<AutoOpen>]\n\
              type Helpers = Shadow.Statics.Holder\n\
              module Use =\n    let a = Ok\n    let b = None 3\n    let c = Some 1\n",
        probes: &[
            defer(
                "Ok",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Statics.Holder.Ok:member",
                "an auto-open type's borrowed statics cannot be listed",
            ),
            defer(
                "None",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Statics.Holder.None:member",
                "an auto-open type's borrowed statics cannot be listed",
            ),
            defer(
                "Some",
                0,
                SOME,
                "an auto-open type's borrowed statics cannot be listed",
            ),
        ],
    },
    Row {
        label: "a custom operation spelled like a case",
        decls: &[],
        src: "module UcR32\n\
              type B() =\n    member _.Yield(_: unit) = 0\n    [<CustomOperation(\"Some\")>]\n    member _.RunSome(state: int, v: int) = state + v\n\
              let builder = B()\n\
              let r = builder { Some 42 }\n\
              let o = Some 1\n",
        probes: &[
            // Occurrence 0 is the custom operation's name, in its attribute.
            defer(
                "Some",
                1,
                "proj:Some:member",
                "a computation statement's head may be a custom operation",
            ),
            commit("Some", 2, SOME),
        ],
    },
    Row {
        label: "a custom operation inside a computation loop",
        decls: &[],
        src: "module UcR32b\n\
              type B() =\n    member _.Yield(x: int) = x\n    member _.For(xs: int list, f: int -> int) = List.sum (List.map f xs)\n    [<CustomOperation(\"Some\", MaintainsVariableSpace = true)>]\n    member _.RunSome(state: int, [<ProjectionParameter>] v: int -> int) = state\n\
              let builder = B()\n\
              let r = builder { for x in [ 1 ] do Some x }\n\
              let o = Some 1\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:Some:member",
                "a computation statement's head may be a custom operation",
            ),
            commit("Some", 2, SOME),
        ],
    },
    Row {
        label: "a custom operation inside a computation conditional",
        decls: &[],
        src: "module UcR32c\n\
              type B() =\n    member _.Yield(_: unit) = 0\n    member _.Zero() = 0\n    [<CustomOperation(\"Some\")>]\n    member _.RunSome(state: int, v: int) = state + v\n\
              let builder = B()\n\
              let r = builder { if true then Some 42 }\n\
              let o = async { return Some 1 }\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:Some:member",
                "a computation statement's head may be a custom operation",
            ),
            commit("Some", 2, SOME),
        ],
    },
    Row {
        label: "a reopened namespace block keeps its earlier cases",
        decls: &[],
        src: "namespace UcR34\n\
              type U = Some of int | Other\n\
              namespace UcR34\n\
              module Use =\n    let a = Some 1\n    let f x = match x with Some y -> y | _ -> 0\n    let b = None\n",
        probes: &[
            commit("Some", 1, "proj:UcR34.U.Some:unioncase"),
            commit("Some", 2, "proj:UcR34.U.Some:unioncase"),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "an auto-open attribute spelled through an abbreviation",
        decls: &[],
        src: "namespace UcR33\n\
              type AO = AutoOpenAttribute\n\
              [<AO>]\n\
              module A =\n    let Some (x: int) = x + 1\n\
              module Use =\n    let a = Some 1\n    let b = None\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:UcR33.A.Some:member",
                "an attribute spelled as an abbreviation may be `[<AutoOpen>]`",
            ),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "open type statics",
        decls: &[],
        src: "module UcR26\n\
              open type Shadow.Statics.Holder\n\
              let a = Ok\n\
              let b = None 3\n\
              let f x = match x with Ok y -> y | Error (_: string) -> 0\n\
              let g x = match x with None -> 0 | Some y -> y\n",
        probes: &[
            commit(
                "Ok",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Statics.Holder.Ok:member",
            ),
            commit(
                "None",
                0,
                "SemaUnionCaseShadowFixture:Shadow.Statics.Holder.None:member",
            ),
            commit("Ok", 1, OK),
            commit("Error", 0, ERROR),
            commit("None", 1, NONE),
            commit("Some", 0, SOME),
        ],
    },
    // Last, because a root-namespace union reaches every later file of the one
    // FCS project the rows share.
    Row {
        label: "a reopened global namespace keeps its earlier cases",
        decls: &[],
        src: "namespace global\n\
              type UcR99U = ValueNone | UcR99Other\n\
              namespace global\n\
              module UcR99Use =\n    let a = ValueNone\n    let f x = match x with ValueNone -> 0 | _ -> 1\n    let b = None\n",
        probes: &[
            commit("ValueNone", 1, "proj:UcR99U.ValueNone:unioncase"),
            commit("ValueNone", 2, "proj:UcR99U.ValueNone:unioncase"),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "cases inside object-expression members",
        decls: &[],
        src: "module UcR42\n\
              type I =\n    abstract M : int option -> int\n    abstract N : unit -> Result<int, string>\n\
              let o =\n    { new I with\n        member _.M x = match x with Some y -> y | None -> 0\n        member this.N () = Ok (this.M (Some 1)) }\n\
              let p = { new System.Object() with member _.ToString() = string (ValueSome 1) }\n",
        probes: &[
            commit("Some", 0, SOME),
            commit("None", 0, NONE),
            commit("Ok", 0, OK),
            commit("Some", 1, SOME),
            commit("ValueSome", 0, VSOME),
        ],
    },
    Row {
        label: "primary-constructor parameters spelled like a case or a value",
        decls: &[],
        src: "module UcR43\n\
              let Foo = 42\n\
              type C (Foo: int) =\n    member _.V = Foo\n\
              type D (Some: int) =\n    member _.V = Some 1\n\
              type E (x: int, Foo) =\n    member _.V = Foo + x\n",
        probes: &[
            defer(
                "Foo",
                2,
                "proj:Foo:member",
                "a capitalised parameter that names no case binds, masking the outer value",
            ),
            commit("Some", 1, SOME),
            defer(
                "Foo",
                4,
                "proj:Foo:member",
                "a capitalised parameter that names no case binds, masking the outer value",
            ),
        ],
    },
    Row {
        label: "a sequence expression's let! binds a case-named head",
        decls: &[],
        src: "module UcR44\n\
              let a = seq { let! Some = [ 1; 2 ] in yield Some }\n\
              let b = [ let! None = [ 1 ] in yield None ]\n\
              let c = async { let! x = async.Return (Some 1) in return x }\n\
              let d = Some 1\n",
        probes: &[
            defer("Some", 0, "-", "a sequence expression's let! head binds"),
            defer(
                "Some",
                1,
                "proj:Some:member",
                "a sequence expression's let! head binds",
            ),
            defer("None", 0, "-", "a sequence expression's let! head binds"),
            defer(
                "None",
                1,
                "proj:None:member",
                "a sequence expression's let! head binds",
            ),
            commit("Some", 2, SOME),
            commit("Some", 3, SOME),
        ],
    },
    Row {
        label: "query range variables an into binds",
        decls: &[],
        src: "module UcR41\n\
              let q =\n    query {\n        for i in [ 1 ] do\n        groupBy i into Some\n        select Some\n    }\n\
              let r =\n    query {\n        for i in [ 1 ] do\n        groupBy i into id\n        select id\n    }\n\
              let s = Some (id 1)\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:Some:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            defer(
                "id",
                1,
                "proj:id:member",
                "a query range variable is a value binder the walk does not intern",
            ),
            commit("Some", 2, SOME),
            commit(
                "id",
                2,
                "FSharp.Core:Microsoft.FSharp.Core.Operators.id:member",
            ),
        ],
    },
    // Last: a `namespace global` block's declarations reach every later file
    // of the project, so no row may follow it.
    Row {
        label: "an earlier namespace global block of the same file",
        decls: &[],
        src: "namespace global\n\
              type UcR45U = Some of int | Other\n\
              [<AutoOpen>]\n\
              module UcR45M =\n    let id (x: int) = x + 1\n\
              namespace UcR45\n\
              module Use =\n    let a = Some 1\n    let b = id 1\n",
        probes: &[
            defer(
                "Some",
                1,
                "proj:UcR45U.Some:unioncase",
                "an earlier block's root contribution",
            ),
            defer(
                "id",
                1,
                "proj:UcR45M.id:member",
                "an earlier block's root contribution",
            ),
        ],
    },
];

/// Rows FCS reports errors for — a declaration or expression cut off where an
/// editor buffer is cut off between keystrokes. Every probe is still graded:
/// a commit must name what FCS bound.
const RECOVERED: &[Row] = &[
    Row {
        label: "an applied pattern over a literal of the name",
        decls: &[],
        src: "module UcX00\n\
              [<Literal>]\n\
              let Some = 42\n\
              let f x = match x with Some y -> 1 | _ -> 0\n",
        probes: &[defer(
            "Some",
            1,
            "proj:UcX00.Some:member",
            "FCS binds the literal, misapplied",
        )],
    },
    Row {
        label: "a case that the walk finds, given its fields as several arguments",
        decls: &[],
        src: "module UcX07\n\
              type Shape = Box of int * int | Dot\n\
              let area shape = match shape with Box width height -> width * height | Dot -> 0\n",
        probes: &[
            commit("Box", 1, "proj:UcX07.Shape.Box:unioncase"),
            commit("width", 1, "proj:width:member"),
            commit("height", 1, "proj:height:member"),
        ],
    },
    Row {
        label: "a pattern cut off mid-name",
        decls: &[],
        src: "module UcX01\n\
              let a = Some 1\n\
              let b = match a with | Some x -> x | Non\n\
              let c = None\n\
              let d = (\n",
        probes: &[
            commit("Some", 0, SOME),
            commit("Some", 1, SOME),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "a class declaration cut off before its body",
        decls: &[],
        src: "module UcX02\n\
              type Error(x: string) =\n\
              let a = Error \"x\"\n\
              let b = Ok 1\n",
        probes: &[
            defer(
                "Error",
                1,
                "proj:UcX02.Error:ctor",
                "a constructible type of the name is declared in the file",
            ),
            commit("Ok", 0, OK),
        ],
    },
    Row {
        label: "an open cut off mid-path",
        decls: &[],
        src: "module UcX03\n\
              open Shadow.\n\
              let a = Some 1\n\
              let b = Error \"x\"\n",
        probes: &[commit("Some", 0, SOME), commit("Error", 0, ERROR)],
    },
    Row {
        label: "a union declaration cut off mid-case",
        decls: &[],
        src: "module UcX04\n\
              type U =\n    | Some of int\n    | \n\
              let a = Some 1\n\
              let b = None\n",
        probes: &[
            commit("Some", 1, "proj:UcX04.U.Some:unioncase"),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "an auto-open module cut off mid-declaration",
        decls: &[],
        src: "namespace UcX05\n\
              [<AutoOpen>]\n\
              module A =\n    type T = Ok of int | \n\
              module Use =\n    let a = Ok 1\n    let b = Some 2\n",
        probes: &[
            commit("Ok", 1, "proj:UcX05.A.T.Ok:unioncase"),
            commit("Some", 0, SOME),
        ],
    },
    Row {
        label: "primary constructors over patterns that are not simple",
        decls: &[],
        src: "module UcX06\n\
              type C1 (Option.None) =\n\
              \x20   member _.V = 0\n\
              type C2 (Result.Ok x) =\n\
              \x20   member _.V = 0\n\
              type C3 (Some (y: int)) =\n\
              \x20   member _.V = 0\n\
              type C4 (Choice1Of2 z, w: int) =\n\
              \x20   member _.V = w\n\
              type C5 ([Some 1]) =\n\
              \x20   member _.V = 0\n\
              let after = Some 1\n",
        probes: &[
            defer("Option.None", 0, "-", "FCS reads nothing of the pattern"),
            defer("Result.Ok", 0, "-", "FCS reads nothing of the pattern"),
            defer("Some", 0, "-", "FCS reads nothing of the pattern"),
            defer("Choice1Of2", 0, "-", "FCS reads nothing of the pattern"),
            defer("Some", 1, "-", "FCS reads nothing of the pattern"),
            commit("w", 1, "proj:w:member"),
            commit("Some", 2, SOME),
        ],
    },
];

/// Rows graded in an env where a second assembly auto-opens `Shadow.Implicit`
/// into every file (`tests/fixtures/union_case_autoopen_env`) — the contests
/// the implicit fold settles before a file says anything.
const IMPLICIT: &[Row] = &[
    Row {
        label: "an implicit case another implicit surface also supplies",
        decls: &[],
        src: "module UcI01\n\
              let a = Ok 1\n\
              let f x = match x with Ok y -> y | _ -> 0\n",
        probes: &[
            defer(
                "Ok",
                0,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Alt.Ok:unioncase",
                "two implicit surfaces supply the name, in assembly reference order",
            ),
            defer(
                "Ok",
                1,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Alt.Ok:unioncase",
                "two implicit surfaces supply the name, in assembly reference order",
            ),
        ],
    },
    Row {
        label: "an implicit case only its own assembly supplies",
        decls: &[],
        src: "module UcI02\n\
              let a = Fresh 1\n\
              let f x = match x with Fresh y -> y | _ -> 0\n",
        probes: &[
            commit(
                "Fresh",
                0,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Alt.Fresh:unioncase",
            ),
            commit(
                "Fresh",
                1,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Alt.Fresh:unioncase",
            ),
        ],
    },
    Row {
        label: "two implicit unions of one namespace sharing a case",
        decls: &[],
        src: "module UcI03\n\
              let a = Twice \"s\"\n\
              let f x = match x with Twice _ -> 1 | _ -> 0\n",
        probes: &[
            defer(
                "Twice",
                0,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Second.Twice:unioncase",
                "the fold cannot vouch for the two unions' declaration order",
            ),
            defer(
                "Twice",
                1,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Second.Twice:unioncase",
                "the fold cannot vouch for the two unions' declaration order",
            ),
        ],
    },
    Row {
        label: "an implicit class takes the slot",
        decls: &[],
        src: "module UcI04\n\
              let a = Error \"x\"\n\
              let f (x: Result<int,string>) = match x with Error e -> e | _ -> \"\"\n",
        probes: &[
            defer(
                "Error",
                0,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Error:ctor",
                "a constructible type takes the bare constructor slot",
            ),
            commit("Error", 1, ERROR),
        ],
    },
    Row {
        label: "FSharp.Core's other cases beside a second implicit surface",
        decls: &[],
        src: "module UcI05\n\
              let a = Some 1\n\
              let f x = match x with Some y -> y | None -> 0\n",
        probes: &[
            commit("Some", 0, SOME),
            commit("Some", 1, SOME),
            commit("None", 0, NONE),
        ],
    },
    Row {
        label: "an earlier file's root-level auto-open module binder",
        decls: &["root_auto_open"],
        src: "module UcI06\n\
              let a = ValueSome 1\n\
              let b = ValueNone\n",
        probes: &[
            defer(
                "ValueSome",
                0,
                "proj:UcRootAuto.ValueSome:member",
                "an earlier file declares a binder of the name",
            ),
            commit("ValueNone", 0, VNONE),
        ],
    },
    Row {
        label: "a value added after two implicit cases of its name takes a dotted head",
        decls: &[],
        src: "module UcI08\n\
              type Both = | Length | Other\n\
              let a = Both.Length\n",
        probes: &[
            defer(
                "Both.",
                0,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Values.Both:member",
                "an implicit value and an implicit case of the name, in an order the seed does not hold",
            ),
            defer(
                "Both.Length",
                0,
                "System.Runtime:System.String.Length:member",
                "an implicit value and an implicit case of the name, in an order the seed does not hold",
            ),
        ],
    },
    Row {
        label: "a value added after two implicit cases of its name, bare",
        decls: &[],
        src: "module UcI10\n\
              let a = Both\n",
        probes: &[defer(
            "Both",
            0,
            "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.Values.Both:member",
            "an implicit value and an implicit case of the name, in an order the seed does not hold",
        )],
    },
    Row {
        label: "a case added after an implicit value of its name leaves a dotted head to the type",
        decls: &[],
        src: "module UcI09\n\
              type Late = | Length | Other\n\
              let a = Late.Length\n",
        probes: &[
            defer(
                "Late.",
                0,
                "proj:UcI09.Late:type",
                "an implicit value and an implicit case of the name, in an order the seed does not hold",
            ),
            defer(
                "Late.Length",
                0,
                "proj:UcI09.Late.Length:unioncase",
                "an implicit value and an implicit case of the name, in an order the seed does not hold",
            ),
        ],
    },
    Row {
        label: "a case added after an implicit value of its name, bare and in a pattern",
        decls: &[],
        src: "module UcI11\n\
              let a = Late\n\
              let f x = match x with Late -> 1 | _ -> 0\n",
        probes: &[
            defer(
                "Late",
                0,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.ValuesThenCase.Afterwards.Late:unioncase",
                "an implicit value and an implicit case of the name, in an order the seed does not hold",
            ),
            commit(
                "Late",
                1,
                "SemaUnionCaseAutoOpenFixture:Shadow.Implicit.ValuesThenCase.Afterwards.Late:unioncase",
            ),
        ],
    },
    Row {
        label: "a dotted head that is a case of two implicit surfaces is left to the type",
        decls: &[],
        src: "module UcI14\n\
              type Ok = | Length | Other\n\
              let a = Ok.Length\n",
        probes: &[
            commit("Ok.", 0, "proj:UcI14.Ok:type"),
            commit("Ok.Length", 0, "proj:UcI14.Ok.Length:unioncase"),
        ],
    },
];

/// Rows graded with two libraries that declare one path, as a namespace in one
/// and a module in the other (the `Demo.NsFold` shapes of the namespace-fold
/// matrix's fixtures). An `open` of the path folds both, in reference order.
/// The project's own type of a case's name shows whether a dotted head was
/// taken for the case, and so left to the type.
const TWO_HALVES: &[Row] = &[
    Row {
        label: "Union: a dotted head that is a case of one half and a value of the other, the file's type after the open",
        decls: &[],
        src: "module UcH01\n\
              open Demo.NsFold.Union\n\
              type UCaseA = | Length | Other\n\
              let a = UCaseA.Length\n",
        probes: &[
            defer(
                "UCaseA.",
                0,
                "proj:UcH01.UCaseA:type",
                "the name is a case of one half and a value of the other, in reference order",
            ),
            defer(
                "UCaseA.Length",
                0,
                "proj:UcH01.UCaseA.Length:unioncase",
                "the name is a case of one half and a value of the other, in reference order",
            ),
        ],
    },
    Row {
        label: "Union: a dotted head that is a case of one half and a value of the other, the file's type before the open",
        decls: &[],
        src: "module UcH02\n\
              type UCaseA = | Length | Other\n\
              open Demo.NsFold.Union\n\
              let a = UCaseA.Length\n",
        probes: &[
            defer(
                "UCaseA.",
                0,
                "proj:UcH02.UCaseA:type",
                "the name is a case of one half and a value of the other, in reference order",
            ),
            defer(
                "UCaseA.Length",
                0,
                "proj:UcH02.UCaseA.Length:unioncase",
                "the name is a case of one half and a value of the other, in reference order",
            ),
        ],
    },
    Row {
        label: "Union: a dotted head that is a case of one half alone, the file's type after the open",
        decls: &[],
        src: "module UcH03\n\
              open Demo.NsFold.Union\n\
              type UCaseB = | Length | Other\n\
              let a = UCaseB.Length\n",
        probes: &[
            commit("UCaseB.", 0, "proj:UcH03.UCaseB:type"),
            commit("UCaseB.Length", 0, "proj:UcH03.UCaseB.Length:unioncase"),
        ],
    },
    Row {
        label: "Union: a dotted head that is a case of one half alone, the file's type before the open",
        decls: &[],
        src: "module UcH04\n\
              type UCaseB = | Length | Other\n\
              open Demo.NsFold.Union\n\
              let a = UCaseB.Length\n",
        probes: &[
            commit("UCaseB.", 0, "proj:UcH04.UCaseB:type"),
            commit("UCaseB.Length", 0, "proj:UcH04.UCaseB.Length:unioncase"),
        ],
    },
    Row {
        label: "UnionBeneath: a dotted head that is a case of one half and a value of the other, the file's type after the open",
        decls: &[],
        src: "module UcH05\n\
              open Demo.NsFold.UnionBeneath\n\
              type BeneathA = | Length | Other\n\
              let a = BeneathA.Length\n",
        probes: &[
            defer(
                "BeneathA.",
                0,
                "SemaFSharpAbbrevFixture:Demo.NsFold.UnionBeneath.BeneathA:member",
                "the name is a case of one half and a value of the other, in reference order",
            ),
            defer(
                "BeneathA.Length",
                0,
                "System.Runtime:System.String.Length:member",
                "the name is a case of one half and a value of the other, in reference order",
            ),
        ],
    },
    Row {
        label: "UnionBeneath: a dotted head that is a case of one half and a value of the other, the file's type before the open",
        decls: &[],
        src: "module UcH06\n\
              type BeneathA = | Length | Other\n\
              open Demo.NsFold.UnionBeneath\n\
              let a = BeneathA.Length\n",
        probes: &[
            defer(
                "BeneathA.",
                0,
                "SemaFSharpAbbrevFixture:Demo.NsFold.UnionBeneath.BeneathA:member",
                "the name is a case of one half and a value of the other, in reference order",
            ),
            defer(
                "BeneathA.Length",
                0,
                "System.Runtime:System.String.Length:member",
                "the name is a case of one half and a value of the other, in reference order",
            ),
        ],
    },
    Row {
        label: "UnionBeneath: a dotted head that is a case of one half alone, the file's type after the open",
        decls: &[],
        src: "module UcH07\n\
              open Demo.NsFold.UnionBeneath\n\
              type BeneathB = | Length | Other\n\
              let a = BeneathB.Length\n",
        probes: &[
            commit("BeneathB.", 0, "proj:UcH07.BeneathB:type"),
            commit("BeneathB.Length", 0, "proj:UcH07.BeneathB.Length:unioncase"),
        ],
    },
    Row {
        label: "UnionBeneath: a dotted head that is a case of one half alone, the file's type before the open",
        decls: &[],
        src: "module UcH08\n\
              type BeneathB = | Length | Other\n\
              open Demo.NsFold.UnionBeneath\n\
              let a = BeneathB.Length\n",
        probes: &[
            commit("BeneathB.", 0, "proj:UcH08.BeneathB:type"),
            commit("BeneathB.Length", 0, "proj:UcH08.BeneathB.Length:unioncase"),
        ],
    },
    Row {
        label: "Exn: a dotted head that is a case of one half and a value of the other, the file's type after the open",
        decls: &[],
        src: "module UcH09\n\
              open Demo.NsFold.Exn\n\
              type NsExn = | Length | Other\n\
              let a = NsExn.Length\n",
        probes: &[
            defer(
                "NsExn.",
                0,
                "proj:UcH09.NsExn:type",
                "the name is a case of one half and a value of the other, in reference order",
            ),
            defer(
                "NsExn.Length",
                0,
                "proj:UcH09.NsExn.Length:unioncase",
                "the name is a case of one half and a value of the other, in reference order",
            ),
        ],
    },
    Row {
        label: "Exn: a dotted head that is a case of one half and a value of the other, the file's type before the open",
        decls: &[],
        src: "module UcH10\n\
              type NsExn = | Length | Other\n\
              open Demo.NsFold.Exn\n\
              let a = NsExn.Length\n",
        probes: &[
            defer(
                "NsExn.",
                0,
                "proj:UcH10.NsExn:type",
                "the name is a case of one half and a value of the other, in reference order",
            ),
            defer(
                "NsExn.Length",
                0,
                "proj:UcH10.NsExn.Length:unioncase",
                "the name is a case of one half and a value of the other, in reference order",
            ),
        ],
    },
    Row {
        label: "Exn: a dotted head that is a case of one half alone, the file's type after the open",
        decls: &[],
        src: "module UcH11\n\
              open Demo.NsFold.Exn\n\
              type NsExnSolo = | Length | Other\n\
              let a = NsExnSolo.Length\n",
        probes: &[
            commit("NsExnSolo.", 0, "proj:UcH11.NsExnSolo:type"),
            commit(
                "NsExnSolo.Length",
                0,
                "proj:UcH11.NsExnSolo.Length:unioncase",
            ),
        ],
    },
    Row {
        label: "Exn: a dotted head that is a case of one half alone, the file's type before the open",
        decls: &[],
        src: "module UcH12\n\
              type NsExnSolo = | Length | Other\n\
              open Demo.NsFold.Exn\n\
              let a = NsExnSolo.Length\n",
        probes: &[
            defer(
                "NsExnSolo.",
                0,
                "proj:UcH12.NsExnSolo:type",
                "an exception an `open` after the type brings in holds the head, and is not followed to the type",
            ),
            defer(
                "NsExnSolo.Length",
                0,
                "proj:UcH12.NsExnSolo.Length:unioncase",
                "an exception an `open` after the type brings in holds the head, and is not followed to the type",
            ),
        ],
    },
    Row {
        label: "TwoUnions: a dotted head that is a case of both halves, the file's type after the open",
        decls: &[],
        src: "module UcH13\n\
              open Demo.NsFold.TwoUnions\n\
              type CaseTwice = | Length | Other\n\
              let a = CaseTwice.Length\n",
        probes: &[
            commit("CaseTwice.", 0, "proj:UcH13.CaseTwice:type"),
            commit(
                "CaseTwice.Length",
                0,
                "proj:UcH13.CaseTwice.Length:unioncase",
            ),
        ],
    },
];

/// Rows graded with a library of recognisers (`tests/fixtures/active_pattern_env`):
/// a use of one whose name something else has too. What wins the name in a
/// pattern decides which arguments are its parameters, read as expressions,
/// and which are patterns.
const RECOGNISERS: &[Row] = &[
    Row {
        label: "a recogniser opened after nothing, module-level",
        decls: &[],
        src: "module UcP01\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let (Scale factor result) = 2\n\
              let probe = factor + result\n",
        probes: &[
            defer(
                "factor",
                1,
                "proj:UcP01.factor:member",
                "a parameter of a module-level deconstruction is not recorded",
            ),
            commit("factor", 2, "proj:UcP01.factor:member"),
            commit("result", 1, "proj:UcP01.result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after nothing, in a match",
        decls: &[],
        src: "module UcP02\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            commit("factor", 1, "proj:UcP02.factor:member"),
            commit("factor", 2, "proj:UcP02.factor:member"),
            commit("result", 1, "proj:result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after a union case of the file, module-level",
        decls: &[],
        src: "module UcP03\n\
              type U = Scale | Rest\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let (Scale factor result) = 2\n\
              let probe = factor + result\n",
        probes: &[
            defer(
                "factor",
                1,
                "proj:UcP03.factor:member",
                "a parameter of a module-level deconstruction is not recorded",
            ),
            commit("factor", 2, "proj:UcP03.factor:member"),
            commit("result", 1, "proj:UcP03.result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after a union case of the file, in a match",
        decls: &[],
        src: "module UcP04\n\
              type U = Scale | Rest\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            commit("factor", 1, "proj:UcP04.factor:member"),
            commit("factor", 2, "proj:UcP04.factor:member"),
            commit("result", 1, "proj:result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after a union case with a field, module-level",
        decls: &[],
        src: "module UcP05\n\
              type U = Scale of int | Rest\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let (Scale factor result) = 2\n\
              let probe = factor + result\n",
        probes: &[
            defer(
                "factor",
                1,
                "proj:UcP05.factor:member",
                "a parameter of a module-level deconstruction is not recorded",
            ),
            commit("factor", 2, "proj:UcP05.factor:member"),
            commit("result", 1, "proj:UcP05.result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after a union case with a field, in a match",
        decls: &[],
        src: "module UcP06\n\
              type U = Scale of int | Rest\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            commit("factor", 1, "proj:UcP06.factor:member"),
            commit("factor", 2, "proj:UcP06.factor:member"),
            commit("result", 1, "proj:result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after an exception of the file, module-level",
        decls: &[],
        src: "module UcP07\n\
              exception Scale of int\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let (Scale factor result) = 2\n\
              let probe = factor + result\n",
        probes: &[
            defer(
                "factor",
                1,
                "proj:UcP07.factor:member",
                "a parameter of a module-level deconstruction is not recorded",
            ),
            commit("factor", 2, "proj:UcP07.factor:member"),
            commit("result", 1, "proj:UcP07.result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after an exception of the file, in a match",
        decls: &[],
        src: "module UcP08\n\
              exception Scale of int\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            commit("factor", 1, "proj:UcP08.factor:member"),
            commit("factor", 2, "proj:UcP08.factor:member"),
            commit("result", 1, "proj:result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after a plain value of the file, module-level",
        decls: &[],
        src: "module UcP09\n\
              let Scale = 1\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let (Scale factor result) = 2\n\
              let probe = factor + result\n",
        probes: &[
            defer(
                "factor",
                1,
                "proj:UcP09.factor:member",
                "a parameter of a module-level deconstruction is not recorded",
            ),
            commit("factor", 2, "proj:UcP09.factor:member"),
            commit("result", 1, "proj:UcP09.result:member"),
        ],
    },
    Row {
        label: "a recogniser opened after a plain value of the file, in a match",
        decls: &[],
        src: "module UcP10\n\
              let Scale = 1\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            commit("factor", 1, "proj:UcP10.factor:member"),
            commit("factor", 2, "proj:UcP10.factor:member"),
            commit("result", 1, "proj:result:member"),
        ],
    },
    Row {
        label: "a recogniser with a plain value of its name after it, in a match",
        decls: &[],
        src: "module UcP11\n\
              open Demo.ApShape.Recognizers\n\
              let Scale = 1\n\
              let factor = 10\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            commit("factor", 1, "proj:UcP11.factor:member"),
            commit("factor", 2, "proj:UcP11.factor:member"),
            commit("result", 1, "proj:result:member"),
        ],
    },
    Row {
        label: "a recogniser of the namespace's auto-opened module, from an earlier file",
        decls: &["namespace_recogniser"],
        src: "namespace UcTable.Own\n\
              module UcP12 =\n\
              \x20   let low = 1\n\
              \x20   let f n = match n with Inner low hit -> low + hit | _ -> low\n",
        probes: &[
            commit(
                "Inner",
                0,
                "proj:UcTable.Own.A.(|Inner|_|).Inner:activepatterncase",
            ),
            commit("low", 1, "proj:UcTable.Own.UcP12.low:member"),
            commit("low", 2, "proj:UcTable.Own.UcP12.low:member"),
            commit("hit", 1, "proj:hit:member"),
        ],
    },
    Row {
        label: "a value with another attribute after the open",
        decls: &[],
        src: "module UcP40\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 10\n\
              [<System.Obsolete>]\n\
              let Scale = 2\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            defer(
                "factor",
                1,
                "proj:UcP40.factor:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
            defer(
                "factor",
                2,
                "proj:UcP40.factor:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
            defer(
                "result",
                1,
                "proj:result:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
        ],
    },
];

const PAST: &str = "proj:UcAutoRecognisers.(|Past|).Past:activepatterncase";
const BETWEEN: &str = "proj:UcAutoRecognisers.(|Between|_|).Between:activepatterncase";

/// Why the heads in [`DECLINED_HEADS`] decline.
const HEAD: &str = "the walk cannot place the name";

/// Why the parameters in [`DECLINED_HEADS`] decline.
const PARAMETER: &str = "no new name, and the walk does not say which value it is";

/// Patterns whose bare head the walk declines. F# reads each curried argument of a
/// recogniser but the last as an expression, so a name in it is a value in scope: the
/// walk declines it, there and in what the pattern scopes over. It binds the names in
/// the last, which is a parameter too where the recogniser hands nothing back (#2172).
///
/// The walk asks only whether it has committed the head, not why it hasn't. So there
/// are rows for the four ways that ordinary code has, and one in which the walk records
/// its decline, all in a `match`; two for the shape of an argument; and one for each
/// loop that binds a pattern's names (`prepare_binding`, `prepare_local_bindings`,
/// `pattern_binders`) in each role it has, for a `let!`, and for the other places that
/// hand such a loop a pattern. A module's own `let (Past low hit) = …` is one of
/// [`UNSETTLED_MODULE_VALUES`]. The last three are a union case's named fields, which
/// all bind, the one answer that this costs under a pattern F# accepts, and an answer
/// that a case of the head's name costs.
const DECLINED_HEADS: &[Row] = &[
    Row {
        label: "the namespace's own auto-opened module, in a match",
        decls: &[],
        src: "namespace UcD01\n\
              [<AutoOpen>]\n\
              module A =\n\
              \x20   let (|Fresh|_|) (d: int) (v: int) = if v > d then Some v else None\n\
              module Use =\n\
              \x20   let low = 1\n\
              \x20   let f n = match n with Fresh low hit -> low + hit | _ -> low\n",
        probes: &[
            defer(
                "Fresh",
                1,
                "proj:UcD01.A.(|Fresh|_|).Fresh:activepatterncase",
                HEAD,
            ),
            defer("low", 1, "proj:UcD01.Use.low:member", PARAMETER),
            defer("low", 2, "proj:UcD01.Use.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD01.Use.low:member"),
        ],
    },
    Row {
        label: "a file that is an auto-opened module, and two parameters",
        decls: &["auto_open_recognisers"],
        src: "module UcD02\n\
              let low = 1\n\
              let high = 9\n\
              let f n = match n with Between low high hit -> low + high + hit | _ -> low\n",
        probes: &[
            defer("Between", 0, BETWEEN, HEAD),
            defer("low", 1, "proj:UcD02.low:member", PARAMETER),
            defer("high", 1, "proj:UcD02.high:member", PARAMETER),
            defer("low", 2, "proj:UcD02.low:member", PARAMETER),
            defer("high", 2, "proj:UcD02.high:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD02.low:member"),
        ],
    },
    Row {
        label: "a module opened before one with an `extern`",
        decls: &["extern"],
        src: "module UcD03\n\
              open Demo.ApShape.Recognizers\n\
              open UcTable.Native\n\
              let factor = 1\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            defer(
                "Scale",
                0,
                "SemaActivePatternFixture:Demo.ApShape.Recognizers.(|Scale|).Scale:activepatterncase",
                HEAD,
            ),
            defer("factor", 1, "proj:UcD03.factor:member", PARAMETER),
            defer("factor", 2, "proj:UcD03.factor:member", PARAMETER),
            commit("result", 1, "proj:result:member"),
        ],
    },
    Row {
        label: "a library's `[<assembly: AutoOpen>]`",
        decls: &[],
        src: "module UcD04\n\
              let low = 1\n\
              let f n = match n with AutoSome1 low hit -> low + hit | _ -> low\n",
        probes: &[
            defer(
                "AutoSome1",
                0,
                "SemaCasePatternAutoOpenFixture:Cases.Retained.Auto.(|AutoSome1|_|).AutoSome1:activepatterncase",
                HEAD,
            ),
            defer("low", 1, "proj:UcD04.low:member", PARAMETER),
            defer("low", 2, "proj:UcD04.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD04.low:member"),
        ],
    },
    Row {
        label: "a module that may have a union case of the name too",
        decls: &["recogniser_and_possible_case"],
        src: "module UcD05\n\
              open UcTable.Beside\n\
              let low = 1\n\
              let f n = match n with Close low hit -> low + hit | _ -> low\n",
        probes: &[
            defer(
                "Close",
                0,
                "proj:UcTable.Beside.(|Close|_|).Close:activepatterncase",
                HEAD,
            ),
            defer("low", 1, "proj:UcD05.low:member", PARAMETER),
            defer("low", 2, "proj:UcD05.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD05.low:member"),
        ],
    },
    Row {
        label: "names inside a larger parameter",
        decls: &["auto_open_recognisers"],
        src: "module UcD06\n\
              let low = 1\n\
              let high = 9\n\
              let f n = match n with Near ((low, high), [low]) hit -> low + high + hit | _ -> low\n",
        probes: &[
            defer(
                "Near",
                0,
                "proj:UcAutoRecognisers.(|Near|_|).Near:activepatterncase",
                HEAD,
            ),
            defer("low", 1, "proj:UcD06.low:member", PARAMETER),
            defer("high", 1, "proj:UcD06.high:member", PARAMETER),
            defer("low", 2, "proj:UcD06.low:member", PARAMETER),
            defer("low", 3, "proj:UcD06.low:member", PARAMETER),
            defer("high", 2, "proj:UcD06.high:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 4, "proj:UcD06.low:member"),
        ],
    },
    Row {
        label: "a second such head in the last argument of the first",
        decls: &["auto_open_recognisers"],
        src: "module UcD07\n\
              let low = 1\n\
              let high = 9\n\
              let f n = match n with Past low (Past high hit) -> low + high + hit\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("Past", 1, PAST, HEAD),
            defer("low", 1, "proj:UcD07.low:member", PARAMETER),
            defer("high", 1, "proj:UcD07.high:member", PARAMETER),
            defer("low", 2, "proj:UcD07.low:member", PARAMETER),
            defer("high", 2, "proj:UcD07.high:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
        ],
    },
    Row {
        label: "a module function's parameter",
        decls: &["auto_open_recognisers"],
        src: "module UcD08\n\
              let low = 1\n\
              let f (Past low hit) = low + hit\n\
              let after = low\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("low", 1, "proj:UcD08.low:member", PARAMETER),
            defer("low", 2, "proj:UcD08.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD08.low:member"),
        ],
    },
    Row {
        label: "a local function's parameter",
        decls: &["auto_open_recognisers"],
        src: "module UcD09\n\
              let low = 1\n\
              let f () =\n\
              \x20   let inner (Past low hit) = low + hit\n\
              \x20   inner low\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("low", 1, "proj:UcD09.low:member", PARAMETER),
            defer("low", 2, "proj:UcD09.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD09.low:member"),
        ],
    },
    Row {
        label: "a local `let`",
        decls: &["auto_open_recognisers"],
        src: "module UcD10\n\
              let low = 1\n\
              let f n =\n\
              \x20   let (Past low hit) = n\n\
              \x20   low + hit\n\
              let after = low\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("low", 1, "proj:UcD10.low:member", PARAMETER),
            defer("low", 2, "proj:UcD10.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD10.low:member"),
        ],
    },
    Row {
        label: "a class's `let`, used in a member",
        decls: &["auto_open_recognisers"],
        src: "module UcD11\n\
              let low = 1\n\
              type C(n: int) =\n\
              \x20   let (Past low hit) = n\n\
              \x20   member _.M = low + hit\n\
              let after = low\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("low", 1, "proj:UcD11.low:member", PARAMETER),
            defer("low", 2, "proj:UcD11.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD11.low:member"),
        ],
    },
    Row {
        label: "a lambda's parameter",
        decls: &["auto_open_recognisers"],
        src: "module UcD12\n\
              let low = 1\n\
              let f = (fun (Past low hit) -> low + hit) low\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("low", 1, "proj:UcD12.low:member", PARAMETER),
            defer("low", 2, "proj:UcD12.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD12.low:member"),
        ],
    },
    Row {
        label: "a `let!`, whose head the walk does not look up",
        decls: &["auto_open_recognisers"],
        src: "module UcD13\n\
              let low = 1\n\
              let high = 9\n\
              let f () = async { let! Between low high hit = async { return 3 } in return low + high + hit }\n\
              let after = low\n",
        probes: &[
            defer("Between", 0, BETWEEN, HEAD),
            defer("low", 1, "proj:UcD13.low:member", PARAMETER),
            defer("high", 1, "proj:UcD13.high:member", PARAMETER),
            defer("low", 2, "proj:UcD13.low:member", PARAMETER),
            defer("high", 2, "proj:UcD13.high:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            commit("low", 3, "proj:UcD13.low:member"),
        ],
    },
    Row {
        label: "an active pattern's own parameter, a member's, a setter's, a loop's variable, a case's \
                field, and a `let!` in parentheses",
        decls: &["auto_open_recognisers"],
        src: "module UcD17\n\
              let low = 1\n\
              let (|Own|) (Past low hit) = low + hit\n\
              type C() =\n\
              \x20   member _.M(Past low hit) = low + hit\n\
              \x20   member _.P with set (Past low hit) = ignore (low + hit)\n\
              let f ns = for Past low hit in ns do ignore (low + hit)\n\
              let g n = match n with Some (Past low hit) -> low + hit | None -> 0\n\
              let h () = async { let! (Past low hit) = async { return 3 } in return low + hit }\n\
              let after = low\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("low", 1, "proj:UcD17.low:member", PARAMETER),
            defer("low", 2, "proj:UcD17.low:member", PARAMETER),
            commit("hit", 1, "proj:hit:member"),
            defer("Past", 1, PAST, HEAD),
            defer("low", 3, "proj:UcD17.low:member", PARAMETER),
            defer("low", 4, "proj:UcD17.low:member", PARAMETER),
            commit("hit", 3, "proj:hit:member"),
            defer("Past", 2, PAST, HEAD),
            defer("low", 5, "proj:UcD17.low:member", PARAMETER),
            defer("low", 6, "proj:UcD17.low:member", PARAMETER),
            commit("hit", 5, "proj:hit:member"),
            defer("Past", 3, PAST, HEAD),
            defer("low", 7, "proj:UcD17.low:member", PARAMETER),
            defer("low", 8, "proj:UcD17.low:member", PARAMETER),
            commit("hit", 7, "proj:hit:member"),
            defer("Past", 4, PAST, HEAD),
            defer("low", 9, "proj:UcD17.low:member", PARAMETER),
            defer("low", 10, "proj:UcD17.low:member", PARAMETER),
            commit("hit", 9, "proj:hit:member"),
            defer("Past", 5, PAST, HEAD),
            defer("low", 11, "proj:UcD17.low:member", PARAMETER),
            defer("low", 12, "proj:UcD17.low:member", PARAMETER),
            commit("hit", 11, "proj:hit:member"),
            commit("low", 13, "proj:UcD17.low:member"),
        ],
    },
    Row {
        label: "the named fields of a union case, before an `extern`",
        decls: &["extern"],
        src: "module UcD14\n\
              type Span = Pair of first: int * second: int\n\
              open UcTable.Native\n\
              let f s = match s with Pair (first = low; second = high) -> low + high\n",
        probes: &[
            defer("Pair", 1, "proj:UcD14.Span.Pair:unioncase", HEAD),
            commit("low", 1, "proj:low:member"),
            commit("high", 1, "proj:high:member"),
        ],
    },
    Row {
        label: "a parameter that is a union case without a field",
        decls: &["auto_open_recognisers"],
        src: "module UcD15\n\
              let f n = match n with Above None hit -> hit | _ -> 0\n",
        probes: &[
            defer(
                "Above",
                0,
                "proj:UcAutoRecognisers.(|Above|_|).Above:activepatterncase",
                HEAD,
            ),
            defer(
                "None",
                0,
                NONE,
                "a cost: the walk would answer it as the pattern it is not",
            ),
            commit("hit", 1, "proj:hit:member"),
        ],
    },
    Row {
        label: "a library's recogniser, and a case of its name that F# rejects",
        decls: &["rejected_case"],
        src: "module UcD16\n\
              open Demo.ApShape.Recognizers\n\
              let factor = 1\n\
              let f n = match n with Scale factor result -> factor + result\n",
        probes: &[
            defer(
                "Scale",
                0,
                "SemaActivePatternFixture:Demo.ApShape.Recognizers.(|Scale|).Scale:activepatterncase",
                HEAD,
            ),
            commit("factor", 1, "proj:UcD16.factor:member"),
            commit("factor", 2, "proj:UcD16.factor:member"),
            defer(
                "result",
                1,
                "proj:result:member",
                "a cost: F# binds nothing under a case it rejects, and the walk goes by the name alone",
            ),
        ],
    },
];

/// Why the uses in [`UNSETTLED_MODULE_VALUES`] decline.
const UNSETTLED: &str = "the module may have a value of the name, or not";

/// Uses of the names in a module's own pattern whose head the walk cannot settle, from
/// wherever a module's values are reached. In `let (Past low hit) = 5` F# reads `low` as
/// a parameter, and so its uses as whatever was in scope above. In
/// `let (Both.Some (left, right)) = …`, whose head goes through an abbreviation of its
/// type, `left` is a new value. The walk cannot tell the one from the other, so it may
/// commit a use of either name neither to the module nor to what the module would hide.
///
/// There is a row for each way to the module, then one each for what else holds a name:
/// a module that is opened before or after, a union of the name, and a constructor of the
/// name, which leaves the module nothing to export.
const UNSETTLED_MODULE_VALUES: &[Row] = &[
    Row {
        label: "below it in its module",
        decls: &["auto_open_recognisers"],
        src: "module UcV01\n\
              let low = 1\n\
              let (Past low hit) = 5\n\
              type Both = (int * int) option\n\
              let (Both.Some (left, right)) = Some (2, 3)\n\
              let sum () = low + hit + left + right\n",
        probes: &[
            defer("Past", 0, PAST, HEAD),
            defer("low", 1, "proj:UcV01.low:member", PARAMETER),
            defer("low", 2, "proj:UcV01.low:member", UNSETTLED),
            commit("hit", 1, "proj:UcV01.hit:member"),
            defer("left", 1, "proj:UcV01.left:member", UNSETTLED),
            defer("right", 1, "proj:UcV01.right:member", UNSETTLED),
        ],
    },
    Row {
        label: "below it in its module, under a library's active pattern that every file has",
        decls: &[],
        src: "module UcV11\n\
              let low = 1\n\
              module Held =\n\
              \x20   let (AutoSome1 low hit) = 5\n\
              \x20   let sum () = low + hit\n",
        probes: &[
            defer("low", 1, "proj:UcV11.low:member", PARAMETER),
            defer("low", 2, "proj:UcV11.low:member", UNSETTLED),
            commit("hit", 1, "proj:UcV11.Held.hit:member"),
        ],
    },
    Row {
        label: "below it in its file, by a path and opened",
        decls: &["auto_open_recognisers"],
        src: "module UcV02\n\
              module Held =\n\
              \x20   let low = 1\n\
              \x20   let (Past low hit) = 5\n\
              \x20   type Both = (int * int) option\n\
              \x20   let (Both.Some (left, right)) = Some (2, 3)\n\
              let path () = Held.low + Held.hit + Held.left\n\
              module Use =\n\
              \x20   open Held\n\
              \x20   let sum () = low + hit + left\n",
        probes: &[
            defer("Held.low", 0, "proj:UcV02.Held.low:member", UNSETTLED),
            commit("Held.hit", 0, "proj:UcV02.Held.hit:member"),
            defer("Held.left", 0, "proj:UcV02.Held.left:member", UNSETTLED),
            defer("low", 2, "proj:UcV02.Held.low:member", UNSETTLED),
            commit("hit", 1, "proj:UcV02.Held.hit:member"),
            defer("left", 1, "proj:UcV02.Held.left:member", UNSETTLED),
        ],
    },
    Row {
        label: "below it in its file, auto-opened",
        decls: &["auto_open_recognisers"],
        src: "module UcV03\n\
              [<AutoOpen>]\n\
              module Held =\n\
              \x20   let low = 1\n\
              \x20   let (Past low hit) = 5\n\
              let sum () = low + hit\n",
        probes: &[
            defer("low", 2, "proj:UcV03.Held.low:member", UNSETTLED),
            commit("hit", 1, "proj:UcV03.Held.hit:member"),
        ],
    },
    Row {
        label: "in a later file, opened after what else has the names",
        decls: &["auto_open_recognisers", "low_and_left", "unsettled_values"],
        src: "module UcV04\n\
              open UcTable.Others\n\
              open UcTable.Unsettled\n\
              let sum () = low + hit + left\n",
        probes: &[
            defer("low", 0, "proj:UcTable.Others.low:member", UNSETTLED),
            commit("hit", 0, "proj:UcTable.Unsettled.hit:member"),
            defer("left", 0, "proj:UcTable.Unsettled.left:member", UNSETTLED),
        ],
    },
    Row {
        label: "in a later file, by a path",
        decls: &["auto_open_recognisers", "low_and_left", "unsettled_values"],
        src: "module UcV05\n\
              let sum () = UcTable.Unsettled.hit + UcTable.Unsettled.left\n",
        probes: &[
            commit(
                "UcTable.Unsettled.hit",
                0,
                "proj:UcTable.Unsettled.hit:member",
            ),
            defer(
                "UcTable.Unsettled.left",
                0,
                "proj:UcTable.Unsettled.left:member",
                UNSETTLED,
            ),
        ],
    },
    Row {
        label: "in a later file, opened before what else has the names",
        decls: &["auto_open_recognisers", "low_and_left", "unsettled_values"],
        src: "module UcV06\n\
              open UcTable.Unsettled\n\
              open UcTable.Others\n\
              let sum () = low + hit + left + right\n",
        probes: &[
            commit("low", 0, "proj:UcTable.Others.low:member"),
            commit("hit", 0, "proj:UcTable.Unsettled.hit:member"),
            commit("left", 0, "proj:UcTable.Others.left:member"),
            defer("right", 0, "proj:UcTable.Unsettled.right:member", UNSETTLED),
        ],
    },
    Row {
        label: "in a later file, through the namespace of an auto-opened module",
        decls: &[
            "auto_open_recognisers",
            "low_and_left",
            "unsettled_values_of_a_namespace",
        ],
        src: "module UcV07\n\
              open UcTable.Others\n\
              open UcTable.UnsettledSpace\n\
              let sum () = low + hit\n",
        probes: &[
            defer("low", 0, "proj:UcTable.Others.low:member", UNSETTLED),
            commit("hit", 0, "proj:UcTable.UnsettledSpace.Held.hit:member"),
        ],
    },
    Row {
        label: "as the head of a path, beside a union of the name",
        decls: &[],
        src: "module UcV08\n\
              [<AutoOpen>]\n\
              module Held =\n\
              \x20   type Both = (string * string) option\n\
              \x20   let (Both.Some (left, right)) = Some (\"\", \"\")\n\
              type left = Length | Other\n\
              let head () = left.Length\n",
        probes: &[
            defer("left.", 0, "proj:UcV08.Held.left:member", UNSETTLED),
            defer(
                "left.Length",
                0,
                "System.Runtime:System.String.Length:member",
                UNSETTLED,
            ),
        ],
    },
    Row {
        label: "as the head of a path, above an enum of the name, which takes it",
        decls: &[],
        src: "module UcV10\n\
              type Both = (int * int) option\n\
              let (Both.Some (left, right)) = Some (2, 3)\n\
              type left = Red = 0 | Blue = 1\n\
              let red () = left.Red\n",
        probes: &[
            commit("left.", 0, "proj:UcV10.left:type"),
            commit("left.Red", 0, "proj:UcV10.left.Red:field"),
        ],
    },
    Row {
        label: "a constructor's name",
        decls: &["levels", "unlisted", "unsettled_case"],
        src: "module UcV09\n\
              open UcTable.Levels\n\
              open UcTable.UnsettledCase\n\
              let full () = Full\n",
        probes: &[commit(
            "Full",
            0,
            "proj:UcTable.Levels.Level.Full:unioncase",
        )],
    },
];

/// Uses of an opened recogniser whose name a literal took after the `open`.
/// F# rejects an applied literal pattern (FS3191), and reads every name under it
/// as a new one.
const RECOGNISERS_UNDER_A_LITERAL: &[Row] = &[
    Row {
        label: "a module's literal after the open",
        decls: &[],
        src: "module UcL01\nopen Demo.ApShape.Recognizers\nlet factor = 10\n[<Literal>]\nlet Scale = 2\nlet f n = match n with Scale factor result -> factor + result | _ -> 0\n",
        probes: &[
            defer(
                "factor",
                2,
                "proj:factor:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
            defer(
                "result",
                1,
                "proj:result:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
        ],
    },
    Row {
        label: "a class's literal after the open",
        decls: &[],
        src: "module UcL02\nopen Demo.ApShape.Recognizers\nlet factor = 10\ntype C() =\n    [<Literal>]\n    let Scale = 2\n    member _.M(n: int) = match n with Scale factor result -> factor + result | _ -> 0\n",
        probes: &[
            defer(
                "factor",
                2,
                "proj:factor:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
            defer(
                "result",
                1,
                "proj:result:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
        ],
    },
    Row {
        label: "a class's literal, attributed inside the let",
        decls: &[],
        src: "module UcL03\nopen Demo.ApShape.Recognizers\nlet factor = 10\ntype C() =\n    let [<Literal>] Scale = 2\n    member _.M(n: int) = match n with Scale factor result -> factor + result | _ -> 0\n",
        probes: &[
            defer(
                "factor",
                2,
                "proj:factor:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
            defer(
                "result",
                1,
                "proj:result:member",
                "the value's attribute is unread, and only a literal takes the name from the recogniser",
            ),
        ],
    },
];

/// The span of the `nth` occurrence of `needle` in `src` that sits at
/// identifier boundaries on both sides. A `.` counts as part of an identifier,
/// so a segment of a dotted path is never counted as a bare occurrence. A
/// `needle` that ends in `.` is the head of a path: its span leaves out the `.`.
fn probe_span(src: &str, needle: &str, nth: usize) -> TextRange {
    let (needle, is_head) = match needle.strip_suffix('.') {
        Some(head) => (head, true),
        None => (needle, false),
    };
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '\'' || c == '.';
    let mut seen = 0;
    let mut from = 0;
    while let Some(i) = src[from..].find(needle) {
        let start = from + i;
        let end = start + needle.len();
        let before_ok = src[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_ident(c));
        let after = src[end..].chars().next();
        let after_ok = match is_head {
            true => after == Some('.'),
            false => after.is_none_or(|c| !is_ident(c)),
        };
        if before_ok && after_ok {
            if seen == nth {
                return TextRange::new(
                    u32::try_from(start).unwrap().into(),
                    u32::try_from(end).unwrap().into(),
                );
            }
            seen += 1;
        }
        from = start + 1;
    }
    panic!("occurrence {nth} of {needle:?} not found in {src:?}");
}

/// FCS's record at exactly `span`, if any — ignoring definitions. Two
/// different records at one span would make the probe ambiguous; the table is
/// written so that never happens, and it is asserted rather than assumed.
fn fcs_at(uses: &FileUses, span: TextRange) -> Option<&NormalisedProjectUse> {
    let (start, end) = (usize::from(span.start()), usize::from(span.end()));
    let at: Vec<&NormalisedProjectUse> = uses
        .uses
        .iter()
        .filter(|u| !u.is_from_definition && u.start == start && u.end == end)
        .collect();
    if let Some(first) = at.first() {
        assert!(
            at.iter()
                .all(|u| u.full_name == first.full_name && u.kind == first.kind),
            "FCS reports more than one symbol at {span:?}: {at:?}"
        );
    }
    at.first().copied()
}

/// The pinned rendering of FCS's record.
fn render_fcs(u: Option<&NormalisedProjectUse>) -> String {
    let Some(u) = u else {
        return "-".to_string();
    };
    let kind = if u.is_constructor {
        "ctor"
    } else {
        u.kind.as_deref().unwrap_or("?")
    };
    let origin = match (&u.decl, &u.assembly) {
        (Some(_), _) => "proj",
        (None, Some(assembly)) => assembly.as_str(),
        (None, None) => "?",
    };
    format!("{origin}:{}:{kind}", u.full_name.as_deref().unwrap_or("?"))
}

/// Whether our committed `res` names exactly FCS's record `u`.
fn agrees(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    paths: &[PathBuf],
    row_idx: usize,
    res: Resolution,
    u: &NormalisedProjectUse,
) -> bool {
    match res {
        Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let Some(decl) = &u.decl else {
                return false;
            };
            let (file_idx, range) = match res {
                Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
                    match proj.item_def(res) {
                        Some((i, def)) => (i, def.range),
                        None => return false,
                    }
                }
                _ => match proj.file(row_idx).resolved_def(res) {
                    Some(def) => (row_idx, def.range),
                    None => return false,
                },
            };
            paths[file_idx].file_name() == decl.file.file_name()
                && (usize::from(range.start()), usize::from(range.end())) == (decl.start, decl.end)
        }
        Resolution::UnionCase { union, case } => {
            let entity = env.entity(union);
            let Some(path) = &u.declaring_path else {
                return false;
            };
            let structural = StructuralName {
                declaring: DeclaringEntity {
                    namespace: u
                        .declaring_namespace
                        .as_deref()
                        .map(|ns| ns.split('.').map(str::to_string).collect())
                        .unwrap_or_default(),
                    path: path.clone(),
                    is_constructor: false,
                },
                leaf: u.name.clone(),
                leaf_arity: None,
            };
            let ours = format!(
                "{}.{}",
                env.entity_full_name(union),
                env.union_case_name(union, case)
            );
            u.decl.is_none()
                && u.kind.as_deref() == Some("unioncase")
                && u.assembly.as_deref() == Some(entity.assembly.name.as_str())
                && certified_expected(env, res, &structural).as_deref() == Some(ours.as_str())
        }
        Resolution::Entity(_) | Resolution::Member { .. } => {
            let Some(full_name) = &u.full_name else {
                return false;
            };
            let ours = match res {
                Resolution::Entity(h) => {
                    (env.entity(h).assembly.name.clone(), env.entity_full_name(h))
                }
                Resolution::Member { parent, idx } => (
                    env.entity(parent).assembly.name.clone(),
                    format!(
                        "{}.{}",
                        env.entity_full_name(parent),
                        env.member_display_name(parent, idx)
                    ),
                ),
                _ => unreachable!(),
            };
            u.decl.is_none()
                && u.assembly.as_deref() == Some(ours.0.as_str())
                && full_name.as_str() == ours.1
        }
        Resolution::Deferred(_) | Resolution::Unresolved => false,
    }
}

fn env_of(dlls: &[&Path]) -> AssemblyEnv {
    let bytes: Vec<Vec<u8>> = dlls
        .iter()
        .map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("read {p:?}: {e}")))
        .collect();
    let views: Vec<Ecma335Assembly> = bytes
        .iter()
        .map(|b| Ecma335Assembly::parse(b).expect("parse assembly"))
        .collect();
    AssemblyEnv::from_views(&views).expect("build AssemblyEnv")
}

/// The row's tree. A recovered row is expected to carry parse errors, and is
/// resolved from the tree the parser recovered, as the LSP resolves a buffer
/// mid-edit; every other row must parse cleanly.
fn impl_file(src: &str, recovered: bool) -> ImplFile {
    let parsed = parse(src);
    assert!(
        recovered || parsed.errors.is_empty(),
        "parse errors in {src:?}: {:?}",
        parsed.errors
    );
    ImplFile::cast(parsed.root).expect("impl file")
}

#[test]
fn every_union_case_spelling_agrees_with_fcs() {
    run_table(ROWS, false, &[ensure_union_case_shadow_fixture_built()]);
}

/// The same grading over **recovered** input — a file mid-edit, which is the
/// LSP's steady state and which no committed corpus contains. FCS still reports
/// what it bound in an erroring file, so certain-implies-exact holds against it
/// exactly as for a clean row; only the clean-check requirement is lifted.
#[test]
fn every_recovered_union_case_spelling_agrees_with_fcs() {
    run_table(RECOVERED, true, &[ensure_union_case_shadow_fixture_built()]);
}

/// The same grading with a second assembly auto-opening a namespace into every
/// file beside FSharp.Core's ([`IMPLICIT`]): the implicit fold's own contests,
/// which no source `open` can reach and which every file of such a project
/// meets.
#[test]
fn every_implicitly_contested_union_case_agrees_with_fcs() {
    run_table(
        IMPLICIT,
        false,
        &[ensure_union_case_autoopen_fixture_built()],
    );
}

/// The same grading over an `open` that folds a namespace of one library and a
/// module of another ([`TWO_HALVES`]).
#[test]
fn every_case_contested_across_an_opens_halves_agrees_with_fcs() {
    run_table(
        TWO_HALVES,
        false,
        &[
            ensure_autoopen_fixture_built(),
            ensure_abbrev_fixture_built(),
        ],
    );
}

/// The same grading of an opened recogniser whose name something else has
/// ([`RECOGNISERS`]).
#[test]
fn every_recogniser_sharing_its_name_agrees_with_fcs() {
    let fixture = &[ensure_active_pattern_fixture_built()];
    run_table(RECOGNISERS, false, fixture);
    run_table(RECOGNISERS_UNDER_A_LITERAL, true, fixture);
}

/// The same grading of the names under a head that the walk declines
/// ([`DECLINED_HEADS`]).
#[test]
fn every_name_under_a_declined_head_agrees_with_fcs() {
    let fixtures = &[
        ensure_active_pattern_fixture_built(),
        ensure_case_pattern_autoopen_fixture_built(),
    ];
    run_table(DECLINED_HEADS, false, fixtures);
}

/// The same grading of the names in a module's own pattern whose head the walk cannot
/// settle ([`UNSETTLED_MODULE_VALUES`]).
#[test]
fn every_name_in_an_unsettled_module_pattern_agrees_with_fcs() {
    let fixtures = &[ensure_case_pattern_autoopen_fixture_built()];
    run_table(UNSETTLED_MODULE_VALUES, false, fixtures);
}

/// Grade `rows` against FCS, with `fixtures` referenced beside FSharp.Core on
/// both sides, in that order.
fn run_table(rows: &[Row], recovered: bool, fixtures: &[&Path]) {
    let fsharp_core = ensure_fsharp_core_dll();
    let assemblies: Vec<&Path> = std::iter::once(fsharp_core.as_path())
        .chain(fixtures.iter().copied())
        .collect();
    let env = env_of(&assemblies);

    // One FCS project: every decl file first, then every row. Rows are
    // isolated by their module / namespace names.
    // Only the decls this table's rows name join its FCS project: a decl can
    // reach every later file of it (a root-level auto-open module does).
    let decl_paths: Vec<(&str, PathBuf, &str)> = DECLS
        .iter()
        .filter(|(label, _)| rows.iter().any(|row| row.decls.contains(label)))
        .map(|(label, src)| (*label, fixture_file("uc_table_decl", src), *src))
        .collect();
    let row_paths: Vec<PathBuf> = rows
        .iter()
        .map(|row| fixture_file("uc_table_row", row.src))
        .collect();
    let mut sources: Vec<(PathBuf, String)> = decl_paths
        .iter()
        .map(|(_, p, s)| (p.clone(), (*s).to_string()))
        .collect();
    sources.extend(
        rows.iter()
            .zip(&row_paths)
            .map(|(row, p)| (p.clone(), row.src.to_string())),
    );
    let paths: Vec<&Path> = sources.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, fixtures);
    let fcs = parse_fcs_uses_project(&json, &sources);

    let mut failures: Vec<String> = Vec::new();
    let mut probes = 0;
    for (row, row_path) in rows.iter().zip(&row_paths) {
        let fu = fcs
            .iter()
            .find(|f| f.path.file_name() == row_path.file_name())
            .unwrap_or_else(|| panic!("no FCS uses for row {:?}", row.label));
        if fu.errors.is_empty() == recovered {
            failures.push(format!(
                "  {}: a {} row, but FCS reports errors {:?}",
                row.label,
                if recovered { "recovered" } else { "clean" },
                fu.errors
            ));
            continue;
        }
        // Our side: the row's decls, in order, then the row.
        let mut files: Vec<ImplFile> = Vec::new();
        let mut file_paths: Vec<PathBuf> = Vec::new();
        for label in row.decls {
            let (_, p, s) = decl_paths
                .iter()
                .find(|(l, _, _)| l == label)
                .unwrap_or_else(|| panic!("unknown decl {label:?}"));
            files.push(impl_file(s, false));
            file_paths.push(p.clone());
        }
        files.push(impl_file(row.src, recovered));
        file_paths.push(row_path.clone());
        let row_idx = files.len() - 1;
        let proj = resolve_project(&files, &env);
        let rf = proj.file(row_idx);

        for probe in row.probes {
            probes += 1;
            let span = probe_span(row.src, probe.at, probe.nth);
            let theirs = fcs_at(fu, span);
            let rendered = render_fcs(theirs);
            let ours = rf.resolution_at(span);
            let committed =
                ours.filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
            let at = format!("{}: {:?} #{}", row.label, probe.at, probe.nth);
            if rendered != probe.fcs {
                failures.push(format!(
                    "  {at} [FCS PIN]\n    pinned: {}\n    FCS:    {rendered}",
                    probe.fcs
                ));
            }
            if let Some(res) = committed {
                let ok = theirs.is_some_and(|u| agrees(&env, &proj, &file_paths, row_idx, res, u));
                if !ok {
                    failures.push(format!(
                        "  {at} [WRONG]\n    FCS:  {rendered}\n    ours: {res:?}"
                    ));
                    continue;
                }
            }
            match (probe.ours, committed) {
                (Ours::Commit, None) => failures.push(format!(
                    "  {at} [MUST COMMIT]\n    FCS:  {rendered}\n    ours: {ours:?}"
                )),
                (Ours::Defer(why), Some(res)) => failures.push(format!(
                    "  {at} [PINNED DEFERRAL: {why}]\n    now commits {res:?} — if that is \
                     right, make the probe a commit"
                )),
                (Ours::Commit, Some(_)) | (Ours::Defer(_), None) => {}
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {probes} union-case probes disagree:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---------------------------------------------------------------------------
// The generated grid
// ---------------------------------------------------------------------------

/// A same-file declaration that may take an implicitly opened case's name.
#[derive(Clone, Copy, Debug)]
enum Shadower {
    /// Nothing: the implicit case is the only reading.
    Nothing,
    /// A union with a case of the name.
    UnionCase,
    /// An `[<RequireQualifiedAccess>]` union with a case of the name — it
    /// shadows nothing bare.
    RqaUnionCase,
    /// An exception of the name.
    Exception,
    /// A class of the name: takes the bare constructor slot.
    Class,
    /// A struct of the name: takes the slot too.
    Struct,
    /// A record of the name: takes no slot.
    Record,
    /// An interface of the name: takes no slot.
    Interface,
    /// An abbreviation of the name.
    Abbreviation,
    /// A partial active pattern whose case is the name — the pattern namespace
    /// only.
    ActivePattern,
    /// An `[<AutoOpen>]` module holding a union with a case of the name.
    AutoOpenUnion,
    /// An `[<AutoOpen>]` module holding an exception of the name.
    AutoOpenException,
    /// An `[<AutoOpen>]` module holding an active pattern whose case is the
    /// name.
    AutoOpenActivePattern,
    /// An `[<AutoOpen>]` module that only *uses* the name, declaring nothing
    /// of it.
    AutoOpenUse,
    /// An `extern` prototype of the name — a value binder the walk never
    /// interns.
    Extern,
    /// An `[<AutoOpen>]` type abbreviation, whose borrowed statics are not
    /// spelled anywhere in the file.
    AutoOpenAbbreviation,
    /// A function whose head is spelled like the case (`let Some x = …`),
    /// which FCS reads as a function definition.
    LetFunction,
}

impl Shadower {
    const ALL: [Shadower; 17] = [
        Shadower::Nothing,
        Shadower::UnionCase,
        Shadower::RqaUnionCase,
        Shadower::Exception,
        Shadower::Class,
        Shadower::Struct,
        Shadower::Record,
        Shadower::Interface,
        Shadower::Abbreviation,
        Shadower::ActivePattern,
        Shadower::AutoOpenUnion,
        Shadower::AutoOpenException,
        Shadower::AutoOpenActivePattern,
        Shadower::AutoOpenUse,
        Shadower::Extern,
        Shadower::AutoOpenAbbreviation,
        Shadower::LetFunction,
    ];

    /// The declaration's lines, unindented.
    fn decl(self, name: &str) -> Vec<String> {
        match self {
            Shadower::Nothing => vec![],
            Shadower::UnionCase => vec![format!("type GridU = {name} of int | GridOther")],
            Shadower::RqaUnionCase => vec![
                "[<RequireQualifiedAccess>]".to_string(),
                format!("type GridU = {name} of int | GridOther"),
            ],
            Shadower::Exception => vec![format!("exception {name} of int")],
            Shadower::Class => vec![format!("type {name}(x: int) = member _.X = x")],
            Shadower::Struct => vec![
                "[<Struct>]".to_string(),
                format!("type {name} = val V: int"),
            ],
            Shadower::Record => vec![format!("type {name} = {{ V: int }}")],
            Shadower::Interface => vec![format!("type {name} = abstract M: int")],
            Shadower::Abbreviation => vec![format!("type {name} = int")],
            Shadower::ActivePattern => vec![format!(
                "let (|{name}|_|) (x: int) = if x > 0 then Option.Some x else Option.None"
            )],
            Shadower::AutoOpenUnion => vec![
                "[<AutoOpen>]".to_string(),
                "module GridAuto =".to_string(),
                format!("    type GridU = {name} of int | GridOther"),
            ],
            Shadower::AutoOpenException => vec![
                "[<AutoOpen>]".to_string(),
                "module GridAuto =".to_string(),
                format!("    exception {name} of int"),
            ],
            Shadower::AutoOpenActivePattern => vec![
                "[<AutoOpen>]".to_string(),
                "module GridAuto =".to_string(),
                format!(
                    "    let (|{name}|_|) (x: int) = if x > 0 then Option.Some x else Option.None"
                ),
            ],
            Shadower::Extern => vec![
                "[<System.Runtime.InteropServices.DllImport(\"probe\")>]".to_string(),
                format!("extern int {name}(int x)"),
            ],
            Shadower::LetFunction => vec![format!("let {name} (x: int) = x + 1")],
            Shadower::AutoOpenAbbreviation => vec![
                "[<AutoOpen>]".to_string(),
                "type GridHelpers = System.Object".to_string(),
            ],
            Shadower::AutoOpenUse => vec![
                "[<AutoOpen>]".to_string(),
                "module GridAuto =".to_string(),
                format!("    let gridUse (x: obj) = match x with :? int -> {name} | _ -> {name}"),
            ],
        }
    }
}

/// Where the shadower sits relative to the use.
#[derive(Clone, Copy, Debug)]
enum Placement {
    /// Declared before the use, in the same module.
    Before,
    /// Declared after the use.
    After,
    /// Inside a nested module that closes before the use.
    NestedClosed,
    /// Inside a nested module that the file then opens.
    NestedOpened,
    /// In a `module rec` file, after the use.
    RecAfter,
}

impl Placement {
    const ALL: [Placement; 5] = [
        Placement::Before,
        Placement::After,
        Placement::NestedClosed,
        Placement::NestedOpened,
        Placement::RecAfter,
    ];
}

/// How the probe uses the name.
#[derive(Clone, Copy, Debug)]
enum Use {
    /// `let probe = Name 1`.
    Applied,
    /// `List.map Name [1]` — the name as a function value.
    FunctionValue,
    /// `match x with Name _ -> …` — an applied pattern head.
    AppliedPattern,
    /// `match x with Name -> …` — a bare pattern head.
    BarePattern,
    /// `type Probe (Name: int) = …` — a primary constructor's parameter,
    /// which FCS compiles to an anonymous `_arg1` without reading the name.
    CtorParam,
    /// `type Probe (x: int, Name as y) = …` — the same as a later tupled
    /// parameter, aliased.
    CtorParamAs,
    /// `type Probe (Name x) = …` — a pattern a primary constructor rejects,
    /// reading nothing of it.
    CtorParamApplied,
    /// `{ new System.Object() with member _.ToString() = string (Name 1) }`
    /// — inside an object expression's member body.
    ObjectExpression,
    /// `{ new System.Object() with member _.Equals x = match x with Name _
    /// -> … }` — an applied pattern head there.
    ObjectExpressionPattern,
}

impl Use {
    const ALL: [Use; 9] = [
        Use::Applied,
        Use::FunctionValue,
        Use::AppliedPattern,
        Use::BarePattern,
        Use::CtorParam,
        Use::CtorParamAs,
        Use::CtorParamApplied,
        Use::ObjectExpression,
        Use::ObjectExpressionPattern,
    ];

    /// The line holding the probe, and where in it the name starts.
    fn line(self, name: &str) -> (String, usize) {
        let (prefix, suffix) = match self {
            Use::Applied => ("let probe = ", " 1"),
            Use::FunctionValue => ("let probe = List.map ", " [ 1 ]"),
            Use::AppliedPattern => ("let probe x = match x with ", " _ -> 1 | _ -> 0"),
            Use::BarePattern => ("let probe x = match x with ", " -> 1 | _ -> 0"),
            Use::CtorParam => ("type Probe (", ": int) = member _.V = 0"),
            Use::CtorParamAs => ("type Probe (x: int, ", " as y) = member _.V = y"),
            Use::CtorParamApplied => ("type Probe (", " x) = member _.V = 0"),
            Use::ObjectExpression => (
                "let probe = { new System.Object() with member _.ToString() = string (",
                " 1) }",
            ),
            Use::ObjectExpressionPattern => (
                "let probe = { new System.Object() with member _.Equals x = match unbox x with ",
                " _ -> true | _ -> false }",
            ),
        };
        (format!("{prefix}{name}{suffix}"), prefix.len())
    }
}

/// One generated cell: its source and the probe's span.
struct GridCell {
    label: String,
    src: String,
    probe: TextRange,
    /// No shadower anywhere: the implicit case is the only reading, so we must
    /// commit to it.
    must_commit: bool,
}

fn grid_cell(
    index: usize,
    name: &str,
    shadower: Shadower,
    placement: Placement,
    use_: Use,
) -> GridCell {
    let module = format!("UcGrid{index:04}");
    let header = match placement {
        Placement::RecAfter => format!("module rec {module}\n"),
        _ => format!("module {module}\n"),
    };
    let decl = shadower.decl(name);
    let nested = |lines: &[String]| -> Vec<String> {
        std::iter::once("module GridInner =".to_string())
            .chain(lines.iter().map(|l| format!("    {l}")))
            // A nested module needs a body even with no shadower in it.
            .chain(std::iter::once("    let gridFiller = 0".to_string()))
            .collect()
    };
    let (before, after): (Vec<String>, Vec<String>) = match placement {
        Placement::Before => (decl, vec![]),
        Placement::After | Placement::RecAfter => (vec![], decl),
        Placement::NestedClosed => (nested(&decl), vec![]),
        Placement::NestedOpened => {
            let mut lines = nested(&decl);
            lines.push("open GridInner".to_string());
            (lines, vec![])
        }
    };
    let (line, offset) = use_.line(name);
    let mut src = header;
    for l in &before {
        src.push_str(l);
        src.push('\n');
    }
    let start = src.len() + offset;
    src.push_str(&line);
    src.push('\n');
    for l in &after {
        src.push_str(l);
        src.push('\n');
    }
    let probe = TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + name.len()).unwrap().into(),
    );
    GridCell {
        label: format!("{name} / {shadower:?} / {placement:?} / {use_:?}"),
        src,
        probe,
        must_commit: matches!(shadower, Shadower::Nothing),
    }
}

/// Every shadowing declaration F# offers, crossed with every placement and
/// every way of using the name, for each of FSharp.Core's implicitly opened
/// case shapes (a field-carrying case and a nullary one, of a one-parameter
/// and a two-parameter union). Each cell is graded certain-implies-exact
/// against FCS; a cell with no shadower must commit; and the grid as a whole
/// must commit somewhere it is shadowed, or it has stopped exercising the
/// guards it exists for.
///
/// Erroring cells are graded too — `None 1` is a type error, and so is a use
/// whose shadower takes an argument of another type — because FCS still
/// reports what it bound, and an editor sends exactly such text.
#[test]
fn the_shadowing_grid_agrees_with_fcs() {
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path()]);
    let mut cells = Vec::new();
    for name in ["Some", "None", "Ok", "Error"] {
        for shadower in Shadower::ALL {
            for placement in Placement::ALL {
                for use_ in Use::ALL {
                    cells.push(grid_cell(cells.len(), name, shadower, placement, use_));
                }
            }
        }
    }
    let sources: Vec<(PathBuf, String)> = cells
        .iter()
        .map(|c| (fixture_file("uc_grid", &c.src), c.src.clone()))
        .collect();
    let paths: Vec<&Path> = sources.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
    let fcs = parse_fcs_uses_project(&json, &sources);

    let mut failures = Vec::new();
    let mut shadowed_commits = 0;
    let mut commits = 0;
    for (cell, (path, _)) in cells.iter().zip(&sources) {
        let fu = fcs
            .iter()
            .find(|f| f.path.file_name() == path.file_name())
            .unwrap_or_else(|| panic!("no FCS uses for {}", cell.label));
        let parsed = parse(&cell.src);
        let file = ImplFile::cast(parsed.root).expect("impl file");
        let proj = resolve_project(std::slice::from_ref(&file), &env);
        let ours = proj
            .file(0)
            .resolution_at(cell.probe)
            .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
        let theirs = fcs_at(fu, cell.probe);
        if let Some(res) = ours {
            commits += 1;
            if !cell.must_commit {
                shadowed_commits += 1;
            }
            let paths = vec![path.clone()];
            if !theirs.is_some_and(|u| agrees(&env, &proj, &paths, 0, res, u)) {
                failures.push(format!(
                    "  {} [WRONG]\n    FCS:  {}\n    ours: {res:?}\n    source: {:?}",
                    cell.label,
                    render_fcs(theirs),
                    cell.src
                ));
            }
        } else if cell.must_commit && theirs.is_some() {
            failures.push(format!(
                "  {} [MUST COMMIT]\n    FCS:  {}\n    source: {:?}",
                cell.label,
                render_fcs(theirs),
                cell.src
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} grid cells disagree:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
    // Non-vacuity: the unshadowed cells are 180 of the 3060, and a grid whose
    // shadowed cells all decline would pass the property above while
    // exercising none of the guards that decide when a shadower does not, in
    // fact, shadow.
    assert!(
        shadowed_commits >= 400,
        "only {shadowed_commits} of {commits} commits are in shadowed cells"
    );
    eprintln!(
        "{commits} of {} grid cells commit, {shadowed_commits} of them shadowed",
        cells.len()
    );
}

/// A namespace F# opens without an `open` whose projection dropped a type may
/// hide a union case of any name, even when no type of it survives: the root
/// namespace of every referenced assembly here, which the fixtures leave
/// empty. Then no implicitly opened case can be committed, in either
/// position: a pattern is not protected by the expression slot's guard.
#[test]
fn a_dropped_type_in_an_empty_implicit_namespace_withholds_every_implicit_case() {
    let fsharp_core = ensure_fsharp_core_dll();
    let env = lacking(
        &env_of(&[fsharp_core.as_path()]),
        &[Gap::DroppedType(Vec::new())],
    );
    let src = "module UcDropped\nlet a = Some 1\nlet f x = match x with Some y -> y | _ -> 0\n";
    let proj = resolve_project(&[impl_file(src, false)], &env);
    for nth in 0..2 {
        let span = probe_span(src, "Some", nth);
        let ours = proj.file(0).resolution_at(span);
        assert!(
            ours.is_none_or(|r| matches!(r, Resolution::Deferred(_))),
            "`Some` #{nth} committed {ours:?} past a dropped root-namespace type"
        );
    }
}

/// The implicit seed is built once per env and memoised on it, so a dropped
/// type marked after a fold has read the seed must still withhold every
/// implicitly opened case from the next fold.
#[test]
fn a_dropped_type_marked_after_a_fold_still_withholds_every_implicit_case() {
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path()]);
    let src = "module UcDroppedLate\nlet a = Some 1\nlet f x = match x with Some y -> y | _ -> 0\n";
    let before = resolve_project(&[impl_file(src, false)], &env);
    assert!(
        matches!(
            before.file(0).resolution_at(probe_span(src, "Some", 0)),
            Some(Resolution::UnionCase { .. })
        ),
        "`Some` commits before the mark, so the fold has read the seed"
    );
    let env = lacking(&env, &[Gap::DroppedType(Vec::new())]);
    let after = resolve_project(&[impl_file(src, false)], &env);
    for nth in 0..2 {
        let span = probe_span(src, "Some", nth);
        let ours = after.file(0).resolution_at(span);
        assert!(
            ours.is_none_or(|r| matches!(r, Resolution::Deferred(_))),
            "`Some` #{nth} committed {ours:?} past a dropped type marked after the first fold"
        );
    }
}
