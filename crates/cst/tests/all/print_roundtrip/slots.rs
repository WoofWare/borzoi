//! Types of abstract slots alone: what F# makes of the type, what it compiles
//! each slot to, and how a slot and its parameters are written.
//!
//! A cell of every table here is an F# text, which FCS and our parser must
//! read alike, and which the lowering turns into a tree or refuses. Six
//! things are held.
//!
//! * **What a slot is** ([`SIGNATURES`]). F# compiles a slot by its accessors and by how
//!   its type groups its arguments, which only parentheses say, and no diagnostic tells
//!   the groupings apart. Each signature lowers to the groups written beside
//!   it, and FCS compiles it, and its printing, to the method or property
//!   written beside it.
//! * **How its type is spelled** ([`type_spellings`]). Every type of the small
//!   ones, with parentheses at any of its positions, has a printing that checks
//!   as it does.
//! * **What it is written with** ([`SLOT`]). Every slot one or two spellings
//!   away from a plain one, over what F#'s grammar admits in each part of it, is
//!   kept whole or declined for what it holds ([`super::head`]).
//! * **What its parameters are written with** ([`PARAMETER`]). The same of a
//!   parameter: its name, its `?`, its attributes and its type, over what stands
//!   before and after it.
//! * **What no slot's parameters may be** ([`REFUSED`]). What F# refuses of them
//!   at every version, whatever a name in the text is, the tree refuses.
//! * **What the type is** ([`TYPES`]). Whole definitions, where one may stand
//!   and with the attributes and names that change what F# makes of it, print as
//!   programs that check as they do.

use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AbstractSlot, FileContents, ImplFile, ModuleDecl, SlotSignature, TypeRepr,
};
use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_standalone_errors;
use super::check_level::{Check, SourceKind, check, compare};
use super::head::Reading::{Declined, Kept};
use super::head::{Part, Reading, hold, printings_check};
use super::lower::lower_file_strict;
use super::members::{all_check, clean, compiled, printing_checks_as, reading, report, tree_of};
use crate::common::par_map;

