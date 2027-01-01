//! The model of F#'s name environment ([`name_env`](crate::name_env)) held to
//! F#'s own tables, entry by entry, for small programs and random projects.
//!
//! At each name that F# looks up in a program, every table of both sides has to
//! have the same for each of the five names that the programs are about, newest
//! first ([`compare`]). The five are in no library that the programs reference,
//! which the tables show by themselves: an entry from a reference would be one
//! that the model doesn't have.

use std::collections::BTreeMap;
use std::rc::Rc;

use borzoi_oracle_harness::par_map::par_map;

use crate::common::env_usize_or;
use crate::common::name_tables::{Item, NameTables, Place};
use crate::name_env::compare::{Compared, NAMES, Project, compare, compare_tables, whole_text};
use crate::name_env::declared::{Cause, Entity, Hides, Kind, Mark, Name, Named, Value};
use crate::name_env::environment::Environment;
use crate::name_env::projects::{Forms, project};

/// Programs, each of one or more files, that the model follows in full.
const FOLLOWED: &[(&str, &[&str])] = &[
    (
        "a value whose pattern says that it's private",
        &[
            "module P\nlet X = 1\nmodule M =\n    let (private X) = 2\n    let private Y = 3\nopen M\nlet p () = id\n",
        ],
    ),
    (
        "types with the short names of F#'s attributes",
        &[
            "module P\ntype Literal = X | Y\ntype AutoOpen = class end\ntype Struct = class end\n[<Literal>]\nlet Z = 1\n[<AutoOpen>]\nmodule M =\n    let X = 1\n[<Struct>]\ntype N = { M: int }\nlet p () = id\n",
        ],
    ),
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
        "an attribute of the project by its path",
        &[
            "module P\nmodule Q =\n    type AutoOpenAttribute() =\n        inherit System.Attribute()\nlet X = 2\n[<Q.AutoOpen>]\nmodule M =\n    let X = 1\nlet p () = id\n",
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

/// Programs about names of expressions, that the model follows in full.
const LOCAL: &[(&str, &[&str])] = &[
    (
        "the name of something",
        &[
            "module P\nlet X = 1\nlet f s =\n    match s with\n    | nameof X -> id\n    | _ -> id\n",
        ],
    ),
    (
        "a loop over something of the same name",
        &["module P\nlet X = [ 1 ]\nlet f () =\n    for X in [ X ] do\n        ignore X\n    id\n"],
    ),
    (
        "a local group of active patterns",
        &[
            "module P\nlet f () =\n    let rec (|X|Y|) (a: int) = if a = 1 then X else Y\n    and (|Y|Z|) (a: int) = if a = 1 then Y else Z\n    id\n",
        ],
    ),
    (
        "a name for a whole parameter, before the next",
        &["module P\nlet X = 1\nlet f ([ Y ] as X) (Z: int) : int -> int = id\n"],
    ),
    (
        "a struct tuple before another parameter",
        &["module P\nlet X = 1\nlet f (struct (X, Y)) (Z: int) : int -> int = id\n"],
    ),
    (
        "the arguments of an enum's case",
        &[
            "module P\nlet Y = 1\ntype E = | X = 1\nlet f a =\n    match a with\n    | E.X Y -> id // an error\n    | _ -> id\n",
        ],
    ),
    (
        "a rejected function's group",
        &[
            "module P\nlet X (a: int) = a\nlet Z = 1\nlet rec (X: int -> int) = fun a -> Y a // an error\nand Y (a: int) : int = X a\nand Z (a: int) = a\nlet p () = id\n",
        ],
    ),
    (
        "a rejected function's group, in another order",
        &[
            "module P\nlet X (a: int) = a\nlet Z = 1\nlet rec Y (a: int) : int = X a\nand (X: int -> int) = fun a -> Y a // an error\nand Z (a: int) = a\nlet p () = id\n",
        ],
    ),
    (
        "a module's recursive function in parentheses, newer than another",
        &[
            "module P\nlet X (a: int) = a\nlet rec (X: int -> int) = fun a -> if a = 0 then 0 else X (a - 1) // an error\nlet p () = id\n",
        ],
    ),
    (
        "a module's recursive function in bare parentheses",
        &[
            "module P\nlet X (a: int) = a\nlet rec (X) = fun (a: int) -> if a = 0 then 0 else X (a - 1) // an error\nlet p () = id\n",
        ],
    ),
    (
        "a parameter and a local value",
        &["module P\nlet X = 2\nlet q (Y: int) =\n    let X = 1\n    ignore (X + Y)\n    id\n"],
    ),
    (
        "the end of a scope",
        &["module P\nlet X = 2\nlet q () =\n    (let X = 1 in ignore X)\n    id\nlet p () = id\n"],
    ),
    (
        "a local value that its own value doesn't see",
        &["module P\nlet X = 2\nlet q () =\n    let X =\n        ignore X\n        id\n    id\n"],
    ),
    (
        "a recursive function of an expression",
        &[
            "module P\nlet X (a: int) = a\nlet q () =\n    let rec X (a: int) : int = if a = 0 then 0 else X (a - 1)\n    ignore X\n    id\n",
        ],
    ),
    (
        "a recursive function with its type",
        &[
            "module P\nlet X (a: int) = a\nlet q () =\n    let rec X : int -> int = fun a -> if a = 0 then 0 else X (a - 1)\n    ignore X\n    id\n",
        ],
    ),
    (
        "a lambda's parameters",
        &["module P\nlet X = 2\nlet q = fun X (Y, _) ->\n    ignore (X + Y + 1)\n    id\n"],
    ),
    (
        "a case's arguments",
        &[
            "module P\ntype N = | N of int | M\nlet X = 2\nlet q a =\n    match a with\n    | N.N X ->\n        ignore (X + 1)\n        id\n    | _ ->\n        id\n",
        ],
    ),
    (
        "a name that a pattern can be",
        &[
            "module P\ntype N = | X | Y\nlet q a =\n    match a with\n    | X ->\n        id\n    | Z ->\n        ignore Z\n        id\n",
        ],
    ),
    (
        "both sides of an or-pattern",
        &[
            "module P\ntype Z = | N of int | M of int\nlet q a =\n    match a with\n    | N X | M X ->\n        ignore (X + 1)\n        id\n",
        ],
    ),
    (
        "a name for a whole pattern",
        &[
            "module P\ntype Z = | N of int | M\nlet q a =\n    match a with\n    | N X as Y ->\n        ignore (X + 1, Y)\n        id\n    | _ -> id\n",
        ],
    ),
    (
        "a record's and a list's patterns",
        &[
            "module P\ntype N = { X: int }\nlet q a =\n    match a with\n    | [ { X = Y } ] ->\n        ignore Y\n        id\n    | Z :: _ ->\n        ignore Z\n        id\n    | _ -> id\n",
        ],
    ),
    (
        "a function by cases",
        &[
            "module P\nlet X = 2\nlet q =\n    function\n    | X when X > 1 ->\n        id\n    | _ -> id\n",
        ],
    ),
    (
        "loops",
        &[
            "module P\nlet X = 2\nlet q () =\n    for X in [ 1 ] do\n        ignore X\n        ignore id\n    for X = X to X do\n        ignore X\n        ignore id\n    id\n",
        ],
    ),
    (
        "a handler's exception",
        &[
            "module P\nlet X = 2\nlet q () =\n    try\n        id\n    with X ->\n        ignore (X.Message)\n        id\n",
        ],
    ),
    (
        "a local active pattern",
        &[
            "module P\nlet q (a: int) =\n    let (|X|Y|) b = if b = 1 then X else Y\n    match a with\n    | X ->\n        id\n    | Y -> id\n",
        ],
    ),
    (
        "a local pattern",
        &["module P\nlet X = 2\nlet q () =\n    let (X, Y) = 1, 2\n    ignore (X + Y)\n    id\n"],
    ),
    (
        "a local group",
        &[
            "module P\nlet X = 2\nlet q () =\n    let rec X (a: int) : int = Y a\n    and Y (a: int) : int = X a\n    ignore (X, Y)\n    id\n",
        ],
    ),
    (
        "a function's own name isn't there",
        &[
            "module P\nlet X = 2\nlet q () =\n    let X (Y: int) =\n        ignore (X + Y)\n        id\n    ignore X\n    id\n",
        ],
    ),
];

/// Programs in each of which a form that the model doesn't follow gives one of the
/// names a newer meaning than the one that the model knows of; and every place
/// where that is so, which a mark has to say: the line, the table and the name.
const HIDDEN: &[(&str, &[&str], &[&str])] = &[
    (
        "the receiver of an object expression's member",
        &[
            "module P\nlet X = 2\nlet q =\n    { new System.IDisposable with\n        member X.Dispose() = id () }\n",
        ],
        &["F0:5 Unqualified X"],
    ),
    (
        "an exception that opens itself",
        &[
            "module P\nlet X = 2\n[<AutoOpen>]\nexception Y of int\n    with static member X = 1\nlet p () = id\n",
        ],
        &[
            "F0:3 Unqualified X",
            "F0:4 Unqualified X",
            "F0:6 Pattern Y",
            "F0:6 Types Y",
            "F0:6 Types Y by 0",
            "F0:6 Unqualified X",
            "F0:6 Unqualified Y",
        ],
    ),
    (
        "a member of an object expression",
        &[
            "module P\ntype I =\n    abstract F: int -> int\nlet X = 2\nlet f () =\n    { new I with\n        member _.F(X) = id X }\n",
        ],
        &["F0:7 Unqualified X"],
    ),
    (
        "a local constant",
        &[
            "module P\nlet f () =\n    let [<Literal>] X = 1 // an error\n    match 1 with\n    | X -> id\n    | _ -> id\n",
        ],
        &[
            "F0:5 Pattern X",
            "F0:5 Unqualified X",
            "F0:6 Pattern X",
            "F0:6 Unqualified X",
        ],
    ),
    (
        "an attribute of a module that isn't known in full",
        &[
            "module P\nmodule Q =\n    type AutoOpenAttribute() =\n        inherit System.Attribute()\n    [<AutoOpen>]\n    type T() =\n        static member A = 1\nlet X = 2\n[<Q.AutoOpen>]\nmodule M =\n    let X = 1\nlet p () = id\n",
        ],
        &[],
    ),
    (
        "the statics of an opened type",
        &["module P\ntype T() =\n    static member X = 1\nlet X = 2\nopen type T\nlet p () = id\n"],
        &["F0:6 Unqualified X"],
    ),
    (
        "an active pattern that a class binds for itself",
        &[
            "module N\nmodule M =\n    let X = 1\n    type T() =\n        let (|X|_|) (a: int) = if a = 1 then Some a else None\n        member _.F a = match a with X b -> b | _ -> 1\n    let p () = id\nlet q () = id\n",
            "module P\nopen N.M\nlet p () = id\n",
        ],
        &[
            "F0:5 Unqualified X",
            "F0:6 Pattern X",
            "F0:6 Unqualified X",
            "F0:7 Unqualified X",
            "F1:3 Pattern X",
            "F1:3 Unqualified X",
        ],
    ),
    (
        "a module on a path, which is recursive",
        &[
            "module P\nmodule N =\n    module rec M =\n        let X = 1\nlet X = 2\nopen N.M\nlet p () = id\n",
        ],
        &["F0:7 Modules N", "F0:7 Unqualified X"],
    ),
    (
        "a recursive module that opens itself",
        &["module P\nlet X = 2\n[<AutoOpen>]\nmodule rec M =\n    let X = 1\nlet p () = id\n"],
        &["F0:3 Unqualified X", "F0:6 Modules M", "F0:6 Unqualified X"],
    ),
    (
        "what is inside a recursive module",
        &["module P\nlet X = 2\nmodule rec M =\n    let X = 1\n    let p () = id\n"],
        &["F0:5 Modules M", "F0:5 Unqualified X"],
    ),
    (
        "a file that is a recursive module",
        &[
            "module rec N.M\nlet X = 1\n",
            "module P\nlet X = 2\nopen N.M\nlet p () = id\n",
        ],
        &[
            "F1:3 Modules N",
            "F1:3 RootModules N",
            "F1:4 Modules N",
            "F1:4 RootModules N",
            "F1:4 Unqualified X",
        ],
    ),
    (
        "a part of a file that is a recursive namespace",
        &[
            "namespace rec N\nmodule X =\n    let Y = 1\n",
            "module P\nmodule X = begin end\nopen N\nlet p () = id\n",
        ],
        &[
            "F1:3 Modules N",
            "F1:3 RootModules N",
            "F1:4 Modules N",
            "F1:4 Modules X",
            "F1:4 RootModules N",
        ],
    ),
    (
        "a pattern",
        &["module P\nlet X = 2\nmodule M =\n    let (X, _) = 1, 2\nopen M\nlet p () = id\n"],
        &["F0:6 Modules M", "F0:6 Unqualified X"],
    ),
    (
        "a measure",
        &[
            "module P\ntype X = { Y: int }\nmodule M =\n    [<Measure>] type X\nopen M\nlet p () = id\n",
        ],
        &[
            "F0:4 Labels Y",
            "F0:4 Types X",
            "F0:4 Types X by 0",
            "F0:6 Types X",
            "F0:6 Types X by 0",
            "F0:6 Unqualified X",
        ],
    ),
    (
        "a type that opens itself",
        &[
            "module P\nlet X = 2\n[<AutoOpen>]\ntype T() =\n    static member X = 1\nlet p () = id\n",
        ],
        &["F0:3 Unqualified X", "F0:6 Unqualified X"],
    ),
    (
        "a member's body, which has its parameters",
        &["module P\nlet X = 2\ntype T() =\n    member _.M(X: int) = id X\n"],
        &["F0:4 Unqualified X"],
    ),
    (
        "an exception's members",
        &["module P\nlet X = 2\nexception X of int with\n    member this.P = id 1\n"],
        &[
            "F0:4 Pattern X",
            "F0:4 Types X",
            "F0:4 Types X by 0",
            "F0:4 Unqualified X",
        ],
    ),
    (
        "a measure that is another's",
        &["module P\n[<Measure>] type N\n[<Measure>] type X = N\nlet p () = id\n"],
        &[
            "F0:2 Types N",
            "F0:2 Types N by 0",
            "F0:3 Types N",
            "F0:3 Types N by 0",
            "F0:3 Types X",
            "F0:3 Types X by 0",
            "F0:3 Unqualified N",
            "F0:4 Types N",
            "F0:4 Types N by 0",
            "F0:4 Types X",
            "F0:4 Types X by 0",
            "F0:4 Unqualified N",
        ],
    ),
    (
        "an attribute by another name",
        &[
            "module P\ntype AO = AutoOpenAttribute\nlet X = 2\n[<AO>]\nmodule M =\n    let X = 1\nlet p () = id\n",
        ],
        &["F0:4 Unqualified X", "F0:7 Modules M", "F0:7 Unqualified X"],
    ),
    (
        "a literal by another name",
        &["module P\ntype LI = LiteralAttribute\n[<LI>]\nlet X = 1\nlet p () = id\n"],
        &["F0:5 Pattern X", "F0:5 Unqualified X"],
    ),
    (
        "another name for something on a path",
        &[
            "module P\nlet X = 1\nmodule N =\n    type Y() = class end\ntype X = N.Y\nlet p () = id\n",
        ],
        &["F0:6 Unqualified X"],
    ),
    (
        "an abbreviation of something unknown",
        &["module P\nmodule X = begin end\nmodule rec N = begin end\nmodule X = N\n"],
        &["F0:4 Modules N", "F0:4 Modules X"],
    ),
    (
        "an exception with another name",
        &["module P\nlet X = 2\nexception X = System.ArgumentException\nlet p () = id\n"],
        &[
            "F0:3 Unqualified X",
            "F0:4 Pattern X",
            "F0:4 Types X",
            "F0:4 Types X by 0",
            "F0:4 Unqualified X",
        ],
    ),
    (
        "an external function",
        &[
            "module P\nlet X = 2\nmodule M =\n    [<System.Runtime.InteropServices.DllImport(\"c\")>]\n    extern int X()\nopen M\nlet p () = id\n",
        ],
        &[
            "F0:4 Unqualified X",
            "F0:5 Unqualified X",
            "F0:7 Modules M",
            "F0:7 Unqualified X",
        ],
    ),
    (
        "a type that a recursive value's type names",
        &["module P\ntype T = int\nlet rec X : T = id 1\n"],
        &["F0:3 Unqualified X"],
    ),
    (
        "a type parameter's constraint",
        &["module P\ntype T() = class end\ntype X<'a when 'a :> T> = { Y: 'a }\n"],
        &["F0:3 Types X", "F0:3 Types X by 1"],
    ),
    (
        "an attribute that the group declares",
        &[
            "module P\ntype StructAttribute() =\n    inherit System.Attribute()\nand [<Struct>] X = { Y: int }\nlet p () = id\n",
        ],
        &[
            "F0:3 Labels Y",
            "F0:3 Types X",
            "F0:3 Types X by 0",
            "F0:4 Types X",
            "F0:4 Types X by 0",
            "F0:5 Labels Y",
            "F0:5 Types X",
            "F0:5 Types X by 0",
        ],
    ),
    (
        "a custom operation",
        &[
            "module P\nlet X = 2\ntype B() =\n    member _.Yield(()) = 0\n    [<CustomOperation(\"X\")>]\n    member _.O(s: int, a: int) = s + a\nlet b = B()\nlet q = b { X (id 1) }\n",
        ],
        &[
            "F0:4 Unqualified X",
            "F0:5 Unqualified X",
            "F0:6 Unqualified X",
            "F0:8 Unqualified X",
        ],
    ),
];

fn compare_program(what: &str, files: &[&str]) -> Compared {
    let mut project = Project::new();
    for text in files {
        let lines = text.lines().zip(1..);
        let may_fail = lines.filter(|(line, _)| line.ends_with("// an error"));
        let may_fail = may_fail.map(|(_, number)| number).collect();
        project.push(((*text).to_owned(), may_fail));
    }
    let files = project;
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
    for (what, files) in FOLLOWED.iter().chain(LOCAL) {
        let outcome = compare_program(what, files);
        assert_eq!(outcome.unknown_at_probes, 0, "{what}");
        assert!(outcome.entries > 0 || files.len() > 1, "{what}");
    }
}

/// Each of [`HIDDEN`] leaves marks that stand for the names, where F# has something
/// else than the model knows of.
#[test]
fn a_mark_stands_for_each_form_that_is_not_followed() {
    for (what, files, places) in HIDDEN {
        let saved = compare_program(what, files).saved_by_marks;
        let saved: Vec<&str> = saved.iter().map(String::as_str).collect();
        assert_eq!(saved, *places, "{what}");
    }
}

/// A comparison that says nothing of a difference would pass everything else here.
/// Each of these has one table that isn't the model's.
#[test]
fn the_comparison_sees_each_table() {
    let place = |start| Place::Project {
        file: "F0.fs".into(),
        start,
    };
    let entity = |name: &str, start, kind, arity| Entity {
        arity,
        ..Entity::new(&name.into(), place(start), kind)
    };
    let mut ours = Environment::new(["X", "Y", "Z", "N", "M"].map(Name::from));
    ours.add_unknown(Mark {
        cause: Cause::NotCopied,
        hides: Hides::Anything,
        name: Some("Z".into()),
    });
    let record = Entity {
        labels: vec![Named {
            name: "Y".into(),
            place: place(2),
        }],
        ..entity("X", 1, Kind::Plain, 4)
    };
    ours.add_type(&Rc::new(record));
    let root = entity("", 0, Kind::Namespace, 0);
    let inside = [
        entity("N", 3, Kind::Module, 0),
        entity("M", 4, Kind::Plain, 3),
    ];
    root.contents
        .borrow_mut()
        .entities
        .extend(inside.map(Rc::new));
    ours.add_root(&root);
    // A type of the name that the mark is for, which is newer than the mark.
    ours.add_type(&Rc::new(entity("Z", 7, Kind::Plain, 0)));
    for (name, start) in [("X", 5), ("Z", 6)] {
        ours.add_value(&Rc::new(Value {
            name: name.into(),
            place: place(start),
            access: Rc::from([]),
            literal: true,
            cases: Vec::new(),
        }));
    }

    let list = |name: &str, start| BTreeMap::from([(name.to_owned(), vec![place(start)])]);
    let items =
        BTreeMap::from([("X", 5), ("Z", 6)].map(|(n, at)| (n.to_owned(), Item::Value(place(at)))));
    let of_root = ("M".to_owned(), 3);
    let same = NameTables {
        unqualified: items.clone(),
        pattern: items,
        modules: list("N", 3),
        root_modules: list("N", 3),
        types: BTreeMap::from(
            [("X", vec![1]), ("M", vec![4]), ("Z", vec![7, 8])]
                .map(|(name, at)| (name.to_owned(), at.into_iter().map(place).collect())),
        ),
        root_types: list("M", 4),
        types_by_arity: BTreeMap::from([
            (("X".to_owned(), 4), place(1)),
            (of_root.clone(), place(4)),
            (("Z".to_owned(), 0), place(7)),
        ]),
        root_types_by_arity: BTreeMap::from([(of_root.clone(), place(4))]),
        labels: list("Y", 1),
        type_parameters: BTreeMap::new(),
    };
    let difference = |theirs: &NameTables| compare_tables(NAMES, &ours, theirs).difference;
    assert_eq!(difference(&same), None);

    type Change = fn(&mut NameTables, Place);
    let changes: [(&str, Change); 13] = [
        ("Unqualified X", |t, _| drop(t.unqualified.remove("X"))),
        ("Unqualified Y", |t, p| {
            drop(t.unqualified.insert("Y".into(), Item::Value(p)))
        }),
        // The model has a mark for this one, but behind what it knows.
        ("Unqualified Z", |t, p| {
            drop(t.unqualified.insert("Z".into(), Item::Value(p)))
        }),
        ("Pattern X", |t, p| {
            drop(t.pattern.insert("X".into(), Item::UnionCase(p)))
        }),
        ("Modules N", |t, p| t.modules.get_mut("N").unwrap().push(p)),
        ("RootModules N", |t, _| drop(t.root_modules.remove("N"))),
        ("Types X", |t, p| t.types.get_mut("X").unwrap().insert(0, p)),
        // Older ones may be behind the mark, as 8 is, but not a newer one.
        ("Types Z", |t, p| t.types.get_mut("Z").unwrap().insert(0, p)),
        ("RootTypes M", |t, _| drop(t.root_types.remove("M"))),
        ("Types X by 4", |t, _| {
            drop(t.types_by_arity.remove(&("X".into(), 4)))
        }),
        ("Types X by 7", |t, p| {
            drop(t.types_by_arity.insert(("X".into(), 7), p))
        }),
        ("RootTypes M by 3", |t, _| t.root_types_by_arity.clear()),
        ("Labels Y", |t, _| t.labels.clear()),
    ];
    for (what, change) in changes {
        let mut theirs = same.clone();
        change(&mut theirs, place(99));
        let found = difference(&theirs).unwrap_or_else(|| panic!("{what} differs"));
        assert!(found.starts_with(&format!("{what}:")), "{what}: {found}");
    }
}

// ---- random projects ---------------------------------------------------------------

/// What came of comparing `seeds` random projects.
struct Sum {
    accepted: usize,
    compared: usize,
    unknown: usize,
    unknown_at_probes: usize,
}

/// Compare random projects, side by side, and fail at any difference.
fn compare_projects(label: &str, seeds: usize, forms: Forms) -> Sum {
    let outcomes = par_map(seeds, |seed| {
        let files = project(u64::try_from(seed).unwrap(), forms);
        let outcome = compare(&format!("{label}_{seed}"), &files)?;
        Some((seed, whole_text(&files), outcome))
    });
    let outcomes: Vec<_> = outcomes.into_iter().flatten().collect();
    let sum = Sum {
        accepted: outcomes.len(),
        compared: outcomes.iter().map(|(_, _, o)| o.entries).sum(),
        unknown: outcomes.iter().map(|(_, _, o)| o.unknown).sum(),
        unknown_at_probes: outcomes.iter().map(|(_, _, o)| o.unknown_at_probes).sum(),
    };
    let Sum {
        accepted,
        compared,
        unknown,
        ..
    } = sum;
    eprintln!(
        "{label}: {accepted} of {seeds} projects, {compared} entries compared, {unknown} unknown"
    );
    let different = || {
        outcomes
            .iter()
            .filter_map(|(seed, text, o)| Some((seed, text, o.difference.as_ref()?)))
    };
    if let Some((seed, text, difference)) = different().min_by_key(|(_, text, _)| text.len()) {
        let count = different().count();
        panic!(
            "{count} of {accepted} projects differ. The smallest, of seed {seed}:\n{text}\n{difference}"
        );
    }
    assert!(
        accepted * 2 > seeds,
        "F# accepts {accepted} of {seeds} projects"
    );
    sum
}

/// Over random projects, every table has what F#'s has at every name that F#
/// looks up.
#[test]
fn the_tables_are_f_sharp_s_over_random_projects() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 200);
    let sum = compare_projects("name_env", seeds, Forms::default());
    assert_eq!(
        sum.unknown_at_probes, 0,
        "nothing in these projects should be unknown"
    );
    assert!(
        sum.compared > 50 * sum.accepted,
        "{} entries compared",
        sum.compared
    );
}

/// So has it in the bodies of functions that bind the names again and again.
#[test]
fn the_tables_are_f_sharp_s_inside_random_functions() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 100);
    let forms = Forms {
        locals: true,
        ..Forms::default()
    };
    let sum = compare_projects("name_env_locals", seeds, forms);
    assert!(
        sum.compared > 50 * sum.accepted,
        "{} entries compared",
        sum.compared
    );
}

/// A declaration that the model doesn't follow leaves a mark, and the marks stand
/// for all that it may have added: what the model still says it knows is right.
#[test]
fn a_declaration_that_is_not_followed_hides_what_it_may_add() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 100);
    let forms = Forms {
        unfollowed: true,
        ..Forms::default()
    };
    let sum = compare_projects("name_env_forms", seeds, forms);
    assert!(
        sum.unknown > 0 && sum.compared > 0,
        "some of it is known, and some isn't"
    );
}
