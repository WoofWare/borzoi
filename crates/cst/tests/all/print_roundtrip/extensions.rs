//! Type extensions, `type T with …`: how one is written, and what its members
//! are.
//!
//! F# makes an extension part of the type where the two stand in one namespace
//! or module of one file, and otherwise compiles its members to functions of
//! the module it is in, which take the instance first. The text says only
//! which type it is, so the tree holds both alike and each table has both.
//!
//! * **How it is spelled** ([`EXTENSION`]). Every extension one or two
//!   spellings away from a plain one, over what stands before the type's name,
//!   the name and its type parameters, how the members are opened, and the
//!   members, is kept whole, and prints as a program that checks as it does,
//!   or is declined for what it holds ([`super::head`]).
//! * **What it means** ([`PROGRAMS`]). Whole files that use what an extension
//!   adds: each and its printing check alike.
//!
//! FCS's checker accepts every program, every plain spelling the tree keeps, and
//! their printings, at every version. A member itself is
//! [`super::members`]' to hold, which has members of extensions too.

use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_standalone_errors;
use super::head::Reading::{Declined, Kept};
use super::head::{Part, Reading, accepted_at, hold, plain_with};
use super::lower::lower_file_strict;
use super::members::{clean, printing_checks_as, reading, report};
use crate::common::par_map;

/// The parts of an extension: what is before the type's name, the name and its
/// type parameters, what opens the members, and the members, with what closes
/// them.
const EXTENSION: [Part; 4] = {
    const ACCESS: Reading = Declined("type extension: access");
    const MEMBERS: &str = "type extension: no members";
    [
        &[
            ("type ", Kept),
            ("type internal ", ACCESS),
            ("type private ", ACCESS),
            ("type public ", ACCESS),
        ],
        &[
            // Of the module the extension is in.
            ("R", Kept),
            ("``R``", Kept),
            ("``a b``", Kept),
            ("U", Kept),
            ("G<'t>", Kept),
            ("G<'u>", Kept),
            ("G<'T1>", Kept),
            ("G< 't >", Kept),
            ("P<'a, 'b>", Kept),
            ("P<'b, 'a>", Kept),
            ("E", Kept),
            ("I", Kept),
            // Of another.
            ("N.Q", Kept),
            ("N.H<'t>", Kept),
            ("List<'a>", Kept),
            ("System.Int32", Kept),
            ("System . Int32", Kept),
            ("System.``Int32``", Kept),
            ("System.String", Kept),
            ("Microsoft.FSharp.Data.UnitSystems.SI.UnitNames.metre", Kept),
            ("System.Collections.Generic.List<'a>", Kept),
            ("System.Collections.Generic.Dictionary<'k, 'v>", Kept),
            (
                "global.System.Int32",
                Declined("type extension: `global` in its type's name"),
            ),
        ],
        &[
            (" with\n    ", Kept),
            ("\n  with\n    ", Kept),
            (" with\n\n    // A comment.\n    ", Kept),
            (" with ", Kept),
        ],
        &[
            ("member this.New1 = 1\n", Kept),
            ("member _.New1 = 1\n", Kept),
            ("member this.New1 = 1\n  end\n", Kept),
            ("member this.New1 () = this\n", Kept),
            ("member this.New1 (a : int, b : int) = a\n", Kept),
            ("static member New1 = 1\n", Kept),
            ("static member New1 (a : int) (b : int) = a\n", Kept),
            ("static member New1 : int = 1\n", Kept),
            ("[<System.Obsolete>] member this.New1 = 1\n", Kept),
            ("[<CompiledName \"C\">] member this.New1 = 1\n", Kept),
            ("member this.New1 = 1\n    static member New2 = 2\n", Kept),
            (
                "member this.New1 (a : int) = 1\n    member this.New1 (a : string) = 2\n",
                Kept,
            ),
            ("member inline this.New1 = 1\n", Declined("member: inline")),
            ("member private this.New1 = 1\n", Declined("member: access")),
            (
                "member this.New1<'z> (z : 'z) = 1\n",
                Declined("member: type parameters"),
            ),
            (
                "member this.New1 with get () = 1\n",
                Declined("type member: property with accessors"),
            ),
            (
                "override this.ToString () = \"\"\n",
                Declined("type member: override"),
            ),
            ("end\n", Declined(MEMBERS)),
        ],
    ]
};

/// Each of `extensions` in a module of its own, after the types it may be of.
fn modules_of(extensions: &[&String]) -> String {
    let mut text =
        String::from("module N =\n    type Q = { X : int }\n    type H<'t> = { X : 't }\n");
    for (i, extension) in extensions.iter().enumerate() {
        text += &format!(
            "module M{i} =
    type R = {{ X : int }}
    type ``a b`` = {{ X : int }}
    type U = | A | B of int
    type G<'t> = {{ X : 't }}
    type P<'a, 'b> = {{ X : 'a; Y : 'b }}
    exception E of int
    type I =
        abstract Old : int
"
        );
        for line in extension.lines() {
            text += &format!("    {line}\n");
        }
    }
    text
}