/// A slot's type as spelled, how many arguments each of its groups has, and
/// what F# compiles `abstract M : …` to with it: a property (`P:`) or a method
/// (`M:`), and the types of its arguments, with `|` between groups. A property has one
/// group, its index, or none. The last argument of its setter is the value.
const SIGNATURES: &[(&str, &[usize], &str)] = &[
    ("int", &[], "P:M"),
    ("(int)", &[], "P:M"),
    ("unit", &[], "P:M"),
    ("int * string", &[], "P:M"),
    ("(int -> int)", &[], "P:M"),
    ("((int -> int))", &[], "P:M"),
    ("(unit -> int)", &[], "P:M"),
    ("(int -> int) list", &[], "P:M"),
    ("unit -> int", &[1], "M:M"),
    ("(unit) -> int", &[1], "M:M"),
    ("unit -> unit", &[1], "M:M"),
    ("int -> int", &[1], "M:M(int)"),
    ("(int) -> (int)", &[1], "M:M(int)"),
    ("int -> int * string", &[1], "M:M(int)"),
    ("int -> (int * string)", &[1], "M:M(int)"),
    (
        "int list -> int",
        &[1],
        "M:M(Microsoft.FSharp.Collections.FSharpList<int>)",
    ),
    ("(int -> string) -> int", &[1], "M:M(int->string)"),
    ("int * string -> int", &[2], "M:M(int,string)"),
    ("(int) * (string) -> int", &[2], "M:M(int,string)"),
    ("(int * string) -> int", &[1], "M:M((int*string))"),
    ("((int * string)) -> int", &[1], "M:M((int*string))"),
    ("((int) * (string)) -> int", &[1], "M:M((int*string))"),
    ("unit * int -> int", &[2], "M:M(unit,int)"),
    ("(unit * int) -> int", &[1], "M:M((unit*int))"),
    ("int * (string * int) -> int", &[2], "M:M(int,(string*int))"),
    ("(int * string) * int -> int", &[2], "M:M((int*string),int)"),
    ("int * string * int -> int", &[3], "M:M(int,string,int)"),
    ("(int * string * int) -> int", &[1], "M:M((int*string*int))"),
    ("int -> string -> int", &[1, 1], "M:M(int|string)"),
    ("int -> (string -> int)", &[1], "M:M(int)"),
    ("(int -> string -> int)", &[], "P:M"),
    ("unit -> int -> int", &[1, 1], "M:M(unit|int)"),
    ("int -> unit -> int", &[1, 1], "M:M(int|unit)"),
    ("unit -> unit -> int", &[1, 1], "M:M(unit|unit)"),
    ("int * string -> int -> int", &[2, 1], "M:M(int,string|int)"),
    ("int -> string * int -> int", &[1, 2], "M:M(int|string,int)"),
    (
        "int -> (string * int) -> int",
        &[1, 1],
        "M:M(int|(string*int))",
    ),
    ("int * string -> (int -> int)", &[2], "M:M(int,string)"),
    ("a : int -> int", &[1], "M:M(int)"),
    ("a : int * string -> int", &[2], "M:M(int,string)"),
    ("int * b : string -> int", &[2], "M:M(int,string)"),
    ("a : (int * string) -> int", &[1], "M:M((int*string))"),
    ("a : (int -> string) -> int", &[1], "M:M(int->string)"),
    ("a : int -> b : string -> int", &[1, 1], "M:M(int|string)"),
    ("a : unit -> int", &[1], "M:M"),
    (
        "?a : int -> int",
        &[1],
        "M:M(Microsoft.FSharp.Core.FSharpOption<int>)",
    ),
    (
        "?a : (int * string) -> int",
        &[1],
        "M:M((Microsoft.FSharp.Core.FSharpOption<int*string>))",
    ),
    ("?a : unit -> int", &[1], "M:M"),
    ("int with get", &[], "P:M"),
    ("int with set", &[], "P:M(int)"),
    ("int with get, set", &[], "P:M; P:M(int)"),
    ("int with set, get", &[], "P:M; P:M(int)"),
    ("(int -> int) with get, set", &[], "P:M; P:M(int->int)"),
    ("int * string with get, set", &[], "P:M; P:M((int*string))"),
    ("unit with get", &[], "P:M"),
    ("unit -> int with get", &[1], "P:M"),
    ("unit -> int with set", &[1], "P:M(unit,int)"),
    ("int -> int with get", &[1], "P:M(int)"),
    ("int -> int with set", &[1], "P:M(int,int)"),
    ("int -> int with get, set", &[1], "P:M(int); P:M(int,int)"),
    ("int -> unit with get, set", &[1], "P:M(int); P:M(int,unit)"),
    (
        "int -> (int -> int) with get, set",
        &[1],
        "P:M(int); P:M(int,int->int)",
    ),
    (
        "int * string -> int with get, set",
        &[2],
        "P:M(int,string); P:M(int,string,int)",
    ),
    (
        "(int * string) -> int with get, set",
        &[1],
        "P:M((int*string)); P:M((int*string),int)",
    ),
    (
        "a : int * b : string -> int with get, set",
        &[2],
        "P:M(int,string); P:M(int,string,int)",
    ),
    (
        "a : int * ?b : string -> int with get, set",
        &[2],
        "P:M(int,Microsoft.FSharp.Core.FSharpOption<string>); P:M(int,Microsoft.FSharp.Core.FSharpOption<string>,int)",
    ),
];

/// A type of one slot, to which a text's is added.
const HOST: &str = "type T =\n    abstract Z : int\n";

fn signature_text(signature: &str) -> String {
    format!("{HOST}    abstract M : {signature}\n")
}

/// The slots of `tree`'s one type.
fn slots_of<V: Version>(tree: &ImplFile<V>) -> &[AbstractSlot<V>] {
    let FileContents::AnonModule(decls) = &tree.contents else {
        panic!("a header: {tree:?}")
    };
    let [ModuleDecl::Types(defs)] = decls.decls() else {
        panic!("not one type: {tree:?}")
    };
    let [def] = defs.as_slice() else {
        panic!("not one type: {tree:?}")
    };
    let TypeRepr::Slots(slots) = def.repr() else {
        panic!("not a type of slots: {tree:?}")
    };
    slots.as_slice()
}

