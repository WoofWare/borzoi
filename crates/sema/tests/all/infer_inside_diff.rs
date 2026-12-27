//! What inference publishes from inside a form FCS may not check the inside
//! of, against FCS: every kind of answer, types, binders, member resolutions
//! and receivers.
//!
//! FCS relates a few forms to the type expected of them before it checks their
//! parts: a lambda, an applied union case, a tuple, an `if` without an `else`
//! and a `while`. Where the relation fails it reports the form and checks
//! nothing inside it, so it has no type, no binder and no member there.
//! Inference often does not know the expected type (once the faithful prefix
//! has ended, or where a value it does not type fixed it), and then it cannot
//! tell which FCS did, so it must say nothing of what is inside.
//!
//! # The grid
//!
//! One function per cell of [`PLACES`] (what is expected, and how inference
//! comes to know it or not) × [`FORMS`] × [`INSIDES`] × whether the prefix has
//! ended before the function's body reaches it. A second crosses the
//! parameters of a lambda with the functions that take one ([`lambdas`]), a
//! third the patterns that guard an expression with where they stand
//! ([`guarded`]), and a fourth the forms with what encloses them
//! ([`enclosed`]).
//!
//! Not in it are a case applied to the wrong number of fields or to a field
//! given by name, in which FCS checks nothing whatever is expected (#2084), and
//! a form met with a type variable its function declares, which inference still
//! lets it fix.
//!
//! The ordinary suite runs the part of each in which any two settings that meet
//! still do ([`covering`]). The whole of each is an ignored sweep, held to the
//! same.
//!
//! # What is asserted
//!
//! - **Certain implies exact, for every kind of answer** ([`answers`]): a type,
//!   a binder, a member resolution or a receiver where FCS has nothing is a
//!   wrong answer.
//! - **Must publish.** Where the place expects nothing, or a type that fits the
//!   form ([`Form::fits`]), each member access inside is resolved and its
//!   receiver recorded, before the prefix ends and after; but in the second
//!   branch of a statement only before, since once the prefix has ended
//!   inference does not know what the first fixes. Without it, saying nothing
//!   anywhere would pass.

use std::collections::HashSet;

use borzoi_oracle_harness::covering::covering;
use borzoi_oracle_harness::par_map::par_map;

use crate::common::infer_answers::{Kind, answers};

/// What the cells use. Inference does not type an `undecided` value.
const HEADER: &str = "module Inside\n\
                      let mono (c: bool) = 1\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let onString (f: string -> int) = f \"s\"\n\
                      let comparable (x: System.IComparable) = 1\n\
                      type D = A of int | B\n\
                      type E = C of int\n\
                      type F = Two of obj * int\n\
                      type G<'a> = Sole of 'a\n\
                      type R = { X: int }\n\
                      exception Failed of int\n\
                      exception FailedTwice of int * int\n\
                      let undecided = List.head [ 1 ]\n\
                      let undecidedFun = List.head [ mono ]\n\
                      let undecidedCase = List.head [ B ]\n\
                      let undecidedPart = (undecided, 1)\n";

/// The type a place expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expects {
    /// None: the form's own.
    Nothing,
    /// One FCS has just made, as for a statement, which anything fits.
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
    /// Any that satisfies a constraint, which a tuple does where its elements
    /// do, and no other form is known to.
    Constrained,
    /// Another, or one inference does not know.
    Other,
    /// Of a form alone: FCS checks nothing inside it, whatever is expected.
    Never,
}

/// Where a form stands, `{F}`, and what is expected of it there.
const PLACES: [(&str, Expects); 62] = [
    ("let v = {F}", Expects::Nothing),
    ("let v = ({F}, 1)", Expects::Nothing),
    ("let v = (if b then 1 else {F})", Expects::Other),
    ("let v = (if b then \"q\" else {F})", Expects::Other),
    ("let v = (if b then box 1 else {F})", Expects::Other),
    ("let v = (if b then mono else {F})", Expects::Function),
    ("let v = (if b then B else {F})", Expects::Case),
    ("let v = (if b then (1, 2) else {F})", Expects::Pair),
    // Not an `if`: one with no `else` at its end is declined whole.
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
    // Where FCS knows a type that inference does not pass on (`KnownAt`).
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
    // A pattern's own type, where a node and a binder are recorded.
    ("let ((m, n), o) = ({F}, 1)", Expects::Pair),
    ("let ((), n) = ({F}, 1)", Expects::Other),
    ("let v = (if b then [ 1 ] else {F})", Expects::Other),
    ("let v = mono ({F})", Expects::Other),
    ("let v = comparable ({F})", Expects::Other),
    ("let v = \"s\".IndexOf({F})", Expects::Fresh),
    ("let v = 1 + {F}", Expects::Other),
    // A type variable that carries a constraint: `equality`, `comparison`, or
    // the member a conversion calls.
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
];

