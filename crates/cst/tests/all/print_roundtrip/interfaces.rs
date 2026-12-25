//! Interface implementations, `interface I with …` in a record or a union: how
//! one is written, and what F# makes of its members.
//!
//! A member of one takes its types and the grouping of its arguments from the
//! interface's slot, which the tree does not see.
//!
//! * **How it is spelled** ([`IMPL`]). Every implementation one or two
//!   spellings away from a plain one, over what stands before it, the
//!   interface, how the members are opened, the members, and what stands after,
//!   is kept whole, and prints as a program that checks as it does, or is
//!   declined for what it holds ([`super::head`]).
//! * **What its members take** ([`SLOTS`]). Every small argument, with
//!   parentheses at any position, of a member of each of a list of slots, as
//!   [`super::members`] has of a type's own.
//! * **What it means** ([`PROGRAMS`]). Files that implement interfaces and use the
//!   types that do: each and its printing check alike.
//!
//! FCS's checker accepts every program, every plain spelling the tree keeps, and
//! their printings, at every version.

use borzoi_print::version::{
    DefaultVersion, LanguageFeature, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0,
    V9_0, V10_0, V11_0, Version,
};

use super::check::check_standalone_errors;
use super::head::Reading::{Declined, Kept};
use super::head::{Part, accepted_at, hold, plain_with, uses_check_as_their_printings};
use super::lower::lower_file_strict;
use super::members::{arguments_kept, clean, reading, reads_aliases, report};

/// The parts of an implementation: what the type holds before it, the
/// interface, what opens the members, the members, and what follows them.
const IMPL: [Part; 5] = [
    &[
        ("", Kept),
        ("    member this.Before = 1\n", Kept),
        ("    static member Before = 1\n", Kept),
        (
            "    interface Two with\n        member this.N = 1\n        member this.O () = 1\n",
            Kept,
        ),
    ],
    &[
        ("    interface I", Kept),
        ("    interface ``I``", Kept),
        ("    interface (I)", Kept),
        ("    interface Alias", Kept),
        ("    interface ``a b``", Kept),
        ("    interface N.J", Kept),
        ("    interface N . J", Kept),
        ("    interface N.G<int>", Kept),
        ("    interface G<int>", Kept),
        ("    interface (G<int>)", Kept),
        ("    interface G<(int)>", Kept),
        ("    interface G< int >", Kept),
        ("    interface int G", Kept),
        ("    interface (int) G", Kept),
        ("    interface G<'t>", Kept),
        ("    interface 't G", Kept),
        ("    interface G<'t list>", Kept),
        ("    interface G<int * string>", Kept),
        ("    interface G<(int * string)>", Kept),
        ("    interface G<int -> int>", Kept),
        ("    interface G<int[]>", Kept),
        ("    interface G<G<int>>", Kept),
        (
            "    interface G<int<FSharp.Data.UnitSystems.SI.UnitNames.metre>>",
            Kept,
        ),
        ("    interface Pair<int, 't>", Kept),
        ("    interface Two", Kept),
        ("    interface System.IDisposable", Kept),
        (
            "    interface System.Collections.Generic.IComparer<int>",
            Kept,
        ),
        (
            "    interface G<struct (int * int)>",
            Declined("type: other"),
        ),
    ],
    &[
        (" with\n        ", Kept),
        ("\n        with\n        ", Kept),
        (" with\n\n        // A comment.\n        ", Kept),
        (" with ", Kept),
    ],
    &[
        ("member this.M (a : int) = a\n", Kept),
        ("member this.M a = a\n", Kept),
        ("member this.M (a) = a\n", Kept),
        ("member _.M a = a\n", Kept),
        ("member ``a b``.M a = a\n", Kept),
        ("member this.``M`` a = a\n", Kept),
        ("member this.M a : int = a\n", Kept),
        ("member this.M (_ : int) = 1\n", Kept),
        ("member this.M (1 | _) = 1\n", Kept),
        ("[<System.Obsolete>] member this.M a = a\n", Kept),
        (
            "member this.N = 1\n        member this.O () = this.X\n",
            Kept,
        ),
        ("member this.Dispose () = ()\n", Kept),
        ("member this.Compare (a, b) = 0\n", Kept),
        ("override this.M a = a\n", Declined("type member: override")),
        (
            "member this.N with get () = 1\n        member this.O () = 1\n",
            Declined("type member: property with accessors"),
        ),
    ],
    &[
        ("", Kept),
        ("    member this.After = 1\n", Kept),
        ("    static member After = 1\n", Kept),
        (
            "    interface N.J with\n        member this.M a = a\n",
            Kept,
        ),
        ("        end\n", Kept),
    ],
];

