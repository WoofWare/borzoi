//! Compare with F# what we publish about code that F# may skip.
//!
//! F# checks a few kinds of expression against the type that the surrounding
//! code expects before it looks inside them: a lambda, a union case with its
//! fields, a tuple, an `if` without an `else`, and a `while`. These tests call
//! them forms. If the check fails, F# reports the form and skips what is inside
//! it. F# then has no type, binder or member for anything in there. We often
//! don't know the expected type, so we can't tell whether F# skipped the
//! inside. We must then publish nothing from inside it, and nothing outside it
//! that depends on it.
//!
//! # The programs
//!
//! Each grid is a list of short functions, made by combining a few settings in
//! every way ([`GRIDS`]). The first grid combines the place where a form stands
//! ([`PLACES`]), the form ([`FORMS`]), what is inside it ([`INSIDES`]), and
//! what comes before it ([`BEFORE`]).
//!
//! The ordinary suite runs part of each grid, chosen so that every two settings
//! that occur together still do ([`covering`]). An ignored sweep runs all of
//! them.
//!
//! The programs leave out code that F# checks, and whose types it then throws
//! away because it fails on a later part of the same function (#2461). F# does
//! that for a `match` with a pattern that it rejects, and for a `let` before
//! another `let` with such a pattern. We publish those types.
//!
//! # What is checked
//!
//! - **Every answer is right.** Each type, binder, member and receiver that we
//!   publish must be the one F# has there ([`answers`]). If F# has nothing
//!   there, our answer is wrong.
//! - **We still answer where we can.** If the place expects nothing, or expects
//!   a type that fits the form ([`Form::must_publish`]), we must publish the
//!   member access inside the form and its receiver. Without this check,
//!   publishing nothing at all would pass.
//! - **We know what isn't checked.** F# gives no typed tree for some of these
//!   functions, so nothing can judge the types and binders in them. A manifest
//!   names them all ([`UNGRADED`]).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use borzoi_oracle_harness::covering::covering;
use borzoi_oracle_harness::manifest::{self, Manifest, key_of};
use borzoi_oracle_harness::par_map::par_map;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::test_support::{InferenceRuns, with_inference_runs};
use borzoi_sema::{PrecedingTypes, ProjectItems, SyntaxRecovery, infer_file, resolve_file};

use crate::common::full_bcl_env;
use crate::common::infer_answers::{Answer, Grade, Kind, answers};

/// What the programs use. We don't type anything named `undecided…`.
const HEADER: &str = "module Inside\n\
                      let mono (c: bool) = 1\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let onString (f: string -> int) = f \"s\"\n\
                      let comparable (x: System.IComparable) = 1\n\
                      type D = A of int | B\n\
                      type E = C of int\n\
                      type F = Two of obj * int\n\
                      type G<'a> = Sole of 'a\n\
                      type N = Named of value: int * other: string\n\
                      let same (x: 'a) = x\n\
                      type R = { X: int }\n\
                      type H =\n\
                      \x20   | Converts of int\n\
                      \x20   static member op_Implicit(h: H) : int = 1\n\
                      exception Failed of int\n\
                      exception FailedTwice of int * int\n\
                      let undecided = List.head [ 1 ]\n\
                      let undecidedFun = List.head [ mono ]\n\
                      let undecidedCase = List.head [ B ]\n\
                      let undecidedUnit = List.head [ () ]\n\
                      let undecidedPart = (undecided, 1)\n\
                      let take (x: int) = 1\n\
                      let ofPair = List.head [ fun (x: int * int) -> 1 ]\n\
                      let toPair = List.head [ fun (x: int) -> (\"q\", \"a\") ]\n";

/// The type that a place expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expects {
    /// Nothing. The form has whatever type it has.
    Nothing,
    /// A new type, as for a statement. Anything fits it.
    Fresh,
    /// A function from `bool`.
    Function,
    /// `D`.
    Case,
    /// An option.
    Option,
    /// A tuple of two.
    Pair,
    Unit,
    /// Any type that satisfies a constraint. We know that a tuple does if its
    /// elements do. We don't know that of any other form.
    Constrained,
    /// Some other type, or one that we don't know.
    Other,
    /// Only used for a form: F# skips its inside, whatever is expected.
    Never,
}

/// Where a form `{F}` stands, and what is expected of it there.
const PLACES: [(&str, Expects); 68] = [
    ("let v = {F}", Expects::Nothing),
    ("let v = ({F}, 1)", Expects::Nothing),
    ("let v = (if b then 1 else {F})", Expects::Other),
    ("let v = (if b then \"q\" else {F})", Expects::Other),
    ("let v = (if b then box 1 else {F})", Expects::Other),
    ("let v = (if b then mono else {F})", Expects::Function),
    ("let v = (if b then B else {F})", Expects::Case),
    ("let v = (if b then (1, 2) else {F})", Expects::Pair),
    // We never infer an `if … elif …` with no final `else`.
    (
        "let v = (match b with true -> () | false -> {F})",
        Expects::Unit,
    ),
    ("(if b then 1 else {F})", Expects::Other),
    ("(if b then box 1 else {F})", Expects::Other),
    ("(if b then mono else {F})", Expects::Function),
    ("(if b then B else {F})", Expects::Case),
    ("(if b then (1, 2) else {F})", Expects::Pair),
    ("(if b then () else {F})", Expects::Unit),
    ("{F}", Expects::Fresh),
    ("({F}; ignore 1)", Expects::Fresh),
    ("(while c do {F})", Expects::Fresh),
    ("(while c do (while c do {F}))", Expects::Fresh),
    ("(while c do ({F}; ignore 1))", Expects::Fresh),
    ("(if c then ({F}; ignore 1))", Expects::Fresh),
    ("(match b with true -> 1 | false -> {F})", Expects::Other),
    ("(if c then {F})", Expects::Unit),
    // F# knows the expected type here, and we don't pass it on (`KnownAt`).
    ("(while c do (if c then {F}))", Expects::Other),
    ("let (v: int * int) = {F}", Expects::Other),
    ("let (v: D) = {F}", Expects::Other),
    ("let (v: bool -> int) = {F}", Expects::Other),
    ("let (v: unit) = {F}", Expects::Other),
    (
        "let (v: D) = (match b with true -> (B: D) | false -> {F})",
        Expects::Other,
    ),
    (
        "let (v: int * int -> D) = (fun (y, z) -> {F})",
        Expects::Other,
    ),
    (
        "let v = List.map (fun (y, z) -> {F}) [ (1, 2) ]",
        Expects::Other,
    ),
    ("let v = both undecided ({F})", Expects::Other),
    ("let v = both undecidedFun ({F})", Expects::Other),
    ("let v = both undecidedCase ({F})", Expects::Other),
    ("(if b then undecided else {F})", Expects::Other),
    ("let v = both q ({F})", Expects::Other),
    ("let v = q ({F})", Expects::Other),
    ("let v = (if b then C 1 else {F})", Expects::Other),
    ("let v = (if b then Some 1 else {F})", Expects::Option),
    // The expected type is that of a pattern.
    ("let ((m, n), o) = ({F}, 1)", Expects::Pair),
    ("let ((), n) = ({F}, 1)", Expects::Other),
    // The prefix ends on the right-hand side, and then we no longer pass on the
    // pattern's type. But F# still knows it, and checks the call against it
    // first.
    (
        "let (m, n) = (let k0 = [ 1 ] in both ({F}) ({F}))",
        Expects::Other,
    ),
    (
        "let (m, (n, o)) = (undecidedPart, both ({F}) ({F}))",
        Expects::Other,
    ),
    ("let v = (if b then [ 1 ] else {F})", Expects::Other),
    ("let v = mono ({F})", Expects::Other),
    ("let v = comparable ({F})", Expects::Other),
    ("let v = \"s\".IndexOf({F})", Expects::Fresh),
    ("let v = 1 + {F}", Expects::Other),
    // The expected type is a variable with a constraint: `equality`,
    // `comparison`, or the member that a conversion calls.
    ("let v = hash ({F})", Expects::Constrained),
    ("let v = compare ({F})", Expects::Constrained),
    ("let v = max p ({F})", Expects::Constrained),
    ("let v = ({F}) = p", Expects::Constrained),
    ("let v = p < ({F})", Expects::Constrained),
    ("let v = hash (1, {F})", Expects::Constrained),
    ("let v = (fun w -> hash w) ({F})", Expects::Other),
    (
        "let v = List.distinctBy (fun (w: int) -> {F})",
        Expects::Constrained,
    ),
    ("let v = Map.add ({F})", Expects::Other),
    (
        "let v = hash (if b then {F} else {F})",
        Expects::Constrained,
    ),
    ("let v = isNull ({F})", Expects::Other),
    ("let v = int ({F})", Expects::Other),
    ("let v = float (if b then {F} else {F})", Expects::Other),
    ("let v = byte (both ({F}) ({F}))", Expects::Other),
    ("let v = string ({F})", Expects::Other),
    ("let v = -({F})", Expects::Other),
    // A conversion waits on a type that holds variables. If the form fixes one
    // of those, F# asks whether the conversion exists, and fails.
    ("let v = int (if b then same else {F})", Expects::Other),
    ("let v = int (both same ({F}))", Expects::Other),
    ("let v = hash (if b then same else {F})", Expects::Other),
    (
        "let v = byte (if b then Some same else Some ({F}))",
        Expects::Other,
    ),
];

/// A form. `{I}` stands for what is inside it.
struct Form {
    text: &'static str,
    /// The expected type that it fits. It also fits where nothing is expected.
    fits: Expects,
}

const fn form(text: &'static str, fits: Expects) -> Form {
    Form { text, fits }
}