/// Each signature compiles as [`SIGNATURES`] says, and so does its printing,
/// which checks as the text does in every other currency too.
#[test]
fn a_slot_compiles_as_its_arguments_are_grouped() {
    let host = clean(HOST);
    let failures = par_map(SIGNATURES.len(), |i| {
        let (signature, _, wanted) = SIGNATURES[i];
        let text = signature_text(signature);
        let of_text = clean(&text);
        let found = compiled(&of_text, &host);
        if found != wanted {
            return Some(format!("compiles to {found}, not {wanted}:\n{text}"));
        }
        printing_checks_as(&text, &of_text).err()
    });
    report(failures.into_iter().flatten().collect());
}

// ---- how a slot's type is spelled ----

/// Every spelling of a slot's type in the small: a leaf, a pair or a function
/// over leaves, or either with one of those on one side, with and without
/// parentheses at every position.
fn type_spellings() -> Vec<String> {
    /// `texts` with no parentheses of their own, and with one pair.
    fn either(texts: &[String]) -> Vec<String> {
        let paren = texts.iter().map(|t| format!("({t})"));
        texts.iter().cloned().chain(paren).collect()
    }
    fn nodes(left: &[String], right: &[String]) -> Vec<String> {
        left.iter()
            .flat_map(|l| {
                right
                    .iter()
                    .flat_map(move |r| [format!("{l} * {r}"), format!("{l} -> {r}")])
            })
            .collect()
    }
    let leaves = either(&["int", "unit", "'a"].map(str::to_owned));
    let small = either(&nodes(&leaves, &leaves));
    let one = either(&["int".to_owned()]);
    let mut all = leaves;
    all.extend(either(&nodes(&small, &one)));
    all.extend(either(&nodes(&one, &small)));
    all.extend(small);
    all.sort();
    all.dedup();
    all
}

/// A type for each of `slots`, which is its one slot.
fn types_of(slots: &[&String]) -> String {
    slots
        .iter()
        .enumerate()
        .map(|(i, slot)| format!("type T{i} =\n    {slot}\n"))
        .collect()
}

/// Each type FCS accepts of a slot prints as one that checks as it does. It
/// refuses only a property that uses a type variable.
#[test]
fn a_slots_type_checks_as_its_printing() {
    let slots: Vec<String> = type_spellings()
        .iter()
        .map(|ty| format!("abstract M : {ty}"))
        .collect();
    let accepted = par_map(slots.len(), |i| {
        match check(&types_of(&[&slots[i]]), SourceKind::File) {
            Check::Clean(_) => true,
            Check::Rejected(codes) => {
                assert!(codes.iter().eq([&39]), "{codes:?}: {}", slots[i]);
                false
            }
        }
    });
    let accepted: Vec<&String> = slots
        .iter()
        .zip(accepted)
        .filter_map(|(slot, accepted)| accepted.then_some(slot))
        .collect();
    assert!(accepted.len() > slots.len() / 2);
    report(printings_check(&accepted, types_of));
}

// ---- how a slot is written ----