#[test]
fn an_extension_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&EXTENSION, modules_of);
}

/// Whole files, each with an extension and what reads it.
const PROGRAMS: &[&str] = &[
    // Of a type of the same module, and of another's.
    "type R =\n    { X : int }\ntype R with\n    member this.M (a : int, b : int) = this.X + a\n    static member S (a : int) = a\nlet v (r : R) = r.M (1, 2) + R.S 1\n",
    "type System.Int32 with\n    member this.M (a : int, b : int) = this + a\n    static member S (a : int) = a\nlet v = (1).M (1, 2) + System.Int32.S 1\n",
    "module N =\n    type R = { X : int }\nmodule P =\n    type N.R with\n        member this.M = this.X\n    let v (r : N.R) = r.M\nopen P\nlet w (r : N.R) = r.M\n",
    // How arguments are grouped.
    "type System.Int32 with\n    member this.F () = 0\n    member this.G (a : int, b : int) = 1\n    member this.H ((a : int, b : int)) = 2\n    member this.I (a : int) (b : int) = 3\nlet v = (1).F () + (1).G (1, 2) + (1).H ((1, 2)) + (1).I 1 2\n",
    "type System.Int32 with\n    static member F () = 0\n    static member G (a : int, b : int) = 1\n    static member H ((a : int, b : int)) = 2\n    static member I (a : int) (b : int) = 3\nlet v = System.Int32.F () + System.Int32.G (1, 2) + System.Int32.H ((1, 2)) + System.Int32.I 1 2\n",
    // Overloads, among them and with the type's own.
    "type System.Int32 with\n    member this.F (a : int) = 0\n    member this.F (a : string) = \"\"\n    member this.F (a : int, b : int) = 'a'\n    member this.F ((a : string, b : int)) = 1.0\nlet v = (1).F 1, (1).F \"\", (1).F (1, 2), (1).F ((\"\", 2))\n",
    "type R =\n    { X : int }\n    member this.F (a : int) = 0\ntype R with\n    member this.F (a : string) = \"\"\nlet v (r : R) = r.F 1, r.F \"\"\n",
    "type System.Int32 with\n    member this.ToString (a : int, b : int, c : int) = 'a'\nlet v = (1).ToString (), (1).ToString (1, 2, 3)\n",
    // Type parameters, by the type's names for them and by others.
    "type List<'a> with\n    member this.Fst (d : 'a) : 'a = match this with x :: _ -> x | [] -> d\n    static member Mk (x : 'a) (y : 'b) = [ x ], y\nlet v = [ 1 ].Fst 2, List<int>.Mk 1 \"\"\n",
    "type G<'t> =\n    { X : 't }\ntype G<'u> with\n    member this.Get () : 'u = this.X\n    static member Mk (x : 'u) : G<'u> = { X = x }\nlet v = (G<int>.Mk 1).Get ()\n",
    "type P<'a, 'b> =\n    { X : 'a; Y : 'b }\ntype P<'x, 'y> with\n    member this.Fst () : 'x = this.X\n    member this.Snd () : 'y = this.Y\nlet v = { X = 1; Y = \"\" }.Fst (), { X = 1; Y = \"\" }.Snd ()\n",
    "type System.Collections.Generic.Dictionary<'k, 'v> with\n    member this.Has (k : 'k) = this.ContainsKey k\nlet v (d : System.Collections.Generic.Dictionary<int, string>) = d.Has 1\n",
    // Members that read each other, before and after F# has checked the one read.
    "type System.Int32 with\n    member this.Fact (n : int) : int = if n = 0 then this else n * this.Fact (n - 1)\n    member this.Later () = this.After 1\n    member this.After (n : int) = n\n",
    "type R =\n    { X : int }\ntype R with\n    member this.A () : int = this.B ()\n    member this.B () : int = this.A ()\ntype R with\n    member this.C () = this.A ()\n",
    // A function in a member's body, which F# makes no part of its arity.
    "type System.Int32 with\n    member this.F = fun (z : int) -> z\n    member this.G () = fun (z : int) -> z\n    member this.H () = (fun (1 | 2) -> 1)\n",
    // Attributes and names.
    "type System.Int32 with\n    [<System.Obsolete \"no\">]\n    member this.F () = 1\n    [<CompiledName \"H\">]\n    member this.G () = 1\n",
    "type ``a b`` =\n    { X : int }\ntype ``a b`` with\n    member ``c d``.``e f`` (``g h`` : int) = ``c d``.X + ``g h``\n",
    "type System.Int32 with\n    member this.op_Addition (o : int) = o\n    member this.Item (i : int) = i\n",
    // The plugins' own shape, and where it may stand.
    "namespace A\ntype R = { X : int }\n[<AutoOpen>]\nmodule internal Ext =\n    type R with\n        /// Parse.\n        static member jsonParse (node : string) : R =\n            failwith \"no\"\nmodule Use =\n    let v = R.jsonParse \"\"\n",
    "namespace A\ntype R = { X : int }\ntype R with\n    member this.M = this.X\n",
    "module rec M\ntype R with\n    member this.M = this.X\ntype R = { X : int }\n",
    "module rec M\nlet f (r : R) = r.M\ntype R = { X : int }\ntype R with\n    member this.M = this.X\n",
];

