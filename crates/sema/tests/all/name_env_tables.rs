//! The model of F#'s name environment ([`name_env`](crate::name_env)) held to
//! F#'s own tables, entry by entry, for small programs.
//!
//! At each name that F# looks up in a program, every table of both sides has to
//! have the same for each of the five names that the programs are about, newest
//! first ([`compare`]). The five are in no library that the programs reference,
//! which the tables show by themselves: an entry from a reference would be one
//! that the model doesn't have.

use std::collections::BTreeSet;

use crate::name_env::compare::{Compared, Project, compare, whole_text};

/// Programs, each of one or more files, that the model follows in full.
const FOLLOWED: &[(&str, &[&str])] = &[
    (
        "a recursive group, whose first is the newest",
        &[
            "module P\nlet rec (|X|Y|) (a: int) = if a = 1 then X else Y\nand (|Y|Z|) (a: int) = if a = 1 then Y else Z\nlet p () = id\n",
        ],
    ),
    (
        "a literal of a recursive group",
        &[
            "module P\nlet rec [<Literal>] X = 1\nand (|X|Y|) (a: int) = if a = 1 then X else Y\nlet p () = id\n",
        ],
    ),
    (
        "a struct with a case of its own",
        &["module P\nlet X = 1\n[<Struct>]\ntype X = Y\nlet p () = id\n"],
    ),
    (
        "the names of a struct tuple, a tuple and a function",
        &[
            "module P\ntype X = (struct (int * int))\ntype Y = int * int\ntype Z = int -> int\nlet p () = id\n",
        ],
    ),
    (
        "a delegate and an empty struct",
        &["module P\ntype X = delegate of int -> int\ntype Y = struct end\nlet p () = id\n"],
    ),
    (
        "a record whose labels need its name",
        &[
            "module P\n[<RequireQualifiedAccess>]\ntype N = { X: int }\ntype M = { Y: int }\nlet p () = id\n",
        ],
    ),
    (
        "names in backticks",
        &[
            "module P\nlet ``X`` = 1\ntype ``Y``() = class end\nmodule ``Z`` =\n    let ``Y`` = 2\nopen ``Z``\nlet p () = id\n",
        ],
    ),
    (
        "a private module at the head of a file",
        &[
            "module private N.X\nlet Y = 1\n",
            "module N.Z\nopen X\nlet p () = id\n",
            "module M\nopen N\nlet p () = id\n",
        ],
    ),
    (
        "an abbreviation of a type with arguments",
        &[
            "module P\ntype X = { Y: int }\ntype X<'a>() = class end\ntype N = X<int>\ntype M = X\nlet p () = id\n",
        ],
    ),
    (
        "an attribute's whole name",
        &[
            "module P\n[<LiteralAttribute>]\nlet X = 1\n[<StructAttribute>]\ntype Y = { Z: int }\nlet p () = id\n",
        ],
    ),
    (
        "the project's own attribute",
        &[
            "module P\ntype LiteralAttribute() =\n    inherit System.Attribute()\n[<Literal>]\nlet X = 1\nlet p () = id\n",
        ],
    ),
    (
        "what declares nothing",
        &["module P\nlet X = 1\nlet _ = 2\nlet () = ()\nlet (Y) = 3\ndo ()\nlet p () = id\n"],
    ),
    (
        "a path from the root",
        &[
            "module N.X\nlet Y = 1\n",
            "module P\nmodule N =\n    let Z = 1\nopen global.N\nopen global.N.X\nlet p () = id\n",
        ],
    ),
    (
        "a partial active pattern",
        &["module P\nlet (|X|_|) (a: int) = if a = 1 then Some X else None\nlet p () = id\n"],
    ),
    (
        "a file's own namespace with the keyword's name",
        &[
            "namespace ``global``.X\nmodule Y =\n    let Z = 1\n",
            "module P\nlet p () = id\n",
        ],
    ),
];