const FORMS: [Form; 46] = [
    form("(fun z -> {I})", Expects::Function),
    form("(fun _ -> {I})", Expects::Function),
    form("(fun (z: string) -> {I})", Expects::Other),
    form("(fun () -> {I})", Expects::Other),
    form("(fun (y, z) -> {I})", Expects::Other),
    form("(fun z z -> {I})", Expects::Other),
    form("(fun y z -> {I})", Expects::Other),
    form("(fun z -> (1, {I}))", Expects::Other),
    form("A ({I})", Expects::Case),
    form("Some ({I})", Expects::Option),
    // The argument is a comparison, not a field given by name.
    form("Some ({I} = 1)", Expects::Option),
    // Fields given by name. We can't tell whether the name is right.
    form("Some (y = {I})", Expects::Never),
    form("Some (y (* c *) = {I})", Expects::Never),
    form("A (op_Equality y {I})", Expects::Never),
    form("Failed (op_Equality y {I})", Expects::Never),
    form("(Failed (op_Equality y {I}) 1)", Expects::Never),
    // The wrong number of fields.
    form("Two ({I}, 1, 2)", Expects::Never),
    form("(Two ({I}, 1, 2) 1)", Expects::Never),
    // A case in parentheses is a function, so F# always checks its argument.
    form("(A) ({I})", Expects::Other),
    // Constructors with two fields or a generic field, and an exception's.
    form("Two ({I}, 1)", Expects::Other),
    form("Sole ({I})", Expects::Other),
    form("Failed ({I})", Expects::Never),
    form("FailedTwice ({I}, 1)", Expects::Never),
    form("(Failed ({I}) 1)", Expects::Never),
    // Something follows the fields.
    form("(Failed 1 ({I}))", Expects::Never),
    form("(FailedTwice (1, 2) ({I}))", Expects::Never),
    form("(FailedTwice (1, 2, 3) ({I}))", Expects::Never),
    form("(A 1 ({I}))", Expects::Never),
    form("(Two (1, 2, 3) ({I}))", Expects::Never),
    form("(B ({I}))", Expects::Never),
    form("(Two ({I}))", Expects::Never),
    form("(1, {I})", Expects::Pair),
    form("({I}, 1, 2)", Expects::Other),
    form("(1, (fun z -> {I}))", Expects::Other),
    form("(1, A ({I}))", Expects::Other),
    form("(if c then ignore ({I}))", Expects::Unit),
    form("(while c do ignore ({I}))", Expects::Unit),
    // A lambda whose parameter might not fit the expected parameter type.
    form("onString (fun z -> {I})", Expects::Other),
    form("onString (fun (z: int) -> {I})", Expects::Never),
    form("onString (fun (y, z) -> {I})", Expects::Never),
    form("(\"s\" |> (fun z -> {I}))", Expects::Other),
    form(
        "(let (w: string, x) = ((fun z -> {I}), 1) in 2)",
        Expects::Never,
    ),
    // F# always checks the parts of these.
    form("(let w = {I} in 2)", Expects::Other),
    form("({I}; 2)", Expects::Other),
    form("mono ({I})", Expects::Other),
    form("\"q\".PadLeft({I})", Expects::Other),
];

impl Form {
    /// Whether we must publish what is inside when `expects` is expected.
    ///
    /// We don't type an `if` without an `else`, or a `while`, where nothing is
    /// expected.
    fn must_publish(&self, expects: Expects) -> bool {
        match expects {
            Expects::Nothing => !matches!(self.fits, Expects::Unit | Expects::Never),
            Expects::Fresh => self.fits != Expects::Never,
            Expects::Constrained => self.fits == Expects::Pair,
            Expects::Other => false,
            _ => self.fits == expects,
        }
    }
}

/// What is inside a form. Each has one member access, `"s".Length`, directly or
/// through a local. Nothing else in the programs contains [`ACCESS`].
const INSIDES: [&str; 2] = ["\"s\".Length", "(let k = \"s\" in k.Length)"];
const ACCESS: &str = ".Length";

/// What comes before the form: nothing, or something that we don't infer, which
/// ends the prefix. The last one makes `q` a `bool -> int`, and we don't
/// notice.
const BEFORE: [&str; 3] = ["", "    let k0 = [ 1 ]\n", "    let k0 = [ q; mono ]\n"];

/// One function: its text after its name, with `{f}` standing for that name,
/// whether we must publish each [`ACCESS`] in it, and its settings, one number
/// for each dimension of the grid.
struct Program {
    text: String,
    /// The two templates that matter most of those that the program is made of:
    /// a line of [`UNGRADED`] is about all the programs that share them.
    cell: String,
    must_publish: bool,
    settings: Vec<usize>,
}

/// A [`Program::cell`]: one line, with the two templates that it is made of.
fn cell(outer: &str, inner: &str) -> String {
    let line = |text: &str| {
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        lines.join(" / ")
    };
    format!("`{}` with `{}`", line(outer), line(inner))
}

/// Whether `text` gives a lambda, or a generic function, to a conversion.
fn converts_a_lambda(text: &str) -> bool {
    let converts = ["int (", "float (", "byte ("];
    let converts = converts.iter().any(|name| text.contains(name));
    converts && (text.contains("(fun ") || text.contains(" same "))
}

/// Whether to leave this form out of this place. F# gives no typed tree at all
/// if a conversion gets a lambda with a tuple or two parameters, or two lambdas.
fn ungraded(place: &str, form: &str) -> bool {
    const TWO_NAMES: [&str; 3] = ["(fun (y, z) ", "(fun y z ", "(fun z z "];
    let is_twice = place.matches("{F}").count() > 1;
    let has_two = is_twice || TWO_NAMES.iter().any(|start| form.starts_with(start));
    has_two && converts_a_lambda(&place.replace("{F}", form))
}

fn grid() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, before) in BEFORE.into_iter().enumerate() {
        for (i, (place, expects)) in PLACES.into_iter().enumerate() {
            for (j, form) in FORMS.iter().enumerate() {
                if ungraded(place, form.text) {
                    continue;
                }
                for (k, inside) in INSIDES.into_iter().enumerate() {
                    let form_text = form.text.replace("{I}", inside);
                    let body = place.replace("{F}", &form_text);
                    // We don't infer a lambda that is a method's argument
                    // (#836). If the form is the second branch of a statement,
                    // the first branch fixes what is expected of it, and we
                    // only know that before the prefix ends. The same goes for
                    // the branch of an `if` with no `else`.
                    let known = before.is_empty()
                        || place.starts_with("let") && expects != Expects::Constrained
                        || expects == Expects::Fresh;
                    programs.push(Program {
                        text: format!("p q (b: bool) (c: bool) =\n{before}    {body}\n    b\n"),
                        cell: cell(place, form.text),
                        must_publish: known
                            && form.must_publish(expects)
                            && !(place.contains("IndexOf") && form.text.starts_with("(fun ")),
                        // We know what a place expects only until the prefix
                        // ends, so that belongs in the same setting as the
                        // form.
                        settings: vec![h, i, 2 * j + usize::from(h > 0), k],
                    });
                }
            }
        }
    }
    programs
}

/// Programs that once got a wrong answer and that the grids don't contain.
const FOUND: [&str; 48] = [
    // F# rejects a qualified name in a binding.
    "(b: bool) = (let Missing.X = 1 in \"q\")\n",
    // F# goes on after `(())`, but keeps no type for the body.
    "(b: bool) =\n    let v = (fun (()) -> \"s\".Length)\n    b\n",
    // We know that any lambda fits a call's new type variable. But here F# checks
    // the call against the pattern first, and the lambda doesn't fit that.
    "(b: bool) =\n    let k0 = [ 1 ]\n    let ((k: int), n) = both (fun (x: int) -> \"s\".Length) (fun (x: int) -> 1)\n    b\n",
    "(b: bool) =\n    let k0 = [ 1 ]\n    let ((k: int), n) = (let k = 1 in both (1, \"s\".Length, 2) (1, 2, 3))\n    b\n",
    "(b: bool) =\n    let k0 = [ 1 ]\n    let (k, n) = both (fun x -> \"s\".Length) [ 1 ]\n    b\n",
    // Only the first argument has a new type, and only if it is the form itself.
    "(b: bool) =\n    let k = [ 1 ]\n    let v = both [ 1 ] (fun y -> \"s\".Length)\n    b\n",
    "(b: bool) =\n    let k = [ 1 ]\n    ignore (if b then [ 1 ] else (fun y -> \"s\".Length))\n    b\n",
    // F# lets nothing make two declared type variables equal, or fix one of them.
    // Here we do, and then a form fits that shouldn't.
    "<'r, 's> p (r: 'r) (y: 's * D) (b: bool) =\n    let v = both (r, p) y\n    let u = (if b then p else 1)\n    let w = (if b then p else A \"s\".Length)\n    b\n",
    "<'r> (r: 'r) (b: bool) =\n    (if b then r else B)\n    (if b then r else A \"s\".Length)\n    b\n",
    // F# still checks the fields of a case that has the wrong type, if a
    // conversion might fix that. It also checks them if the case has several
    // fields and gets something other than a tuple.
    "p (b: bool) =\n    let v = (if b then (1 :> obj) else A (mono p))\n    p\n",
    "p (b: bool) =\n    let v = (if b then box 1 else A (mono p))\n    p\n",
    "p (b: bool) =\n    let v = (if b then 1 else Two (mono p))\n    p\n",
    "p (b: bool) =\n    let v = (if b then 1 else Converts (mono p))\n    p\n",
    "p (b: bool) =\n    let ((), n) = (Two (mono p), 1)\n    p\n",
    // Here nothing can convert the case, so F# skips its fields.
    "p (b: bool) =\n    let ((), n) = (A (mono p), 1)\n    p\n",
    "p (b: bool) =\n    let ((), n) = (Converts (mono p), 1)\n    p\n",
    // Code that F# may skip would fix the type of `p`, which is outside it.
    "p =\n    let v = both undecided (fun z -> mono p)\n    p\n",
    "p =\n    let v = both undecided (A (mono p))\n    p\n",
    "p (b: bool) =\n    (if b then undecided else (1, mono p))\n    p\n",
    "p (b: bool) =\n    let v = (if b then undecidedPart else A (mono p))\n    p\n",
    "p : F = Two (1, mono p, 1)\n",
    "p = Some (y = mono p)\n",
    "p : F =\n    let k = [ 1 ]\n    Two (y = 1, \"s\".Length)\n",
    "p =\n    let v = both undecided (A (p 1))\n    p\n",
    "(b: bool) =\n    let x = if b then box 1 else A 1\n    if b then 1 else A \"s\".Length\n",
    "(b: bool) =\n    (if b then 1 else (1, 2))\n    (if b then 1 else fun x -> \"s\".Length)\n    b\n",
    // F# knows the expected type of these lambdas, and we don't. They contain a
    // call whose arguments F# skips (#2139), and one where F# picks another
    // overload than we do (#2230).
    "x = let (v: string -> int) = (fun s -> x.Foo(s.Length)) in 1\n",
    ": int * int -> string -> int = fun (a, b) -> fun s -> s.PadLeft(1, 'x')\n",
    "x : int * int -> string -> int = fun (a, b) -> fun s -> x.Foo(s.Length)\n",
    "x (c: bool) : string -> int =\n    match c with true -> [ 1 ] | false -> (fun s -> x.Foo(s.Length))\n",
    // We know that the type expected of this case is not its union, but we
    // don't know all of that type, so we can't tell that the relation fails.
    "(b: bool) = if b then undecidedPart else A \"s\".Length\n",
    // We know the type of a conversion's result whatever it is given. Here it
    // is given a form that may not fit, or its result meets a pattern that may
    // not.
    "= (int (Some 1)).Foo(\"s\".Length)\n",
    "[ (y: int) ] = true\nlet v{f} = (int ({f} [ 1 ])).Foo(\"s\".Length)\n",
    "p =\n    take (ofPair (1, 2))\n    (if p then 1 else 2)\n    p\nlet v{f} = (int ({f} true)).Foo(\"s\".Length)\n",
    "= (int (fun (x: int) -> 1)).Foo(\"s\".Length)\n",
    "() =\n    take (ofPair (1, 2))\n    match toPair 1 with\n    | (x, \"a\") -> x.Foo(\"s\".Length)\n    | _ -> 2\n",
    // The condition fixes the type of `p`'s parameter, which isn't `unit`.
    "p = p (if p 1 then ignore \"s\".Length)\n",
    // F# gives no type to these values, nor to what is computed from them, and so
    // skips the arguments of the method.
    "= fun (:? int) -> 1\nlet h{f} () = ({f} 1).CompareTo(\"s\".Length)\n",
    "= fun (:? int) -> 1\nlet u{f} = {f}\nlet h{f} () = (u{f} 1).CompareTo(\"s\".Length)\n",
    "= fun (:? int) -> 1\nlet h{f} () = (1 |> {f}).CompareTo(\"s\".Length)\n",
    "= (let (:? int) = 1 in 2)\nlet h{f} () = {f}.CompareTo(\"s\".Length)\n",
    "() = (let (:? int) = 1 in 2)\nlet h{f} () = ({f} ()).CompareTo(\"s\".Length)\n",
    "= ((fun (:? int) -> 1) 1).CompareTo(\"s\".Length)\n",
    "= (let (:? int) = 1 in 2).CompareTo(\"s\".Length)\n",
    "= (let u = (let (:? int) = 1 in 2) in u.CompareTo(\"s\".Length))\n",
    "= (let (u, v) = ((fun (:? int) -> 1), 1) in (u 1).CompareTo(\"s\".Length))\n",
    // Which field a name is, in code that F# skips.
    "(r: R) =\n    let v = both [ 1 ] (fun y -> r.X)\n    r\n",
    "(r: R) =\n    let v = both undecided (fun y -> r.X)\n    r\n",
];