/// A record for each of `bodies`, which is what it holds after its fields,
/// after the interfaces [`IMPL`] names, most of one slot of the same type.
fn records_of(bodies: &[&String]) -> String {
    let mut text = String::from(
        "module N =
    type J =
        abstract M : int -> int
    type G<'t> =
        abstract M : int -> int
type I =
    abstract M : int -> int
type Alias = I
type ``a b`` =
    abstract M : int -> int
type G<'t> =
    abstract M : int -> int
type Pair<'t, 'u> =
    abstract M : int -> int
type Two =
    abstract N : int
    abstract O : unit -> int
",
    );
    for (i, body) in bodies.iter().enumerate() {
        text += &format!("type T{i}<'t> =\n    {{ X : int; Y : 't }}\n{body}");
    }
    text
}

#[test]
fn an_implementation_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&IMPL, records_of);
}

/// The types of the slots whose implementations take every small argument: of
/// one argument, two, a pair, a pair and one more, and an option.
pub(super) const SLOTS: &[&str] = &[
    "int -> int",
    "int * int -> int",
    "(int * int) -> int",
    "(int * int) * int -> int",
    "int * (int * int) -> int",
    "((int * int) * int) -> int",
    "int option -> int",
];

/// A record that implements an interface of slots `M0`, `M1`, … of the type
/// `slot`, each by a member that takes one of the arguments it is given.
fn implementations_taking(slot: &str) -> impl Fn(&[&String]) -> String + Sync {
    move |arguments| {
        let numbered = || arguments.iter().enumerate();
        let slots: String = numbered()
            .map(|(i, _)| format!("    abstract M{i} : {slot}\n"))
            .collect();
        let members: String = numbered()
            .map(|(i, argument)| format!("        member this.M{i} ({argument}) = 1\n"))
            .collect();
        format!("type I =\n{slots}type T =\n    {{ X : int }}\n    interface I with\n{members}")
    }
}

/// Each small argument F# accepts of a member that implements one of [`SLOTS`]
/// is compiled in its printing as it is in the text, or is declined for an
/// alias.
#[test]
fn an_implementations_argument_keeps_its_parentheses_or_is_declined() {
    let kept: Vec<Vec<String>> = SLOTS
        .iter()
        .map(|slot| arguments_kept(implementations_taking(slot)))
        .collect();
    for (slot, kept) in SLOTS.iter().zip(&kept) {
        assert!(!kept.is_empty(), "no argument of {slot} is kept");
    }
    reads_aliases(&kept.concat());
    // F# reads a pair for two arguments and for one as different members.
    let is_kept = |slot: usize, s: &str| kept[slot].iter().any(|k| k == s);
    assert!(is_kept(1, "a, b") && !is_kept(1, "(a, b)"));
    assert!(is_kept(2, "(a, b)") && !is_kept(2, "a, b"));
}

/// Interfaces [`PROGRAMS`] implement, apart from them as the tree does not hold
/// each.
pub(super) const DECLARATIONS: &str = "module N =
    type E = interface end
    type I =
        abstract M : int -> int
    type J =
        inherit I
        abstract P : int
    type G<'t> =
        abstract Id : 't -> 't
        abstract Zero : 't
    type Groups =
        abstract F : unit -> int
        abstract G : int * int -> int
        abstract H : (int * int) -> int
        abstract K : int -> int -> int
        abstract L : a : int * b : string -> c : int -> int
        abstract U : unit * unit -> int
    type Over =
        abstract F : int -> int
        abstract F : string -> string
        abstract F : int * int -> int
        abstract F : (string * int) -> int
    type Generic =
        abstract Map<'a, 'b> : ('a -> 'b) * 'a list -> 'b list
        abstract Id : 'a -> 'a
    type Funs =
        abstract F : (int -> int)
        abstract G : unit -> (int -> int)
        abstract H : int -> int -> int
    type Out =
        abstract Try : int * byref<int> -> bool
    type Props =
        abstract Get : int with get
    type Kinded =
        interface
            abstract M : int
        end
open N
";