/// The parts of a slot in the order they are written: those of FCS's grammar
/// (`classDefnMember`'s `abstractMemberFlags`, `pars.fsy`), with every
/// construct each admits in the small but `inline`, which F# refuses of every
/// slot.
const SLOT: [Part; 6] = {
    const NOT_AN_IDENTIFIER: Reading = Declined("name: not an identifier");
    const OPERATOR: Reading = Declined("abstract slot: named by an operator");
    const STATIC: Reading = Declined("abstract slot: static");
    const TYPARS: Reading = Declined("abstract slot: type parameters");
    const TARGET: Reading = Declined("attribute target");
    const RESULT: Reading = Declined("abstract slot: named or attributed result");
    const CONSTRAINTS: Reading = Declined("abstract slot: constraints");
    [
        &[
            ("", Kept),
            ("[<System.Obsolete>] ", Kept),
            ("[<System.Obsolete>]\n    ", Kept),
            (
                "[<System.Obsolete(\"a\"); System.CLSCompliant false>] ",
                Kept,
            ),
            ("[<System.Obsolete>] [<System.CLSCompliant(false)>] ", Kept),
            ("[<CLIEvent>] ", Kept),
            ("[<method: System.Obsolete>] ", TARGET),
        ],
        &[
            ("abstract ", Kept),
            ("abstract member ", Kept),
            ("static abstract ", STATIC),
            ("static abstract member ", STATIC),
        ],
        &[
            ("M", Kept),
            ("``M``", Kept),
            ("``a b``", Kept),
            ("``type``", Kept),
            ("Item", Kept),
            ("op_Addition", Kept),
            ("``_``", NOT_AN_IDENTIFIER),
            ("``+``", OPERATOR),
            ("(+)", OPERATOR),
            ("( * )", OPERATOR),
        ],
        &[
            ("", Kept),
            ("< >", TYPARS),
            ("< .. >", TYPARS),
            ("<'a>", TYPARS),
            ("<'a, .. >", TYPARS),
            ("<'a when 'a : equality>", TYPARS),
        ],
        &[
            (" : int -> int", Kept),
            (" : int", Kept),
            (" : IEvent<int>", Kept),
            (" : _ -> int", Kept),
            (" : 'a -> 'a", Kept),
            (" : int * 'a -> int -> int[]", Kept),
            (" : int -> (int -> int)", Kept),
            (" : (int * int) -> (int * int)", Kept),
            (" : a: int -> int", Kept),
            (" : a: int * b: int -> int", Kept),
            (" : ?a: int -> int", Kept),
            (" : [<System.ParamArray>] a: int[] -> int", Kept),
            (" : [<System.Diagnostics.CodeAnalysis.NotNull>] int", RESULT),
            (
                " : int -> [<System.Diagnostics.CodeAnalysis.NotNull>] int",
                RESULT,
            ),
            (" : 'a -> int when 'a : equality", CONSTRAINTS),
            (" : #seq<int> -> int", Declined("type: other")),
            (" : struct (int * int) -> int", Declined("type: other")),
        ],
        &[
            ("", Kept),
            (" with get", Kept),
            (" with set", Kept),
            (" with get, set", Kept),
            (" with set, get", Kept),
        ],
    ]
};

/// Every slot one or two spellings of [`SLOT`] away from a plain one is kept
/// whole or declined for what it holds ([`hold`]).
#[test]
fn a_slot_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&SLOT, types_of);
}

// ---- how a parameter is written ----

/// The parts of a parameter in the order they are written, those of FCS's
/// grammar (`topAppType`, `pars.fsy`), after the parameters before it and
/// before the ones after it.
const PARAMETER: [Part; 5] = {
    const RESULT: Reading = Declined("abstract slot: named or attributed result");
    [
        &[
            ("", Kept),
            ("int * ", Kept),
            ("b : int * ", Kept),
            ("?b : int * ", Kept),
            (
                "[<System.Diagnostics.CodeAnalysis.NotNull>] b : string * ",
                Kept,
            ),
            ("b : int * int * ", Kept),
            ("int -> ", Kept),
            ("b : int -> ", Kept),
            ("b : int * int -> ", Kept),
        ],
        &[
            ("", Kept),
            ("[<System.Diagnostics.CodeAnalysis.NotNull>] ", Kept),
            (
                "[<System.Diagnostics.CodeAnalysis.NotNull>]\n        ",
                Kept,
            ),
            (
                "[<System.Diagnostics.CodeAnalysis.NotNull; System.Runtime.InteropServices.In>] ",
                Kept,
            ),
            (
                "[<System.Diagnostics.CodeAnalysis.NotNull>] [<System.Runtime.InteropServices.In>] ",
                Kept,
            ),
            (
                "[<System.Runtime.InteropServices.Optional; System.Runtime.InteropServices.DefaultParameterValue 3>] ",
                Kept,
            ),
            (
                "[<System.Diagnostics.CodeAnalysis.NotNullIfNotNull(\"b\")>] ",
                Kept,
            ),
            (
                "[<System.Diagnostics.CodeAnalysis.NotNullIfNotNull \"b\">] ",
                Kept,
            ),
            ("[<System.ParamArray>] ", Kept),
            ("[<Struct>] ", Kept),
            (
                "[<param: System.Diagnostics.CodeAnalysis.NotNull>] ",
                Declined("attribute target"),
            ),
        ],
        &[
            ("a : ", Kept),
            ("", Kept),
            ("a: ", Kept),
            ("a:", Kept),
            ("``a`` : ", Kept),
            ("``a b`` : ", Kept),
            ("``a.b`` : ", Kept),
            ("``type`` : ", Kept),
            ("``global`` : ", Kept),
            ("op_Addition : ", Kept),
            ("``+`` : ", Declined("name: not an identifier")),
            ("``_`` : ", Declined("name: not an identifier")),
            ("?a : ", Kept),
            ("?a:", Kept),
            ("? a : ", Kept),
            ("?``a`` : ", Kept),
            ("?``type`` : ", Kept),
        ],
        &[
            ("int", Kept),
            ("(int)", Kept),
            ("(int * string)", Kept),
            ("(int -> int)", Kept),
            ("(int -> int) list", Kept),
            ("unit", Kept),
            ("'c", Kept),
            ("_", Kept),
            ("int option", Kept),
            ("int[]", Kept),
            ("System.Collections.Generic.List<int>", Kept),
            ("#seq<int>", Declined("type: other")),
        ],
        &[
            (" -> int", Kept),
            (" * int -> int", Kept),
            (" * c : int -> int", Kept),
            (" * ?c : int -> int", Kept),
            (" -> int -> int", Kept),
            (" -> c : int -> int", Kept),
            (" -> (int -> int)", Kept),
            (" -> int * int", Kept),
            (
                " -> [<System.Diagnostics.CodeAnalysis.NotNull>] string",
                RESULT,
            ),
        ],
    ]
};