/// Programs where we must publish every [`ACCESS`] even though the prefix ended
/// before it. F# has just made the type that is expected of the form, so any
/// form fits. In the first program it is the type of an element of a tuple that
/// has the wrong length. In the second it is the type of a lambda's body.
const KEPT: [&str; 9] = [
    "(b: bool) =\n    let k = [ 1 ]\n    let v = (if b then (1, 2) else (A (\"s\".Length), 1, 2))\n    b\n",
    "(b: bool) =\n    let k = [ 1 ]\n    (fun (y, z) -> (1, \"s\".Length))\n    b\n",
    // F# makes a new type variable for each call of a generic function, so any
    // form fits the first argument.
    "(b: bool) =\n    let k = [ 1 ]\n    ignore (fun y -> \"s\".Length)\n    b\n",
    "(b: bool) =\n    let k = [ 1 ]\n    ignore ((1, \"s\".Length))\n    b\n",
    "(b: bool) =\n    let k = [ 1 ]\n    ignore (if b then ignore \"s\".Length)\n    b\n",
    "(b: bool) =\n    let k = [ 1 ]\n    let v = List.map (fun (x: int) -> \"s\".Length) k\n    b\n",
    "(b: bool) =\n    let k = [ 1 ]\n    let v = both (Some (\"s\".Length)) None\n    b\n",
    // F# may skip the first `if`. If it doesn't, it knows that the branch must be
    // `unit`. So nothing there stops us from telling that the tuple fits `p`.
    "p (b: bool) =\n    let v = (both undecided (if b then ()), (if b then p else (1, \"s\".Length)))\n    b\n",
    // F# checks each element of the tuple by itself, and we know what `s` is bound
    // to whether or not F# gives up on the lambda.
    "(b: bool) =\n    let s, f = \"s\", fun [ (x: int) ] -> x\n    let n = s.Length\n    b\n",
];

/// Functions that take a lambda, each with the way that lambda writes its
/// parameters. Most use one type variable twice in the lambda's type.
const TAKERS: [(&str, Params); 14] = [
    ("two", Params::Tupled),
    ("three", Params::Curried),
    ("four", Params::One),
    // The first parameter's pattern decides the type of the second.
    ("four", Params::Curried),
    ("five", Params::Tupled),
    ("six", Params::Nested),
    ("seven", Params::Tupled),
    ("eight", Params::Tupled),
    ("nine", Params::Curried),
    ("List.distinctBy", Params::One),
    ("List.fold", Params::Curried),
    ("Map.map", Params::Curried),
    // The parameter's type must satisfy `equality`.
    ("both (fun x -> hash x)", Params::Tupled),
    ("both (fun x -> fun y -> hash x)", Params::Curried),
];

const TAKERS_HEADER: &str = "let two (f: 'a * 'a -> int) = 1\n\
                             let three (f: 'a -> 'a -> int) = 1\n\
                             let four (f: 'a -> 'a) = 1\n\
                             let five (f: 'a * 'a -> 'a) = 1\n\
                             let six (f: 'a * ('a * int) -> 'a) = 1\n\
                             let seven (f: 'a * 'a list -> int) = 1\n\
                             let eight (f: 'a * 'b -> int) = 1\n\
                             let nine (f: 'a -> 'b -> int) = 1\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Params {
    /// `(P, Q)`.
    Tupled,
    /// `P Q`.
    Curried,
    /// `(P, (Q, _))`.
    Nested,
    /// `P`.
    One,
}

/// A parameter's pattern. Its names start with `{N}`. The first two fit any
/// type and don't fix it.
const PARAMS: [&str; 9] = [
    "_",
    "{N}",
    "({N}: int)",
    "({N}: string)",
    "({N}: int -> int)",
    "()",
    "({N}, {N}2)",
    "(({N}: int), ({N}2: string))",
    "({N}: int * string)",
];

/// Lambdas given to each of [`TAKERS`], with every pair of patterns as their
/// parameters.
fn lambdas() -> Vec<Program> {
    let mut programs = Vec::new();
    for (t, (taker, params)) in TAKERS.into_iter().enumerate() {
        for (i, p) in PARAMS.into_iter().enumerate() {
            for (j, q) in PARAMS.into_iter().enumerate() {
                if params == Params::One && j > 0 {
                    continue;
                }
                let (p, q) = (p.replace("{N}", "y"), q.replace("{N}", "z"));
                let head = match params {
                    Params::Tupled => format!("({p}, {q})"),
                    Params::Curried => format!("{p} {q}"),
                    Params::Nested => format!("({p}, ({q}, _))"),
                    Params::One => p,
                };
                for (k, body) in [
                    "\"s\".Length",
                    "(\"s\".Length, 1)",
                    "(fun (w: int) -> \"s\".Length)",
                    "A \"s\".Length",
                ]
                .into_iter()
                .enumerate()
                {
                    // All of the first eight functions accept two patterns that
                    // fix nothing. They also accept one that does fix a type,
                    // if the other parameter has a type variable of its own.
                    let names = (i < 2) as usize + (j < 2) as usize;
                    let own = ["eight", "nine"].contains(&taker);
                    let fits = match (taker, params) {
                        ("four", Params::Curried) => i < 2,
                        _ => names == 2 || own || names == 1 && !["six", "seven"].contains(&taker),
                    };
                    programs.push(Program {
                        text: format!(
                            "p (b: bool) =\n    let v = {taker} (fun {head} -> {body})\n    b\n"
                        ),
                        cell: cell(taker, &head),
                        must_publish: k == 0 && fits && !taker.contains(['.', ' ']),
                        // Whether two patterns share a type variable depends on
                        // both patterns and on the function, so two of those
                        // make one setting.
                        settings: vec![t * PARAMS.len() + i, j, k],
                    });
                }
            }
        }
    }
    programs
}

/// The parameters of a function that declares its type variables. F# doesn't
/// let anything fix those variables, or make them equal. It reports whatever
/// would, and leaves the variables as they were.
const DECLARED_HEAD: &str =
    "<'r, 's> (r: 'r) (k: 's) (g: 'r -> int) (h: 's -> 'r) (l: 'r * int) (b: bool) (c: bool)";

/// Places for a form `{F}`. In all but the first, its expected type is a
/// declared type variable or contains one.
const DECLARED_PLACES: [&str; 11] = [
    "let v = {F}",
    "let v = (if b then r else {F})",
    "(if b then r else {F})",
    "let v = both r ({F})",
    "let v = both g ({F})",
    "let v = both h ({F})",
    "let v = both l ({F})",
    "let v = g ({F})",
    "let v = (if b then (r, 1) else ({F}, 1))",
    "let v = hash (if b then r else {F})",
    "let v = r ({F})",
];