/// What follows [`DECLARATIONS`] in a file that implements them.
const PROGRAMS: &[&str] = &[
    // An interface of no slots.
    "type T =\n    { X : int }\n    interface E\n",
    "type T =\n    | A\n    interface E\n    member this.M = 1\n",
    "type T =\n    { X : int }\n    member this.M = 1\n    interface E\n    interface I with\n        member this.M a = a\nlet e (t : T) = t :> E\n",
    // How the members' arguments are grouped, by the slots.
    "type T =\n    { X : int }\n    interface Groups with\n        member this.F () = this.X\n        member this.G (a, b) = a + b\n        member this.H ((a, b)) = a + b\n        member this.K a b = a + b\n        member this.L (a, b) c = a + c\n        member this.U (a, b) = 1\nlet f (g : Groups) = g.F () + g.G (1, 2) + g.H ((1, 2)) + g.K 1 2 + g.L (1, \"\") 2 + g.U ((), ())\nlet v = f { X = 1 }\n",
    "type T =\n    { X : int }\n    interface Groups with\n        member this.F () : int = 1\n        member this.G (a : int, b : int) : int = a\n        member this.H (((a, b) : int * int)) : int = a\n        member this.K (a : int) (b : int) : int = a\n        member this.L (x : int, y : string) (z : int) : int = x\n        member this.U ((), ()) : int = 1\n",
    "type T =\n    { X : int }\n    interface Groups with\n        member this.F () = 1\n        member this.G (_, _) = 1\n        member this.H _ = 1\n        member this.K _ _ = 1\n        member this.L (_, _) _ = 1\n        member this.U (_, _) = 1\n",
    "type T =\n    { X : int }\n    interface Groups with\n        member this.F () = 1\n        member this.G (a, _) = a\n        member this.H ab = fst ab\n        member this.K (1 | _) (_ as b) = b\n        member this.L (a, (\"\" | _)) c = c\n        member this.U (a, ()) = 1\n",
    // A slot that gives a function, and one that takes two arguments.
    "type T =\n    { X : int }\n    interface Funs with\n        member this.F = fun a -> a\n        member this.G () = fun a -> a\n        member this.H a b = a\n",
    "type T =\n    { X : int }\n    interface Funs with\n        member this.F = (fun (1 | _) -> 1)\n        member this.G () = (fun (1 | _) -> 1)\n        member this.H (a) (b) = a\n",
    // Overloads, by their types, by annotations and by grouping.
    "type T =\n    { X : int }\n    interface Over with\n        member this.F (a : int) = a\n        member this.F (a : string) = a\n        member this.F (a : int, b : int) = a\n        member this.F ((a : string, b : int)) = b\nlet f (o : Over) = o.F 1, o.F \"\", o.F (1, 2), o.F ((\"\", 2))\n",
    // A generic interface, at a type and at the type's own parameter.
    "type T =\n    { X : int }\n    interface G<int> with\n        member this.Id a = a\n        member this.Zero = 0\n",
    "type T<'a> =\n    { X : 'a }\n    interface G<'a> with\n        member this.Id a = a\n        member this.Zero = this.X\nlet f (t : T<int>) = (t :> G<int>).Id (t :> G<_>).Zero\n",
    "type T<'a> =\n    { X : 'a }\n    interface G<'a list> with\n        member this.Id (a : 'a list) = this.X :: a\n        member this.Zero : 'a list = []\n",
    "type T =\n    { X : int }\n    interface G<int * string> with\n        member this.Id ((a, b)) = (a, b)\n        member this.Zero = 0, \"\"\n",
    "type T =\n    { X : int }\n    interface G<int -> int> with\n        member this.Id a = a\n        member this.Zero = fun a -> a\n",
    // Slots with type parameters.
    "type T =\n    { X : int }\n    interface Generic with\n        member this.Map (f, xs) = List.map f xs\n        member this.Id a = a\n",
    "type T =\n    { X : int }\n    interface Generic with\n        member this.Map (f : 'a -> 'b, xs : 'a list) : 'b list = List.map f xs\n        member this.Id (a : 'c) : 'c = a\nlet f (g : Generic) = g.Map (string, [ 1 ]), g.Id 1, g.Id \"\"\n",
    // An interface that inherits another, given together and apart.
    "type T =\n    { X : int }\n    interface J with\n        member this.M a = a\n        member this.P = 1\n",
    "type T =\n    { X : int }\n    interface I with\n        member this.M a = a\n    interface J with\n        member this.P = 1\n",
    "type T =\n    { X : int }\n    interface J with\n        member this.P = 1\n    interface I with\n        member this.M a = a\n",
    // What a slot takes by reference, and a property.
    "type T =\n    { X : int }\n    interface Out with\n        member this.Try (a, b) =\n            b <- a\n            true\n",
    "type T =\n    { X : int }\n    interface Props with\n        member this.Get = 1\n",
    "type T =\n    { X : int }\n    interface Kinded with\n        member this.M = 1\n",
    // The type's own members of the same names, read before and after, each
    // through the interface or not.
    "type T =\n    { M : int -> int }\n    interface I with\n        member this.M a = this.M a\nlet f (t : T) = t.M 1 + (t :> I).M 2\n",
    "type T =\n    { X : int }\n    member this.M (a : int) = (this :> I).M a\n    interface I with\n        member this.M a = a\n    member this.N = this.M 1\n",
    "type T =\n    { X : int }\n    interface I with\n        member this.M a = this.N a\n    member this.N a = a\n",
    "type T =\n    { X : int }\n    member this.N a = a\n    interface I with\n        member this.M a = this.N a\n",
    "type T =\n    { X : int }\n    static member Make () : I = ({ X = 1 } :> I)\n    interface I with\n        member this.M a = if a = 0 then this.X else (T.Make ()).M (a - 1)\n",
    "type T =\n    { X : U }\n    interface I with\n        member this.M a = (this.X :> I).M a\nand U =\n    | A\n    | B of T\n    interface I with\n        member this.M a = match this with A -> a | B t -> (t :> I).M a\n",
    // How the instance is named.
    "type T =\n    { X : int }\n    interface I with\n        member ``a b``.M ``c d`` = ``a b``.X + ``c d``\n    interface G<int> with\n        member None.Id a = None.X\n        member T.Zero = T.X\n",
    "type T =\n    { X : int }\n    interface G<int * int> with\n        member this.Id ((this, b)) = this, b\n        member this.Zero = this.X, 1\n",
    // Attributes, on a member and on the type.
    "type T =\n    { X : int }\n    interface I with\n        [<System.Obsolete \"no\">]\n        member this.M a = a\n",
    "[<Struct>]\ntype T =\n    { X : int }\n    interface I with\n        member this.M a = this.X\n",
    "[<Struct>]\ntype T =\n    | A of int\n    interface I with\n        member this.M a = match this with A b -> a + b\n",
    "[<NoComparison; ReferenceEquality>]\ntype T =\n    { mutable X : int }\n    interface I with\n        member this.M a =\n            this.X <- a\n            this.X\n",
    "[<CustomComparison; CustomEquality>]\ntype T =\n    { X : int }\n    interface System.IComparable with\n        member this.CompareTo other = 0\n    interface System.IEquatable<T> with\n        member this.Equals other = true\n",
    "[<NoComparison; NoEquality>]\ntype T =\n    { X : int }\n    interface System.Collections.Generic.IEnumerable<int> with\n        member this.GetEnumerator () = (Seq.singleton this.X).GetEnumerator ()\n    interface System.Collections.IEnumerable with\n        member this.GetEnumerator () = ((Seq.singleton this.X) :> System.Collections.IEnumerable).GetEnumerator ()\nlet v = [ for a in { X = 1 } do yield a ]\n",
    // The plugins' own shape, and where it may stand.
    "module internal M =\n    type internal PublicTypeMock =\n        { Mem1 : string * int -> string list\n          Mem2 : string -> int }\n\n        static member Empty : PublicTypeMock =\n            { Mem1 = (fun _ -> raise (System.NotImplementedException \"no\"))\n              Mem2 = (fun _ -> raise (System.NotImplementedException \"no\")) }\n\n        interface Old with\n            member this.Mem1 (arg_0_0, arg_0_1) = this.Mem1 (arg_0_0, arg_0_1)\n            member this.Mem2 arg_0_0 = this.Mem2 (arg_0_0)\n    and Old =\n        abstract Mem1 : string * int -> string list\n        abstract Mem2 : string -> int\n",
    "type T =\n    { Dispose : unit -> unit }\n    interface System.IDisposable with\n        member this.Dispose () = this.Dispose ()\nlet f () = ({ Dispose = ignore } :> System.IDisposable).Dispose ()\n",
    "module rec R =\n    type T =\n        { X : int }\n        interface K with\n            member this.L a = a\n    type K =\n        abstract L : int -> int\n",
];