/// Every parameter one or two spellings of [`PARAMETER`] away from a plain one
/// is kept whole or declined for what it holds ([`hold`]).
#[test]
fn a_parameter_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&PARAMETER, |params| {
        let slots: Vec<String> = params.iter().map(|p| format!("abstract M : {p}")).collect();
        types_of(&slots.iter().collect::<Vec<_>>())
    });
}

/// A slot's type F# refuses at every version for its parameters, F#'s number
/// for it, and what the lowering, whose tree refuses it, says.
const REFUSED: &[(&str, i32, &str)] = &[
    ("a : int * a : int -> int", 3550, NAMED_TWICE),
    ("a : int * ?a : string -> int", 3550, NAMED_TWICE),
    ("a : int * ``a`` : int -> int", 3550, NAMED_TWICE),
    ("a : int -> a : int -> int", 3550, NAMED_TWICE),
    ("?a : int -> int -> int", 440, OPTIONAL),
    ("int -> ?a : int -> int", 440, OPTIONAL),
    ("int -> int * ?a : int -> int", 440, OPTIONAL),
    ("int -> int -> ?a : int -> int", 440, OPTIONAL),
    (
        "[<System.Obsolete>] int -> int",
        640,
        "abstract slot: attributed parameter with no name",
    ),
    (
        "int -> a : int",
        641,
        "abstract slot: named or attributed result",
    ),
    ("a : int", 641, "abstract slot: named or attributed result"),
    ("int -> int -> int with get", 701, GROUPS),
    ("int -> int -> int with set", 701, GROUPS),
    ("int -> int -> int with get, set", 701, GROUPS),
    ("unit -> int -> int with get", 701, GROUPS),
    ("a : int * a : int -> int with get", 3550, NAMED_TWICE),
    ("a : int * a : int -> int with set", 3550, NAMED_TWICE),
];

const NAMED_TWICE: &str = "abstract slot: a parameter's name twice";
const GROUPS: &str = "abstract slot: a property with groups of parameters";
const OPTIONAL: &str = "abstract slot: an optional parameter among groups";

/// F# at `V` refuses each of [`REFUSED`], and so does the tree.
fn refused_at<V: Version>() {
    let failures = par_map(REFUSED.len(), |i| {
        let (signature, code, why) = REFUSED[i];
        let text = format!("type I =\n    abstract M : {signature}\n");
        let errors = check_standalone_errors(&text, V::LANGUAGE);
        let codes: Vec<i32> = errors.iter().map(|(_, code, _)| *code as i32).collect();
        let lowered = lower_file_strict::<V>(&reading(&text, V::LANGUAGE)).map_err(|why| why.0);
        (!codes.contains(&code) || lowered.as_ref().err() != Some(&why))
            .then(|| format!("{codes:?}, {lowered:?}: {text}"))
    });
    report(failures.into_iter().flatten().collect());
}

// ---- what the type is ----

