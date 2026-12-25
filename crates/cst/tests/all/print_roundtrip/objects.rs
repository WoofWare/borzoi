//! Object expressions of an interface, `{ new I with … }`: how one is written,
//! where, and what F# makes of its members.
//!
//! * **How it is spelled** ([`OBJECT`]). Every object expression one or two
//!   spellings away from a plain one, over what stands before and after it, the
//!   interface, how the members are opened, the members, and how it is closed,
//!   is kept whole, and prints as a program that checks as it does, or is
//!   declined for what it holds ([`super::head`]).
//! * **What its members take** ([`SLOTS`]). Every small argument, with
//!   parentheses at any position, of a member of each of a list of slots, as
//!   [`super::interfaces`] has of a type's.
//! * **What it means** ([`USES`]). Declarations that hold object expressions of
//!   [`DECLARATIONS`]' interfaces: each and its printing check alike.
//!
//! FCS's checker accepts every use, every plain spelling the tree keeps, and
//! their printings, at every version.

use borzoi_print::version::{
    Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::head::Reading::{Declined, Kept};
use super::head::{Part, Reading, accepted_at, hold, plain_with, uses_check_as_their_printings};
use super::interfaces::{DECLARATIONS, SLOTS};
use super::members::{arguments_kept, reads_aliases};

/// The parts of an object expression in an expression: what is before it, the
/// interface, what opens the members, the members, what closes them, and what
/// is after.
const OBJECT: [Part; 6] = {
    const CLASS: Reading = Declined("object expression: of a class");
    const SEVERAL: Reading = Declined("object expression: of several interfaces");
    [
        &[
            ("", Kept),
            ("(", Kept),
            ("((", Kept),
            ("f ", Kept),
            ("f (", Kept),
            ("Q.Take ", Kept),
            ("Q.Take (", Kept),
            ("Q.Take ((", Kept),
            ("Some ", Kept),
            ("[ ", Kept),
            ("let z = 1 in ", Kept),
            ("fun () -> ", Kept),
            ("lazy ", Kept),
            ("1, ", Kept),
            ("if true then failwith \"\" else ", Kept),
        ],
        &[
            ("{ new I", Kept),
            ("{new I", Kept),
            ("{ new ``I``", Kept),
            ("{ new (I)", Kept),
            ("{ new Alias", Kept),
            ("{ new N.J", Kept),
            ("{ new G<int>", Kept),
            ("{ new (G<int>)", Kept),
            ("{ new G<(int)>", Kept),
            ("{ new G<_>", Kept),
            ("{ new G<'a>", Kept),
            ("{ new G<int * string>", Kept),
            ("{ new G<int -> int>", Kept),
            ("{ new Two", Kept),
            ("{ new System.IDisposable", Kept),
            ("{ new System.Collections.Generic.IComparer<int>", Kept),
            ("{ new System.Object ()", CLASS),
        ],
        &[
            (" with\n                        ", Kept),
            (" with ", Kept),
            (
                "\n                        with\n                        ",
                Kept,
            ),
            (
                " with\n                        // A comment.\n                        ",
                Kept,
            ),
        ],
        &[
            ("member this.M (a : int) = a", Kept),
            ("member this.M a = a", Kept),
            ("member this.M a = (a)", Kept),
            ("member _.M a = a", Kept),
            ("member ``a b``.M a = a", Kept),
            ("member this.M a : int = a", Kept),
            ("member this.M (1 | _) = 1", Kept),
            ("member this.M a = match a with 1 -> 1 | b -> b", Kept),
            ("[<System.Obsolete>] member this.M a = a", Kept),
            (
                "[<System.Obsolete>]\n                        member this.M a = a",
                Kept,
            ),
            (
                "member this.N = 1\n                        member this.O () = 1",
                Kept,
            ),
            (
                "member this.N = 1\n                        [<System.Obsolete>] member this.O () = 1",
                Kept,
            ),
            ("member this.Dispose () = ()", Kept),
            ("member this.Compare (a, b) = 0", Kept),
            ("override this.M a = a", Declined("type member: override")),
            (
                "override this.ToString () = \"\"",
                Declined("type member: override"),
            ),
            (
                "member this.N with get () = 1\n                        member this.O () = 1",
                Declined("type member: property with accessors"),
            ),
        ],
        &[
            (" }", Kept),
            ("}", Kept),
            (" end }", Kept),
            ("\n                        }", Kept),
            (
                "\n      interface N.J with\n                        member this.M a = a }",
                SEVERAL,
            ),
        ],
        &[
            ("", Kept),
            (")", Kept),
            ("))", Kept),
            (" ]", Kept),
            (" :> obj", Kept),
            (" |> f", Kept),
            (", 1", Kept),
            (").M 1", Kept),
            (" : I)", Kept),
        ],
    ]
};

/// A function that gives each of `texts`, after the interfaces [`OBJECT`]
/// names, most of one slot of the same type, and what takes one.
fn values_of(texts: &[&String]) -> String {
    let mut file = String::from(
        "module N =
    type J =
        abstract M : int -> int
type I =
    abstract M : int -> int
type Alias = I
type G<'t> =
    abstract M : int -> int
type Two =
    abstract N : int
    abstract O : unit -> int
type Q =
    { X : int }
    static member Take (i : I) = 1
    static member Take (i : int) = \"\"
let f (i : I) = i
",
    );
    for (n, text) in texts.iter().enumerate() {
        file += &format!("let v{n} () =\n    {text}\n");
    }
    file
}

#[test]
fn an_object_expression_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&OBJECT, values_of);
}