/// More of [`PROGRAMS`], which implement one interface at two types, as F# lets
/// them from 5.0.
const TWICE: &[&str] = &[
    "type T =\n    { X : int }\n    interface G<int> with\n        member this.Id a = a\n        member this.Zero = 0\n    interface G<string> with\n        member this.Id a = a\n        member this.Zero = \"\"\nlet f (t : T) = (t :> G<int>).Zero, (t :> G<string>).Zero\n",
    "type T<'a> =\n    { X : 'a }\n    interface G<int> with\n        member this.Id a = a\n        member this.Zero = 0\n    interface I with\n        member this.M a = a\n    interface G<'a list> with\n        member this.Id a = this.X :: a\n        member this.Zero = []\n",
];

/// The programs F# at `lang` has.
fn programs_at(lang: LanguageVersion) -> Vec<&'static str> {
    let twice = lang.supports(LanguageFeature::InterfacesWithMultipleGenericInstantiation);
    let twice = if twice { TWICE } else { &[] };
    PROGRAMS.iter().chain(twice).copied().collect()
}

/// Each program's printing checks as the program does.
#[test]
fn a_program_with_implementations_checks_as_its_printing() {
    uses_check_as_their_printings(DECLARATIONS, &programs_at(DefaultVersion::LANGUAGE));
}