/// Whole files with a type of slots: wherever one may stand, with each
/// attribute that says what kind of type it is, with overloads and slots that
/// share a name's spelling, and called.
const TYPES: &[&str] = &[
    "type I =\n    abstract M : int -> int\n",
    "type I = abstract M : int -> int\n",
    "type I = abstract M : int -> int\n         abstract N : int\n",
    "type private I =\n    abstract M : int -> int\n",
    "type I<'a> =\n    abstract M : 'a -> 'b\n    abstract P : 'a\n",
    "type I<'a, 'b> =\n    abstract P : int\n",
    "[<Interface>]\ntype I =\n    abstract M : int -> int\n",
    "[<AbstractClass>]\ntype I =\n    abstract M : int -> int\n",
    "[<System.Obsolete; AllowNullLiteral>]\ntype I =\n    abstract M : int -> int\n",
    "type I =\n    abstract M : J -> int\nand J =\n    abstract N : I -> K\nand K =\n    { X : I }\n",
    "module rec M =\n    type I =\n        abstract M : J -> int\n    type J =\n        abstract N : I -> int\n",
    "module M =\n    module N =\n        type I =\n            abstract M : int -> int\n            abstract N : int\n        let x = 1\n    type J =\n        abstract M : N.I -> int\n",
    "namespace A\ntype I =\n    abstract M : int -> int\nnamespace B\ntype I =\n    abstract M : A.I -> int\n",
    "type I =\n    abstract M : unit -> int\n    abstract M : int -> int\n    abstract M : string -> int\n    abstract M : 'a list -> int\n    abstract M : int * int -> int\n    abstract M : (int * int) -> int\n",
    "type I =\n    abstract Item : int -> int\n    abstract P : unit\n    abstract op_Addition : int -> int\n",
    "type I =\n    abstract M : int * string -> int\n    abstract P : int\n    abstract F : (int -> int)\n    abstract G : int -> (int -> int)\nlet f (i : I) = i.M (1, \"\") + i.P + i.F 1 + i.G 1 2\n",
    "type I =\n    abstract M : (int * string) -> int\nlet f (i : I) t = i.M t + i.M (1, \"\") + i.M ((1, \"\"))\n",
    "type I =\n    abstract M : unit -> int\nlet f (i : I) = i.M ()\nlet g (i : I) = i.M\n",
    "type I =\n    abstract M : int * 'a -> 'a\nlet f (i : I) = i.M (1, 2), i.M (1, \"\")\n",
    // Slots a call may name the arguments of, or leave one out of.
    "type I =\n    abstract M : a : int * b : string -> int\nlet f (i : I) = i.M (1, \"\") + i.M (b = \"\", a = 1) + i.M (1, b = \"\")\n",
    "type I =\n    abstract M : a : int * ?b : int -> int\nlet f (i : I) = i.M 1 + i.M (1, 2) + i.M (b = 1, a = 2)\n",
    "type I =\n    abstract M : ?a : (int * string) -> int\nlet f (i : I) t = i.M () + i.M t + i.M ((1, \"\"))\n",
    "type I =\n    abstract M : a : (int * string) -> int\nlet f (i : I) t = i.M t + i.M (1, \"\") + i.M (a = t)\n",
    "type I =\n    abstract M : a : int -> b : int -> int\nlet f (i : I) = i.M 1 2 + i.M (1) (2)\n",
    "type I =\n    abstract M : a : int * [<System.ParamArray>] rest : int[] -> int\nlet f (i : I) = i.M 1 + i.M (1, 2, 3) + i.M (1, [| 2 |])\n",
    "open System.Runtime.InteropServices\ntype I =\n    abstract M : [<Optional; DefaultParameterValue 3>] a : int -> int\nlet f (i : I) = i.M () + i.M 1\n",
    "open System.Runtime.CompilerServices\ntype I =\n    abstract M : a : int * [<CallerMemberName>] ?b : string * [<CallerLineNumber>] ?c : int -> int\nlet f (i : I) = i.M 1 + i.M (1, \"\")\n",
    "type I =\n    abstract M : a : int * ?b : int -> int\n    abstract M : a : string * ?c : int -> int\nlet f (i : I) = i.M 1 + i.M \"\" + i.M (1, b = 2) + i.M (\"\", c = 2)\n",
    // As a RestEase client is written.
    "open System.Diagnostics.CodeAnalysis\ntype IGitea =\n    [<System.Obsolete \"admin/cron\">]\n    abstract AdminCronList : [<NotNullIfNotNull \"page\">] page : int * [<NotNullIfNotNull \"limit\">] limit : int * ?ct : System.Threading.CancellationToken -> int list System.Threading.Tasks.Task\n",
    // Properties that have a setter or an index, implemented and called.
    "type I =\n    abstract P : int with get, set\n    abstract Q : int with set\n    abstract R : string with get\n    abstract S : (int -> int) with get, set\ntype T =\n    { X : int }\n    interface I with\n        member this.P with get () = 1 and set (v) = ignore<int> v\n        member this.Q with set (v) = ignore<int> v\n        member this.R = \"\"\n        member this.S with get () = (fun a -> a) and set (f) = ignore<int> (f 1)\nlet f (i : I) =\n    i.P <- i.P + 1\n    i.Q <- i.S 2\n    i.S <- (fun a -> a + i.R.Length)\n",
    "type I =\n    [<System.Obsolete>]\n    abstract P : int with get, set\n",
    "type I =\n    [<CLIEvent>]\n    abstract E : IEvent<int> with get\n",
    // Implemented, where an optional argument is an option.
    "type I =\n    abstract M : a : int * ?b : int -> int\ntype T =\n    { X : int }\n    interface I with\n        member this.M (a, b) = a + Option.defaultValue 0 b\nlet o = { new I with member this.M (c, d) = c }\n",
];