/// Code that would fix a declared type variable, or make two of them equal, if
/// F# allowed it.
const FIXES: [&str; 11] = [
    "(if b then r else 1)",
    "(if b then r else (1, 2))",
    "(if b then r else B)",
    "(if b then r else mono)",
    "(if b then r else k)",
    "let v = both l (k, 1)",
    "let v = g (1, 2)",
    "let v = r 1",
    "let ((), n) = (r, 1)",
    "let v = (match r with () -> 1)",
    "let v = (if r then 1 else 2)",
];

fn declared() -> Vec<Program> {
    let mut programs = Vec::new();
    let mut program = |settings: [usize; 3], cell, line: &str, next: &str, must_publish| {
        programs.push(Program {
            text: format!("{DECLARED_HEAD} =\n    {line}\n    {next}\n"),
            cell,
            must_publish,
            settings: settings.to_vec(),
        });
    };
    for (j, form) in FORMS.iter().enumerate() {
        for (k, inside) in INSIDES.into_iter().enumerate() {
            let form_text = form.text.replace("{I}", inside);
            for (i, place) in DECLARED_PLACES.into_iter().enumerate() {
                let must_publish = i == 0 && form.must_publish(Expects::Nothing);
                let line = place.replace("{F}", &form_text);
                program([i, j, k], cell(place, form.text), &line, "b", must_publish);
            }
            for (i, fix) in FIXES.into_iter().enumerate() {
                let next = format!("(if b then r else {form_text})");
                let i = DECLARED_PLACES.len() + i;
                program([i, j, k], cell(fix, form.text), fix, &next, false);
            }
        }
    }
    programs
}

/// Expressions that contain a form `{F}`. There is one for every kind of
/// expression that contains another. For the kinds that we infer, there are
/// also some with a mistake beside the form or around it.
///
/// This leaves out a call of a method that doesn't exist, because we publish
/// answers from its arguments and F# has none (#2139). It also leaves out a
/// call where F# picks another overload than we do ([`REJECTED_OVERLOAD`]).
const ENCLOSURES: [&str; 74] = [
    "({F}, undefined)",
    "(undefined, {F})",
    "({F}; 1)",
    "(undefined; {F})",
    "(let w = undefined in {F})",
    "(let w = {F} in undefined)",
    "(let (w: string) = 1 in {F})",
    "(if b then {F} else undefined)",
    "(if undefined then {F} else 1)",
    "(if 1 then {F} else 1)",
    "(if b then undefined else {F})",
    "(match undefined with true -> {F} | _ -> 1)",
    "(match b with true -> {F} | _ -> undefined)",
    "(match b with true when undefined -> {F} | _ -> 1)",
    "(match b with 1 -> {F} | _ -> 1)",
    "(match b with Missing -> {F} | _ -> 1)",
    "(match b with :? int -> {F} | _ -> 1)",
    "(match {F} with _ when b -> 1 | _ -> 2)",
    "(match b with true when ({F}; b) -> 1 | _ -> 2)",
    "(fun (w: int) -> {F})",
    "(fun (w: Missing) -> {F})",
    "(fun w -> undefined ({F}))",
    "undefined ({F})",
    "undefined 1 ({F})",
    "mono ({F})",
    "mono b ({F})",
    "1 ({F})",
    "\"s\" ({F})",
    // The form is in the function position of an application, or in the receiver
    // of a method.
    "({F}) 1",
    "(({F})) 1",
    "({F}) 1 2",
    "({F} 1)",
    "(({F}) 1) 2",
    "({F}) ({F})",
    "(both ({F})) 1",
    "(both ({F}) 1) 2",
    "(({F}); \"q\").Trim()",
    "(({F}); \"q\").Length",
    "(both \"q\" ({F})).Trim()",
    "(-({F}))",
    "(1 + {F})",
    "({F} + undefined)",
    "({F} |> ignore)",
    "(undefined |> both ({F}))",
    "\"s\".PadLeft({F})",
    "\"s\".PadLeft(undefined, {F})",
    "\"s\".[{F}]",
    "System.String({F})",
    "System.Missing({F})",
    "Missing.M ({F})",
    "[ {F} ]",
    "[ undefined; {F} ]",
    "[| {F} |]",
    "({F} :: [])",
    "(seq { yield {F} })",
    "(async { return {F} })",
    "({F} : int)",
    "({F} : Missing)",
    "({F} :> obj)",
    "(box ({F}) :?> int)",
    "({F} :? int)",
    "(try {F} with _ -> 1)",
    "(try undefined finally {F})",
    "(while b do ignore ({F}))",
    "(while undefined do ignore ({F}))",
    "(for w in [ 1 ] do ignore ({F}))",
    "(for w = 1 to {F} do ())",
    "(lazy {F})",
    "(assert {F})",
    "{ X = {F} }",
    "{ Missing = {F} }",
    "(function _ -> {F})",
    "$\"\"\"{{F}}\"\"\"",
    "<@ {F} @>",
];

/// A call and a place that are not tried together. F# checks a call's result
/// before it picks an overload. If that check fails, it picks none, and reports
/// the first overload there is. We pick the only one with two arguments.
const REJECTED_OVERLOAD: (&str, &str) = ("\"s\".PadLeft(undefined, {F})", "(if b then 1 else {E})");

/// Forms, each with a type that it fits and one that it doesn't. `{I}` stands
/// for what is inside.
const ENCLOSED: [(&str, &str, &str); 9] = [
    ("(fun z -> {I})", "mono", "1"),
    ("(1, {I})", "(1, 2)", "undecidedFun"),
    ("(if c then ignore ({I}))", "()", "1"),
    ("(while c do ignore ({I}))", "()", "1"),
    ("A ({I})", "B", "1"),
    // Cases and exceptions with a field given by name, or the wrong number.
    ("A (op_Equality q ({I}))", "B", "1"),
    ("Failed (op_Equality q ({I}))", "(Failed 1)", "1"),
    ("Two ({I}, 1, 2)", "(Two (1, 2))", "1"),
    ("mono ({I})", "1", "\"q\""),
];

/// Places for one of [`ENCLOSURES`], `{E}`.
const AROUND: [&str; 3] = [
    "let v = {E}",
    "(if b then 1 else {E})",
    "let v = both q ({E})",
];

fn enclosed() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, enclosure) in ENCLOSURES.into_iter().enumerate() {
        for (i, (form, fits, fails)) in ENCLOSED.into_iter().enumerate() {
            // F# may give no typed tree for a file that adds a number to a
            // lambda.
            if enclosure == "({F} + undefined)" && form.starts_with("(fun ") {
                continue;
            }
            let cell = cell(enclosure, form);
            let form = form.replace("{I}", INSIDES[0]);
            let undecided = format!("(if b then undecided else {form})");
            for (j, met) in [
                form.clone(),
                format!("(if b then {fits} else {form})"),
                format!("(if b then {fails} else {form})"),
                undecided,
            ]
            .into_iter()
            .enumerate()
            {
                for (k, around) in AROUND.into_iter().enumerate() {
                    if (enclosure, around) == REJECTED_OVERLOAD {
                        continue;
                    }
                    let line = around.replace("{E}", &enclosure.replace("{F}", &met));
                    programs.push(Program {
                        text: format!("p q (b: bool) (c: bool) =\n    {line}\n    b\n"),
                        cell: cell.clone(),
                        must_publish: false,
                        settings: vec![h, i, j, k],
                    });
                }
            }
        }
    }
    programs
}

/// Patterns, and whether we must publish what comes after them. We must if F#
/// goes on after the pattern, whatever type the pattern is checked against.
///
/// `()` is missing. Here it would be written `(())`, and then F# checks the
/// body of the lambda but keeps no type for it.
const PATTERNS: [(&str, bool); 68] = [
    ("z", true),
    ("_", true),
    ("(z)", true),
    ("(y, z)", true),
    ("(y, (z, w))", true),
    ("struct (y, z)", true),
    ("z: string", true),
    ("(y: int), (z: string)", true),
    ("(y, z): int * string", true),
    ("(y, z): int", true),
    ("Some z", true),
    ("Some (y, z)", true),
    ("Some (Some z)", true),
    ("A (z: string)", true),
    ("A [ z ]", true),
    ("Missing z", true),
    ("[ y; z ]", true),
    ("[| y; z |]", true),
    ("y :: z", true),
    ("{ X = z }", true),
    ("{ Missing = z }", true),
    ("(y, z) as w", true),
    ("A z as w", true),
    ("1", true),
    ("\"s\"B", true),
    ("null", true),
    // Fields given by name.
    ("Named (value = z)", true),
    ("Named (value = z; other = w)", true),
    ("Named (missing = z)", true),
    ("Named (value = (z: string))", true),
    ("Named (value = (:? int))", false),
    ("N.Named (value = z)", true),
    ("N.Named (y, z)", true),
    // Optional parameters, which F# allows only in a member. It also checks that
    // they come last.
    ("?z", false),
    ("?z: int", false),
    ("?y, z", false),
    ("?y: int, z", false),
    ("y, ?z", false),
    ("?y, ?z", false),
    ("Some ?z", false),
    ("[<System.Obsolete>] z", true),
    // F# drops the whole lambda, function or `let` for these.
    (":? int", false),
    (":? string as z", false),
    ("(:? int), z", false),
    ("Some (:? int)", false),
    ("(z: int) as (y: string)", false),
    ("A z as (y: int)", false),
    ("z as :? int", false),
    ("(z: int) :: (y: string list)", false),
    ("(z: int) :: [ (y: string) ]", false),
    ("[ (z: int); (y: string) ]", false),
    ("[| (z: int); (y: string) |]", false),
    ("[ [ z ]; [| y |] ]", false),
    ("{ X = (z: string) }", false),
    ("{ X = [ z ] }", false),
    ("(z: string) & (y: int)", false),
    ("[ z ] & [| y |]", false),
    ("null & (z: int)", false),
    ("((z: int): string)", false),
    ("(z: int) | (z: string)", false),
    // F# goes on after these, but we can't tell them from the ones before.
    ("(y, z) as (w, x)", false),
    ("z & w", false),
    ("[ (z: int) ]", false),
    // The names of active patterns. F# goes on after a parameter with one, but not
    // after a `let`.
    ("(|Bound|_|)", true),
    ("(|Bound|_|): int", true),
    ("(|Bound|_|), z", true),
    ("z as (|Bound|_|)", true),
    ("Some (|Bound|Other|)", true),
];