/// The tree refuses the pairs of interfaces that F# at `V` does for being one
/// at two types (FS3350), and no other pair that F# accepts.
fn pairs_at<V: Version>() {
    let declared = "type I =\n    abstract M : int\ntype G =\n    abstract M : int\ntype G<'t> =\n    abstract M : int\ntype G<'t, 'u> =\n    abstract M : int\nmodule N =\n    type G<'t> =\n        abstract M : int\n";
    let of = [
        "I",
        "G",
        "G<int>",
        "G<string>",
        "G<G<int>>",
        "G<int, string>",
        "G<string, int>",
        "N.G<int>",
        "N.G<string>",
    ];
    let lang = V::LANGUAGE;
    let mut failures = Vec::new();
    let mut refused = 0;
    for (i, a) in of.iter().enumerate() {
        for b in &of[i + 1..] {
            let implements =
                |of: &str| format!("    interface {of} with\n        member this.M = 1\n");
            let implements = implements(a) + &implements(b);
            let text = format!("{declared}type T =\n    {{ X : int }}\n{implements}");
            let errors = check_standalone_errors(&text, lang);
            let expected = match errors[..] {
                [] => None,
                [(_, 3350, _)] => Some("type: an interface at two types"),
                _ => panic!("{errors:?}: {text}"),
            };
            refused += usize::from(expected.is_some());
            let lowered = lower_file_strict::<V>(&reading(&text, lang)).err();
            if lowered.map(|why| why.0) != expected {
                failures.push(format!(
                    "{lowered:?}, not {expected:?}, at {lang}: {a} and {b}"
                ));
            }
        }
    }
    report(failures);
    let one_at_two = LanguageFeature::InterfacesWithMultipleGenericInstantiation;
    assert_eq!(refused, if lang.supports(one_at_two) { 0 } else { 5 });
}

#[test]
fn one_interface_at_two_types_is_refused_before_its_version() {
    pairs_at::<V4_6>();
    pairs_at::<V4_7>();
}

#[test]
fn one_interface_at_two_types_is_kept_from_its_version() {
    pairs_at::<V5_0>();
    pairs_at::<Preview>();
}

/// Implementations F# accepts that the tree does not hold: one of a static slot,
/// which F# has from 7.0; and one of no members that has a `with`, which F#
/// checks against the interface's slots, and reads beside the type's other
/// implementations, where it does neither with one that has no `with`.
#[test]
fn an_implementation_the_tree_does_not_hold_is_declined() {
    for (slots, implementation, why) in [
        (
            "    static abstract Z : int\n",
            "    interface S with\n        static member Z = 1\n",
            "interface implementation: static member",
        ),
        (
            "    interface\n    end\n",
            "    interface S with\n",
            "interface implementation: `with` and no members",
        ),
    ] {
        let implementation = format!("type T =\n    {{ X : int }}\n{implementation}");
        clean(&format!("type S =\n{slots}{implementation}"));
        let lowered = lower_file_strict::<DefaultVersion>(&reading(
            &implementation,
            DefaultVersion::LANGUAGE,
        ));
        assert_eq!(lowered.expect_err(&implementation).0, why);
    }
}