/// Each of [`TYPES`]' printings checks as the file does.
#[test]
fn a_type_of_slots_checks_as_its_printing() {
    let failures = par_map(TYPES.len(), |i| {
        printing_checks_as(TYPES[i], &clean(TYPES[i])).err()
    });
    report(failures.into_iter().flatten().collect());
}

/// Types of slots, and files that use them in a way that the tree can't hold, such as
/// `i.[1] <- 2`.
const USED: &[(&str, &str)] = &[
    (
        "type I =\n    abstract Item : int -> string with get, set\n    abstract Item : string -> int with get\n    abstract Item : a : int * b : string -> int with get, set\n    abstract Named : key : int -> string with get, set\n",
        "let f (i : I) =\n    i.[1] <- i.[2]\n    i.[1, \"\"] <- i.[\"\"] + i.[3, \"\"]\n    i.Named(1) <- i.Named(2)\n",
    ),
    (
        "type I =\n    abstract Item : (int * string) -> int with get, set\n",
        "let f (i : I) t = i.[t] <- i.[(1, \"\")]\n",
    ),
    (
        "type I<'a> =\n    abstract Value : 'a with get, set\n    abstract Item : int -> 'a with get, set\n",
        "let f (i : I<int>) = i.[2] <- i.[1] + i.Value\n",
    ),
    (
        "type I =\n    abstract Item : a : int * ?b : int -> int with get, set\n",
        "let f (i : I) = i.[1, 2] <- i.[1]\n",
    ),
    (
        "type I =\n    abstract Item : [<System.ParamArray>] keys : int[] -> int with get\n    abstract Item : string -> int with set\n",
        "let f (i : I) = i.[\"\"] <- i.[1, 2] + i.[3]\n",
    ),
];

/// A file that uses a type of slots checks the same with the type's printing.
#[test]
fn a_printed_type_of_slots_is_used_as_the_type_is() {
    let failures = par_map(USED.len(), |i| {
        let (slots, uses) = USED[i];
        let printed = print_impl_file(&tree_of::<DefaultVersion>(slots));
        let of_text = clean(&format!("{slots}{uses}"));
        let of_printing = check(&format!("{printed}{uses}"), SourceKind::File);
        let verdict = compare(&of_text, &of_printing).to_string();
        (verdict != "same").then(|| format!("{verdict}:\n{slots}{uses}--- printed ---\n{printed}"))
    });
    report(failures.into_iter().flatten().collect());
}