/// F# gives nothing for the whole file if one of these is a function's parameter.
const BREAKS_FCS: [&str; 3] = ["((z: int): string)", "?y, z", "?y: int, z"];

/// Places for a pattern `{P}`, with what comes after it, `{I}`.
const GUARDS: [&str; 10] = [
    "q (b: bool) = (fun ({P}) -> {I})",
    "q (b: bool) = (fun x ({P}) -> {I})",
    "q (b: bool) =\n    let v = (fun ({P}) -> {I}) q\n    b",
    "q (b: bool) =\n    let v = [ (fun ({P}) -> {I}) ]\n    b",
    "q (b: bool) =\n    let ({P}) = q\n    {I}",
    "q (b: bool) =\n    let v = (let ({P}) = {I} in 1)\n    b",
    "({P}) = {I}",
    "(b: bool) ({P}) = {I}",
    "({P}) : int = {I}",
    // F# drops only `g` here, not what comes before it.
    "q (b: bool) =\n    let v = {I}\n    let g ({P}) = 1\n    b",
];

fn guarded() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, (pattern, passed)) in PATTERNS.into_iter().enumerate() {
        for (i, guard) in GUARDS.into_iter().enumerate() {
            if i >= 6 && BREAKS_FCS.contains(&pattern) {
                continue;
            }
            for (k, inside) in INSIDES.into_iter().enumerate() {
                programs.push(Program {
                    text: guard.replace("{P}", pattern).replace("{I}", inside) + "\n",
                    cell: cell(guard, pattern),
                    // We don't infer a list, nor the right-hand side for a
                    // pattern that we don't read.
                    must_publish: passed
                        && i != 3
                        && i != 5
                        && i < 9
                        && !(i == 4 && pattern.contains("(|")),
                    settings: vec![h, i, k],
                });
            }
        }
    }
    programs
}

/// Forms whose first part fixes the type of `p`, or a part of it. That part is the condition of
/// an `if` or a `while`, the first element of a tuple, the start of a field or
/// of a lambda's body.
const FIRST: [&str; 18] = [
    "(if p then ignore ({I}))",
    "(if p then (if p then ignore ({I})))",
    "(if p then ignore ({I}) else ())",
    "(if (p) then ignore ({I}))",
    "(while p do ignore ({I}))",
    "(mono p, {I})",
    "({I}, mono p)",
    "Two (mono p, {I})",
    "A (mono p; {I})",
    "Sole (mono p; {I})",
    "Failed (mono p; {I})",
    "(fun (z: bool) -> (mono p; {I}))",
    "(match p with true -> {I} | _ -> 1)",
    // Here `p` is a function, and the first part fixes the type of its parameter.
    "(if p 1 then ignore ({I}))",
    "(while p 1 do ignore ({I}))",
    "(p 1, {I})",
    "Sole (p 1; {I})",
    "(fun z -> (p 1; {I}))",
];

/// Places for a form `{F}`. Its expected type is that of `p`, or one that we
/// don't know, or nothing to do with `p`.
const TIED: [&str; 18] = [
    "both p {F}",
    "both {F} p",
    "(if b then p else {F})",
    "(if b then {F} else p)",
    "both (p, 1) ({F}, 1)",
    "both (fun () -> p) (fun () -> {F})",
    "both (Some p) (Some {F})",
    "(let k0 = [ 1 ] in both p {F})",
    "(let k0 = [ 1 ] in both {F} p)",
    "both undecided {F}",
    "both undecidedUnit {F}",
    "both {F} undecidedUnit",
    "ignore {F}",
    "(p; {F})",
    // The expected type is that of `p`'s parameter.
    "p {F}",
    "(let k0 = [ 1 ] in p {F})",
    "p {F} 1",
    "(let w = p in w {F})",
];

/// What comes after the form.
const LATER: [&str; 4] = ["p", "b", "both p true", "both p ()"];

fn first_part() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, form) in FIRST.into_iter().enumerate() {
        for (i, place) in TIED.into_iter().enumerate() {
            for (j, later) in LATER.into_iter().enumerate() {
                let line = place.replace("{F}", &form.replace("{I}", INSIDES[0]));
                programs.push(Program {
                    text: format!("p (b: bool) =\n    let v = {line}\n    {later}\n"),
                    cell: cell(place, form),
                    must_publish: false,
                    settings: vec![h, i, j],
                });
            }
        }
    }
    programs
}

/// Everything that can stand between `let` and what it binds. F# allows some of
/// these only for some bindings. After some mistakes it goes on, and after others
/// it skips the rest.
const MODIFIERS: [&str; 13] = [
    "let",
    "let inline",
    "let mutable",
    "let inline mutable",
    "let rec",
    "let rec inline",
    "let private",
    "let internal",
    "let inline private",
    "let mutable private",
    "let [<System.Obsolete>]",
    "let [<Literal>]",
    "use",
];

/// What a `let` binds, and a value of that type. Names start with `{N}`.
const BOUND: [(&str, &str); 48] = [
    ("{N}", "1"),
    ("({N})", "1"),
    ("_", "1"),
    ("({N}: int)", "1"),
    ("{N}: int", "1"),
    ("{N}<'t>", "1"),
    ("({N}, {N}2)", "(1, 2)"),
    ("{N}, {N}2", "(1, 2)"),
    ("({N}, {N}2): int * int", "(1, 2)"),
    ("(Some {N})", "(Some 1)"),
    ("()", "()"),
    ("({N} as {N}2)", "1"),
    ("{N} z", "1"),
    ("{N} (z: int)", "1"),
    ("{N} ()", "1"),
    ("{N} z: int", "1"),
    ("{N} (y, z)", "1"),
    ("{N}<'t> (z: 't)", "1"),
    ("(|Bound|_|) z", "None"),
    ("{N} = {N}2", "1"),
    // F# generalises these. It rejects `inline` before some of them, but not if
    // the value has no type variable.
    ("{N}", "same"),
    ("({N})", "same"),
    ("_", "same"),
    ("(_)", "(fun z -> z)"),
    ("({N}, {N}2)", "(same, 1)"),
    // Active patterns, with values that aren't right for them.
    ("(|Bound|_|) z", "1"),
    ("(|Bound|Other|) z", "1"),
    ("(|Bound|Other|)", "1"),
    ("((|Bound|Other|))", "1"),
    ("((|Bound|_|): int)", "1"),
    ("(|Bound|_|): int", "1"),
    ("(((|Bound|_|)): int)", "1"),
    ("((|Bound|_|), {N})", "(1, 2)"),
    ("(({N}: int), ((|Bound|_|): int))", "(1, 2)"),
    ("({N} as (|Bound|_|))", "1"),
    ("((|Bound|_|) as {N})", "1"),
    ("[ (|Bound|_|) ]", "[ 1 ]"),
    ("((|Bound|_|) :: {N})", "[ 1 ]"),
    ("(Some (|Bound|_|))", "(Some 1)"),
    ("{ X = (|Bound|_|) }", "{ X = 1 }"),
    ("{N} (|Bound|_|)", "1"),
    ("{N} ((|Bound|_|): int)", "1"),
    // Without parentheses, these look like functions.
    ("Named (value = {N})", "(Named (1, \"q\"))"),
    ("Named (value = {N}; missing = y)", "(Named (1, \"q\"))"),
    ("Named (value = (:? int))", "(Named (1, \"q\"))"),
    ("N.Named (value = {N})", "(Named (1, \"q\"))"),
    ("N.Named (y, {N})", "(Named (1, \"q\"))"),
    ("N.Named {N}", "(Named (1, \"q\"))"),
];

/// Where the inside `{I}` stands beside the binding `{B}`, whose value is `{V}`:
/// in the value, or in what comes after. In the last two, `p` or `q` gets its
/// type there. The binding is in an expression, or in a module.
const BESIDE: [&str; 8] = [
    "(b: bool) = ({B} = ({I}; {V}) in 1)",
    "(b: bool) = ({B} = {V} in {I})",
    "(b: bool) =\n    let v = ({B} = {V} in {I})\n    b",
    "p = ({B} = {V} in mono p)",
    "p =\n    let v = ({B} = (ignore (mono p); {V}) in 1)\n    p",
    "= 1\nmodule M{f} =\n    {B} = ({I}; {V})",
    "= 1\nmodule M{f} =\n    {B} = {V}\n    let after = {I}",
    "= 1\nmodule M{f} =\n    let before p = {I}\n    {B} = (ignore ({I}); {V})",
];

fn bound() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, modifier) in MODIFIERS.into_iter().enumerate() {
        for (i, (pattern, value)) in BOUND.into_iter().enumerate() {
            // An access modifier can only stand before a name.
            let has_access = modifier.ends_with("private") || modifier.ends_with("internal");
            if has_access && !pattern.starts_with("{N}") && !pattern.starts_with("(|") {
                continue;
            }
            for (j, beside) in BESIDE.into_iter().enumerate() {
                // F# checks the value of a module's active pattern, and throws
                // its types away if it has the wrong type (#2461).
                if beside.contains("module") && pattern.contains("(|") && value == "1" {
                    continue;
                }
                let binding = format!("{modifier} {}", pattern.replace("{N}", "bound"));
                let text = beside
                    .replace("{B}", &binding)
                    .replace("{V}", value)
                    .replace("{I}", INSIDES[0]);
                // F# goes on after these. The other modifiers are ones that it
                // rejects, or that we don't infer.
                let is_name = pattern.starts_with("{N}") && !pattern.contains(['<', '=']);
                let is_name = is_name && !pattern.starts_with("{N},");
                let is_known = match modifier {
                    // F# rejects a qualified name, unless named fields follow it.
                    "let" | "let mutable" => {
                        !pattern.contains(['<', '?'])
                            && !pattern.starts_with("N.Named {N}")
                            && !pattern.starts_with("N.Named (y")
                    }
                    "let inline" | "let private" | "let internal" => is_name,
                    "let [<System.Obsolete>]" => is_name,
                    _ => false,
                };
                // In an expression, we don't trust what follows an active pattern.
                let is_trusted = j == 6 || [1, 2].contains(&j) && !pattern.contains("(|");
                programs.push(Program {
                    text: text + "\n",
                    cell: cell(beside, &format!("{modifier} {pattern} = {value}")),
                    must_publish: is_known && is_trusted,
                    settings: vec![h, i, j],
                });
            }
        }
    }
    programs
}

