//! A type application, `f<int>`: how one is written, and what it is before.
//!
//! The printer writes `f<(int)>`, and leaves it without parentheses before an
//! argument or a member: `(f<int>)` is a value, where `f` may be a type or a
//! method. F# tells the two apart sometimes with an error and sometimes without
//! one. Two things are held.
//!
//! * **How it is spelled** ([`APPLIED`]). Every expression one or two spellings
//!   away from a plain one, over what stands before it, what is given the
//!   types, the types, and what stands after, is kept whole, and prints as a
//!   program that checks as it does, or is declined for what it holds
//!   ([`super::head`]).
//! * **What is given types** ([`USES`]). Constructors, members of generic
//!   types, types nested in them, generic methods and their overloads, and the
//!   operators that read a type: each use and its printing check alike.
//!
//! FCS's checker accepts every text the tree keeps, and its printing, at every
//! version.

use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};

use super::head::Reading::{Declined, Kept};
use super::head::{Part, Reading, accepted_at, hold, plain_with, uses_check_as_their_printings};
use super::lower::lower_file_strict;
use super::members::{clean, reading};

/// The values a spelling reads.
const HOST: &str = "\
type R = { L : ResizeArray<int>; Y : int }
let l = ResizeArray [ 0; 1 ]
let ls = [ l; l ]
let r = { L = l; Y = 0 }
let g (x : int) = x
";

/// The parts of an expression that holds a type application: what is before
/// it, what is given types, the types, and what is after.
const APPLIED: [Part; 4] = {
    const HEAD: Reading = Declined("expr: application of a parenthesised name");
    const RECEIVER: Reading = Declined("expr: member of a parenthesised type application");
    const TYPE: Reading = Declined("type: other");
    const ADJACENT: Reading = Declined("expr: application to an adjacent list");
    [
        &[
            ("", Kept),
            ("(", Kept),
            ("((", Kept),
            ("List.map ", Kept),
            ("g <| ", Kept),
            ("- ", Kept),
            ("1 + ", Kept),
            ("ignore ", Kept),
            ("id <| fun () -> ", Kept),
            ("let j = 0 in ", Kept),
            ("lazy ", Kept),
            ("1 |> ", Kept),
        ],
        &[
            ("id", Kept),
            ("``id``", Kept),
            ("typeof", Kept),
            ("sizeof", Kept),
            ("Unchecked.defaultof", Kept),
            ("List.empty", Kept),
            ("Seq.cast", Kept),
            ("ResizeArray", Kept),
            ("System.Collections.Generic.List", Kept),
            ("System.Collections.Generic.Comparer", Kept),
            ("System.Array.Empty", Kept),
            ("l.ConvertAll", Kept),
            ("(l).ConvertAll", Kept),
            ("((l)).ConvertAll", Kept),
            ("r.L.ConvertAll", Kept),
            ("(r).L.ConvertAll", Kept),
            ("ls.[0].ConvertAll", Kept),
            ("(l : ResizeArray<int>).ConvertAll", Kept),
            ("ResizeArray<int>().ConvertAll", Kept),
            ("(ResizeArray<int> ()).ConvertAll", Kept),
        ],
        &[
            ("<int>", Kept),
            ("< int >", Kept),
            ("<(int)>", Kept),
            ("<((int))>", Kept),
            ("<_>", Kept),
            ("<(_)>", Kept),
            ("<'a>", Kept),
            ("<System.Int32>", Kept),
            ("<int list>", Kept),
            ("<list<int>>", Kept),
            ("<list<list<int>>>", Kept),
            ("<int * int>", Kept),
            ("<(int * int)>", Kept),
            ("<int -> int>", Kept),
            ("<(int -> int) -> int>", Kept),
            ("<int[]>", Kept),
            ("<int[,]>", Kept),
            ("<float<1>>", TYPE),
            ("<struct (int * int)>", TYPE),
            ("<{| A : int |}>", TYPE),
            ("<#seq<int>>", TYPE),
        ],
        &[
            (" 1", Kept),
            ("", Kept),
            (" (1)", Kept),
            ("(1)", Kept),
            (" ()", Kept),
            ("()", Kept),
            (" [ 1 ]", Kept),
            (" [| 1 |]", Kept),
            (" <| 1", Kept),
            (" 1 + 1", Kept),
            (" (1).GetHashCode ()", Kept),
            (" 1 |> g", Kept),
            (" 1, 2", Kept),
            (" : int -> int", Kept),
            (" (fun x -> x + 1)", Kept),
            (".Length", Kept),
            (".Name", Kept),
            (".Name.Length", Kept),
            (".Default", Kept),
            (".Default.Compare (1, 2)", Kept),
            (".Create (fun x y -> 0)", Kept),
            (".[0]", Kept),
            ("[0]", ADJACENT),
            (")", Kept),
            (") 1", HEAD),
            (")(1)", HEAD),
            (").ToString ()", RECEIVER),
            ("))", Kept),
            (")) 1", HEAD),
        ],
    ]
};