/// An object expression of an interface of slots `M0`, `M1`, … of the type
/// `slot`, each implemented by a member that takes one of the arguments it is
/// given.
fn objects_taking(slot: &str) -> impl Fn(&[&String]) -> String + Sync {
    move |arguments| {
        let numbered = || arguments.iter().enumerate();
        let slots: String = numbered()
            .map(|(i, _)| format!("    abstract M{i} : {slot}\n"))
            .collect();
        let members: String = numbered()
            .map(|(i, argument)| format!("\n        member this.M{i} ({argument}) = 1"))
            .collect();
        format!("type I =\n{slots}let v =\n    {{ new I with{members} }}\n")
    }
}

/// Each small argument F# accepts of a member that implements one of [`SLOTS`]
/// is read in its printing as it is in the text, or is declined for an alias.
#[test]
fn an_object_expressions_argument_keeps_its_parentheses_or_is_declined() {
    let kept: Vec<Vec<String>> = SLOTS
        .iter()
        .map(|slot| arguments_kept(objects_taking(slot)))
        .collect();
    reads_aliases(&kept.concat());
}

/// Declarations that hold object expressions of [`DECLARATIONS`]' interfaces.
const USES: &[&str] = &[
    // Of an interface of no slots.
    "let v = { new E }\n",
    "let v = [ { new E }; { new E } ]\n",
    "let f (e : E) = 1\nlet v = f { new E }\n",
    // How the members' arguments are grouped, by the slots.
    "let v =\n    { new Groups with\n        member this.F () = 1\n        member this.G (a, b) = a + b\n        member this.H ((a, b)) = a + b\n        member this.K a b = a + b\n        member this.L (a, b) c = a + c\n        member this.U (a, b) = 1 }\nlet w = v.F () + v.G (1, 2) + v.H ((1, 2)) + v.K 1 2 + v.L (1, \"\") 2 + v.U ((), ())\n",
    "let v =\n    { new Groups with\n        member _.F () = 1\n        member _.G (_, _) = 1\n        member _.H _ = 1\n        member _.K _ _ = 1\n        member _.L (_, _) _ = 1\n        member _.U (_, _) = 1 }\n",
    "let v =\n    { new Funs with\n        member this.F = fun a -> a\n        member this.G () = fun a -> a\n        member this.H a b = a }\nlet w =\n    { new Funs with\n        member this.F = (fun (1 | _) -> 1)\n        member this.G () = (fun (1 | _) -> 1)\n        member this.H (a) (b) = a }\n",
    // Overloads.
    "let v =\n    { new Over with\n        member this.F (a : int) = a\n        member this.F (a : string) = a\n        member this.F (a : int, b : int) = a\n        member this.F ((a : string, b : int)) = b }\nlet w = v.F 1, v.F \"\", v.F (1, 2), v.F ((\"\", 2))\n",
    // A generic interface: at a type, at one F# infers, at a type variable of
    // the function around it, and at one that nothing declares.
    "let v = { new G<int> with\n            member this.Id a = a\n            member this.Zero = 0 }\n",
    "let v = { new G<_> with\n            member this.Id a = a\n            member this.Zero = 0 }\nlet w : int = v.Zero\n",
    "let v (z : 'a) = { new G<'a> with\n                     member this.Id a = a\n                     member this.Zero = z }\nlet w = (v 1).Zero, (v \"\").Zero\n",
    "let v (z : 'a) = { new G<'a list> with\n                     member this.Id (a : 'a list) = z :: a\n                     member this.Zero = [] }\n",
    "let v () = { new G<'b> with\n               member this.Id a = a\n               member this.Zero = failwith \"\" }\nlet w = (v () : G<int>).Zero\n",
    "let v = { new G<'b> with\n            member this.Id a = a\n            member this.Zero = failwith \"\" }\n",
    "let v =\n    { new Generic with\n        member this.Map (f, xs) = List.map f xs\n        member this.Id a = a }\nlet w = v.Map (string, [ 1 ]), v.Id 1, v.Id \"\"\n",
    "let v =\n    { new Generic with\n        member this.Map (f : 'a -> 'b, xs : 'a list) : 'b list = List.map f xs\n        member this.Id (a : 'c) : 'c = a }\n",
    // An interface that inherits another, and a slot that takes by reference.
    "let v =\n    { new J with\n        member this.M a = a\n        member this.P = this.M 1 }\n",
    "let v =\n    { new Out with\n        member this.Try (a, b) =\n            b <- a\n            true }\n",
    // What the members read: the scope around them, the instance, themselves,
    // and the instance of a member around them.
    "let v z =\n    let y = z + 1\n    { new I with\n        member this.M a = if a = 0 then z + y else this.M (a - 1) }\n",
    "let rec v z =\n    { new I with\n        member this.M a = if a = 0 then z else w (v (z + 1)) a }\nand w (i : I) a = i.M (a - 1)\n",
    "type T =\n    { X : int }\n    member this.I () =\n        { new I with\n            member _.M a = this.X + a }\n    member this.J () =\n        { new I with\n            member this.M a = this.M a }\n    interface I with\n        member this.M a = (this.I ()).M a\n",
    "let v = { new G<int * int> with\n            member this.Id ((this, b)) = this, b\n            member this.Zero = 1, 1 }\n",
    // One inside another, as the last thing on its line and not.
    "let v =\n    { new G<I> with\n        member this.Id a = { new I with member that.M b = a.M b }\n        member this.Zero =\n            { new I with\n                member that.M b = this.Zero.M b } }\n",
    // Where it may stand, and what follows its last member there.
    "let f (i : I) (n : int) = i.M n\nlet v = f { new I with member this.M a = a } 1\nlet w = f ({ new I with member this.M a = a }) 1\n",
    "let v b =\n    if b then { new I with member this.M a = a }\n    else { new I with member this.M a = a + 1 }\n",
    "let v b =\n    match b with\n    | 1 -> { new I with member this.M a = match a with 1 -> 2 | c -> c }\n    | _ -> { new I with member this.M a = a }\n",
    "let v = [ { new I with member this.M a = a }; { new I with member this.M a = 1 } ]\n",
    "let v = seq {\n    yield { new I with member this.M a = a }\n    yield { new I with member this.M a = 1 }\n    }\n",
    "let v = async {\n    let x = { new I with member this.M a = a }\n    do! Async.Sleep 1\n    return { new I with member this.M a = x.M a }\n    }\n",
    "type R = { A : I; B : int }\nlet v = { A = { new I with member this.M a = a }; B = 1 }\nlet w = { v with A = { new I with member this.M a = 1 } }\n",
    "let v = { new I with member this.M a = a }.M 1\nlet w = ({ new I with member this.M a = a }).M 1\n",
    "let v = { new I with member this.M a = a }, { new I with member this.M a = a } :> obj\n",
    "let v = { new System.IDisposable with member this.Dispose () = () }.Dispose ()\n",
    "type T =\n    { X : int }\n    static member Take (i : I) = 1\n    static member Take (i : obj) = \"\"\nlet v = T.Take { new I with member this.M a = a }, T.Take ({ new I with member this.M a = a } :> obj)\n",
    "let v = List.sortWith (fun a b -> { new System.Collections.Generic.IComparer<int> with member _.Compare (c, d) = c - d }.Compare (a, b)) [ 1 ]\n",
    // Attributes on a member.
    "let v =\n    { new G<int> with\n        [<System.Obsolete \"no\">]\n        member this.Id a = a\n        [<System.Obsolete>]\n        member this.Zero = 0 }\n",
    // The plugins' own shape.
    "module Gym =\n    let make (client : System.Net.Http.HttpClient) : I =\n        { new I with\n            member _.M (a : int) =\n                let c = client.Timeout\n                a + c.Seconds\n        }\n",
];

