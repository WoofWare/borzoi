//! A full name, `global.N.I`: where F# takes one, and what it means.
//!
//! F# looks a name such as `N.I` up in the namespaces that are open before it tries
//! the root. Every use here is after `open Outer`, and `Outer` has a namespace `N` of
//! its own, so a name means the real `N` only if it starts with `global.`.
//!
//! * **Every position** ([`USES`]). Each use checks as its printing does, and FCS's
//!   checker accepts both at every version.
//! * **What it means.** Without its `global.`, each use is another program, or none.
//! * **One name after `global`** ([`OF_THE_ROOT`]). This works for a type, a module or an
//!   attribute ([`borzoi_print::names::EntityRef`]). In an expression F# ignores the
//!   `global`, and in a pattern it refuses the name, so
//!   [`borzoi_print::names::ValueRef`] has at least two names ([`ONE_VALUE_NAME`]).
//! * **Nowhere else** ([`REFUSED`]). F# refuses `global.` in every position where the
//!   tree has a plain path, and `global` with nothing after it.

use std::io::Write as _;

use borzoi_print::print_impl_file;
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};

use super::check::check_standalone_errors;
use super::check_level::{SourceKind, check, compare};
use super::head::{accepted_at, uses_check_as_their_printings};
use super::lower::lower_file_strict;
use super::members::{clean, reading, report, tree_of};
use crate::common::{fcs_xml_docs, par_map};

/// The real `N`, and the `N` that `open Outer` puts before the real one. Wherever they
/// can, the two of a name have different types.
const DECLARATIONS: &str = "\
namespace N
type I =
    abstract M : int -> int
type IG<'T> =
    abstract G : 'T -> int
type R = { X : int; Y : int }
type RG<'T> = { Z : 'T }
type U =
    | A of int
    | B
type E =
    | Red = 0
type SpecialAttribute () =
    inherit System.Attribute ()
type C (n : int) =
    static let mutable p = 1
    static member P with get () = p and set (v : int) = p <- v
    static member F (x : int) : int = x
    static member G<'T> (x : 'T) : int = 1
    member this.Q = n
type D<'T> () =
    static member S : int = 1
exception Ex of int
type Builder () =
    member this.Return (x : int) = x
module Mod =
    let f (x : int) : int = x
    let mutable v = 1
    [<Literal>]
    let L = 1
    let (|Even|_|) (x : int) = if x % 2 = 0 then Some x else None
    let (|DivBy|_|) (n : int) (x : int) = if x % n = 0 then Some x else None
    let g<'T> (x : 'T) : int = 1
    let r = { X = 1; Y = 2 }
    let b = Builder ()
    let xs = [ 1 ]

namespace Outer.N
type I =
    abstract M : int -> int
type IG<'T> =
    abstract G : 'T -> int
type R = { X : string; Y : string }
type RG<'T> = { Z : string }
type U =
    | A of string
    | B
type E =
    | Red = 0
type SpecialAttribute () =
    inherit System.Attribute ()
type C (n : string) =
    static let mutable p = \"\"
    static member P with get () = p and set (v : string) = p <- v
    static member F (x : int) : string = \"\"
    static member G<'T> (x : 'T) : string = \"\"
    member this.Q = n
type D<'T> () =
    static member S : string = \"\"
exception Ex of string
type Builder () =
    member this.Return (x : string) = x