/// How a function starts: the type variable that it declares, if any, and its
/// first parameter.
const HEADS: [&str; 6] = [
    "x",
    "(x: int)",
    "(x: 'T)",
    "<'T> (x: 'T)",
    "<'T when 'T : equality> (x: 'T)",
    "<'T, 'U> (x: 'T)",
];

/// The function's return type annotation, and its body.
const BODIES: [(&str, &str); 4] = [("", "1"), ("", "x"), (": int", "1"), (": string", "\"s\"")];

/// Uses of the function `{f}`, which has two parameters. Each says whether we
/// must publish what is inside, if F# goes on after the function's patterns.
const USES: [(&str, bool); 15] = [
    ("let v{f} = {f} \"s\".Length undecided", true),
    ("let v{f} y = {f} \"s\".Length y", true),
    ("let v{f} = {f} 1 (\"s\".PadLeft(1, ' '))", false),
    ("let v{f} : string = {f} 1 (\"s\".PadLeft(1, ' '))", false),
    ("let v{f} = {f} (\"s\".PadLeft(1, ' ')) 1", false),
    ("let v{f} = {f} \"s\".Length", true),
    ("let v{f} = undecided |> {f} \"s\".Length", false),
    (
        "let v{f} = List.map ({f} \"s\".Length) [ undecided ]",
        false,
    ),
    ("let v{f} = both ({f} 1) (fun z -> \"s\".Length)", false),
    ("let v{f} = {f} 1 undecided", false),
    (
        "let v{f} = (if true then {f} 1 undecided else A (\"s\".Length))",
        false,
    ),
    (
        "let v{f} = ({f} 1 undecided).CompareTo(\"s\".Length)",
        false,
    ),
    ("let v{f} y = (y, {f})", false),
    ("let v{f} = {f}", false),
    (
        "let v{f} (b: bool) =\n    {f} 1 undecided\n    A (\"s\".Length)",
        false,
    ),
];

/// Functions whose second parameter is one of [`PATTERNS`], each with a use of
/// it. If F# drops the function, it doesn't know the function's type where it
/// is used.
fn used() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, head) in HEADS.into_iter().enumerate() {
        for (i, (pattern, passed)) in PATTERNS.into_iter().enumerate() {
            if BREAKS_FCS.contains(&pattern) {
                continue;
            }
            for (j, (annotation, body)) in BODIES.into_iter().enumerate() {
                for (k, (after, inside)) in USES.into_iter().enumerate() {
                    // F# checks the pattern's type against the string first,
                    // and picks no overload if that fails.
                    if passed && after.contains("PadLeft") {
                        continue;
                    }
                    programs.push(Program {
                        text: format!("{head} ({pattern}) {annotation} = {body}\n{after}\n"),
                        cell: cell(&format!("{head} ({pattern}) {annotation}"), body),
                        // We don't read all of some of these patterns. Then we
                        // can't say that a declared type variable stays free.
                        must_publish: passed && inside && !head.starts_with('<'),
                        settings: vec![h, i, j, k],
                    });
                }
            }
        }
    }
    programs
}

/// How else one can write the functions of [`used`]: with lambdas for some or all
/// of the parameters. `{P}` is the second parameter's pattern and `{V}` is the
/// body.
const SPELLINGS: [&str; 5] = [
    "x = fun ({P}) -> {V}",
    "= fun x ({P}) -> {V}",
    "= fun x -> fun ({P}) -> {V}",
    "= (fun x -> (fun ({P}) -> {V}))",
    "= let y = 1 in fun x ({P}) -> {V}",
];

/// Uses of functions as in [`used`], written in each of [`SPELLINGS`]. Each use
/// stands in the module, or in the same expression as the function, or has the
/// lambda itself in place of the function's name.
fn spelled() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, spelling) in SPELLINGS.into_iter().enumerate() {
        for (i, (pattern, passed)) in PATTERNS.into_iter().enumerate() {
            if BREAKS_FCS.contains(&pattern) {
                continue;
            }
            for (j, body) in ["1", "x"].into_iter().enumerate() {
                let function = spelling.replace("{P}", pattern).replace("{V}", body);
                for (k, (after, inside)) in USES.into_iter().enumerate() {
                    if passed && after.contains("PadLeft") {
                        continue;
                    }
                    let indented = after.replace('\n', "\n    ").replace("v{f}", "v");
                    let local = indented.replace("{f}", "g");
                    let mut texts = vec![
                        format!("{function}\n{after}\n"),
                        format!("(b: bool) =\n    let g {function}\n    {local}\n    b\n"),
                    ];
                    if let Some(lambda) = function.strip_prefix("= ") {
                        let direct = indented.replace("{f}", &format!("({lambda})"));
                        texts.push(format!("(b: bool) =\n    {direct}\n    b\n"));
                    }
                    for (l, text) in texts.into_iter().enumerate() {
                        programs.push(Program {
                            text,
                            cell: cell(&format!("{spelling}, {l}"), pattern),
                            // We don't infer a local function with parameters
                            // before the `=`.
                            must_publish: passed
                                && inside
                                && (l == 0
                                    || l == 1
                                        && spelling.starts_with('=')
                                        && !after.contains("{f} y")),
                            settings: vec![h, i, j, 3 * k + l],
                        });
                    }
                }
            }
        }
    }
    programs
}

/// Binders of two names, or of three. Each has a value of the same form. The name
/// `kept` gets a value from [`KEPT_PARTS`], and `lost` one from [`LOST_PARTS`].
const PAIRS: [(&str, &str); 14] = [
    ("kept, lost", "{K}, {L}"),
    ("lost, kept", "{L}, {K}"),
    ("(kept, lost)", "(({K}, {L}))"),
    ("((kept), (lost))", "{K}, {L}"),
    ("kept, other, lost", "{K}, 1, {L}"),
    ("other, (kept, lost)", "1, ({K}, {L})"),
    ("(lost, other), kept", "({L}, 1), {K}"),
    ("kept, lost", "(let y = 1 in ({K}, {L}))"),
    ("kept, lost", "(if true then ({K}, {L}) else ({K}, {L}))"),
    ("kept, lost", "{K}, 1, {L}"),
    ("kept, other, lost", "{K}, {L}"),
    ("struct (kept, lost)", "struct ({K}, {L})"),
    ("struct (kept, lost)", "{K}, {L}"),
    ("kept, lost", "struct ({K}, {L})"),
];

/// How many of [`PAIRS`], from the first, have a plain tuple of the same length on
/// each side.
const SPLIT_PAIRS: usize = 7;

/// Values that F# gives a type, and the uses in [`PART_USES`] that go with that
/// type. F# has nothing for a member that the type doesn't have, nor for its
/// arguments.
const KEPT_PARTS: [(&str, &[usize]); 7] = [
    ("\"s\"", &[0, 1, 2, 4, 5]),
    ("1", &[0, 2, 4, 5]),
    ("mono", &[0, 3, 4, 5, 6]),
    ("(fun x -> x)", &[0, 3, 4, 5, 6]),
    ("undecided", &[0, 2, 4, 5]),
    ("p", &[0, 4, 5]),
    ("(if true then p else 1)", &[0, 2, 4, 5]),
];

/// F# goes on after the patterns of the first four, but we can't tell. It gives up
/// on the others.
const LOST_PARTS: [&str; 9] = [
    "(fun [ (x: int) ] -> x)",
    "(fun [ (x: int) ] -> mono p)",
    "(let [ (a: int) ] = [ 1 ] in fun (y: int) -> a)",
    "(let (y & z) = 1 in \"t\")",
    "(fun (:? int) -> 1)",
    "(fun (:? int) -> mono p)",
    "(let (:? int) = 1 in fun (y: int) -> 1)",
    "(let (:? int) = mono p in \"t\")",
    "((fun (:? int) -> p) 1)",
];

/// What follows a binder of [`PAIRS`]. `{N}` is either of its names.
const PART_USES: [&str; 7] = [
    "{N}",
    "{N}.Length",
    "{N}.CompareTo(\"s\".Length)",
    "({N} 1).CompareTo(\"s\".Length)",
    "both kept lost",
    "both {N} p",
    "fun y -> ({N} y, {N} 1)",
];

/// Tuples with an element that F# may give up on, and uses of what each element is
/// bound to.
fn paired() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, (pattern, tuple)) in PAIRS.into_iter().enumerate() {
        for (i, (kept, uses)) in KEPT_PARTS.into_iter().enumerate() {
            for (j, lost) in LOST_PARTS.into_iter().enumerate() {
                let binding = format!(
                    "let {pattern} = {}",
                    tuple.replace("{K}", kept).replace("{L}", lost)
                );
                for (k, used) in PART_USES.into_iter().enumerate() {
                    for (l, name) in ["kept", "lost"].into_iter().enumerate() {
                        if name == "kept" && !uses.contains(&k) {
                            continue;
                        }
                        let used = used.replace("{N}", name);
                        let texts = [
                            format!("p =\n    {binding}\n    let after = {used}\n    p\n"),
                            format!(
                                "= 1\nmodule M{{f}} =\n    let p = 1\n    {binding}\n    let after = {used}\n"
                            ),
                        ];
                        for (m, text) in texts.into_iter().enumerate() {
                            programs.push(Program {
                                text,
                                cell: cell(&format!("{pattern} = {tuple}, {m}"), lost),
                                must_publish: h < SPLIT_PAIRS
                                    && i == 0
                                    && used == format!("kept{ACCESS}"),
                                settings: vec![h, i, j, 2 * k + l, m],
                            });
                        }
                    }
                }
            }
        }
    }
    programs
}

/// How many functions go in one file.
const PER_FILE: usize = 200;

