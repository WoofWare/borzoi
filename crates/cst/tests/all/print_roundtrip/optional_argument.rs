//! An optional argument given as an option, `f (?x = e)`: how one is written,
//! where, and what F# passes.
//!
//! * **How it is spelled** ([`CALL`]). Every call of a method or a constructor
//!   one or two spellings away from a plain one, over what is called, the
//!   arguments before and after, and the argument itself, is kept whole, and
//!   prints as a program that checks as it does ([`super::head`]).
//! * **What it means** ([`USES`]). Declarations that call members of
//!   [`DECLARATIONS`]' types, whose parameters tell an option from the value in
//!   it: each and its printing check alike. [`DOTNET_USES`] are of .NET's.
//! * **Where F# refuses one** ([`REFUSED`]).
//!
//! FCS's checker accepts every use, every plain spelling, and their printings,
//! at every version that has them. Which texts name an argument is held in
//! [`super::index`].

use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_text_errors;
use super::head::Reading::Kept;
use super::head::{Part, accepted_at, hold_after, plain_with, uses_check_as_their_printings};

/// The types a spelling calls members of, and what it uses beside them, before
/// each and its printing alike, as the tree has no class.
const HOST: &str = "\
type T (?a : int, ?x : int, ?y : string) =
    member val P = 0 with get, set
    member this.X = x
    member this.M (?a : int, ?x : int, ?y : string) = T (?x = x)
    member this.Gen<'t> (?a : int, ?x : 't, ?y : string) = T ()
    static member S (?a : int, ?x : int, ?y : string) = T (?x = x)
type G<'t> (?a : int, ?x : 't, ?y : string) =
    member val P = 0 with get, set
    member this.X = x
    static member S (?a : int, ?x : 't, ?y : string) = G<'t> (?x = x)
let o = T ()
let i = 1
let p = Some 1
let f (q : int option) = q
";

/// The parts of a call: what is called, the arguments before the one held, that
/// argument, and what follows it.
const CALL: [Part; 4] = [
    &[
        ("o.M ", Kept),
        ("o.M", Kept),
        ("(o).M ", Kept),
        ("(T ()).M ", Kept),
        ("T.S ", Kept),
        ("T.S", Kept),
        ("T ", Kept),
        ("T", Kept),
        ("new T ", Kept),
        ("new T", Kept),
        ("o.Gen ", Kept),
        ("o.Gen<int> ", Kept),
        ("o.Gen<_>", Kept),
        ("G ", Kept),
        ("G<int> ", Kept),
        ("new G<int> ", Kept),
        ("new G<_>", Kept),
        ("G<int>.S ", Kept),
        ("ignore <| o.M ", Kept),
    ],
    &[
        ("(", Kept),
        ("( ", Kept),
        ("(1, ", Kept),
        ("(1,", Kept),
        ("(a = 1, ", Kept),
        ("(?a = p, ", Kept),
        ("(?a = None, ", Kept),
        ("(y = \"\", ", Kept),
        ("(?y = None, ", Kept),
        ("(P = 2, ", Kept),
        ("(1, ?y = Some \"\", ", Kept),
        ("(\n        1,\n        ", Kept),
    ],
    &[
        ("?x = p", Kept),
        ("? x = p", Kept),
        ("?x=p", Kept),
        ("?``x`` = p", Kept),
        ("?x = Some 1", Kept),
        ("?x = None", Kept),
        ("?x = (p)", Kept),
        ("?x = (p : int option)", Kept),
        ("?x = f p", Kept),
        ("?x = f (p)", Kept),
        ("?x = f(p)", Kept),
        ("?x = o.X", Kept),
        ("?x = o.M(?x = p).X", Kept),
        ("?x = (p |> f)", Kept),
        ("?x = Some (i + 1)", Kept),
        ("?x = if i > 1 then p else None", Kept),
        ("?x = match p with None -> None | q -> q", Kept),
        ("?x =\n            p", Kept),
        ("x = 1", Kept),
        ("x = i", Kept),
    ],
    &[
        (")", Kept),
        (" )", Kept),
        ("\n    )", Kept),
        (", y = \"\")", Kept),
        (", ?y = None)", Kept),
        (", ?y = Some \"\")", Kept),
        (",?y=None)", Kept),
        (", ?a = p)", Kept),
        (", P = 2)", Kept),
        (", ?y = None, P = 2)", Kept),
        (").P", Kept),
        (").X", Kept),
        (") |> ignore", Kept),
    ],
];

/// Each of `calls`, the body of a function of its own.
fn values_of(calls: &[&String]) -> String {
    let calls = calls.iter().enumerate();
    calls
        .map(|(n, call)| format!("let v{n} () =\n    {call}\n"))
        .collect()
}

/// Every call one or two spellings of [`CALL`] away from a plain one that F#
/// accepts is kept, and its printing checks as it does.
#[test]
fn a_call_with_an_option_is_kept_and_checks_as_its_printing() {
    hold_after(HOST, &CALL, values_of);
}

/// Members whose parameters tell an option from the value in it, before each of
/// [`USES`] and its printing alike.
const DECLARATIONS: &str = "\
type Overloaded () =
    member this.M (?x : int) = 1
    member this.M (x : string) = \"\"
    member this.M (x : int option, y : int) = 'c'
type OfOption (?x : int option) =
    member this.X = x
type Generic<'t> (?x : 't) =
    member this.X = x