module Mod =
    let f (x : int) : string = \"\"
    let mutable v = \"\"
    [<Literal>]
    let L = 1
    let (|Even|_|) (x : int) = if x % 2 = 0 then Some \"\" else None
    let (|DivBy|_|) (n : int) (x : int) = if x % n = 0 then Some \"\" else None
    let g<'T> (x : 'T) : string = \"\"
    let r = { X = \"\"; Y = \"\" }
    let b = Builder ()
    let xs = [ \"\" ]

";

/// Declarations of a module after `open Outer`, each with at least one full name, in
/// every position of the tree that holds one.
const USES: &[&str] = &[
    // Types.
    "let t (x : global.N.R) = x.X + 1",
    "let t (x : global.N.RG<int>) = x.Z + 1",
    "let t (x : list<global.N.R>) = 1",
    "let t (x : global.N.R[]) = 1",
    "let t (x : global.N.R * int -> global.N.R) = 1",
    "type T = global.N.R",
    "type T = { F : global.N.R }",
    "type T =\n    | T1 of global.N.R",
    "type T =\n    abstract S : global.N.R -> int",
    "exception T of global.N.R",
    "let t (x : obj) = x :? global.N.I",
    "let t (x : obj) = (x :?> global.N.I).M 1",
    "let t (x : global.N.I) = x :> global.System.Object",
    // Expressions.
    "let t : int = global.N.Mod.f 1",
    "let t : int -> int = global.N.Mod.f",
    "let t = (global.N.Mod.f 1).GetHashCode ()",
    "let t = global.N.U.A 1",
    "let t = global.N.A 1",
    "let t = int global.N.E.Red",
    "let t : int = global.N.C.P",
    "let t : int = global.N.C.F (1)",
    "let t : int = global.N.C.F (x = 1)",
    "let t = (global.N.C (1)).Q",
    "let t () : int = raise (global.N.Ex 1)",
    "let t = [ global.N.Mod.L; 2 ]",
    "let t = [ global.N.Mod.L .. 3 ]",
    "let t = global.N.Mod.b { return 1 }",
    "let t () = for i in global.N.Mod.xs do ignore i",
    "let t = { global.N.Mod.r with Y = 3 }",
    "let t = new global.N.C (1)",
    "let t = new global.N.D<int> ()",
    "let t = { new global.N.I with member this.M x = x }",
    "let t = { new global.N.IG<int> with member this.G x = x }",
    // What is given types.
    "let t = global.N.Mod.g<int> 1",
    "let t = global.N.Mod.g<global.N.R>",
    "let t = global.N.D<int>.S",
    "let t = global.N.D<int> ()",
    "let t = global.N.C.G<int> (1)",
    // What is assigned to.
    "let t () = global.N.C.P <- 2",
    "let t () = global.N.Mod.v <- 2",
    // Patterns.
    "let t x = match x with | global.N.U.A y -> y + 1 | _ -> 0",
    "let t x = match x with | global.N.A y -> y + 1 | _ -> 0",
    "let t x = match x with | global.N.U.B -> 1 | _ -> 0",
    "let t x = match x with | global.N.E.Red -> 1 | _ -> 0",
    "let t x = match x with | global.N.Mod.Even y -> y + 1 | _ -> 0",
    "let t x = match x with | global.N.Mod.DivBy global.N.Mod.L y -> y | _ -> 0",
    "let t () = try 1 with | global.N.Ex y -> y + 1",
    "let t (x : obj) = match x with | :? global.N.R -> 1 | _ -> 0",
    "let t = fun (x, global.N.U.B) -> 1",
    // Declarations.
    "open global.N\nlet t : int = Mod.f 1",
    "open global.N.Mod\nlet t : int = f 1",
    "open global.System\nlet t : Int32 = 1",
    "module M2 = global.N.Mod\nlet t : int = M2.f 1",
    "[<global.N.Special>]\ntype T = { F : int }",
    "[<global.N.SpecialAttribute>]\nlet t = 1",
    "type T = { [<global.N.Special>] F : int }",
    "type T =\n    { F : int }\n    interface global.N.I with\n        member this.M x = x",
    "type T =\n    { F : int }\n    interface global.N.IG<int> with\n        member this.G x = x",
    "type global.N.R with\n    member this.Sum = this.X + this.Y",
    "type global.N.RG<'T> with\n    member this.Z2 = this.Z",
];

/// As [`USES`], from F# 5.0.
const USES_FROM_5: &[&str] = &[
    "let t = nameof global.N.Mod.f",
    "let t = nameof (global.N.Mod.f : int -> int)",
];

fn uses_at(lang: LanguageVersion) -> Vec<String> {
    let from_5: &[_] = match lang >= LanguageVersion::V5_0 {
        true => USES_FROM_5,
        false => &[],
    };
    USES.iter()
        .chain(from_5)
        .map(|text| of_a_file(text))
        .collect()
}

/// `declarations` in a module of a namespace, after `open Outer`.
fn of_a_file(declarations: &str) -> String {
    let lines = declarations.lines().map(|line| format!("    {line}\n"));
    let declarations: String = lines.collect();
    format!("namespace Use\nopen Outer\nmodule T =\n{declarations}")
}

/// Each use checks as its printing does.
#[test]
fn a_full_name_checks_as_its_printing() {
    let uses = uses_at(DefaultVersion::LANGUAGE);
    let uses: Vec<&str> = uses.iter().map(String::as_str).collect();
    uses_check_as_their_printings(DECLARATIONS, &uses);
}

/// No use is the same program without its `global.`: the names would mean what is in
/// `Outer`, and F# may not say so.
#[test]
fn a_name_without_global_means_something_else() {
    let uses = uses_at(DefaultVersion::LANGUAGE);
    let verdicts = par_map(uses.len(), |i| {
        let plain = uses[i]
            .replace("global.N.", "N.")
            .replace("open global.N\n", "open N\n");
        if plain == uses[i] {
            // `Outer` has no `System`.
            assert!(plain.contains("open global.System"), "{plain}");
            return "not compared".to_owned();
        }
        let of_use = clean(&format!("{DECLARATIONS}{}", uses[i]));
        let of_plain = check(&format!("{DECLARATIONS}{plain}"), SourceKind::File);
        compare(&of_use, &of_plain).to_string()
    });
    let same = uses.iter().zip(&verdicts).filter(|(_, v)| *v == "same");
    let same: Vec<&String> = same.map(|(text, _)| text).collect();
    assert!(same.is_empty(), "{same:#?}");
    // F# accepts some of them all the same. This is the mock that implements the wrong
    // interface.
    let silent = |text: &str| {
        let at = uses.iter().position(|u| *u == of_a_file(text));
        verdicts[at.expect("a use")].starts_with("differ")
    };
    assert!(silent(
        "let t = { new global.N.I with member this.M x = x }"
    ));
    assert!(silent(
        "type T =\n    { F : int }\n    interface global.N.I with\n        member this.M x = x"
    ));
}

/// The root's own declarations, and what `open Outer` puts before them. F# doesn't find
/// a declaration of the root in the same file from `global`, so they are in other files
/// than the uses.
const ROOT: [&str; 2] = [
    "\
namespace global
type C () =
    member this.Q = 1
type G<'T> () =
    member this.Q = 1
type R = { X : int }
type U = | A of int
type I =
    abstract M : int -> int
exception Ex of int
type MarkAttribute (n : int) =
    inherit System.Attribute ()
module M =
    let mutable v = 1
",
    "\
namespace Outer
type C () =
    member this.Q = \"\"
type G<'T> () =
    member this.Q = \"\"
type R = { X : string }
type U = | A of string
type I =
    abstract M : string -> string
exception Ex of string
type MarkAttribute (n : string) =
    inherit System.Attribute ()
module M =
    let mutable v = \"\"
",
];

/// Uses of the root's own declarations, in every position that can have one name after
/// `global`, and of two names that start with one of them. Each is an error if the name
/// means what is in `Outer`.
const OF_THE_ROOT: &[&str] = &[
    "let t (x : global.R) = x.X + 1",
    "let t (x : global.G<int>) = x.Q + 1",
    "type T = global.R\nlet t (x : T) = x.X + 1",
    "let t (x : obj) = (x :?> global.R).X + 1",
    "let t = (new global.C ()).Q + 1",
    "let t = (new global.G<int> ()).Q + 1",
    "let t = { new global.I with member this.M x = x + 1 }",
    "type T =\n    { F : int }\n    interface global.I with\n        member this.M x = x + 1",
    "[<global.Mark(1)>]\ntype T = { F : int }",
    "[<global.MarkAttribute(1)>]\ntype T = { F : int }",
    "open global.M\nlet t = v + 1",
    "module M2 = global.M\nlet t = M2.v + 1",
    "type global.R with\n    member this.X2 = this.X + 1",
    "let t = global.M.v + 1",
    "let t () = global.M.v <- 2",
    "let t x = (global.U.A 1 = x)",
    "let t x = match x with | global.U.A y -> y + 1",
];

/// One name after `global` in an expression or a pattern. The tree has none of these.
const ONE_VALUE_NAME: &[(&str, Option<i64>)] = &[
    // F# ignores the `global`, so these are of what is in `Outer`. Hence no error.
    ("let t = (global.C ()).Q.Length", None),
    ("let t = (global.G<int> ()).Q.Length", None),
    ("let t = global.A \"\"", None),
    (
        "let t (x : int) =\n    let mutable y = x\n    global.y <- 2\n    y",
        None,
    ),
    // Here it doesn't find the name at all.
    ("let t x = match x with | global.A y -> y", Some(39)),
    ("let t () = try 1 with | global.Ex y -> 2", Some(39)),
    ("let t x = match x with | global.y -> 1", Some(39)),
];

/// The errors that F# reports in a project of [`ROOT`]'s files and then `text`.
fn errors_after_the_root(text: &str, lang: LanguageVersion) -> Vec<String> {
    #[derive(Debug, serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Checked {
        diagnostics: Vec<serde_json::Value>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Response {
        files: Vec<Checked>,
        diagnostics: Vec<serde_json::Value>,
    }
    let files = [ROOT[0], ROOT[1], text].map(|text| {
        let mut file = tempfile::Builder::new()
            .prefix("Checked")
            .suffix(".fs")
            .tempfile()
            .expect("create tempfile");
        file.write_all(text.as_bytes()).expect("write source");
        file
    });
    let paths = files.each_ref().map(|file| file.path());
    let response = fcs_xml_docs(&paths, &lang.to_string());
    let response: Response =
        serde_json::from_str(&response).unwrap_or_else(|why| panic!("{why} in {response}"));
    assert_eq!(response.files.len(), files.len());
    let of_files = response.files.into_iter().flat_map(|file| file.diagnostics);
    let all = of_files.chain(response.diagnostics);
    let errors = all.filter(|d| d["Severity"] == "Error");
    errors.map(|d| d.to_string()).collect()
}

/// A name of the root's own works with one name after `global`, and so does its printing.
fn of_the_root<V: Version>() {
    let failures = par_map(OF_THE_ROOT.len(), |i| {
        let text = of_a_file(OF_THE_ROOT[i]);
        let printed = print_impl_file(&tree_of::<V>(&text));
        [text, printed].into_iter().find_map(|text| {
            let errors = errors_after_the_root(&text, V::LANGUAGE);
            (!errors.is_empty()).then(|| format!("{errors:?}\n{text}"))
        })
    });
    report(failures.into_iter().flatten().collect());
    // The names do differ: `Outer` is what F# finds without the `global.`.
    let plain = of_a_file(&OF_THE_ROOT[0].replace("global.", ""));
    assert_ne!(errors_after_the_root(&plain, V::LANGUAGE), [""; 0]);
}

#[test]
fn a_value_has_two_names_after_global() {
    let lang = DefaultVersion::LANGUAGE;
    let failures = par_map(ONE_VALUE_NAME.len(), |i| {
        let (text, code) = ONE_VALUE_NAME[i];
        let text = of_a_file(text);
        let errors = errors_after_the_root(&text, lang);
        let is_as_expected = match code {
            None => errors.is_empty(),
            Some(code) => errors
                .iter()
                .any(|e| e.contains(&format!("\"ErrorNumber\":{code},"))),
        };
        if !is_as_expected {
            return Some(format!("F# reports {errors:?}, and not {code:?}:\n{text}"));
        }
        let lowered = lower_file_strict::<DefaultVersion>(&reading(&text, lang));
        (lowered.as_ref().err().map(|why| why.0) != Some(ONE_NAME))
            .then(|| format!("{lowered:?}:\n{text}"))
    });
    report(failures.into_iter().flatten().collect());
}

/// Texts that F# refuses, with the error, and what the lowering says if F#'s parser
/// takes one. No tree prints as any of them.
const REFUSED: &[(&str, i64, Option<&str>)] = &[
    // The positions of a plain path.
    (
        "let t = { global.N.R.X = 1; Y = 2 }",
        1126,
        Some(NOT_A_NAME),
    ),
    (
        "let t = { global.N.X = 1; global.N.Y = 2 }",
        1126,
        Some(NOT_A_NAME),
    ),
    (
        "let t (r : global.N.R) = { r with global.N.R.X = 1 }",
        10,
        None,
    ),
    ("let t { global.N.R.X = x } = x", 1126, Some(NOT_A_NAME)),
    (
        "let t : string -> int = _.global.Length",
        39,
        Some(NOT_A_NAME),
    ),
    // Nothing after it.
    ("let t = global", 1126, Some("expr: `global` alone")),
    ("let t (x : global) = 1", 1126, Some(EMPTY)),
    ("open global", 1126, Some(EMPTY)),
    ("module M2 = global", 1126, Some(EMPTY)),
    ("[<global>]\nlet t = 1", 1126, Some(EMPTY)),
    ("let t () = global <- 1", 1126, None),
    ("let t x = match x with | global -> 1", 10, None),
    (
        "type global with\n    member this.New = 1",
        1126,
        Some(EMPTY),
    ),
    // Anywhere but first.
    ("let t = N.global.Mod.f 1", 1126, None),
    ("let t = global.global.N.Mod.f 1", 1126, None),
    // The name in backticks is an ordinary one.
    ("let t = ``global``.N.Mod.f 1", 39, None),
];

const EMPTY: &str = "name: empty path";
const NOT_A_NAME: &str = "name: not an identifier";
const ONE_NAME: &str = "name: `global.` with one name after it";

#[test]
fn what_fsharp_refuses_has_no_tree() {
    let lang = DefaultVersion::LANGUAGE;
    let failures = par_map(REFUSED.len(), |i| {
        let (text, code, declined) = REFUSED[i];
        let text = of_a_file(text);
        let errors = check_standalone_errors(&format!("{DECLARATIONS}{text}"), lang);
        if !errors.iter().any(|(_, c, _)| *c == code) {
            return Some(format!("F# reports {errors:?} and not {code}:\n{text}"));
        }
        let declined = declined?;
        let lowered = lower_file_strict::<DefaultVersion>(&reading(&text, lang));
        (lowered.as_ref().err().map(|why| why.0) != Some(declined))
            .then(|| format!("{lowered:?}, and not {declined}:\n{text}"))
    });
    report(failures.into_iter().flatten().collect());
}

/// At `V`, FCS's checker accepts each use and its printing.
fn accepted<V: Version>() {
    of_the_root::<V>();
    let uses = uses_at(V::LANGUAGE).into_iter();
    accepted_at::<V>(&uses.map(|text| (DECLARATIONS, text)).collect::<Vec<_>>());
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            accepted::<$version>();
        }
    )*};
}

per_version! {
    full_names_check_at_v4_6: V4_6;
    full_names_check_at_v4_7: V4_7;
    full_names_check_at_v5_0: V5_0;
    full_names_check_at_v6_0: V6_0;
    full_names_check_at_v7_0: V7_0;
    full_names_check_at_v8_0: V8_0;
    full_names_check_at_v9_0: V9_0;
    full_names_check_at_v10_0: V10_0;
    full_names_check_at_v11_0: V11_0;
    full_names_check_at_preview: Preview;
}
