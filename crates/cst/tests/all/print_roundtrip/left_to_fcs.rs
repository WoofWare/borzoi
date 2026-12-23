//! What F# says of each program a refusal could concern, beside what the
//! tree says.
//!
//! The tree refuses only where a printing would read back as another tree
//! or as another program, or (a statement alone) where F# accepts a program
//! in a form the printer cannot write (`crates/print/AGENTS.md`, "What the
//! tree refuses"); what F#'s checker refuses, the tree holds and the checker
//! reports. This table pins, for a closed list of F# texts ([`rows`]), one
//! row per cause F#'s checker or the tree refuses and per witness of an
//! issue about one, these facts at every language version:
//!
//! - `text`: whether FCS parses the text, and if so the codes of the errors
//!   its checker reports in it, or `accepted`;
//! - `ours`: whether our parser parses it and our lowering builds a tree of
//!   it ([`lower::lower_file_strict`]), or the reason it declines;
//! - where it builds, `printing`: whether the printing reads back as the
//!   tree ([`super::round_trips_at`]), and the codes FCS's checker reports in
//!   it;
//! - at F# 11.0, where the text and the printing are both accepted, `level`:
//!   how FCS's check of the printing compares with its check of the text
//!   ([`check_level::compare`]), or `unanswered` where the oracle gives the
//!   text no check ([`Check::Unanswered`]).
//!
//! A row may need declarations the tree does not model, such as an attribute
//! class or an active pattern: those are its `prelude`, which FCS checks
//! before the text and the printing alike, and which is not lowered.
//!
//! The `ours` column is the lowering's, and the lowering reads two causes
//! before the tree's constructor sees them: it reads a list of plain
//! elements as [`borzoi_print::tree::ListBody::Elements`] and an alias of one
//! name as a variable, as the printing of the tree reads back. Those rows pin
//! what FCS says of the cause, and move when the lowering's reading goes, not
//! when the constructor's refusal does alone. And the lowering itself
//! declines, with no constructor's refusal behind it, three texts whose
//! printing F# would read otherwise: a parenthesised `_` in a recursive
//! group and a parenthesised `()` or `do ()` in a namespace, which the
//! printer writes bare and F# then accepts, and a bare name after `as` that
//! is no variable of the tree's, which the printer writes in parentheses.
//!
//! [`ours_match_the_manifest`] computes the `ours` column alone, without FCS,
//! so a change to the tree can be iterated on against the pinned column;
//! [`fcs_says_what_the_manifest_pins`] computes every column and pins the
//! whole manifest, `print_left_to_fcs.txt`. It also requires that a built
//! row's text and printing are both refused or both accepted, and that at
//! F# 11.0 the comparison of two accepted ones is `same` or listed in
//! [`LEVEL_DIFFERS`].

use std::collections::{BTreeMap, BTreeSet, HashSet};

