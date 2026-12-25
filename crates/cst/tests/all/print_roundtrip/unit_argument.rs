//! A call given no argument, `f ()`, and one given `()`, `f (())`: which is
//! which, and what each calls.
//!
//! * **How it is spelled** ([`CALL`]). Every call one or two spellings away from
//!   a plain one, over what stands before and after it, what is called, and the
//!   ways to write `()`, is kept whole, and prints as a program that checks as
//!   it does ([`super::head`]).
//! * **What it means** ([`USES`]). Declarations that call members of
//!   [`DECLARATIONS`]' types, which tell the two apart: each and its printing
//!   check alike.
//! * **Where F# refuses `f (())`** ([`REFUSED`]): where `f` is a method or a
//!   constructor with no parameters. The tree does not know what `f` names.
//!
//! FCS's checker accepts every use, every plain spelling, and their printings,
//! at every version.

use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_text_errors;
use super::head::Reading::{Declined, Kept};
use super::head::{
    Part, Reading, accepted_at, hold_after, plain_with, uses_check_as_their_printings,
};

/// What a spelling calls, before each and its printing alike, as the tree has
/// no class.
const HOST: &str = "\
type T () =
    member this.Zero () = 1
    member this.OfUnit (u : unit) = 1
    member this.OfAny (x : 'a) = 1
    member this.Maybe (?x : unit) = 1
    member this.Many ([<System.ParamArray>] xs : unit[]) = 1
    member this.Curried () () = 1
    member this.Pair (u : unit, n : int) = 1
    member this.Over () = 1
    member this.Over (x : unit) = 1
    member this.Function : unit -> int = fun () -> 1
    static member S () = 1
    static member S (x : unit) = 1
type U (u : unit) =
    member this.N = 1
type G<'a> (x : 'a) =
    member this.X = x
type C = Case of unit
let f () = 1
let g (u : unit) = 1
let h x = x
let u = ()
let o = T ()
let xs = ResizeArray<unit> ()
";

/// The parts of a call: what is before it, what is called, the argument, and
/// what is after.
const CALL: [Part; 4] = {
    const NAME: Reading = Declined("expr: application of a parenthesised name");
    [
        &[
            ("", Kept),
            ("(", Kept),
            ("ignore (", Kept),
            ("ignore <| ", Kept),
            ("[ ", Kept),
            ("[ yield ", Kept),
            ("let z = 1 in ", Kept),
            ("fun () -> ", Kept),
            ("lazy ", Kept),
            ("1, ", Kept),
        ],
        &[
            ("o.OfUnit", Kept),
            ("o.Zero", Kept),
            ("o.OfAny", Kept),
            ("o.OfAny<unit>", Kept),
            ("o.Maybe", Kept),
            ("o.Many", Kept),
            ("o.Curried ()", Kept),
            ("o.Curried (())", Kept),
            ("o.Over", Kept),
            ("o.Function", Kept),
            ("(o).Over", Kept),
            ("(T ()).Over", Kept),
            ("T.S", Kept),
            ("T", Kept),
            ("new T", Kept),
            ("U", Kept),
            ("new U", Kept),
            ("G", Kept),
            ("G<unit>", Kept),
            ("new G<_>", Kept),
            ("Case", Kept),
            ("Some", Kept),
            ("f", Kept),
            ("g", Kept),
            ("h", Kept),
            ("(f)", NAME),
            ("(o.Over)", NAME),
            ("(fun () -> 1)", Kept),
            ("h f", Kept),
            ("xs.Add", Kept),
            ("id<unit>", Kept),
        ],
        &[
            (" ()", Kept),
            ("()", Kept),
            (" ( )", Kept),
            (" (())", Kept),
            ("(())", Kept),
            (" ((()))", Kept),
            (" ( () )", Kept),
            (" (() : unit)", Kept),
            (" (() |> id)", Kept),
            (" (u)", Kept),
            (" u", Kept),
            (" ((u))", Kept),
            (" begin () end", Kept),
            (" (begin end)", Kept),
            (" begin end", Kept),
            (" (\n        ()\n    )", Kept),
            (" (if true then () else ())", Kept),
            (" [| () |]", Kept),
            (" (null; ())", Kept),
        ],
        &[
            ("", Kept),
            (")", Kept),
            (" |> ignore", Kept),
            (") |> ignore", Kept),
            (" : _", Kept),
            (" :> obj", Kept),
            (").ToString ()", Kept),
            (", ()", Kept),
            (" ]", Kept),
            ("; o.Zero () ]", Kept),
        ],
    ]
};

/// Each of `calls`, the body of a function of its own.
fn values_of(calls: &[&String]) -> String {
    let calls = calls.iter().enumerate();
    calls
        .map(|(n, call)| format!("let v{n} () =\n    {call}\n"))
        .collect()
}

/// Every call one or two spellings of [`CALL`] away from a plain one is kept
/// whole or declined for what it holds, and its printing checks as it does.
#[test]
fn a_call_is_kept_whole_or_declined_for_what_it_holds() {
    hold_after(HOST, &CALL, values_of);
}

/// Members that tell no argument from `()`, before each of [`USES`] and its
/// printing alike.
const DECLARATIONS: &str = "\
type Over () =
    member this.OfUnit () = 1
    member this.OfUnit (x : unit) = \"\"
    member this.OfAny () = 1
    member this.OfAny (x : 'a) = x
    member this.OfObj () = 1
    member this.OfObj (x : obj) = \"\"
    member this.Maybe (?x : unit) = x
    member this.Many ([<System.ParamArray>] xs : unit[]) = xs.Length
    member this.ManyObj ([<System.ParamArray>] xs : obj[]) = xs.Length
    member this.Pair (x : unit, n : int) = n
    member this.Named (x : unit) = x
type Made (kind : int) =
    new () = Made 0
    new (x : unit) = Made 1
    member val P = 0 with get, set
    member this.Kind = kind
type Generic<'t> (x : 't) =
    member this.X = x