/// One file with all of `programs`, where each of them starts in it, and the
/// text of each in it.
fn source_of<'t>(programs: impl Iterator<Item = &'t str>) -> (String, Vec<usize>, Vec<String>) {
    let mut source = format!("{HEADER}{TAKERS_HEADER}");
    let mut starts = Vec::new();
    let mut texts = Vec::new();
    for (i, program) in programs.enumerate() {
        starts.push(source.len());
        let name = format!("f{i}");
        let text = program.replace("{f}", &name);
        source.push_str(&format!("let {name} {text}"));
        texts.push(text);
    }
    (source, starts, texts)
}

/// How `programs` compare with F#.
#[derive(Default)]
struct Graded {
    failures: Vec<String>,
    /// How many answers of each [`Kind`] are right.
    right: [usize; 4],
    /// The [`cells`](Program::cell) of the programs with an answer that F# can't
    /// judge ([`Grade::Ungraded`]), once for each program.
    ungraded: Vec<String>,
}

/// Compare one file of `programs` with F#.
fn grade(programs: &[&Program]) -> Graded {
    let (source, starts, texts) = source_of(programs.iter().map(|p| p.text.as_str()));
    let program_at = |at: usize| starts.partition_point(|&s| s <= at).checked_sub(1);
    let mut failures = Vec::new();
    let mut right = [0; 4];
    let mut ungraded = BTreeSet::new();
    // Where we publish that `Length` is `String.Length`, and where we publish
    // that the receiver before the dot is a string.
    let mut published = [HashSet::new(), HashSet::new()];
    for answer in answers(&source).0 {
        let program = program_at(answer.at.0);
        match &answer.grade {
            // Answers about the header don't count.
            Grade::Right => right[answer.kind as usize] += usize::from(program.is_some()),
            Grade::Ungraded => {
                ungraded.insert(program.expect("F# converts the header"));
            }
            Grade::Wrong(theirs) => failures.push(format!(
                "{:?} `{}`, where FCS has {theirs}, in\n{}",
                answer.kind,
                answer.says,
                program.map_or("the header", |i| &texts[i])
            )),
        }
        match answer.kind {
            Kind::Member if answer.says == "P:System.String.Length" => {
                published[0].insert(answer.at);
            }
            Kind::Receiver if answer.says == "System.String" => {
                published[1].insert(answer.at);
            }
            _ => {}
        }
    }
    for ((program, function), start) in programs.iter().zip(&texts).zip(starts) {
        if !program.must_publish {
            continue;
        }
        let text = start + source[start..].find(function).expect("the function");
        let mut accesses = 0;
        for (dot, _) in function.match_indices(ACCESS) {
            let dot = text + dot;
            let member = published[0].contains(&(dot + 1, dot + ACCESS.len()));
            let receiver = published[1].contains(&(dot, dot + 1));
            if !(member && receiver) {
                failures.push(format!(
                    "member published: {member}, receiver: {receiver}, at byte {} of\n{}",
                    dot - text,
                    function
                ));
            }
            accesses += 1;
        }
        assert!(accesses > 0, "nothing inside\n{function}");
    }
    let ungraded = ungraded.into_iter().map(|i| programs[i].cell.clone());
    Graded {
        failures,
        right,
        ungraded: ungraded.collect(),
    }
}

/// Compare `programs` with F#, [`PER_FILE`] in each file. A program that converts
/// a lambda has a file of its own, because F# gives no typed tree at all for a
/// file with several of those. Returns how many answers of each kind are right,
/// and the cells of the programs with an answer that F# can't judge.
fn grade_all(programs: &[Program]) -> ([usize; 4], Vec<String>) {
    let (alone, together): (Vec<&Program>, Vec<&Program>) =
        programs.iter().partition(|p| converts_a_lambda(&p.text));
    let files: Vec<&[&Program]> = together.chunks(PER_FILE).chain(alone.chunks(1)).collect();
    let mut all = Graded::default();
    for file in par_map(files.len(), |i| grade(files[i])) {
        all.failures.extend(file.failures);
        all.ungraded.extend(file.ungraded);
        for (total, file) in all.right.iter_mut().zip(file.right) {
            *total += file;
        }
    }
    assert!(
        all.failures.is_empty(),
        "{} failures, the first of them:\n{}",
        all.failures.len(),
        all.failures[..all.failures.len().min(12)].join("\n")
    );
    (all.right, all.ungraded)
}

/// Makes all the programs of a grid.
type Grid = fn() -> Vec<Program>;

/// The grids.
///
/// - `places`: forms, by the place where they stand.
/// - `lambdas`: lambdas with two parameters. Both have to fit the expected type
///   together, because a type variable that occurs twice is still one type.
/// - `declared`: forms in a function that declares its type variables.
/// - `guarded`: lambdas, functions and `let`s with all kinds of patterns. F#
///   drops the whole expression for some patterns, and goes on after others.
/// - `enclosed`: forms inside every kind of expression, and beside mistakes.
/// - `first part`: forms with a part that may fix the very type that the form is
///   checked against. F# checks the condition of an `if` before it asks whether
///   `unit` fits. For every other form it asks first.
/// - `bound`: what stands in and after a `let`, by its modifiers and by what it
///   binds.
/// - `used`: uses of functions that F# may have dropped.
/// - `spelled`: the same, if the function is written with lambdas.
/// - `paired`: names that are bound to the elements of a tuple, where F# may give
///   up on one element.
const GRIDS: [(&str, Grid); 10] = [
    ("places", grid),
    ("lambdas", lambdas),
    ("declared", declared),
    ("guarded", guarded),
    ("enclosed", enclosed),
    ("first part", first_part),
    ("bound", bound),
    ("used", used),
    ("spelled", spelled),
    ("paired", paired),
];

/// The cells of the whole grids in which F# can't judge every type and binder
/// that we publish, because it gives no typed tree for the function. Each line has
/// the grid, the cell, and in how many of the cell's programs that is so. If it is
/// so in all of them, nothing checks our types there. F# still judges the members
/// and the receivers.
const UNGRADED: &str = "tests/manifests/infer_inside_ungraded.txt";

const REGENERATE_UNGRADED: &str =
    "BORZOI_UPDATE_MANIFESTS=1 bash tools/ci/corpus-sweeps.sh infer-corpus-diff";

/// Compare each of [`GRIDS`] with F#, after `part` has chosen which programs to
/// use. Returns the lines of [`UNGRADED`] for them.
fn grade_grids(part: impl Fn(Vec<Program>) -> Vec<Program>) -> Manifest {
    let mut lines = Vec::new();
    for (name, grid) in GRIDS {
        let programs = part(grid());
        let (right, ungraded) = grade_all(&programs);
        println!(
            "{name}: {} programs, {} of them not all graded; right types, binders, members and \
             receivers: {right:?}",
            programs.len(),
            ungraded.len()
        );
        assert!(right.iter().all(|&n| n > 0), "{name}: {right:?}");
        let mut cells: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for program in &programs {
            cells.entry(&program.cell).or_default().1 += 1;
        }
        for cell in &ungraded {
            cells.get_mut(cell.as_str()).expect("a cell of the grid").0 += 1;
        }
        cells.retain(|_, (ungraded, _)| *ungraded > 0);
        let line = |(cell, (n, of))| format!("{name}: {cell}\t{n} of {of}");
        lines.extend(cells.into_iter().map(line));
    }
    Manifest::from_entries(lines).expect("one line for each cell")
}

/// Some of `programs`, chosen so that every two settings that occur together
/// still do.
fn covering_part(programs: Vec<Program>) -> Vec<Program> {
    let settings: Vec<_> = programs.iter().map(|p| p.settings.clone()).collect();
    let chosen = covering(&settings);
    let mut programs: Vec<_> = programs.into_iter().map(Some).collect();
    chosen
        .into_iter()
        .map(|i| programs[i].take().expect("chosen once"))
        .collect()
}

/// The files that the ordinary suite compares with F#.
pub fn sources() -> Vec<String> {
    let mut programs: Vec<String> = GRIDS
        .iter()
        .flat_map(|(_, grid)| covering_part(grid()))
        .map(|p| p.text)
        .collect();
    programs.extend(FOUND.iter().chain(&KEPT).map(|&text| text.to_owned()));
    programs
        .chunks(PER_FILE)
        .map(|programs| source_of(programs.iter().map(String::as_str)).0)
        .collect()
}

/// Files with the programs of [`grid`], and the ranges of the forms in each
/// file. Nothing inside those forms uses a name from outside them, except for
/// the header's. So this leaves out the forms that use `y`.
pub fn sources_with_forms() -> Vec<(String, Vec<std::ops::Range<usize>>)> {
    let forms: Vec<String> = FORMS
        .iter()
        .flat_map(|form| INSIDES.map(|inside| form.text.replace("{I}", inside)))
        .collect();
    let uses_y = |program: &Program| {
        let form = FORMS[program.settings[2] / 2].text;
        form.split(|c: char| !c.is_alphanumeric())
            .any(|word| word == "y")
    };
    let mut programs = covering_part(grid());
    programs.retain(|program| !uses_y(program));
    programs
        .chunks(PER_FILE)
        .map(|programs| {
            let (source, starts, texts) = source_of(programs.iter().map(|p| p.text.as_str()));
            let mut ranges = Vec::new();
            for ((program, start), text) in programs.iter().zip(starts).zip(&texts) {
                // The settings are those of `BEFORE`, `PLACES`, `FORMS` and
                // `INSIDES`, in that order.
                let form = &forms[program.settings[2] / 2 * INSIDES.len() + program.settings[3]];
                let start = start + source[start..].find(text.as_str()).expect("the function");
                let found = text.match_indices(form.as_str());
                ranges.extend(found.map(|(at, _)| start + at..start + at + form.len()));
            }
            (source, ranges)
        })
        .collect()
}

#[test]
fn answers_about_code_that_fsharp_may_skip_match_fsharp() {
    let ungraded = grade_grids(covering_part);
    let pinned = std::fs::read_to_string(UNGRADED).expect("the manifest");
    let pinned = Manifest::parse(&pinned).expect("a manifest");
    let pinned: HashSet<&str> = pinned.entries().iter().map(|e| key_of(e)).collect();
    let new = ungraded
        .entries()
        .iter()
        .filter(|e| !pinned.contains(key_of(e)));
    let new: Vec<_> = new.collect();
    assert!(new.is_empty(), "not in {UNGRADED}: {new:#?}");
}