use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_oracle_harness::manifest::{KEY_SEPARATOR, Manifest, update_requested};
use borzoi_print::print_impl_file;
use borzoi_print::version::{
    LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::{PRELUDE, check_standalone_errors};
use super::check_level::{self, Check, SourceKind};
use super::lower::{self, Decline};
use super::{fcs_record_at, round_trips_at};
use crate::common::corpus_manifest::{check_manifest, manifest_path, regenerate};
use crate::common::normalised_ast::normalise_parse;
use crate::common::{fcs_parse_had_errors, par_map};

/// The manifest's name.
const MANIFEST: &str = "print_left_to_fcs";

/// The test that regenerates the manifest.
const FCS_TEST: &str = "print_roundtrip::left_to_fcs::fcs_says_what_the_manifest_pins";

/// Every version a row is read at.
fn versions() -> Vec<LanguageVersion> {
    LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .collect()
}

/// One text of the table.
#[derive(Clone, Debug)]
struct Row {
    /// The cause, then what this text shows of it.
    name: String,
    /// Declarations FCS checks before `text` and before its printing, which
    /// are not lowered.
    prelude: &'static str,
    /// A whole file, as F# reads it.
    text: String,
}

fn row(name: &str, text: &str) -> Row {
    Row {
        name: name.to_owned(),
        prelude: "",
        text: text.to_owned(),
    }
}

fn row_after(name: &str, prelude: &'static str, text: &str) -> Row {
    Row {
        name: name.to_owned(),
        prelude,
        text: text.to_owned(),
    }
}

/// Active patterns and a record for the rows of a constructor's arguments
/// (#1615, #1449).
const PATTERNS: &str = "\
type AB = { a: int; b: int }
type O = One of AB
type T2 = Two of int * int
let (|Eq|_|) (e: 'v) (v: 'v) = if e = v then Some () else None
let (|Part|_|) (e: 'e) (v: 'v) = Some v
let (|Ap|) (e: 'a) (v: 'b) = v
let x = 1
";

/// Attribute classes of a user's, as #1553 writes them, and a literal.
const ATTRIBUTES: &str = "\
type StrArgAttribute(compiledName: string) =
    inherit System.Attribute()
    member val Other = 0 with get, set
type FlagsArgAttribute(flags: string) =
    inherit System.Attribute()
let [<Literal>] Lit = 1
";

/// A union case and a literal whose initials no case test reads alike
/// (#1457, #1449).
const UNSURE: &str = "\
type T = 零 | 一
let [<Literal>] Ā = 1
";

/// A form of expression [`borzoi_print::tree::needs_parentheses`] holds
/// needs parentheses as a statement: its name, its spelling in a builder of
/// [`PRELUDE`]'s, its spelling in a list, the type of the list's elements,
/// which is annotated so that no row is refused only for leaving it open
/// (FS0030), and the element that is yielded beside it.
const STATEMENT_FORMS: &[(&str, &str, &str, &str, &str)] = &[
    ("if", "if c then e else z", "if c then 1 else 2", "int", "0"),
    (
        "match",
        "match a with _ -> e",
        "match a with _ -> 1",
        "int",
        "0",
    ),
    ("let", "let q = e in q", "let q = 1 in q", "int", "0"),
    ("sequence", "ignore a; e", "ignore a; 1", "int", "0"),
    (
        "try with",
        "try e with _ -> z",
        "try 1 with _ -> 2",
        "int",
        "0",
    ),
    (
        "try finally",
        "try e finally ()",
        "try 1 finally ()",
        "int",
        "0",
    ),
    (
        "while",
        "while false do ()",
        "while false do ()",
        "unit",
        "()",
    ),
    (
        "for",
        "for i = 1 to 2 do ()",
        "for i = 1 to 2 do ()",
        "unit",
        "()",
    ),
    (
        "for in",
        "for o in xs do ()",
        "for o in xs do ()",
        "unit",
        "()",
    ),
    ("annotation", "e : obj", "1 : int", "int", "0"),
    ("equality", "a = b", "a = b", "bool", "true"),
    ("( * )", "( * )", "( * )", "(int -> int -> int)", "( * )"),
];

/// The table: one row for each cause F#'s checker or the tree refuses, and
/// each witness of the issues about them.
fn rows() -> Vec<Row> {
    let mut rows = vec![
        // What F#'s checker refuses of a declaration list, a row each.
        row("DuplicateTypar", "type T<'a, 'a> = | A of 'a\n"),
        row("UnusedTypar", "type T<'a> = int\n"),
        row(
            "DuplicateField in a record",
            "type R = { A: int; A: int }\n",
        ),
        row(
            "DuplicateField in a union case",
            "type U = | C of a: int * a: int\n",
        ),
        row(
            "DuplicateField in an exception",
            "exception E of a: int * a: int\n",
        ),
        row("DuplicateCase", "type U = | A | A\n"),
        row("CaseNamedTags", "type U = | Tags | B\n"),
        row("AnonymousType in an abbreviation", "type T = list<_>\n"),
        row("AnonymousType in a record", "type R = { A: _ }\n"),
        row("ValueInNamespace: a let", "namespace N\nlet x = 1\n"),
        row("ValueInNamespace: an expression", "namespace N\nignore 1\n"),
        row("ValueInNamespace: ()", "namespace N\n()\n"),
        row("ValueInNamespace: do ()", "namespace N\ndo ()\n"),
        row("ValueInNamespace: (())", "namespace N\n(())\n"),
        row("ValueInNamespace: do (())", "namespace N\ndo (())\n"),
        row("ValueInNamespace: (do ())", "namespace N\n(do ())\n"),
        row("UndeclaredTypar in a union", "type U = | A of 'a\n"),
        row("UndeclaredTypar in an exception", "exception E of 'a\n"),
        row("DuplicateTester", "type U = | ([]) | Empty\n"),
        row("CaseNamedAsTester", "type U = | A | IsA\n"),
        row(
            "FieldNamedAsGenerated in a union case",
            "type U = | C of int * Item1: int\n",
        ),
        row(
            "FieldNamedAsGenerated in an exception",
            "exception E of int * Data0: int\n",
        ),
        row("DuplicateValue", "let x = 1\nlet x = 2\n"),
        row(
            "MayDuplicateValue: a getter",
            "let x = 1\nlet get_x _ = 1\n",
        ),
        row(
            "MayDuplicateValue",
            "let [<CompiledName(\"x\")>] y = 1\nlet x = 2\n",
        ),
        row(
            "MayDuplicateValue: a pattern",
            "let (x, _) = (1, 2)\nlet x = 3\n",
        ),
        row(
            "WildcardMayClaimValue",
            "let x = 1\nlet rec [<CompiledName(\"x\")>] _ = 1\n",
        ),
        row("DuplicateEntity", "type X = | A\ntype X = | B\n"),
        row(
            "MayDuplicateEntity",
            "type X = | A\n[<CompiledName(\"X\")>]\ntype Z = | B\n",
        ),
        row(
            "UnreadableName",
            "let [<System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)>] f x = x\n",
        ),
        row("UnmodelledName: op_", "let op_Addition a b = a - b\n"),
        row("UnmodelledName: op_ of no operator", "let op_Foo x = x\n"),
        row("UnmodelledName: parenthesised", "let ``(x)`` = 1\n"),
        row(
            "UnmodelledName: op_ in an and binding",
            "let rec f x = x\nand op_Foo y = y\n",
        ),
        row("UnmodelledName: op_ as an alias", "let (_ as op_Foo) = 1\n"),
        row(
            "RenamesSeveralValues",
            "let [<CompiledName(\"Q\")>] (x, y) = (1, 2)\n",
        ),
        row(
            "SectionsClash",
            "namespace A\ntype X = | C\nnamespace A\ntype X = | C\n",
        ),
        row(
            "SectionsMayClash",
            "namespace global\ntype X = | A\nnamespace global\n[<CompiledName \"X\">]\ntype Z = | A\n",
        ),
        // A name bound twice, and an or-pattern's sides, at each site.
        row("BoundTwice at LinearPat: a let", "let (x, x) = (1, 2)\n"),
        row(
            "BoundTwice at LinearPat: a clause",
            "let f v = match v with (x, x) -> 0\n",
        ),
        row(
            "SidesBindDifferently at LinearPat",
            "let f (v: int option) = match v with (Some x | None) -> 0\n",
        ),
        row("BoundTwice at Params", "let g (x, x) = 0\n"),
        row("BoundTwice at Params: a lambda", "let h = fun x x -> 0\n"),
        row(
            "SidesBindDifferently at Params",
            "let g (Some x | None) = 0\n",
        ),
        row(
            "BoundTwice at LetBang",
            "let r =\n    async {\n        let! (x, x) = async { return (1, 2) }\n        return 0\n    }\n",
        ),
        row(
            "SidesBindDifferently at LetBang",
            "let r =\n    async {\n        let! (Some x | None) = async { return None }\n        return 0\n    }\n",
        ),
        row_after(
            "BoundTwice at LetBang: across and!",
            PRELUDE,
            "let res =\n    builder {\n        let! x = e\n        and! x = e\n        return e\n    }\n",
        ),
        // What F# refuses of a `let` group in a module.
        row("admitted_anywhere: an inline value", "let inline x = 1\n"),
        row(
            "admitted_anywhere: an inline mutable",
            "let inline mutable x = 1\n",
        ),
        row(
            "admitted_anywhere: an inline pattern",
            "let inline (x, y) = (1, 2)\n",
        ),
        row(
            "admitted_anywhere: a recursive mutable",
            "let rec mutable x = 1\n",
        ),
        row(
            "admitted_anywhere: a recursive pattern",
            "let rec (x, y) = (1, 2)\n",
        ),
        row("admitted_anywhere: a recursive (_)", "let rec (_) = 1\n"),
        row("admitted_anywhere: a recursive _", "let rec _ = 1\n"),
        row(
            "admitted_anywhere: one name twice",
            "let rec f x = 1\nand f y = 2\n",
        ),
        row(
            "admitted_anywhere: an operator beside op_",
            "let rec (+) a b = a\nand op_Foo a = a\n",
        ),
        row(
            "admitted_anywhere: an operator beside its op_ name",
            "let rec (+) a b = a\nand op_Addition a b = a\n",
        ),
        row("admitted_anywhere: null", "let rec null = null\n"),
        // The same, and what only a local group refuses, in an expression.
        row(
            "local: an inline value",
            "let f () = (let inline x = 1 in x)\n",
        ),
        row(
            "local: a recursive mutable",
            "let f () = (let rec mutable x = 1 in x)\n",
        ),
        row(
            "local: a recursive pattern",
            "let f () = (let rec (x, y) = (1, 2) in x)\n",
        ),
        row(
            "local: one name twice",
            "let f () =\n    let rec g x = 1\n    and g y = 2\n    g\n",
        ),
        row(
            "local: an access modifier",
            "let g () = (let private x = 1 in x)\n",
        ),
        row(
            "local: an attribute",
            "let g () = (let [<System.Obsolete>] x = 1 in x)\n",
        ),
        // What F# refuses of a recursive module's declarations.
        row(
            "rec_group_admits: an open after a declaration",
            "module rec M =\n    let x = 1\n    open System\n",
        ),
        row(
            "rec_group_admits: an abbreviation after a declaration",
            "module rec M =\n    let x = 1\n    module L = List\n",
        ),
        row(
            "rec_group_admits: a mutable",
            "module rec M =\n    let mutable x = 1\n",
        ),
        row(
            "rec_group_admits: a pattern",
            "module rec M =\n    let (x, y) = (1, 2)\n",
        ),
        row(
            "rec_group_admits: a mutable in a nested module",
            "module rec M =\n    module N =\n        let mutable x = 1\n",
        ),
        // Each form F# does not read as an expression, before the last.
        row_after(
            "reads_as_expression: _",
            PATTERNS,
            "let f v = match v with Ap _ z -> z\n",
        ),
        row_after(
            "reads_as_expression: ::",
            PATTERNS,
            "let f v = match v with Ap (h :: t) z -> z\n",
        ),
        row_after(
            "reads_as_expression: as",
            PATTERNS,
            "let f v = match v with Ap (q as w) z -> z\n",
        ),
        row_after(
            "reads_as_expression: |",
            PATTERNS,
            "let f v = match v with Ap (q | w) z -> z\n",
        ),
        row_after(
            "reads_as_expression: &",
            PATTERNS,
            "let f v = match v with Ap (q & w) z -> z\n",
        ),
        row_after(
            "reads_as_expression: a record",
            PATTERNS,
            "let f v = match v with Ap { a = q } z -> z\n",
        ),
        row_after(
            "reads_as_expression: :?",
            PATTERNS,
            "let f v = match v with Ap (:? int) z -> z\n",
        ),
        // A list body of a literal's elements, and one with an `if` that F#
        // before 4.7 reads as a literal's elements.
        row("is_literal_shaped: elements", "let l = [ 1; 2 ]\n"),
        row(
            "is_literal_shaped: an if before implicit yields",
            "let l : unit list = [ (); if true then () ]\n",
        ),
        // AliasPat::new and ArrayRank::new, each reason.
        row(
            "AliasPat: a single name",
            "let f v = match v with _ as (x) -> x\n",
        ),
        row_after(
            "AliasPat: an unsure initial",
            UNSURE,
            "let f v = match v with _ as (Ā) -> 0\n",
        ),
        row_after(
            "AliasPat: an unsure initial, nested",
            UNSURE,
            "let f v = match v with _ as (y, Ā) -> 0\n",
        ),
        row(
            "AliasPat: an active pattern's spelling",
            "let f (v: int) = match v with _ as ((|A|_|) : int) -> 0\n",
        ),
        row(
            "AliasPat: an active pattern's spelling, alone",
            "let f v = match v with _ as (|A|_|) -> 0\n",
        ),
        row(
            "AliasPat: an active pattern's spelling, alone, in parentheses",
            "let f v = match v with _ as ((|A|_|)) -> 0\n",
        ),
        row(
            "AliasPat: an active pattern's spelling, nested",
            "let f v = match v with _ as (y, (|A|_|)) -> 0\n",
        ),
        row(
            "ArrayRank: 32",
            &format!("let f (a : int[{}]) = 0\n", ",".repeat(31)),
        ),
        row(
            "ArrayRank: 33",
            &format!("let f (a : int[{}]) = 0\n", ",".repeat(32)),
        ),
        // The statements a builder takes bare after a binding (#1023).
        row_after(
            "StmtExpr: a = b bare after a let in a builder",
            PRELUDE,
            "let res =\n    builder {\n        let k = a\n        k = b\n    }\n",
        ),
        row_after(
            "StmtExpr: e : t bare after a let in a list",
            PRELUDE,
            "let l : int list =\n    [ let k = 0\n      k : int ]\n",
        ),
        row_after(
            "StmtExpr: e : t bare after a let in a builder",
            PRELUDE,
            "let res =\n    builder {\n        let k = e\n        k : obj\n    }\n",
        ),
        // #1434
        row(
            "issue 1434 1: a name in a pattern that is a union case",
            "type Y = | X\nlet (X) = Y.X\nlet X = 1\n",
        ),
        row(
            "issue 1434 3: a getter of a keyword's name",
            "let not = 1\nlet get_not _ = 1\n",
        ),
        row(
            "issue 1434 3: a getter of a function",
            "let x = fun y -> y\nlet get_x _ = 1\n",
        ),
        row(
            "issue 1434 4: a CompiledName type after an entity",
            "type X = | A\n[<CompiledName(\"X\")>]\ntype Z = | B\n",
        ),
        row(
            "issue 1434 5: a ModuleSuffix module beside an exception",
            "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\nmodule X =\n    let y = 1\nexception X\n",
        ),
        row(
            "issue 1434 9: a flags argument",
            "[<CompilationRepresentation(flags = CompilationRepresentationFlags.None)>]\ntype T = | A\n",
        ),
        row(
            "issue 1434 10: one at a time",
            "module XException =\n    let a = 1\nexception X\ntype XException = int\nlet y = 1\nlet y = 2\n",
        ),
        // #1435
        row(
            "issue 1435: nameof as an attribute's argument",
            "let x = 1\nlet [<System.Obsolete(nameof x)>] y = 2\n",
        ),
        row(
            "issue 1435: UseNullAsTrueValue",
            "[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]\ntype U = | A | B of string\n",
        ),
        // #1445
        row(
            "issue 1445: an or-pattern in a tuple",
            "let g ((x | x), x) = 0\n",
        ),
        row(
            "issue 1445: an or-pattern in a tuple, a lambda",
            "let h = fun ((x | x), x) -> 0\n",
        ),
        row(
            "issue 1445: a nested tuple",
            "let g (x, w) ((v, x), u) = 0\n",
        ),
        row(
            "issue 1445: a name before an or-pattern",
            "let g x ((x | x), y) = 0\n",
        ),
        row_after(
            "issue 1445: a union case's arguments",
            PATTERNS,
            "let f y (Two (y, w)) = 0\n",
        ),
        // #1449
        row_after(
            "issue 1449: an active pattern with no result",
            PATTERNS,
            "let f v = match v with (Eq x, x) -> x | _ -> 0\n",
        ),
        row_after(
            "issue 1449: an active pattern with no result, or",
            PATTERNS,
            "let g (v: int) = match v with (Eq x | _) -> 0\n",
        ),
        row(
            "issue 1449: nameof",
            "let x = 1\nlet h (v: string * int) = match v with (nameof x, x) -> x | _ -> 0\n",
        ),
        // #1457
        row_after(
            "issue 1457: a caseless initial",
            UNSURE,
            "let f = function (零, 零) -> 0 | _ -> 1\n",
        ),
        row_after(
            "issue 1457: an unsure initial",
            UNSURE,
            "let f v = match v with (Ā, Ā) -> 0 | _ -> 1\n",
        ),
        row_after(
            "issue 1457: an unsure initial, or",
            UNSURE,
            "let g v = match v with (Ā | _) -> 0\n",
        ),
        // #1463
        row("issue 1463: _arg1 alone", "let f = fun _arg1 -> 0\n"),
        row_after(
            "issue 1463: _arg1 in a case",
            PATTERNS,
            "let g (Two (_arg1, q)) = 0\n",
        ),
        row("issue 1463: unitVar0", "let g y unitVar0 = 0\n"),
        row("issue 1463: _arg", "let g _arg (_) = 1\n"),
        row("issue 1463: _arg0", "let g (_arg0) (_) = 1\n"),
        row("issue 1463: _arg01", "let g _arg01 _ = 0\n"),
        row("issue 1463: _arg10", "let g _arg10 _ = 0\n"),
        row("issue 1463: unitVar", "let h (unitVar) () = 1\n"),
        row("issue 1463: unitVar00", "let h (unitVar00) () = 1\n"),
        row("issue 1463: unitVar01", "let h (unitVar01) () = 1\n"),
        row("issue 1463: unitVar10", "let h (unitVar10) () = 1\n"),
        // Silent captures: each a name F# makes or reads, and a fresh name.
        row(
            "silent _arg1: captured",
            "let g a (Some (_arg1 : int option)) (Some (y : string)) = y\n",
        ),
        row(
            "silent _arg1: fresh",
            "let g a (Some (q : int option)) (Some (y : string)) = y\n",
        ),
        row(
            "silent unitVar0: captured",
            "let f (unitVar0 : int) = (fun () -> (unitVar0 : int))\n",
        ),
        row(
            "silent unitVar0: fresh",
            "let f (q : int) = (fun () -> (q : int))\n",
        ),
        row(
            "silent unitVar: captured",
            "let f (unitVar : int) = async { return (unitVar : int) }\n",
        ),
        row(
            "silent unitVar: fresh",
            "let f (q : int) = async { return (q : int) }\n",
        ),
        row(
            "issue 1445: an alias in a tuple parameter",
            "let g (x, (Some y as (x))) = x\n",
        ),
        row(
            "silent alias: captured",
            "let g (Some x, (Some y as x)) = y\n",
        ),
        row("silent alias: fresh", "let g (Some x, (Some y as z)) = y\n"),
        row(
            "silent alias, typed: captured",
            "let g (Some (x : int), (Some (y : string) as x)) = y\n",
        ),
        row(
            "silent alias, typed: fresh",
            "let g (Some (x : int), (Some (y : string) as z)) = y\n",
        ),
        row(
            "silent alias, curried: captured",
            "let f a (Some x) (Some y as x) = y\n",
        ),
        row(
            "silent alias, curried: fresh",
            "let f a (Some x) (Some y as z) = y\n",
        ),
        row(
            "bare alias outside VarName: in a tuple parameter",
            "let g (ō, (Some y as ō)) = ō\n",
        ),
        row(
            "bare alias outside VarName: in parentheses",
            "let g (ō, (Some y as (ō))) = ō\n",
        ),
        row(
            "bare alias outside VarName: alone",
            "let g (Some y as ō) = ō\n",
        ),
        row(
            "silent op_Addition: captured",
            "let op_Addition (a : int) (b : int) = \"s\"\nlet y : string = 1 + 2\n",
        ),
        row(
            "silent op_Addition: fresh",
            "let plus (a : int) (b : int) = \"s\"\nlet y : string = 1 + 2\n",
        ),
        // #1550, #1551
        row(
            "issue 1550: Literal on a pattern",
            "let [<Literal>] (x, y) = (1, 2)\n",
        ),
        row("issue 1550: Literal on a name", "let [<Literal>] (x) = 1\n"),
        row(
            "issue 1551: ThreadStatic",
            "let [<System.ThreadStatic>] (x) = 1\n",
        ),
        row(
            "issue 1551: VolatileField",
            "let [<VolatileField>] (x, y) = (1, 2)\n",
        ),
        row(
            "issue 1551: DefaultValue",
            "let [<DefaultValue>] (x, y) = (1, 2)\n",
        ),
        row(
            "issue 1551: EntryPoint",
            "let [<EntryPoint>] (x, y) = (1, 2)\n",
        ),
        // #1553, #1554
        row(
            "issue 1553: Obsolete on a pattern",
            "let [<System.Obsolete(\"m\")>] (x, y) = (1, 2)\n",
        ),
        row(
            "issue 1553: a capitalised name that resolves",
            "let [<CompiledName(\"Q\")>] (None, x) = (None, 1)\n",
        ),
        row(
            "issue 1553: CompiledName(null)",
            "let [<CompiledName(null)>] (x, y) = (1, 2)\n",
        ),
        // #1615
        row_after(
            "issue 1615: Eq of a record",
            PATTERNS,
            "let f (v: AB) = match v with Eq { a = q; b = w } -> 0 | _ -> 1\n",
        ),
        row_after(
            "issue 1615: Part _",
            PATTERNS,
            "let f v = match v with Part _ -> 0 | _ -> 1\n",
        ),
        row(
            "issue 1615: nameof _",
            "let f (v: string) = match v with nameof _ -> 0 | _ -> 1\n",
        ),
        row_after(
            "issue 1615: One of a record",
            PATTERNS,
            "let f (v: O) = match v with One { a = q; b = w } -> q\n",
        ),
        row_after(
            "issue 1615: One _",
            PATTERNS,
            "let f (v: O) = match v with One _ -> 0\n",
        ),
        row_after(
            "issue 1615: Ap _",
            PATTERNS,
            "let f v = match v with Ap _ -> 0\n",
        ),
        // #1646, #1648
        row(
            "issue 1646: CompiledName doval",
            "let rec _ = 1\nlet [<CompiledName(\"doval@1\")>] y = 2\n",
        ),
        row(
            "issue 1648: CompiledName twice",
            "let [<CompiledName(\"a\"); CompiledName(\"b\")>] x = 1\n",
        ),
        row(
            "issue 1648: Literal twice",
            "let [<Literal; Literal>] X = 1\n",
        ),
        row(
            "issue 1648: RequireQualifiedAccess twice",
            "[<RequireQualifiedAccess; RequireQualifiedAccess>]\nmodule M =\n    let x = 1\n",
        ),
        // #1658
        row(
            "issue 1658: CompiledName on a _ not recursive",
            "module M =\n    let [<CompiledName(\"x\")>] _ = 1\n    let x = 1\n",
        ),
        row(
            "issue 1658: Obsolete on a recursive _",
            "module rec M =\n    let [<System.Obsolete(\"x\")>] _ = 1\n    let x = 1\n",
        ),
        // #1675
        row(
            "issue 1675: a CompiledName type after its name, in sections",
            "namespace global\ntype X = | A\nnamespace global\n[<CompiledName \"X\">]\ntype Z = | A\n",
        ),
        row(
            "issue 1675: a CompiledName type before its name, in sections",
            "namespace global\n[<CompiledName \"X\">]\ntype Z = | A\nnamespace global\ntype X = | A\n",
        ),
        // More of the issues' witnesses.
        row(
            "issue 1434 2: op_Addition as a value",
            "let op_Addition = 1\n",
        ),
        row(
            "issue 1434 2: an operator's display name",
            "let ``(+)`` = 1\n",
        ),
        row(
            "issue 1434 3: a getter of params",
            "let params = 1\nlet get_params _ = 1\n",
        ),
        row(
            "issue 1434 3: a getter of __LINE__",
            "let __LINE__ = 1\nlet get___LINE__ _ = 1\n",
        ),
        row(
            "issue 1434 3: a getter of é",
            "let é = 1\nlet get_é _ = 1\n",
        ),
        row(
            "issue 1434 4: a CompiledName type before a ModuleSuffix module",
            "[<CompiledName(\"X\")>]\ntype Z = | A\n[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\nmodule X =\n    let y = 1\n",
        ),
        row(
            "issue 1434 6: a module and an exception of one name, not recursive",
            "module M =\n    module X =\n        let a = 1\n    exception X\n",
        ),
        row(
            "issue 1434 6: a module and an exception of one name, in a recursive namespace",
            "namespace rec N\nmodule X =\n    let a = 1\nexception X\n",
        ),
        row(
            "issue 1445: a nested tuple, a lambda",
            "let h = fun (x, w) ((v, x), u) -> 0\n",
        ),
        row_after(
            "issue 1463: _arg1 in One",
            PATTERNS,
            "let g (One _arg1) = 0\n",
        ),
        row_after(
            "issue 1553: a user's attribute named compiledName",
            ATTRIBUTES,
            "let [<StrArg(compiledName = \"Q\")>] (x, y) = (1, 2)\n",
        ),
        row_after(
            "issue 1553: a user's attribute named flags",
            ATTRIBUTES,
            "let [<FlagsArg(flags = \"Q\")>] (x, y) = (1, 2)\n",
        ),
        row_after(
            "issue 1553: compiledName among named arguments",
            ATTRIBUTES,
            "let [<StrArg(compiledName = \"Q\", Other = 1)>] (x, y) = (1, 2)\n",
        ),
        row(
            "issue 1553: ModuleSuffix on a pattern",
            "let [<CompilationRepresentation(flags = CompilationRepresentationFlags.ModuleSuffix)>] (x, y) = (1, 2)\n",
        ),
        row_after(
            "issue 1553: a capitalised name that is a literal",
            ATTRIBUTES,
            "let [<CompiledName(\"Q\")>] (Lit, x) = (1, 1)\n",
        ),
        row_after(
            "issue 1615: Eq _",
            PATTERNS,
            "let f v = match v with Eq _ -> 0 | _ -> 1\n",
        ),
        row(
            "issue 1646: the other order",
            "let [<CompiledName(\"doval@2\")>] y = 2\nlet rec _ = 1\n",
        ),
        row(
            "issue 1646: a function",
            "let rec _ = 1\nlet [<CompiledName(\"doval@1\")>] y () = 2\n",
        ),
        row(
            "issue 1646: on a recursive _",
            "let rec _ = 1\nlet rec [<CompiledName(\"doval@1\")>] _ = 2\n",
        ),
        row(
            "issue 1646: a _ in a recursive module",
            "module rec M =\n    let _ = 1\n    let [<CompiledName(\"doval@2\")>] y = 2\n",
        ),
        row(
            "issue 1646: an expression in a recursive module",
            "module rec M =\n    ignore 1\n    let [<CompiledName(\"doval@2\")>] y = 2\n",
        ),
        row(
            "issue 1646: another line",
            "let rec _ = 1\nlet [<CompiledName(\"doval@2\")>] y = 2\n",
        ),
        row(
            "issue 1646: not recursive",
            "let _ = 1\nlet [<CompiledName(\"doval@1\")>] y = 2\n",
        ),
        row(
            "issue 1646: an expression in a module",
            "module M =\n    ignore 1\n    let [<CompiledName(\"doval@2\")>] y = 2\n",
        ),
        row(
            "issue 1646: a type",
            "let rec _ = 1\n[<CompiledName(\"doval@1\")>]\ntype Y = | A\n",
        ),
        row(
            "issue 1648: CompiledName in two lists",
            "let [<CompiledName(\"a\")>] [<CompiledName(\"b\")>] x = 1\n",
        ),
        row(
            "issue 1648: CompiledName twice alike",
            "let [<CompiledName(\"a\"); CompiledName(\"a\")>] x = 1\n",
        ),
        row(
            "issue 1648: CompiledName twice on a type",
            "[<CompiledName(\"A\"); CompiledName(\"B\")>]\ntype T = | C\n",
        ),
        row(
            "issue 1648: Obsolete twice",
            "let [<System.Obsolete(\"a\"); System.Obsolete(\"b\")>] x = 1\n",
        ),
        row(
            "issue 1675 2: a ModuleSuffix module in another section",
            "namespace A\n[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\nmodule X =\n    let y = 1\nnamespace A\ntype X = | C\n",
        ),
        row(
            "issue 1675 3: Obsolete on a type in another section",
            "namespace global\n[<System.Obsolete \"X\">]\ntype Z = | A\nnamespace global\ntype X = | A\n",
        ),
        row(
            "issue 1675: a CompiledName type after a namespace of its name",
            "namespace X\ntype Y = | A\nnamespace global\n[<CompiledName \"X\">]\ntype Z = | A\n",
        ),
        // One declaration of each kind in a namespace, a recursive one and
        // the global one (a value is FS0201 there, but `()` and `do ()`).
    ];
    for (kind, decl) in [
        ("let", "let x = 1"),
        ("expression", "ignore 1"),
        ("unit", "()"),
        ("do ()", "do ()"),
        ("do (u)", "do (ignore 1)"),
        ("open", "open System"),
        ("abbreviation", "module A = List"),
        ("type", "type T = int"),
        ("exception", "exception E"),
        ("module", "module M =\n    let x = 1"),
    ] {
        for (section, header) in [
            ("a namespace", "namespace N"),
            ("a recursive namespace", "namespace rec N"),
            ("the global namespace", "namespace global"),
        ] {
            rows.push(row(
                &format!("in {section}: {kind}"),
                &format!("{header}\n{decl}\n"),
            ));
        }
    }
    rows.extend([
        // The shapes the typed generator's rule of distinct names keeps out.
        row(
            "distinct names: a type beside a module of its name",
            "type T = | A\nmodule T =\n    let x = 1\n",
        ),
        row(
            "distinct names: T beside T<'a>",
            "type T = | A\ntype T<'a> = | B of 'a\n",
        ),
        // The shapes of a recursive group F#'s checker accepts.
        row(
            "recursive: a module and an exception of one name",
            "module rec M =\n    module X =\n        let a = 1\n    exception X\n",
        ),
        row(
            "recursive: XException before exception X",
            "module rec M =\n    type XException = | A\n    exception X\n",
        ),
        row(
            "recursive: XModule beside a ModuleSuffix X",
            "module rec M =\n    module XModule =\n        let a = 1\n    [<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\n    module X =\n        let b = 1\n",
        ),
        row(
            "recursive: two modules of one name",
            "module rec M =\n    module X =\n        let a = 1\n    module X =\n        let b = 1\n",
        ),
    ]);
    // From F# 9 each union case has a tester property, `IsA` for `A` and
    // `IsEmpty`/`IsCons` for `[]`/`::`, which may share a name with neither
    // another case (FS0023) nor another tester (FS0438): every union of two
    // cases from the names that can collide.
    const TESTER_NAMES: &[&str] = &[
        "A",
        "IsA",
        "op_Nil",
        "op_ColonColon",
        "Empty",
        "Cons",
        "IsEmpty",
        "IsCons",
    ];
    for (i, a) in TESTER_NAMES.iter().enumerate() {
        for b in &TESTER_NAMES[i + 1..] {
            rows.push(row(
                &format!("testers: {a} and {b}"),
                &format!("type Y = | {a} | {b}\n"),
            ));
        }
    }
    // needs_parentheses, each form, first and after a `let`, in a builder
    // and in a list.
    for &(form, in_builder, in_list, element, beside) in STATEMENT_FORMS {
        rows.push(row_after(
            &format!("needs_parentheses: {form} first in a builder"),
            PRELUDE,
            &format!(
                "let res =\n    builder {{\n        ({in_builder})\n        return e\n    }}\n"
            ),
        ));
        rows.push(row_after(
            &format!("needs_parentheses: {form} between a let! and a return in a builder"),
            PRELUDE,
            &format!(
                "let res =\n    builder {{\n        let! k = e\n        ({in_builder})\n        return e\n    }}\n"
            ),
        ));
        rows.push(row_after(
            &format!("needs_parentheses: {form} after a let in a builder"),
            PRELUDE,
            &format!(
                "let res =\n    builder {{\n        let k = e\n        ({in_builder})\n    }}\n"
            ),
        ));
        rows.push(row_after(
            &format!("needs_parentheses: {form} first in a list"),
            PRELUDE,
            &format!("let l : {element} list =\n    [ ({in_list})\n      yield {beside} ]\n"),
        ));
        rows.push(row_after(
            &format!("needs_parentheses: {form} after a let in a list"),
            PRELUDE,
            &format!("let l : {element} list =\n    [ let k = 0\n      ({in_list}) ]\n"),
        ));
    }
    rows
}

/// What our lowering makes of a text at a version.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ours {
    /// Our parser reports errors.
    Unparsed,
    /// The lowering declines it, for this reason.
    Declined(Decline),
    /// It builds this tree's printing.
    Built(String),
}