/// Each program's printing checks as the program does.
#[test]
fn a_program_with_an_extension_checks_as_its_printing() {
    let failures = par_map(PROGRAMS.len(), |i| {
        printing_checks_as(PROGRAMS[i], &clean(PROGRAMS[i])).err()
    });
    report(failures.into_iter().flatten().collect());
}

/// What an extension of the tree's is not.
#[test]
fn what_the_tree_does_not_hold_is_declined() {
    const GROUP: &str = "type extension: in a group";
    let host = "type R = { X : int }\n";
    let texts = [
        (
            "type R with\n    member this.M = 1\nand System.Int32 with\n    member this.N = 1\n",
            GROUP,
        ),
        (
            "type Q = { Y : int }\nand R with\n    member this.M = 1\n",
            GROUP,
        ),
        (
            "type R with\n    member this.M = 1\nand Q = { Y : int }\n",
            GROUP,
        ),
    ];
    for (text, why) in texts {
        let text = format!("{host}{text}");
        clean(&text);
        let lowered =
            lower_file_strict::<DefaultVersion>(&reading(&text, DefaultVersion::LANGUAGE));
        assert_eq!(lowered.expect_err(&text).0, why, "{text}");
    }
}

/// An extension that names a type parameter twice is one the tree refuses, as
/// F# does of a type of the same file and of any other (FS0037).
#[test]
fn a_type_parameter_named_twice_is_refused() {
    let lang = DefaultVersion::LANGUAGE;
    for (before, name) in [
        ("type P<'a, 'b> = { X : 'a; Y : 'b }\n", "P"),
        ("", "System.Collections.Generic.Dictionary"),
    ] {
        let text = format!("{before}type {name}<'a, 'a> with\n    member this.M = 1\n");
        let errors = check_standalone_errors(&text, lang);
        assert!(
            errors.iter().any(|(_, c, _)| *c == 37),
            "{errors:?}: {text}"
        );
        let lowered = lower_file_strict::<DefaultVersion>(&reading(&text, lang));
        assert_eq!(
            lowered.expect_err(&text).0,
            "type: a type parameter twice",
            "{text}"
        );
    }
}

/// What F# refuses of an extension that the tree admits, each with a number of
/// its own: a type of the wrong number of parameters (FS0957), or none of that
/// name (FS0039); an abbreviation (FS0964); an extension in a namespace of a
/// type defined outside it (FS0644); and a member the type has (FS0438).
#[test]
fn f_sharp_reports_what_the_tree_leaves_to_it() {
    const REFUSED: &[(&str, i64)] = &[
        (
            "type G<'t> = { X : 't }\ntype G with\n    member this.M = 1\n",
            957,
        ),
        (
            "type R = { X : int }\ntype R<'a> with\n    member this.M = 1\n",
            957,
        ),
        ("type Nope with\n    member this.M = 1\n", 39),
        ("type A = int\ntype A with\n    member this.M = 1\n", 964),
        (
            "namespace A\ntype System.Int32 with\n    member this.M = 1\n",
            644,
        ),
        (
            "type R = { X : int }\ntype R with\n    member this.M = 1\n    member this.M = 2\n",
            438,
        ),
    ];
    let lang = DefaultVersion::LANGUAGE;
    let failures = REFUSED.iter().filter_map(|(text, code)| {
        lower_file_strict::<DefaultVersion>(&reading(text, lang))
            .unwrap_or_else(|why| panic!("declined for {why:?}: {text}"));
        let errors = check_standalone_errors(text, lang);
        let reported = errors.iter().any(|(_, c, _)| c == code);
        (!reported).then(|| format!("{errors:?}, not FS{code:04}: {text}"))
    });
    report(failures.collect());
}

/// At `V`, FCS's checker accepts the plainest of each spelling [`EXTENSION`]
/// keeps, where it does at the default version, each program, and every one's
/// printing.
fn extensions_at<V: Version>() {
    let mut files: Vec<(&str, String)> = plain_with(&EXTENSION)
        .iter()
        .filter(|text| V::LANGUAGE > V4_6::LANGUAGE || !text.contains("member _."))
        .map(|text| ("", modules_of(&[text])))
        .collect();
    files.extend(PROGRAMS.iter().map(|p| ("", (*p).to_owned())));
    accepted_at::<V>(&files);
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            extensions_at::<$version>();
        }
    )*};
}

per_version! {
    extensions_check_at_v4_6: V4_6;
    extensions_check_at_v4_7: V4_7;
    extensions_check_at_v5_0: V5_0;
    extensions_check_at_v6_0: V6_0;
    extensions_check_at_v7_0: V7_0;
    extensions_check_at_v8_0: V8_0;
    extensions_check_at_v9_0: V9_0;
    extensions_check_at_v10_0: V10_0;
    extensions_check_at_v11_0: V11_0;
    extensions_check_at_preview: Preview;
}