/// A form, `{I}` standing for what is inside.
struct Form {
    text: &'static str,
    /// The expected type it fits, besides none.
    fits: Expects,
}

const fn form(text: &'static str, fits: Expects) -> Form {
    Form { text, fits }
}

const FORMS: [Form; 32] = [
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
    // An equality, and not a field given by name.
    form("Some ({I} = 1)", Expects::Option),
    // A function of the case's fields, whatever is expected of it.
    form("(A) ({I})", Expects::Other),
    // Constructors of two fields, of a type variable, and an exception's.
    form("Two ({I}, 1)", Expects::Other),
    form("Sole ({I})", Expects::Other),
    form("Failed ({I})", Expects::Never),
    form("FailedTwice ({I}, 1)", Expects::Never),
    form("(Failed ({I}) 1)", Expects::Never),
    form("(1, {I})", Expects::Pair),
    form("({I}, 1, 2)", Expects::Other),
    form("(1, (fun z -> {I}))", Expects::Other),
    form("(1, A ({I}))", Expects::Other),
    form("(if c then ignore ({I}))", Expects::Unit),
    form("(while c do ignore ({I}))", Expects::Unit),
    // A lambda whose domain is known, and whose parameter may not fit it.
    form("onString (fun z -> {I})", Expects::Other),
    form("onString (fun (z: int) -> {I})", Expects::Never),
    form("onString (fun (y, z) -> {I})", Expects::Never),
    form("(\"s\" |> (fun z -> {I}))", Expects::Other),
    form(
        "(let (w: string, x) = ((fun z -> {I}), 1) in 2)",
        Expects::Never,
    ),
    // Forms whose parts FCS checks whatever is expected.
    form("(let w = {I} in 2)", Expects::Other),
    form("({I}; 2)", Expects::Other),
    form("mono ({I})", Expects::Other),
    form("\"q\".PadLeft({I})", Expects::Other),
];

impl Form {
    /// Whether what is inside must be published where `expects` is expected.
    ///
    /// An `if` without an `else` and a `while` are not typed where nothing is
    /// expected of them.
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

/// What is inside, holding one member access: `"s".Length`, on its own or on a
/// local. No other [`ACCESS`] stands in any grid, so each is one of these.
const INSIDES: [&str; 2] = ["\"s\".Length", "(let k = \"s\" in k.Length)"];
const ACCESS: &str = ".Length";

/// What comes first: nothing, or a construct inference does not model, which
/// ends the faithful prefix; the last fixes `q` to `bool -> int`, unseen.
const BEFORE: [&str; 3] = ["", "    let k0 = [ 1 ]\n", "    let k0 = [ q; mono ]\n"];

/// One function of a grid: its text after its name, `{f}` standing for the name
/// again, whether each [`ACCESS`] inside must be published, and its settings,
/// one for each dimension.
struct Program {
    text: String,
    must_publish: bool,
    settings: Vec<usize>,
}

/// Whether the grid leaves the form out there: a conversion of a lambda. FCS
/// may give no typed tree at all for a file holding several.
fn ungraded(place: &str, form: &str) -> bool {
    ["int (", "float (", "byte ("]
        .iter()
        .any(|conversion| place.contains(conversion))
        && form.starts_with("(fun ")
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
                    // A lambda is not walked as a method's argument (#836).
                    // Where a form is a statement's second branch, its first
                    // fixes what is expected by a decision, and so does an `if`
                    // with no `else` before its branch.
                    let known = before.is_empty()
                        || place.starts_with("let") && expects != Expects::Constrained
                        || expects == Expects::Fresh;
                    programs.push(Program {
                        text: format!("p q (b: bool) (c: bool) =\n{before}    {body}\n    b\n"),
                        must_publish: known
                            && form.must_publish(expects)
                            && !(place.contains("IndexOf") && form.text.starts_with("(fun ")),
                        // What a place expects of a form is known only while
                        // the prefix is whole, so that goes with the form.
                        settings: vec![h, i, 2 * j + usize::from(h > 0), k],
                    });
                }
            }
        }
    }
    programs
}