impl Ours {
    /// The manifest's `ours` field.
    fn field(&self) -> String {
        match self {
            Ours::Unparsed => "unparsed".to_owned(),
            Ours::Declined(Decline(why)) => format!("declined({why})"),
            Ours::Built(_) => "built".to_owned(),
        }
    }
}

/// What our lowering makes of `text` at `V`, and, where it builds, whether
/// the printing reads back as the tree at `V` (which asks FCS).
fn ours_at<V: Version>(text: &str, with_round_trip: bool) -> (Ours, Option<bool>) {
    let parse = parse_with_options(
        text,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang: V::LANGUAGE,
        },
    );
    if !parse.errors.is_empty() {
        return (Ours::Unparsed, None);
    }
    match lower::lower_file_strict::<V>(&normalise_parse(&parse)) {
        Err(why) => (Ours::Declined(why), None),
        Ok(tree) => {
            let reads_back = with_round_trip.then(|| round_trips_at(&tree, &[V::LANGUAGE]).is_ok());
            (Ours::Built(print_impl_file(&tree)), reads_back)
        }
    }
}

/// [`ours_at`] at `lang`.
fn ours(text: &str, lang: LanguageVersion, with_round_trip: bool) -> (Ours, Option<bool>) {
    match lang {
        LanguageVersion::V4_6 => ours_at::<V4_6>(text, with_round_trip),
        LanguageVersion::V4_7 => ours_at::<V4_7>(text, with_round_trip),
        LanguageVersion::V5_0 => ours_at::<V5_0>(text, with_round_trip),
        LanguageVersion::V6_0 => ours_at::<V6_0>(text, with_round_trip),
        LanguageVersion::V7_0 => ours_at::<V7_0>(text, with_round_trip),
        LanguageVersion::V8_0 => ours_at::<V8_0>(text, with_round_trip),
        LanguageVersion::V9_0 => ours_at::<V9_0>(text, with_round_trip),
        LanguageVersion::V10_0 => ours_at::<V10_0>(text, with_round_trip),
        LanguageVersion::V11_0 => ours_at::<V11_0>(text, with_round_trip),
        LanguageVersion::Preview => ours_at::<Preview>(text, with_round_trip),
    }
}