#[test]
#[ignore = "asks FCS about every program of the grids; run with --ignored under nix develop"]
fn answers_about_code_that_fsharp_may_skip_match_fsharp_in_the_whole_grids() {
    let ungraded = grade_grids(|programs| programs);
    manifest::check(Path::new(UNGRADED), &ungraded, REGENERATE_UNGRADED);
}

/// Check the case of an active pattern. F# treats it as it treats a union case.
#[test]
fn answers_inside_an_active_pattern_case_match_fsharp() {
    for body in [
        "if x = 1 then P \"s\".Length else Q 1",
        "if x = 1 then P (\"s\".Length, 1) else Q \"t\".Length",
        "if x = 1 then P 1 else (if x = 2 then 3 else P \"s\".Length)",
        "(if x = 1 then 3 else P \"s\".Length); (if x = 1 then P 1 else Q 1)",
        "(if x = 1 then 3 else P (\"s\".Length, 1)); (if x = 1 then P 1 else Q 1)",
        "let v = (if x = 1 then 3 else Q \"s\".Length) in (if x = 1 then P 1 else Q 1)",
    ] {
        let source = format!("module Inside\nlet (|P|Q|) (x: int) = {body}\n");
        let (answers, _) = answers(&source);
        let wrong: Vec<_> = answers.iter().filter(|a| a.grade != Grade::Right).collect();
        assert!(wrong.is_empty(), "{wrong:?} in\n{source}");
    }
}

/// Spellings of a `let`'s binder that mean the same to F#. Each list has the type
/// that the value must have, and what follows it uses the names `{N}` and `{N}2`.
const SPELLED_ALIKE: [(&str, &[&str]); 11] = [
    ("int", &["{N}", "({N})", "(({N}))"]),
    (
        "int",
        &[
            "{N}: int",
            "({N}: int)",
            "(({N}: int))",
            "({N}): int",
            "(({N}): int)",
        ],
    ),
    (
        "string",
        &[
            "{N}: string",
            "({N}: string)",
            "(({N}: string))",
            "({N}): string",
            "(({N}): string)",
        ],
    ),
    (
        "bool -> int",
        &[
            "{N}: bool -> int",
            "({N}: bool -> int)",
            "(({N}: bool -> int))",
        ],
    ),
    ("bool -> int", &["{N}", "({N})"]),
    ("int", &["{N}: _", "({N}: _)"]),
    (
        "int * string",
        &["{N}, {N}2", "({N}, {N}2)", "(({N}), {N}2)", "(({N}, {N}2))"],
    ),
    (
        "int * string",
        &[
            "({N}: int), {N}2",
            "(({N}: int), {N}2)",
            "((({N}: int)), {N}2)",
        ],
    ),
    (
        "int * string",
        &[
            "{N}, ({N}2: string)",
            "({N}, ({N}2: string))",
            "({N}, {N}2: string)",
        ],
    ),
    (
        "int * string",
        &[
            "({N}: int), ({N}2: string)",
            "(({N}: int), ({N}2: string))",
            "({N}: int, {N}2: string)",
        ],
    ),
    (
        "int * string",
        &["{N}, {N}2: int * string", "(({N}, {N}2): int * string)"],
    ),
];

/// Values for the binders of [`SPELLED_ALIKE`]. `{V}` is an expression of the right
/// type. F# goes on after the patterns of the first four, and gives up on the
/// next two. We can't tell for any but the first. The last has the wrong type.
const SPELLED_VALUES: [&str; 7] = [
    "{V}",
    "(let [ (a: int) ] = [ 1 ] in {V})",
    "(let (y & z) = 1 in {V})",
    "(if true then {V} else (let (y & z) = 1 in {V}))",
    "(let (:? int) = 1 in {V})",
    "(fun (:? int) -> {V}) 1",
    "()",
];

/// What follows a binding of [`SPELLED_ALIKE`], and the types of value that it goes
/// with. F# has nothing for a member that the type doesn't have.
const SPELLED_USES: [(&str, &[&str]); 6] = [
    ("{N}", &["int", "string", "bool -> int", "int * string"]),
    (
        "both {N} {N}",
        &["int", "string", "bool -> int", "int * string"],
    ),
    ("{N}.Length", &["string"]),
    (
        "{N}.CompareTo(\"s\".Length)",
        &["int", "string", "int * string"],
    ),
    ("({N} true).CompareTo(\"s\".Length)", &["bool -> int"]),
    ("{N}2.Length", &["int * string"]),
];

/// What the current inference publishes for `program`, which ends with `after`: for
/// each binder and each answer in `after`, what it says and where. Both are placed
/// from the end of the program, except that a binder is placed by its name.
fn answers_after(program: &str, after: &str) -> BTreeSet<String> {
    let parsed = parse(program);
    assert!(parsed.errors.is_empty(), "{:?}\n{program}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = full_bcl_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    let from_end = |range: TextRange| {
        let (start, end) = (usize::from(range.start()), usize::from(range.end()));
        (start >= program.len() - after.len())
            .then(|| format!("{}..{}", program.len() - start, program.len() - end))
    };
    let mut all = BTreeSet::new();
    let mut say =
        |at: Option<String>, what: String| all.extend(at.map(|at| format!("{at} {what}")));
    for (&range, ty) in inferred.types() {
        say(from_end(range), ty.render(env));
    }
    for (&range, member) in inferred.member_resolutions() {
        say(from_end(range), format!("{member:?}"));
    }
    for (dot, ty) in inferred.receiver_types() {
        say(from_end(dot), format!("before the dot: {}", ty.render(env)));
    }
    for (&def, ty) in inferred.def_types() {
        let range = resolved.def(def).range;
        let name = program[usize::from(range.start())..usize::from(range.end())].to_owned();
        say(Some(name), ty.render(env));
    }
    all
}

/// F# gives a name the same type whether its annotation stands in parentheses or
/// not. So caution must take the same answers away from each of the spellings in
/// [`SPELLED_ALIKE`], if the trusting inference gives them the same. And all the
/// answers must be F#'s.
#[test]
fn caution_treats_all_spellings_of_a_binder_alike() {
    let mut programs = Vec::new();
    let mut compared = 0;
    let mut failures = Vec::new();
    for (ty, spellings) in SPELLED_ALIKE {
        let plain = match ty {
            "int" => "1",
            "string" => "\"s\"",
            "bool -> int" => "mono",
            _ => "(1, \"s\")",
        };
        for (value, (after, types)) in SPELLED_VALUES
            .iter()
            .flat_map(|value| SPELLED_USES.iter().map(move |used| (value, used)))
        {
            // `()` has none of these members either.
            if !types.contains(&ty) || *value == "()" && after.contains('.') {
                continue;
            }
            let value = value.replace("{V}", plain);
            for local in [false, true] {
                // By what the trusting inference gives: the first spelling with
                // that, and what caution publishes for it.
                let mut groups = BTreeMap::new();
                for spelling in spellings {
                    let binder = spelling.replace("{N}", "bound");
                    let after = after.replace("{N}", "bound");
                    let text = if local {
                        format!("() =\n    let {binder} = {value}\n    {after}\n")
                    } else {
                        format!(
                            "= 1\nmodule M{{f}} =\n    let {binder} = {value}\n    let after = {after}\n"
                        )
                    };
                    let source = format!("{HEADER}let f0 {}", text.replace("{f}", "0"));
                    let published = answers_after(&source, &format!("{after}\n"));
                    let trusting = with_inference_runs(InferenceRuns::Trusting, || {
                        answers_after(&source, &format!("{after}\n"))
                    });
                    match groups.entry(trusting) {
                        Entry::Vacant(group) => {
                            group.insert((text.clone(), published));
                        }
                        Entry::Occupied(group) => {
                            compared += 1;
                            let (same_as, first) = group.get();
                            if *first != published {
                                failures.push(format!(
                                    "{published:?} for\n{text}but {first:?} for\n{same_as}"
                                ));
                            }
                        }
                    }
                    programs.push(Program {
                        cell: cell(&text, ""),
                        text,
                        must_publish: false,
                        settings: Vec::new(),
                    });
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {compared} differ, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(6)].join("\n")
    );
    let (right, ungraded) = grade_all(&programs);
    assert!(ungraded.is_empty(), "{ungraded:#?}");
    println!(
        "{} programs, {compared} compared, {right:?} right",
        programs.len()
    );
    assert!(compared > programs.len() / 2, "{compared}");
}

/// Here the inside of a lambda would make `p` one type, and code after it makes
/// `p` another. F# skips the lambda, so for F# `p` has the second type. We must
/// not decide from the first type that a later form fits.
#[test]
fn skipped_code_does_not_make_a_later_form_fit() {
    let source = format!(
        "{HEADER}\
         let f p q (b: bool) =\n    \
             let v = both undecided (fun z -> onString p)\n    \
             let w = take p\n    \
             let (x, y) = ((if b then p else (fun z -> \"s\".Length)), q)\n    \
             b\n"
    );
    let inside = |a: &Answer| matches!(a.kind, Kind::Member | Kind::Receiver);
    let (answers, _) = answers(&source);
    let published: Vec<_> = answers.into_iter().filter(inside).collect();
    assert!(published.is_empty(), "{published:?}");
}

/// Check [`FOUND`], [`KEPT`] and the programs here, which each say what they
/// are for.
#[test]
fn answers_in_programs_outside_the_grids_match_fsharp() {
    let programs: Vec<Program> = [(&FOUND[..], false), (&KEPT[..], true)]
        .into_iter()
        .flat_map(|(texts, must_publish)| {
            texts.iter().map(move |&text| Program {
                text: text.to_owned(),
                cell: cell(text, ""),
                must_publish,
                settings: Vec::new(),
            })
        })
        .collect();
    let (_, ungraded) = grade_all(&programs);
    assert!(ungraded.is_empty(), "{ungraded:#?}");
}