/// Programs with more than one form, or whose answer from inside is a type
/// outside it: `p`, which an argument check inside would fix.
const FOUND: [&str; 11] = [
    "(b: bool) =\n    let x = if b then box 1 else A 1\n    if b then 1 else A \"s\".Length\n",
    "(b: bool) =\n    (if b then 1 else (1, 2))\n    (if b then 1 else fun x -> \"s\".Length)\n    b\n",
    "p =\n    let v = both undecided (fun z -> mono p)\n    p\n",
    "p =\n    let v = both undecided (A (mono p))\n    p\n",
    "p (b: bool) =\n    (if b then undecided else (1, mono p))\n    p\n",
    // A lambda whose type FCS knows from where it stands, and inference does
    // not say (`KnownAt`): inside are a call FCS does not come to (#2139), and
    // one whose overload it does not choose (#2230).
    "x = let (v: string -> int) = (fun s -> x.Foo(s.Length)) in 1\n",
    ": int * int -> string -> int = fun (a, b) -> fun s -> s.PadLeft(1, 'x')\n",
    "x : int * int -> string -> int = fun (a, b) -> fun s -> x.Foo(s.Length)\n",
    "x (c: bool) : string -> int =\n    match c with true -> [ 1 ] | false -> (fun s -> x.Foo(s.Length))\n",
    // A case that meets a type known not to be its union, part of which is
    // not known: whether the two relate is not decided.
    "(b: bool) = if b then undecidedPart else A \"s\".Length\n",
    "p (b: bool) =\n    let v = (if b then undecidedPart else A (mono p))\n    p\n",
];

/// Programs whose every [`ACCESS`] must be published though the prefix has ended
/// before it, since FCS has just made the type the form around it meets: an
/// element's of a tuple that meets one of another length, and what is left of a
/// statement's for a lambda's body.
const KEPT: [&str; 2] = [
    "(b: bool) =\n    let k = [ 1 ]\n    let v = (if b then (1, 2) else (A (\"s\".Length), 1, 2))\n    b\n",
    "(b: bool) =\n    let k = [ 1 ]\n    (fun (y, z) -> (1, \"s\".Length))\n    b\n",
];

/// Functions that take one, most using a type variable more than once in its
/// type, with the way a lambda for each writes its parameters.
const TAKERS: [(&str, Params); 14] = [
    ("two", Params::Tupled),
    ("three", Params::Curried),
    ("four", Params::One),
    // The lambda's second parameter is part of what its first fixes.
    ("four", Params::Curried),
    ("five", Params::Tupled),
    ("six", Params::Nested),
    ("seven", Params::Tupled),
    ("eight", Params::Tupled),
    ("nine", Params::Curried),
    ("List.distinctBy", Params::One),
    ("List.fold", Params::Curried),
    ("Map.map", Params::Curried),
    // A domain that must satisfy `equality`.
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

/// A parameter's pattern, its names starting with `{N}`. The first two fix
/// nothing.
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

/// Every pair of patterns in the parameters of a lambda for each of
/// [`TAKERS`].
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
                    // Two patterns that fix nothing, or one that does on a
                    // variable of its own, fit every one of the first eight.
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
                        must_publish: k == 0 && fits && !taker.contains(['.', ' ']),
                        // Whether two patterns share a variable takes both of
                        // them and the taker, so two of those are one setting.
                        settings: vec![t * PARAMS.len() + i, j, k],
                    });
                }
            }
        }
    }
    programs
}

/// What a form stands inside, `{F}`: every kind of expression that has another
/// in it, those inference walks and those it declines, and with each of the
/// former something FCS gives up on beside the form or around it.
///
/// Not here is a call of a method that does not exist: FCS does not come to its
/// arguments, and inference walks them. Nor, where another type is expected, one
/// of an overload that is not the first of its name ([`REJECTED_OVERLOAD`]).
const ENCLOSURES: [&str; 62] = [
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

/// FCS relates a call's result before it chooses an overload, so where that
/// fails it has chosen none, and its use names the first there is. Inference
/// takes the only one of two arguments.
const REJECTED_OVERLOAD: (&str, &str) = ("\"s\".PadLeft(undefined, {F})", "(if b then 1 else {E})");

/// Forms, `{I}` standing for what is inside, each with a type that fits it and
/// one that does not.
const ENCLOSED: [(&str, &str, &str); 6] = [
    ("(fun z -> {I})", "mono", "1"),
    ("(1, {I})", "(1, 2)", "undecidedFun"),
    ("(if c then ignore ({I}))", "()", "1"),
    ("(while c do ignore ({I}))", "()", "1"),
    ("A ({I})", "B", "1"),
    ("mono ({I})", "1", "\"q\""),
];

/// Where an [`ENCLOSURES`] stands, `{E}`.
const AROUND: [&str; 3] = [
    "let v = {E}",
    "(if b then 1 else {E})",
    "let v = both q ({E})",
];

fn enclosed() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, enclosure) in ENCLOSURES.into_iter().enumerate() {
        for (i, (form, fits, fails)) in ENCLOSED.into_iter().enumerate() {
            // FCS may give no typed tree for a file that adds a lambda.
            if enclosure == "({F} + undefined)" && form.starts_with("(fun ") {
                continue;
            }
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
                        must_publish: false,
                        settings: vec![h, i, j, k],
                    });
                }
            }
        }
    }
    programs
}