/// A row's key at a version.
fn key(row: &Row, lang: LanguageVersion) -> String {
    format!("{} @ {lang}", row.name)
}

/// What FCS's checker says of a whole file: its error codes, or `accepted`.
fn codes(source: &str, lang: LanguageVersion) -> String {
    let codes: BTreeSet<i64> = check_standalone_errors(source, lang)
        .into_iter()
        .map(|(_, code, _)| code)
        .collect();
    if codes.is_empty() {
        "accepted".to_owned()
    } else {
        codes
            .iter()
            .map(|c| format!("FS{c:04}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Rows at F# 11.0 whose text and printing FCS's checker both accept and
/// whose check-level comparison is not `same`, each with the reason.
const LEVEL_DIFFERS: &[(&str, &str)] = &[
    (
        "issue 1445: an or-pattern in a tuple, a lambda",
        LAMBDA_IN_PARENTHESES,
    ),
    (
        "issue 1445: a nested tuple, a lambda",
        LAMBDA_IN_PARENTHESES,
    ),
];

/// Why a lambda a `let` binds compares `differ definitions`: the printer
/// writes it in parentheses, which moves its compiled shape by itself
/// (#1570).
const LAMBDA_IN_PARENTHESES: &str = "the printer writes a lambda a `let` binds in parentheses, \
     which moves its compiled shape (#1570)";

/// Rows whose text FCS's checker refuses and whose printing it accepts, or
/// the other way round, each at the version it is so, with the reason.
const REFUSED_APART: &[(&str, LanguageVersion, &str)] = &[
    (
        "needs_parentheses: equality first in a list",
        LanguageVersion::V4_6,
        EQUALITY_IN_A_LIST,
    ),
    (
        "needs_parentheses: equality after a let in a list",
        LanguageVersion::V4_6,
        EQUALITY_IN_A_LIST,
    ),
];

/// Why a list's parenthesised `a = b` and its printing are answered apart
/// at F# 4.6.
const EQUALITY_IN_A_LIST: &str = "the lowering strips a statement's parentheses, which F# \
     before 4.7 refuses in a list (FS0793), and in a list `a = b` needs none, so the printing \
     is the program the parentheses held, which F# accepts";

/// An exception of [`REFUSED_APART`] or [`LEVEL_DIFFERS`] a cell used, by
/// its row and version.
type Excused = (String, LanguageVersion);

/// Every fact of `row` at `lang`: the manifest's value; each way it breaks
/// what the module docs require, pushed to `failures`; and each exception it
/// is excused by, pushed to `excused`.
fn facts(
    row: &Row,
    lang: LanguageVersion,
    failures: &mut Vec<String>,
    excused: &mut Vec<Excused>,
) -> String {
    let source = format!("{}{}", row.prelude, row.text);
    let text = if fcs_parse_had_errors(&fcs_record_at(&source, lang)) {
        "unparsed".to_owned()
    } else {
        codes(&source, lang)
    };
    let (ours, reads_back) = ours(&row.text, lang, true);
    let mut value = format!("text={text}; ours={}", ours.field());
    let Ours::Built(printed) = ours else {
        return value;
    };
    let printed_source = format!("{}{printed}", row.prelude);
    let printing = codes(&printed_source, lang);
    let reads = if reads_back == Some(true) {
        "reads back"
    } else {
        "reads otherwise"
    };
    value.push_str(&format!("; printing={printing}, {reads}"));
    if reads_back != Some(true) {
        failures.push(format!(
            "{} at {lang}: the printing does not read back as the tree:\n{}--- printed ---\n{printed}",
            row.name, row.text
        ));
    }
    if text != "unparsed" && (text == "accepted") != (printing == "accepted") {
        if REFUSED_APART
            .iter()
            .any(|&(name, at, _)| name == row.name && at == lang)
        {
            excused.push((row.name.clone(), lang));
        } else {
            failures.push(format!(
            "{} at {lang}: the text is {text} and its printing {printing}:\n{}--- printed ---\n{printed}",
            row.name, row.text
        ));
        }
    }
    if lang == LanguageVersion::V11_0 && text == "accepted" && printing == "accepted" {
        let original = match check_level::check(&source, SourceKind::File) {
            Check::Clean(original) => original,
            // The oracle gives no check of a text that declares a member FCS
            // cannot convert a use of, so there is nothing to compare.
            Check::Unanswered(_) => {
                value.push_str("; level=unanswered");
                return value;
            }
            Check::Rejected(codes) => panic!(
                "{}: the checker accepts the text, but its check reports {codes:?}",
                row.name
            ),
        };
        let verdict = check_level::compare(
            &original,
            &check_level::check(&printed_source, SourceKind::File),
        )
        .to_string();
        if verdict != "same" && LEVEL_DIFFERS.iter().any(|(name, _)| *name == row.name) {
            excused.push((row.name.clone(), lang));
        } else if verdict != "same" {
            failures.push(format!(
                "{}: the printing compares `{verdict}`:\n{}--- printed ---\n{printed}",
                row.name, row.text
            ));
        }
        value.push_str(&format!("; level={verdict}"));
    }
    value
}

/// The value of a manifest entry's field `name`.
fn field<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    value
        .split("; ")
        .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
}

/// The table's rows are named apart.
#[test]
fn rows_are_named_apart() {
    let rows = rows();
    let names: HashSet<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names.len(), rows.len(), "two rows share a name");
}

/// Our column, without FCS: each row's `ours` field at every version is the
/// manifest's, and each refusal's row shows that refusal at some version.
#[test]
fn ours_match_the_manifest() {
    let rows = rows();
    let versions = versions();
    let computed: BTreeMap<String, String> = rows
        .iter()
        .flat_map(|row| {
            versions
                .iter()
                .map(move |&lang| (key(row, lang), ours(&row.text, lang, false).0.field()))
        })
        .collect();
    let shows = |name: &str, decline: Decline| {
        let field = Ours::Declined(decline).field();
        let row = rows
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no row {name}"));
        assert!(
            versions
                .iter()
                .any(|&lang| computed[&key(row, lang)] == field),
            "{name} is not {field} at any version"
        );
    };
    shows("UnmodelledName: op_", lower::OP_PREFIXED_VALUE);
    shows("issue 1463: _arg1 alone", lower::GENERATED_PARAMETER_NAME);
    shows("silent alias: captured", lower::ALIAS_SPELLED_ELSEWHERE);
    shows(
        "bare alias outside VarName: in a tuple parameter",
        lower::BARE_ALIAS_NOT_A_VARIABLE,
    );
    shows(
        "silent alias, curried: captured",
        lower::ALIAS_SPELLED_ELSEWHERE,
    );
    if update_requested() {
        return;
    }
    let path = manifest_path(MANIFEST);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let pinned: BTreeMap<String, String> = Manifest::parse(&text)
        .unwrap_or_else(|(line, e)| panic!("{MANIFEST} line {line}: {e:?}"))
        .entries()
        .iter()
        .map(|entry| {
            let (key, value) = entry
                .split_once(KEY_SEPARATOR)
                .unwrap_or_else(|| panic!("an entry with no value: {entry}"));
            let ours = field(value, "ours").unwrap_or_else(|| panic!("no ours in {entry}"));
            (key.to_owned(), ours.to_owned())
        })
        .collect();
    let moved: Vec<String> = computed
        .iter()
        .filter(|(key, ours)| pinned.get(*key) != Some(*ours))
        .map(|(key, ours)| {
            format!(
                "{key}: pinned {}, now {ours}",
                pinned.get(key).map_or("nothing", String::as_str)
            )
        })
        .chain(
            pinned
                .keys()
                .filter(|key| !computed.contains_key(*key))
                .map(|key| format!("{key}: pinned, no longer a row")),
        )
        .collect();
    assert!(
        moved.is_empty(),
        "the lowering's column moved; regenerate with `{}`:\n{}",
        regenerate(FCS_TEST),
        moved.join("\n")
    );
}

/// Every column of every row at every version is the manifest's.
#[test]
fn fcs_says_what_the_manifest_pins() {
    let rows = rows();
    let cells: Vec<(&Row, LanguageVersion)> = rows
        .iter()
        .flat_map(|row| versions().into_iter().map(move |lang| (row, lang)))
        .collect();
    let found = par_map(cells.len(), |i| {
        let (mut failures, mut excused) = (Vec::new(), Vec::new());
        let value = facts(cells[i].0, cells[i].1, &mut failures, &mut excused);
        (value, failures, excused)
    });
    let mut failures: Vec<String> = found.iter().flat_map(|(_, f, _)| f.clone()).collect();
    let excused: HashSet<Excused> = found.iter().flat_map(|(_, _, e)| e.clone()).collect();
    let listed = REFUSED_APART
        .iter()
        .map(|&(name, at, _)| (name.to_owned(), at))
        .chain(
            LEVEL_DIFFERS
                .iter()
                .map(|&(name, _)| (name.to_owned(), LanguageVersion::V11_0)),
        );
    failures.extend(
        listed
            .filter(|e| !excused.contains(e))
            .map(|(name, at)| format!("{name} at {at} is excused, and needs no excuse")),
    );
    let manifest = Manifest::from_keyed(
        cells
            .iter()
            .zip(&found)
            .map(|((row, lang), (value, _, _))| (key(row, *lang), value.clone())),
    )
    .expect("one line per row and version");
    assert!(
        failures.is_empty(),
        "{} cells break the table's rules:\n{}",
        failures.len(),
        failures
            .iter()
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    check_manifest(MANIFEST, &manifest, &regenerate(FCS_TEST));
}