/// Names F# refuses beside each other in one type, and types it refuses in a
/// slot, which the tree does not check: each prints as a program F# refuses
/// for the same reason.
#[test]
fn a_type_of_slots_f_sharp_refuses_prints_as_one_it_refuses() {
    let texts = [
        "type I =\n    abstract M : int -> int\n    abstract M : int -> string\n",
        "type I =\n    abstract M : unit -> int\n    abstract M : int\n",
        "type I =\n    abstract M : int * int -> int\n    abstract M : int -> int -> int\n",
        "type I =\n    abstract P : int\n    abstract get_P : unit -> int\n",
        "type I =\n    abstract P : 'a\n",
        "type I =\n    abstract P : unit with set\n",
        "type I =\n    abstract P : unit -> int with get, set\n",
        "type I =\n    abstract P : _\n",
        "type I =\n    [<CompiledName \"N\">]\n    abstract M : int -> int\n",
        "[<Struct>]\ntype I =\n    abstract M : int -> int\n",
        "[<Class>]\ntype I =\n    abstract M : int -> int\n",
        "[<Measure>]\ntype I =\n    abstract M : int -> int\n",
    ];
    let failures = par_map(texts.len(), |i| {
        let printed = print_impl_file(&tree_of::<DefaultVersion>(texts[i]));
        let [of_text, of_printing] =
            [texts[i], &printed].map(|text| match check(text, SourceKind::File) {
                Check::Rejected(codes) => codes,
                Check::Clean(_) => panic!("FCS accepts:\n{text}"),
            });
        (of_text != of_printing).then(|| {
            format!(
                "{of_text:?}, and its printing {of_printing:?}:\n{}--- printed ---\n{printed}",
                texts[i]
            )
        })
    });
    report(failures.into_iter().flatten().collect());
}

/// What FCS's checker reports of `text` at `V`, if anything.
fn errors_at<V: Version>(text: &str) -> Option<String> {
    let errors = check_standalone_errors(text, V::LANGUAGE);
    (!errors.is_empty()).then(|| format!("{errors:?}\n{text}"))
}

/// At `V`, each signature lowers to its groups, and FCS's checker accepts its
/// text and its printing, and each file's; and it refuses each of [`REFUSED`].
fn slots_at<V: Version>() {
    refused_at::<V>();
    let of_signatures = par_map(SIGNATURES.len(), |i| {
        let (signature, groups, _) = SIGNATURES[i];
        let text = signature_text(signature);
        let tree = tree_of::<V>(&text);
        let [_, slot] = slots_of(&tree) else {
            panic!("not two slots: {tree:?}")
        };
        let found: Vec<usize> = match &slot.signature {
            SlotSignature::Method { params, .. } => {
                let groups = params.groups().iter();
                groups.map(|group| group.as_slice().len()).collect()
            }
            SlotSignature::Property { index, .. } => match index.params() {
                [] => Vec::new(),
                params => vec![params.len()],
            },
        };
        assert_eq!(found, groups, "{text}");
        let printed = print_impl_file(&tree);
        [text, printed]
    });
    all_check(&of_signatures.concat(), V::LANGUAGE);
    // Each a file of its own, as one may have a header.
    let failures = par_map(TYPES.len(), |i| {
        let printed = print_impl_file(&tree_of::<V>(TYPES[i]));
        [TYPES[i], &printed].map(errors_at::<V>)
    });
    report(failures.concat().into_iter().flatten().collect());
    let failures = par_map(USED.len(), |i| {
        let (slots, uses) = USED[i];
        let printed = print_impl_file(&tree_of::<V>(slots));
        [slots, &printed].map(|slots| errors_at::<V>(&format!("{slots}{uses}")))
    });
    report(failures.concat().into_iter().flatten().collect());
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            slots_at::<$version>();
        }
    )*};
}

per_version! {
    slots_lower_and_check_at_v4_6: V4_6;
    slots_lower_and_check_at_v4_7: V4_7;
    slots_lower_and_check_at_v5_0: V5_0;
    slots_lower_and_check_at_v6_0: V6_0;
    slots_lower_and_check_at_v7_0: V7_0;
    slots_lower_and_check_at_v8_0: V8_0;
    slots_lower_and_check_at_v9_0: V9_0;
    slots_lower_and_check_at_v10_0: V10_0;
    slots_lower_and_check_at_v11_0: V11_0;
    slots_lower_and_check_at_preview: Preview;
}