type Inferred () =
    static member Of (?x : 'a) = x
    static member Both (?x : 'a, ?y : 'a) = [ x; y ]
type OfFunction () =
    member this.M (?f : int -> int) = f
type Settable (?x : int) =
    member val P = 0 with get, set
    member val Q : int option = None with get, set
    member this.X = x
type I =
    abstract M : a : int * ?x : int -> int option
type Implemented () =
    interface I with
        member this.M (a, ?x) = x
type Curried () =
    member this.M (a : int) = fun (b : int) -> a + b
type Extended () = class end
type Extended with
    member this.M (?x : int) = x
let ct = Some 1
let x = Some 2
";

/// Each a file's declarations after [`DECLARATIONS`].
const USES: &[&str] = &[
    "let v (o : Overloaded) = o.M (?x = Some 1), o.M (x = 1), o.M (x = \"\"), o.M (1)\n",
    "let v (o : Overloaded) = o.M (x = Some 1, y = 1), o.M (Some 1, 1), o.M ()\n",
    "let v () = OfOption (?x = Some (Some 1)), OfOption (x = Some 1), OfOption (?x = Some None)\n",
    "let v () = Generic (?x = Some 1), Generic (x = Some 1), Generic (Some 1)\n",
    "let v () = new Generic<_> (?x = ct), new Generic<_> (x = ct), new Generic<int> (?x = None)\n",
    "let v () = Inferred.Of (?x = ct), Inferred.Of (x = ct), Inferred.Of (?x = Some ct)\n",
    "let v () = Inferred.Both (?x = ct, y = 1), Inferred.Both (1, ?y = ct)\n",
    "let v () = Inferred.Both (?y = ct, ?x = None), Inferred.Both (y = 1, ?x = ct)\n",
    "let v () = Inferred.Of (?x = x), Inferred.Of (x = x), Inferred.Of (x = (x = x))\n",
    "let v (o : OfFunction) = o.M (?f = Some (fun x -> x + 1)), o.M (f = fun x -> x + 1)\n",
    "let v (f : (int -> int) option) (o : OfFunction) = o.M (?f = f)\n",
    "let v () = Settable (?x = ct, P = 1), Settable (P = 1, ?x = ct), Settable (Q = ct, ?x = ct)\n",
    "let v () = (Settable (?x = ct)).X, Settable(?x = ct).P.ToString ()\n",
    "let v (o : I) = o.M (1, ?x = ct), o.M (1, x = 1), o.M (1), o.M (?x = ct, a = 1)\n",
    "let v (o : Extended) = o.M (?x = ct)\n",
    "let v (o : Extended) = [ o.M (?x = ct); o.M (?x = None) ]\n",
    "let v (o : Extended) = seq { yield o.M (?x = ct) }\n",
    "let v (o : Extended) = async {\n    let y = o.M (?x = ct)\n    return y\n}\n",
    "let v (o : Extended) = ct |> fun ct -> o.M (?x = ct)\n",
    "let v (o : Extended) (xs : int list) = o.M (?x = List.tryHead xs)\n",
    "let v (o : Extended) = o.M (?x = o.M (?x = ct))\n",
    "let v (o : Extended) (a : int option) = o.M (?x = if a = ct then a else ct)\n",
    "type R =\n    { X : int option }\n    member this.Y (o : Extended) = o.M (?x = this.X)\n",
    // As a REST client Myriad writes ends each method.
    "let v (ct : System.Threading.CancellationToken option) =\n    async { return 1 }\n    |> (fun a -> Async.StartAsTask (a, ?cancellationToken = ct))\n",
];

/// As [`USES`], of a .NET method's parameters with a default, which F# gives an
/// option from F# 5.0.
const DOTNET_USES: &[&str] = &[
    "let v (s : string) = System.Text.Json.JsonDocument.Parse (s, ?options = None)\n",
    "let v (o : System.Text.Json.JsonDocumentOptions option) =\n    System.Text.Json.JsonDocument.Parse (\"\", ?options = o)\n",
    "let v (o : System.Text.Json.JsonDocumentOptions) =\n    System.Text.Json.JsonDocument.Parse (\"\", options = o)\n",
    "let v (s : string option) = System.ArgumentNullException.ThrowIfNull (\"\", ?paramName = s)\n",
];

/// Each of [`USES`]' and [`DOTNET_USES`]' printings checks as the use does.
#[test]
fn a_use_of_an_option_checks_as_its_printing() {
    uses_check_as_their_printings(DECLARATIONS, USES);
    uses_check_as_their_printings(DECLARATIONS, DOTNET_USES);
}

/// Texts F# refuses whatever their names are, each with the error. The tree
/// holds the last two, as it leaves to F# which names are a method's and which
/// expressions are constants.
const REFUSED: &[(&str, i64)] = &[
    ("let v (o : Extended) = o.M (?x)\n", 734),
    ("let v (o : Extended) = o.M (?x.Value = 1)\n", 734),
    ("let v (o : Extended) = o.M ((?x = ct))\n", 734),
    ("let v (o : Extended) = o.M ((?x) = ct)\n", 734),
    ("let v (o : Inferred) = Inferred.Both (?x = ct, 1)\n", 691),
    ("let v = id (?x = ct)\n", 734),
    (
        "type OfAttribute (?x : string) =\n    inherit System.Attribute ()\n[<Of (?x = None)>]\nlet v = 1\n",
        267,
    ),
];

#[test]
fn fsharp_refuses_an_option_outside_a_method_call() {
    let texts: Vec<String> = REFUSED
        .iter()
        .map(|(text, _)| format!("{DECLARATIONS}{text}"))
        .collect();
    let errors = check_text_errors(&texts, DefaultVersion::LANGUAGE);
    for ((text, code), errors) in REFUSED.iter().zip(errors) {
        assert!(errors.iter().any(|(c, _)| c == code), "{text}: {errors:?}");
    }
}

/// At `V`, FCS's checker accepts the plainest call with each spelling of
/// [`CALL`], where it does at the default version, each of [`USES`] and, from
/// F# 5.0, [`DOTNET_USES`], and every one's printing.
fn calls_at<V: Version>() {
    let plain: Vec<String> = plain_with(&CALL)
        .iter()
        .map(|call| values_of(&[call]))
        .collect();
    let after_host: Vec<String> = plain.iter().map(|text| format!("{HOST}{text}")).collect();
    let errors = check_text_errors(&after_host, DefaultVersion::LANGUAGE);
    let accepted = plain.into_iter().zip(errors).filter(|(_, e)| e.is_empty());
    let mut files: Vec<(&str, String)> = accepted.map(|(text, _)| (HOST, text)).collect();
    let dotnet: &[&str] = if V::LANGUAGE >= V5_0::LANGUAGE {
        DOTNET_USES
    } else {
        &[]
    };
    let uses = USES.iter().chain(dotnet);
    files.extend(uses.map(|uses| (DECLARATIONS, (*uses).to_owned())));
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