/// What F# refuses of an implementation whatever its interface is, which the
/// tree refuses: one of a type parameter the type does not declare (FS0039),
/// one of `_` (FS0715), and two of one interface (FS0888).
#[test]
fn what_no_interface_allows_is_refused() {
    let one = |of: &str| format!("    interface {of} with\n        member this.Id a = a\n");
    for (body, code, why) in [
        (one("G<'t>"), 39, "type: an undeclared type parameter"),
        (one("G<_>"), 715, "type: `_` in a declaration"),
        (
            one("G<int>") + &one("(G<(int)>)"),
            888,
            "type: an interface twice",
        ),
        (
            one("G<int>") + "    interface G<int>\n",
            888,
            "type: an interface twice",
        ),
    ] {
        let text = format!("type T =\n    {{ X : int }}\n{body}");
        let text = format!("type G<'t> =\n    abstract Id : 't -> 't\n{text}");
        let lang = DefaultVersion::LANGUAGE;
        let errors = check_standalone_errors(&text, lang);
        assert!(
            errors.iter().any(|(_, c, _)| *c == code),
            "{errors:?}: {text}"
        );
        let lowered = lower_file_strict::<DefaultVersion>(&reading(&text, lang));
        assert_eq!(lowered.expect_err(&text).0, why, "{text}");
    }
}

/// What F# refuses of an implementation that the tree admits, as it knows no
/// interface: one that leaves a slot (FS0366), a member of no slot (FS0859) or
/// that takes other arguments than its slot (FS0856), a type that is no
/// interface (FS0887), two of one interface by two names (FS0888), and two that
/// may be one (FS0362).
#[test]
fn f_sharp_reports_what_the_tree_leaves_to_it() {
    const REFUSED: &[(&str, i64)] = &[
        ("    interface I\n", 366),
        (
            "    interface I with\n        member this.M a = a\n        member this.Z = 1\n",
            859,
        ),
        ("    interface I with\n        member this.M a b = a\n", 856),
        (
            "    interface System.String with\n        member this.M a = a\n",
            887,
        ),
        (
            "    interface I with\n        member this.M a = a\n    interface Alias with\n        member this.M a = a\n",
            888,
        ),
        (
            "    interface G<int> with\n        member this.M a = a\n    interface G<'t> with\n        member this.M a = a\n",
            362,
        ),
    ];
    let lang = DefaultVersion::LANGUAGE;
    let failures = REFUSED.iter().filter_map(|(body, code)| {
        let text = records_of(&[&(*body).to_owned()]);
        lower_file_strict::<DefaultVersion>(&reading(&text, lang))
            .unwrap_or_else(|why| panic!("declined for {why:?}: {text}"));
        let errors = check_standalone_errors(&text, lang);
        let reported = errors.iter().any(|(_, c, _)| c == code);
        (!reported).then(|| format!("{errors:?}, not FS{code:04}: {body}"))
    });
    report(failures.collect());
}

/// At `V`, FCS's checker accepts the plainest of each spelling [`IMPL`] keeps,
/// where it does at the default version, each program, and every one's
/// printing.
fn implementations_at<V: Version>() {
    let mut files: Vec<(&str, String)> = plain_with(&IMPL)
        .iter()
        .filter(|text| V::LANGUAGE > V4_6::LANGUAGE || !text.contains("member _."))
        .map(|text| ("", records_of(&[text])))
        .collect();
    let programs = programs_at(V::LANGUAGE).into_iter();
    files.extend(programs.map(|p| (DECLARATIONS, p.to_owned())));
    accepted_at::<V>(&files);
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            implementations_at::<$version>();
        }
    )*};
}

per_version! {
    implementations_check_at_v4_6: V4_6;
    implementations_check_at_v4_7: V4_7;
    implementations_check_at_v5_0: V5_0;
    implementations_check_at_v6_0: V6_0;
    implementations_check_at_v7_0: V7_0;
    implementations_check_at_v8_0: V8_0;
    implementations_check_at_v9_0: V9_0;
    implementations_check_at_v10_0: V10_0;
    implementations_check_at_v11_0: V11_0;
    implementations_check_at_preview: Preview;
}