/// Each of [`USES`]' printings checks as the use does.
#[test]
fn a_use_checks_as_its_printing() {
    uses_check_as_their_printings(DECLARATIONS, USES);
}

/// At `V`, FCS's checker accepts the plainest of each spelling [`OBJECT`]
/// keeps, where it does at the default version, each of [`USES`], and every
/// one's printing.
fn objects_at<V: Version>() {
    let named = |text: &&str| V::LANGUAGE > V4_6::LANGUAGE || !text.contains("member _.");
    let plain = plain_with(&OBJECT);
    let mut files: Vec<(&str, String)> = plain
        .iter()
        .filter(|text| named(&text.as_str()))
        .map(|text| ("", values_of(&[text])))
        .collect();
    let uses = USES.iter().copied().filter(named);
    files.extend(uses.map(|u| (DECLARATIONS, u.to_owned())));
    accepted_at::<V>(&files);
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            objects_at::<$version>();
        }
    )*};
}

per_version! {
    objects_check_at_v4_6: V4_6;
    objects_check_at_v4_7: V4_7;
    objects_check_at_v5_0: V5_0;
    objects_check_at_v6_0: V6_0;
    objects_check_at_v7_0: V7_0;
    objects_check_at_v8_0: V8_0;
    objects_check_at_v9_0: V9_0;
    objects_check_at_v10_0: V10_0;
    objects_check_at_v11_0: V11_0;
    objects_check_at_preview: Preview;
}