/// Patterns that guard what follows them, and whether what they guard must be
/// published: it is for one FCS gets past, whatever it is matched with.
///
/// `()` is not among them: in the parentheses each stands in it is `(())`, for
/// which FCS checks a lambda's body and keeps no node of it.
const PATTERNS: [(&str, bool); 47] = [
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
    ("null", true),
    // What FCS drops the whole construct for.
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
    // And others inference does not tell from those.
    ("(y, z) as (w, x)", false),
    ("z & w", false),
    ("[ (z: int) ]", false),
];

/// Where a pattern stands, `{P}`, and what it guards, `{I}`.
const GUARDS: [&str; 9] = [
    "q (b: bool) = (fun ({P}) -> {I})",
    "q (b: bool) = (fun x ({P}) -> {I})",
    "q (b: bool) =\n    let v = (fun ({P}) -> {I}) q\n    b",
    "q (b: bool) =\n    let v = [ (fun ({P}) -> {I}) ]\n    b",
    "q (b: bool) =\n    let ({P}) = q\n    {I}",
    "q (b: bool) =\n    let v = (let ({P}) = {I} in 1)\n    b",
    "({P}) = {I}",
    "(b: bool) ({P}) = {I}",
    "({P}) : int = {I}",
];

fn guarded() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, (pattern, passed)) in PATTERNS.into_iter().enumerate() {
        for (i, guard) in GUARDS.into_iter().enumerate() {
            // FCS fails on the file, not only the function, for a parameter
            // annotated twice.
            if i >= 6 && pattern == "((z: int): string)" {
                continue;
            }
            for (k, inside) in INSIDES.into_iter().enumerate() {
                programs.push(Program {
                    text: guard.replace("{P}", pattern).replace("{I}", inside) + "\n",
                    // A list is not walked, nor what a pattern inference does
                    // not read is bound to.
                    must_publish: passed && i != 3 && i != 5,
                    settings: vec![h, i, k],
                });
            }
        }
    }
    programs
}

/// How the head of a function that is used after it starts: the type variable
/// it declares, and its first parameter.
const HEADS: [&str; 6] = [
    "x",
    "(x: int)",
    "(x: 'T)",
    "<'T> (x: 'T)",
    "<'T when 'T : equality> (x: 'T)",
    "<'T, 'U> (x: 'T)",
];

/// The type the function is annotated with, and its body.
const BODIES: [(&str, &str); 4] = [("", "1"), ("", "x"), (": int", "1"), (": string", "\"s\"")];

/// Uses of a function `{f}` of two parameters after it, each with whether what
/// is inside must be published where FCS gets past the function's patterns.
const USES: [(&str, bool); 14] = [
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
    ("let v{f} y = (y, {f})", false),
    ("let v{f} = {f}", false),
    (
        "let v{f} (b: bool) =\n    {f} 1 undecided\n    A (\"s\".Length)",
        false,
    ),
];

/// The function whose second parameter each of [`PATTERNS`] is, used after it.
/// What inference records of a function it declines shows only there.
fn used() -> Vec<Program> {
    let mut programs = Vec::new();
    for (h, head) in HEADS.into_iter().enumerate() {
        for (i, (pattern, passed)) in PATTERNS.into_iter().enumerate() {
            if pattern == "((z: int): string)" {
                continue;
            }
            for (j, (annotation, body)) in BODIES.into_iter().enumerate() {
                for (k, (after, inside)) in USES.into_iter().enumerate() {
                    // FCS relates the pattern's type to the string there
                    // first, and where that fails it chooses no overload.
                    if passed && after.contains("PadLeft") {
                        continue;
                    }
                    programs.push(Program {
                        text: format!("{head} ({pattern}) {annotation} = {body}\n{after}\n"),
                        // Inference reads some of those patterns no further, and
                        // then does not say that a declared variable stays free.
                        must_publish: passed && inside && !head.starts_with('<'),
                        settings: vec![h, i, j, k],
                    });
                }
            }
        }
    }
    programs
}

/// How many functions a file holds.
const PER_FILE: usize = 200;