/// [`HOST`] and each of `texts`, the value of a name of its own.
fn values_of(texts: &[&String]) -> String {
    let mut file = String::from(HOST);
    for (n, text) in texts.iter().enumerate() {
        file.push_str(&format!("let v{n} () = ({text})\n"));
    }
    file
}

/// Every type application one or two spellings of [`APPLIED`] away from a plain
/// one is kept whole or declined for what it holds ([`hold`]).
#[test]
fn a_type_application_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&APPLIED, values_of);
}

/// Generic types and methods, before each of [`USES`] and its printing alike,
/// as the tree has no class. A member's overloads differ in what they return,
/// so a call of another is seen.
const DECLARATIONS: &str = "\
[<Measure>] type kg
type TypeAttribute (t : System.Type) =
    inherit System.Attribute ()
type R = { A : int; B : int }
type Builder () =
    member this.Return x = x
type C<'T> () =
    static member S = 1
    static member R = { A = 1; B = 2 }
    static member Sl : 'T list = []
    static member F (x : 'T) = x
    static member F (x : 'T, y : int) = \"\"
    static member O (x : 'T, ?y : int) = x
    static member G<'U> (x : 'U) = x
    member this.P = 1
    member this.M<'U> (x : 'U) = x
    member this.N<'U> () = Unchecked.defaultof<'U>
    member this.O2<'U> (x : 'U, ?y : int) = x
type C () =
    static member S = \"\"
type A =
    static member M (x : int) = 1
    static member M<'T> (x : 'T) = \"\"
    static member M<'T, 'U> (x : 'T) = 'c'
    static member N<'T> (x : 'T) = 1
    static member N<'T> (x : 'T, y : int) = \"\"
type U<'T> =
    | Case of 'T
    | Empty
module M =
    let f<'T> (x : 'T) = x
    let e<'T> : 'T list = []
    let h<'T, 'U> (x : 'T) (y : 'U) = x
    let u<'T> () = Unchecked.defaultof<'T>
    let b<'T> = Builder ()
";

/// Each a file's declarations after [`DECLARATIONS`].
const USES: &[&str] = &[
    "let v = M.f<int> 1\n",
    "let v = M.f<int>\n",
    "let v = M.h<int, string> 1 \"\"\n",
    "let v = M.e<int>.Length\n",
    "let v = M.e<int>.[0]\n",
    "let v = (M.e<int>).[0]\n",
    "let v = M.u<int> () < 3\n",
    "let v = List.map M.f<int> [ 1 ]\n",
    "let v (x : 'a) = M.f<'a> x\n",
    "let v (x : 'a) (y : 'b) = M.h<'a, 'b> x y\n",
    "let v = C<int> ()\n",
    "let v = C<int>().P\n",
    "let v = (C<int> ()).P\n",
    "let v = C<int>.S\n",
    "let v = C.S\n",
    "let v = C<int>.Sl.Length\n",
    "let v = (C<int>.Sl.IsEmpty)\n",
    "let v = C<int>.Sl.[0]\n",
    "let v = C<int>.F 1\n",
    "let v = C<int>.F (1, 2)\n",
    "let v = C<int * int>.F ((1, 2))\n",
    "let v = C<int>.O (1, y = 2)\n",
    "let v = C<int>.G<string> \"\"\n",
    "let v = List.map C<int>.G<string> [ \"\" ]\n",
    "let v (c : C<int>) = c.M<string> \"\"\n",
    "let v (c : C<int>) = 1 |> c.M<int>\n",
    "let v (c : C<int>) = c.N<string> ()\n",
    "let v (c : C<int>) = c.N<string>().Length\n",
    "let v (c : C<int>) = c.O2<int> 1\n",
    "let v (c : C<int>) = c.O2<int> (1, y = 2)\n",
    "let v (c : C<int>) = (id c).M<int> 1\n",
    "let v = C<int>().M<int> 1\n",
    "let v = A.M 1\n",
    "let v = A.M<int> 1\n",
    "let v = A.M<_> 1\n",
    "let v = A.M<int, string> 1\n",
    "let v = A.N<int> 1\n",
    "let v = A.N<int> (1, 2)\n",
    "let v = A.N<int * int> ((1, 2))\n",
    "let v = U<int>.Case 1\n",
    "let v = U<int>.Empty\n",
    "let v = List.map U<int>.Case [ 1 ]\n",
    "let v = { C<int>.R with A = 3 }\n",
    "let v = M.b<int> { return 1 }\n",
    "let v = (M.f<int> : int -> int)\n",
    "let v = typeof<int>\n",
    "let v = typeof<int>.Name\n",
    "let v = string typeof<int>\n",
    "let v = typedefof<_ list>\n",
    "let v = typeof<System.Collections.Generic.Dictionary<int, string>>\n",
    "type V = { [<Type(typeof<int>)>] A : int }\n",
    "type V = { [<Type(typeof<int list>)>] A : int }\n",
    "let v (x : float) = LanguagePrimitives.FloatWithMeasure<kg> x\n",
    "let v = System.Collections.Generic.Dictionary<int, string> 1\n",
    "let v = System.Collections.Generic.Comparer<int>.Default.Compare (1, 2)\n",
    "let v (xs : ResizeArray<int>) = xs.ConvertAll<string> (fun x -> string x)\n",
    // A member of a type nested in a generic one.
    "let v = System.Runtime.InteropServices.Marshalling.ArrayMarshaller<int, int>\
     .ManagedToUnmanagedIn.BufferSize\n",
];

