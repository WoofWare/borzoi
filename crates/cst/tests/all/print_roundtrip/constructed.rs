//! An object made with `new`, `new T (e)`: how one is written, where, and what
//! its constructor is given.
//!
//! * **How it is spelled** ([`NEW`]). Every expression one or two spellings
//!   away from a plain one, over what stands before and after it, the type, and
//!   the arguments, is kept whole, and prints as a program that checks as it
//!   does, or is declined for what it holds ([`super::head`]).
//! * **What it means** ([`USES`]). Declarations that make objects of
//!   [`DECLARATIONS`]' types, whose constructors tell a pair from two arguments,
//!   an argument by name from a comparison, and an argument from a property to
//!   set: each and its printing check alike.
//!
//! FCS's checker accepts every use, every plain spelling the tree keeps, and
//! their printings, at every version. Which texts name an argument is held in
//! [`super::index`], with a call's.

use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_text_errors;
use super::head::Reading::{Declined, Kept};
use super::head::{
    Part, Reading, accepted_at, hold_after, plain_with, uses_check_as_their_printings,
};
use super::lower::lower_file_strict;
use super::members::{clean, reading};

/// The types a spelling makes objects of, and what it uses beside them, before
/// each and its printing alike, as the tree has no class.
const HOST: &str = "\
module N =
    type C (a : int) =
        member val P = 0 with get, set
        member this.A = a
type C (a : int) =
    new () = C 0
    new (a : int, b : int) = C a
    new (p : int * int) = C 0
    new (s : string) = C 0
    new (xs : int[]) = C 0
    member val P = 0 with get, set
    member this.A = a
type Alias = C
type ``a b`` (a : int) =
    member this.A = a
type G<'t> (a : int) =
    new () = G<'t> 0
    member val P = 0 with get, set
    member this.A = a
type Pair<'t, 'u> (a : int) =
    member this.A = a