/// Grade `programs`, one file of them: what is wrong, and how many answers of
/// each kind were right.
fn grade(programs: &[Program]) -> (Vec<String>, [usize; 4]) {
    let mut source = format!("{HEADER}{TAKERS_HEADER}");
    let mut starts = Vec::with_capacity(programs.len());
    let mut texts = Vec::with_capacity(programs.len());
    for (i, program) in programs.iter().enumerate() {
        starts.push(source.len());
        let name = format!("f{i}");
        let text = program.text.replace("{f}", &name);
        source.push_str(&format!("let {name} {text}"));
        texts.push(text);
    }
    let program_at = |at: usize| starts.partition_point(|&s| s <= at).checked_sub(1);
    let mut failures = Vec::new();
    let mut right = [0; 4];
    // Where a `Length` is published as `String.Length`, and where the dot
    // before one as having a string before it.
    let mut published = [HashSet::new(), HashSet::new()];
    for answer in answers(&source).0 {
        let program = program_at(answer.at.0);
        match &answer.wrong {
            // What the header holds says nothing of the grid.
            None => right[answer.kind as usize] += usize::from(program.is_some()),
            Some(theirs) => failures.push(format!(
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
    (failures, right)
}

/// Grade `programs` in files of [`PER_FILE`], and return how many answers of
/// each kind were right.
fn grade_all(programs: &[Program]) -> [usize; 4] {
    let files: Vec<&[Program]> = programs.chunks(PER_FILE).collect();
    let mut failures = Vec::new();
    let mut right = [0; 4];
    for (failed, ok) in par_map(files.len(), |i| grade(files[i])) {
        failures.extend(failed);
        for (total, file) in right.iter_mut().zip(ok) {
            *total += file;
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(12)].join("\n")
    );
    right
}

/// What makes a grid.
type Grid = fn() -> Vec<Program>;

/// Each grid by name, and what it asserts.
///
/// - `places`: the forms by where they stand.
/// - `lambdas`: a lambda's parameters fit the type expected of it only
///   together, as a type variable in two places is one type.
/// - `guarded`: FCS drops a lambda, a `let` or a function whole for some
///   patterns, and goes on past others that are no less wrong.
/// - `enclosed`: whatever a form stands inside, what is published from inside
///   it is what FCS has there, also where FCS gives up on something around it.
/// - `used`: a function whose parameter FCS may reject it for, by its later
///   uses.
const GRIDS: [(&str, Grid); 5] = [
    ("places", grid),
    ("lambdas", lambdas),
    ("guarded", guarded),
    ("enclosed", enclosed),
    ("used", used),
];

/// Hold what `part` keeps of each of [`GRIDS`] to FCS.
fn grade_grids(part: impl Fn(Vec<Program>) -> Vec<Program>) {
    for (name, grid) in GRIDS {
        let programs = part(grid());
        let right = grade_all(&programs);
        println!(
            "{name}: {} programs; right types, binders, members and receivers: {right:?}",
            programs.len()
        );
        assert!(right.iter().all(|&n| n > 0), "{name}: {right:?}");
    }
}

#[test]
fn nothing_is_published_from_inside_a_form_fcs_may_not_check() {
    grade_grids(|programs| {
        let settings: Vec<_> = programs.iter().map(|p| p.settings.clone()).collect();
        let chosen = covering(&settings);
        let mut programs: Vec<_> = programs.into_iter().map(Some).collect();
        chosen
            .into_iter()
            .map(|i| programs[i].take().expect("chosen once"))
            .collect()
    });
}

#[test]
#[ignore = "asks FCS about every program of the grids; run with --ignored under nix develop"]
fn nothing_is_published_from_inside_a_form_fcs_may_not_check_over_the_whole_grids() {
    grade_grids(|programs| programs);
}

/// An active pattern's case, applied, is related to the pattern's result as a
/// union case is to its union.
#[test]
fn nothing_is_published_from_inside_an_active_pattern_case() {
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
        let wrong: Vec<_> = answers.iter().filter(|a| a.wrong.is_some()).collect();
        assert!(wrong.is_empty(), "{wrong:?} in\n{source}");
    }
}

/// Programs of their own, each beside what it is here for.
#[test]
fn the_programs_found_apart_from_the_grids_agree() {
    let programs: Vec<Program> = [(&FOUND[..], false), (&KEPT[..], true)]
        .into_iter()
        .flat_map(|(texts, must_publish)| {
            texts.iter().map(move |&text| Program {
                text: text.to_owned(),
                must_publish,
                settings: Vec::new(),
            })
        })
        .collect();
    grade_all(&programs);
}