/// `nameof` of an annotated type application, or of a member of one, whose name
/// F# finds only where the annotation is straight on it.
const USES_FROM_5: &[&str] = &[
    "let v = nameof M.f<int>\n",
    "let v = nameof (M.f<int> : int -> int)\n",
    "let v = nameof (C<int>.S : int)\n",
    "let v = nameof (M.e<int>.Length : int)\n",
    "let v = nameof (C<int>.G<string> : string -> string)\n",
    "let v (c : C<int>) = nameof (c.M<string> : string -> string)\n",
];

/// `nameof` of a type variable.
const USES_FROM_6: &[&str] = &["let v (x : 'a) = nameof<'a>\n"];

/// Each use the language has at `lang`.
fn uses_at(lang: LanguageVersion) -> Vec<&'static str> {
    [
        (LanguageVersion::V4_6, USES),
        (LanguageVersion::V5_0, USES_FROM_5),
        (LanguageVersion::V6_0, USES_FROM_6),
    ]
    .into_iter()
    .filter(|(from, _)| lang >= *from)
    .flat_map(|(_, uses)| uses.iter().copied())
    .collect()
}

/// Each of [`USES`]' printings checks as the use does.
#[test]
fn a_use_checks_as_its_printing() {
    uses_check_as_their_printings(DECLARATIONS, &uses_at(DefaultVersion::LANGUAGE));
}

/// A type application in parentheses that F# reads as a value is none the tree
/// holds, nor is one in the attribute of a declaration, though F# accepts each.
#[test]
fn what_is_not_as_printed_is_declined() {
    const HEAD: &str = "expr: application of a parenthesised name";
    const RECEIVER: &str = "expr: member of a parenthesised type application";
    const ANNOTATED: &str = "expr: annotation of a parenthesised name";
    const RENAMES: &str = "module: an attribute that may rename what it marks";
    let texts = [
        ("let v (c : C<int>) = (c.M<int>) 1\n", HEAD),
        ("let v = (C<int>.F) 1\n", HEAD),
        ("let v = (A.M<int>) 1\n", HEAD),
        ("let v (c : C<int>) = (c.M<int>).ToString ()\n", RECEIVER),
        ("let v = (C<int>.G<int>).ToString ()\n", RECEIVER),
        ("let v = (C<int>.Sl).Length\n", RECEIVER),
        ("let v = (M.e<int>).Length\n", RECEIVER),
        ("let v = ((M.f<int>) : int -> int)\n", ANNOTATED),
        ("let v = ((M.e<int>.Length) : int)\n", ANNOTATED),
        // An attribute whose argument the tree cannot read may be a
        // `CompiledName` (#1435).
        ("[<Type(typeof<int>)>]\nlet v = 1\n", RENAMES),
    ];
    for (text, why) in texts {
        clean(&format!("{DECLARATIONS}{text}"));
        let read = reading(text, DefaultVersion::LANGUAGE);
        let lowered = lower_file_strict::<DefaultVersion>(&read);
        assert_eq!(lowered.expect_err(text).0, why, "{text}");
    }
}

/// At `V`, FCS's checker accepts the plainest of each spelling [`APPLIED`]
/// keeps, where it does at the default version, each of [`uses_at`]' uses, and
/// every one's printing.
fn applied_at<V: Version>() {
    let mut files: Vec<(&str, String)> = plain_with(&APPLIED)
        .iter()
        .map(|text| ("", values_of(&[text])))
        .collect();
    let uses = uses_at(V::LANGUAGE).into_iter();
    files.extend(uses.map(|u| (DECLARATIONS, u.to_owned())));
    accepted_at::<V>(&files);
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            applied_at::<$version>();
        }
    )*};
}

per_version! {
    applied_check_at_v4_6: V4_6;
    applied_check_at_v4_7: V4_7;
    applied_check_at_v5_0: V5_0;
    applied_check_at_v6_0: V6_0;
    applied_check_at_v7_0: V7_0;
    applied_check_at_v8_0: V8_0;
    applied_check_at_v9_0: V9_0;
    applied_check_at_v10_0: V10_0;
    applied_check_at_v11_0: V11_0;
    applied_check_at_preview: Preview;
}