type R = { F : int }
type B () =
    member this.Yield (x : 'a) = [ box x ]
    member this.Return (x : 'a) = [ box x ]
    member this.Combine (a : obj list, b : obj list) = a @ b
    member this.Delay (f : unit -> obj list) = f ()
let b = B ()
let f x = 1
let i = 1
let p = (1, 2)
let r = { F = 1 }
";

/// The parts of an expression that makes an object: what is before it, the
/// type, the arguments, and what is after.
const NEW: [Part; 4] = {
    const UNNAMED: Reading = Declined("expr: new of no named type");
    [
        &[
            ("", Kept),
            ("(", Kept),
            ("((", Kept),
            ("f (", Kept),
            ("f <| ", Kept),
            ("ignore (", Kept),
            ("Some (", Kept),
            ("box (", Kept),
            ("[ ", Kept),
            ("[ yield ", Kept),
            ("[| ", Kept),
            ("b { ", Kept),
            ("b { yield ", Kept),
            ("b { return ", Kept),
            ("b { yield 1; ", Kept),
            ("seq { ", Kept),
            ("seq { yield ", Kept),
            ("let z = 1 in ", Kept),
            ("fun () -> ", Kept),
            ("lazy ", Kept),
            ("1, ", Kept),
            ("if true then failwith \"\" else ", Kept),
            ("f 1; ", Kept),
        ],
        &[
            ("new C", Kept),
            ("new ``C``", Kept),
            ("new (C)", Kept),
            ("new Alias", Kept),
            ("new N.C", Kept),
            ("new N . C", Kept),
            ("new ``a b``", Kept),
            ("new G<int>", Kept),
            ("new G<_>", Kept),
            ("new (G<int>)", Kept),
            ("new G<(int)>", Kept),
            ("new G< int >", Kept),
            ("new N.C ", Kept),
            ("new G<int * int>", Kept),
            ("new G<int -> int>", Kept),
            ("new G<G<int>>", Kept),
            ("new Pair<int, string>", Kept),
            ("new Pair<_, _>", Kept),
            ("new System.Object", Kept),
            ("new System.Collections.Generic.List<int>", Kept),
            ("new (int * int)", UNNAMED),
            ("new G<struct (int * int)>", Declined("type: other")),
        ],
        &[
            (" (1)", Kept),
            ("(1)", Kept),
            (" 1", Kept),
            (" ((1))", Kept),
            (" ()", Kept),
            ("()", Kept),
            (" (i)", Kept),
            (" (i + 1)", Kept),
            (" (i : int)", Kept),
            (" (1, 2)", Kept),
            ("(1, 2)", Kept),
            (" ((1, 2))", Kept),
            (" (((1, 2)))", Kept),
            (" (p)", Kept),
            (" (a = 1)", Kept),
            (" (P = 1)", Kept),
            (" (1, P = 2)", Kept),
            (" (P = 2, a = 3)", Kept),
            (" (P = (1))", Kept),
            (" (a = 1, b = 2)", Kept),
            (" (b = 1, a = 2)", Kept),
            (" (1, b = 2)", Kept),
            (" \"\"", Kept),
            (" (\"\")", Kept),
            (" [| 1 |]", Kept),
            (" ([| 1 |])", Kept),
            (" begin 1 end", Kept),
            (" (if true then 1 else 2)", Kept),
            (" (f 1)", Kept),
            (" (r.F)", Kept),
            (" (\n        1\n    )", Kept),
            (" (\n        1,\n        P = 2\n    )", Kept),
        ],
        &[
            ("", Kept),
            (")", Kept),
            ("))", Kept),
            (").A", Kept),
            (").ToString ()", Kept),
            (").Equals(1)", Kept),
            (" |> f", Kept),
            (" : C", Kept),
            (" :> obj", Kept),
            (") :> obj", Kept),
            (", 1", Kept),
            (" ]", Kept),
            ("; new C (2) ]", Kept),
            (" |]", Kept),
            (" }", Kept),
            ("; yield 1 }", Kept),
        ],
    ]
};

/// Each of `news`, the body of a function of its own.
fn values_of(news: &[&String]) -> String {
    let news = news.iter().enumerate();
    news.map(|(n, new)| format!("let v{n} () =\n    {new}\n"))
        .collect()
}

/// Every object one or two spellings of [`NEW`] away from a plain one is kept
/// whole or declined for what it holds ([`hold`]).
#[test]
fn an_object_is_kept_whole_or_declined_for_what_it_holds() {
    hold_after(HOST, &NEW, values_of);
}

/// Types whose constructors read their arguments apart, before each of
/// [`USES`] and its printing alike.
const DECLARATIONS: &str = "\
type Pairs (kind : string) =
    new (i : int, j : int) = Pairs \"two\"
    new (p : int * int) = Pairs \"pair\"
    member this.Kind = kind
type Pair (p : int * int) =
    member this.P = p
type Truth (x : int) =
    new (x : bool) = Truth 0
    member val X = false with get, set
type Optional (a : int, ?b : int) =
    member val P = 0 with get, set
    member this.B = b
type Many ([<System.ParamArray>] xs : int[]) =
    member this.N = xs.Length
type OfUnit (u : unit) =
    member this.U = u
type Convert (f : System.Func<int, int>) =
    member this.V = f.Invoke 1
type Settable () =
    member val P = 0 with get, set
    member val Q = \"\" with get, set
type Generic<'t> (x : 't) =
    member val P = x with get, set
type Disposable () =
    member this.M = 1
    interface System.IDisposable with
        member this.Dispose () = ()
let x = 1
";

/// Each a file's declarations after [`DECLARATIONS`].
const USES: &[&str] = &[
    "let v () = new Pairs (1, 2), new Pairs ((1, 2)), new Pairs (\"\")\n",
    "let v (p : int * int) = new Pairs (p), new Pairs (i = 1, j = 2), new Pairs (p = p)\n",
    "let v () = new Pair (1, 2), new Pair ((1, 2)), new Pair (p = (1, 2))\n",
    "let v () = new Truth (x = 1), new Truth ((x = 1)), new Truth ((x) = 1), new Truth (1 = x)\n",
    "let v () = new Truth (1, X = (x = 1)), new Truth (true, X = true)\n",
    "let v () = new Optional (1), new Optional (1, 2), new Optional (1, b = 2, P = 3)\n",
    "let v () = new Many (), new Many (1), new Many (1, 2, 3), new Many ([| 1; 2 |])\n",
    "let v (u : unit) = new OfUnit (), new OfUnit (u)\n",
    "let v () = new Convert (fun x -> x + 1), new Convert ((fun x -> x + 1))\n",
    "let v (f : System.Func<int, int>) = new Convert (f)\n",
    "let v () = new Settable (), new Settable (P = 1), new Settable (Q = \"\", P = 1)\n",
    "let v () = new Generic<int> (1), new Generic<_> (\"\"), new Generic<int * int> ((1, 2))\n",
    "let v (x : 'a) = new Generic<'a> (x), new Generic<'a list> ([ x ], P = [])\n",
    "let v () = (new Generic<int> (1)).P, (new Settable (P = 1)).P.ToString ()\n",
    "let v () = Pairs (1, 2), new Pairs (1, 2)\n",
    "let v () = using (new Disposable ()) (fun d -> d.M)\n",
    "let v () = async {\n    use d = new Disposable ()\n    return d.M\n}\n",
    "let v () = new Disposable () :> System.IDisposable\n",
    "let v () = [ new Settable (); new Settable (P = 1) ]\n",
    "let v () = [ for i in 0 .. 1 -> new Settable (P = i) ]\n",
    "let v () = seq { yield new Settable (); yield new Settable (P = 1) }\n",
    "let v () = raise (new System.ArgumentException (\"a\", \"b\"))\n",
    "let v () = new System.String ('a', 3), new System.String ([| 'a' |]), new string ('a', 3)\n",
    "let v () = new System.Collections.Generic.Dictionary<string, int> ()\n",
    "let v () = new System.Collections.Generic.List<int> ([ 1 ], Capacity = 3)\n",
    "let v () = new System.Text.StringBuilder (\"a\", 16)\n",
    "type T =\n    { X : int }\n    static member Make () = new Pairs (1, 2)\n",
    // As a REST client Myriad writes makes them.
    "let v (uri : System.Uri) =\n    let httpMessage =\n        new System.Net.Http.HttpRequestMessage (\n            Method = System.Net.Http.HttpMethod.Get,\n            RequestUri = uri\n        )\n    httpMessage\n",
    "let v (user : string) =\n    let content = new System.Net.Http.StringContent (user, null, \"application/json\")\n    content.Headers\n",
];

/// Each of [`USES`]' printings checks as the use does.
#[test]
fn a_use_of_new_checks_as_its_printing() {
    uses_check_as_their_printings(DECLARATIONS, USES);
}

/// Types F# makes objects of that are no name, and the `()` a constructor may be
/// given, which the tree does not hold.
#[test]
fn what_the_tree_does_not_hold_is_declined() {
    for (text, why) in [
        (
            "let inline v () : 't = new 't ()\n",
            "expr: new of no named type",
        ),
        (
            "let v () = new (int * int) (1, 2)\n",
            "expr: new of no named type",
        ),
        (
            "let v () = new OfUnit (())\n",
            "expr: a parenthesised unit argument",
        ),
        (
            "let v () = new Optional (1, ?b = None)\n",
            "expr: an optional argument",
        ),
    ] {
        clean(&format!("{DECLARATIONS}{text}"));
        let lowered = lower_file_strict::<DefaultVersion>(&reading(text, DefaultVersion::LANGUAGE));
        assert_eq!(lowered.expect_err(text).0, why, "{text}");
    }
}

/// At `V`, FCS's checker accepts the plainest object with each spelling [`NEW`]
/// keeps, where it does at the default version, each of [`USES`], and every
/// one's printing.
fn objects_at<V: Version>() {
    let plain: Vec<String> = plain_with(&NEW)
        .iter()
        .map(|new| values_of(&[new]))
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