type OfUnitAttribute (x : unit) =
    inherit System.Attribute ()
type Union =
    | One of unit
    | Two of unit * int
type Mock =
    { Mem2 : unit -> int }
";

/// Each a file's declarations after [`DECLARATIONS`].
const USES: &[&str] = &[
    "let v (o : Over) = o.OfUnit (), o.OfUnit (()), o.OfUnit ((()))\n",
    "let v (o : Over) = o.OfAny (), o.OfAny (()), o.OfAny<unit> (())\n",
    "let v (o : Over) = o.OfObj (), o.OfObj (())\n",
    "let v (o : Over) = o.Maybe (), o.Maybe (()), o.Maybe (x = ()), o.Maybe (?x = Some ())\n",
    "let v (o : Over) = o.Many (), o.Many (()), o.Many ((), ())\n",
    "let v (o : Over) = o.ManyObj (), o.ManyObj (()), o.ManyObj ((), ())\n",
    "let v (o : Over) = o.Pair ((), 1), o.Pair (x = (), n = 1), o.Pair ((()), 1)\n",
    "let v (o : Over) = o.Named (), o.Named (()), o.Named (x = ()), o.Named (x = (()))\n",
    "let v (o : Over) (u : unit) = o.OfUnit u, o.OfUnit (u), o.OfAny (u)\n",
    "let v () = Made (), Made (()), new Made (), new Made (()), new Made ((), P = 1)\n",
    "let v () = Generic (), Generic (()), new Generic<unit> (), new Generic<_> (())\n",
    "let v () = One (), One (()), Two ((), 1), Some (), Some (())\n",
    "let v (f : unit -> int) = f (), f (()), f ((()))\n",
    "let v (f : unit -> unit -> int) = f () (), f (()) (), f () (()), f (()) (())\n",
    "let v f = f (), f (())\n",
    "let v () = id (), id (()), (fun () -> 1) (()), (fun x -> x) (())\n",
    "let v (o : Over) = (o.OfUnit ()).ToString (), (o.OfUnit (())).Length\n",
    "let v (xs : ResizeArray<unit>) =\n    xs.Add ()\n    xs.Add (())\n",
    "let v (xs : unit list) = List.contains () xs, List.contains (()) xs, () :: xs\n",
    "let v (o : Over) = [ o.OfUnit (()); o.OfUnit (()) ]\n",
    "let v (o : Over) = seq { yield o.OfUnit () }\n",
    "let v (o : Over) = async {\n    let s = o.OfUnit (())\n    return s.Length\n}\n",
    "[<OfUnit>]\nlet v = 1\n[<OfUnit()>]\nlet w = 1\n[<OfUnit(())>]\nlet x = 1\n",
    // As a mock Myriad writes passes `()` on.
    "type Mock with\n    member this.Call () = this.Mem2 (())\n    member this.Again () = this.Mem2 ()\n",
];

/// Each of [`USES`]' printings checks as the use does.
#[test]
fn a_use_of_a_unit_argument_checks_as_its_printing() {
    uses_check_as_their_printings(DECLARATIONS, USES);
}

/// Calls F# accepts given no argument, and refuses given `()` (FS0501).
const REFUSED: &[&str] = &[
    "let v (o : System.Text.StringBuilder) = o.Clear @\n",
    "let v = System.Object @\n",
    "let v = new System.Object @\n",
    "[<System.Serializable @>]\ntype V () = class end\n",
];

#[test]
fn fsharp_refuses_unit_where_a_method_has_no_parameters() {
    let texts: Vec<String> = REFUSED
        .iter()
        .flat_map(|text| ["()", "(())"].map(|argument| text.replace('@', argument)))
        .collect();
    let errors = check_text_errors(&texts, DefaultVersion::LANGUAGE);
    for (texts, errors) in texts.chunks(2).zip(errors.chunks(2)) {
        assert!(errors[0].is_empty(), "{}: {:?}", texts[0], errors[0]);
        let refused = errors[1].iter().any(|(code, _)| *code == 501);
        assert!(refused, "{}: {:?}", texts[1], errors[1]);
    }
}

/// At `V`, FCS's checker accepts the plainest call with each spelling [`CALL`]
/// keeps, where it does at the default version, each of [`USES`], and every
/// one's printing.
fn calls_at<V: Version>() {
    let plain: Vec<String> = plain_with(&CALL)
        .iter()
        .map(|call| values_of(&[call]))
        .collect();
    let after_host: Vec<String> = plain.iter().map(|text| format!("{HOST}{text}")).collect();
    let errors = check_text_errors(&after_host, DefaultVersion::LANGUAGE);
    let accepted = plain.into_iter().zip(errors).filter(|(_, e)| e.is_empty());
    let mut files: Vec<(&str, String)> = accepted.map(|(text, _)| (HOST, text)).collect();
    files.extend(USES.iter().map(|uses| (DECLARATIONS, (*uses).to_owned())));
    accepted_at::<V>(&files);
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            calls_at::<$version>();
        }
    )*};
}

per_version! {
    calls_check_at_v4_6: V4_6;
    calls_check_at_v4_7: V4_7;
    calls_check_at_v5_0: V5_0;
    calls_check_at_v6_0: V6_0;
    calls_check_at_v7_0: V7_0;
    calls_check_at_v8_0: V8_0;
    calls_check_at_v9_0: V9_0;
    calls_check_at_v10_0: V10_0;
    calls_check_at_v11_0: V11_0;
    calls_check_at_preview: Preview;
}