/// Programs in each of which a form that the model doesn't follow gives one of the
/// names a newer meaning than the one that the model knows of.
const HIDDEN: &[(&str, &[&str])] = &[
    (
        "the statics of an opened type",
        &["module P\ntype T() =\n    static member X = 1\nlet X = 2\nopen type T\nlet p () = id\n"],
    ),
    (
        "a module on a path, which is recursive",
        &[
            "module P\nmodule N =\n    module rec M =\n        let X = 1\nlet X = 2\nopen N.M\nlet p () = id\n",
        ],
    ),
    (
        "a recursive module that opens itself",
        &["module P\nlet X = 2\n[<AutoOpen>]\nmodule rec M =\n    let X = 1\nlet p () = id\n"],
    ),
    (
        "what is inside a recursive module",
        &["module P\nlet X = 2\nmodule rec M =\n    let X = 1\n    let p () = id\n"],
    ),
    (
        "a file that is a recursive module",
        &[
            "module rec N.M\nlet X = 1\n",
            "module P\nlet X = 2\nopen N.M\nlet p () = id\n",
        ],
    ),
    (
        "a part of a file that is a recursive namespace",
        &[
            "namespace rec N\nmodule X =\n    let Y = 1\n",
            "module P\nmodule X = begin end\nopen N\nlet p () = id\n",
        ],
    ),
    (
        "a pattern",
        &["module P\nlet X = 2\nmodule M =\n    let (X, _) = 1, 2\nopen M\nlet p () = id\n"],
    ),
    (
        "a measure",
        &[
            "module P\ntype X = { Y: int }\nmodule M =\n    [<Measure>] type X\nopen M\nlet p () = id\n",
        ],
    ),
    (
        "a type that opens itself",
        &[
            "module P\nlet X = 2\n[<AutoOpen>]\ntype T() =\n    static member X = 1\nlet p () = id\n",
        ],
    ),
    (
        "a member's body, which has its parameters",
        &["module P\nlet X = 2\ntype T() =\n    member _.M(X: int) = id X\n"],
    ),
    (
        "an exception's members",
        &["module P\nlet X = 2\nexception X of int with\n    member this.P = id 1\n"],
    ),
    (
        "a measure that is another's",
        &["module P\n[<Measure>] type N\n[<Measure>] type X = N\nlet p () = id\n"],
    ),
    (
        "an attribute of the project by its path",
        &[
            "module P\nmodule Q =\n    type AutoOpenAttribute() =\n        inherit System.Attribute()\nlet X = 2\n[<Q.AutoOpen>]\nmodule M =\n    let X = 1\nlet p () = id\n",
        ],
    ),
    (
        "an attribute by another name",
        &[
            "module P\ntype AO = AutoOpenAttribute\nlet X = 2\n[<AO>]\nmodule M =\n    let X = 1\nlet p () = id\n",
        ],
    ),
    (
        "a literal by another name",
        &["module P\ntype LI = LiteralAttribute\n[<LI>]\nlet X = 1\nlet p () = id\n"],
    ),
    (
        "another name for something on a path",
        &[
            "module P\nlet X = 1\nmodule N =\n    type Y() = class end\ntype X = N.Y\nlet p () = id\n",
        ],
    ),
    (
        "an abbreviation of something unknown",
        &["module P\nmodule X = begin end\nmodule rec N = begin end\nmodule X = N\n"],
    ),
    (
        "an exception with another name",
        &["module P\nlet X = 2\nexception X = System.ArgumentException\nlet p () = id\n"],
    ),
    (
        "an external function",
        &[
            "module P\nlet X = 2\nmodule M =\n    [<System.Runtime.InteropServices.DllImport(\"c\")>]\n    extern int X()\nopen M\nlet p () = id\n",
        ],
    ),
    (
        "a type that a recursive value's type names",
        &["module P\ntype T = int\nlet rec X : T = id 1\n"],
    ),
    (
        "a type parameter's constraint",
        &["module P\ntype T() = class end\ntype X<'a when 'a :> T> = { Y: 'a }\n"],
    ),
    (
        "a local value",
        &["module P\nlet X = 2\nlet q () =\n    let X = 1\n    id X\n"],
    ),
    ("a parameter", &["module P\nlet X = 2\nlet q X = id X\n"]),
    (
        "a function's parameter",
        &["module P\nlet X = 2\nlet q = fun X -> id X\n"],
    ),
    (
        "a pattern's second name",
        &["module P\nlet X = 2\nlet q (_ as X) = id X\n"],
    ),
    (
        "a counter",
        &["module P\nlet X = 2\nlet q () =\n    for X = 1 to 2 do\n        ignore X\n"],
    ),
    (
        "an attribute that the group declares",
        &[
            "module P\ntype StructAttribute() =\n    inherit System.Attribute()\nand [<Struct>] X = { Y: int }\nlet p () = id\n",
        ],
    ),
    (
        "a loop's name",
        &[
            "module P\nlet X = 2\nlet q () =\n    for X in [ 1 ] do\n        ignore X\n    for X = 1 to 2 do\n        ignore X\n",
        ],
    ),
    (
        "a case's name for its value",
        &[
            "module P\nlet X = 2\nlet q a =\n    match a with\n    | Some X -> id X\n    | None -> 0\n",
        ],
    ),
    (
        "a custom operation",
        &[
            "module P\nlet X = 2\ntype B() =\n    member _.Yield(()) = 0\n    [<CustomOperation(\"X\")>]\n    member _.O(s: int, a: int) = s + a\nlet b = B()\nlet q = b { X (id 1) }\n",
        ],
    ),
];

fn compare_program(what: &str, files: &[&str]) -> Compared {
    let files: Project = files
        .iter()
        .map(|text| ((*text).to_owned(), BTreeSet::new()))
        .collect();
    let outcome = compare("name_env_program", &files);
    let outcome = outcome.unwrap_or_else(|| panic!("F# accepts {what}"));
    if let Some(difference) = &outcome.difference {
        panic!("{what}:\n{}\n{difference}", whole_text(&files));
    }
    outcome
}

/// All of the tables are F#'s for each of [`FOLLOWED`].
#[test]
fn each_form_that_is_followed_is_as_f_sharp_has_it() {
    for (what, files) in FOLLOWED {
        let outcome = compare_program(what, files);
        assert_eq!(outcome.unknown_at_probes, 0, "{what}");
        assert!(outcome.entries > 0 || files.len() > 1, "{what}");
    }
}

/// Each of [`HIDDEN`] leaves a mark that stands for the name.
#[test]
fn a_mark_stands_for_each_form_that_is_not_followed() {
    for (what, files) in HIDDEN {
        assert!(compare_program(what, files).unknown > 0, "{what}");
    }
}
