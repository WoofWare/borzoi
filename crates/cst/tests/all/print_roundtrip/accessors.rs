//! Properties with accessors, `member this.P with get () = … and set (v) = …`: how one is
//! written, and what F# makes of its accessors.
//!
//! * **How it is spelled** ([`PROPERTY`]). Every property one or two spellings away from a plain
//!   one is kept whole and prints as a program that checks as it does, or is declined for what it
//!   holds ([`super::head`]).
//! * **What the patterns of an accessor are** ([`SHAPES`]). `get (i, j)` has two indices and
//!   `get ((i, j))` has one. Every small argument, with parentheses at any position, is held too,
//!   as [`super::members`] does for a method.
//! * **Which names they may bind.** The tree admits no setter that F# refuses for a name.
//! * **What it means** ([`USES`]). Each file that implements properties and its printing check
//!   alike, at every version. [`PROGRAM`] is also run.

use std::process::Command;

use borzoi_oracle_harness::BoundedCommand;
use borzoi_print::print_impl_file;
use borzoi_print::tree::{Accessors, FileContents, MemberBody, ModuleDecl, TypeMember};
use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_standalone_errors;
use super::head::Reading::{Declined, Kept};
use super::head::{Part, Reading, accepted_at, hold, plain_with, uses_check_as_their_printings};
use super::lower::lower_file_strict;
use super::members::{
    RECORD, admitted_and_accepted, arguments_kept, clean, reading, reads_aliases, report,
    spells_twice, tree_of, types_of,
};

/// The parts of a property with accessors: its attributes, the keyword, its name, what opens the
/// accessors, the accessors, and what follows them.
const PROPERTY: [Part; 6] = {
    const INLINE: Reading = Declined("member: inline");
    const ACCESS: Reading = Declined("member: access");
    const ONE_PAIR: Reading =
        Declined("member: a setter of a pair or `()` in one pair of parentheses");
    const SETTER_FIRST: Reading = Declined("member: a setter before the getter");
    const OWN: Reading = Declined("member: attributes of an accessor");
    [
        &[
            ("", Kept),
            ("[<System.Obsolete>] ", Kept),
            ("[<System.Obsolete>]\n    ", Kept),
            (
                "[<property: System.Obsolete>] ",
                Declined("attribute target"),
            ),
        ],
        &[
            ("member this.", Kept),
            ("static member ", Kept),
            ("member _.", Kept),
            ("member ``a b``.", Kept),
            ("member private this.", ACCESS),
            ("static member private ", ACCESS),
            ("member inline this.", INLINE),
            ("static member inline ", INLINE),
        ],
        &[
            ("P", Kept),
            ("Item", Kept),
            ("``a b``", Kept),
            ("``type``", Kept),
            ("``a@b``", Declined("name: not an identifier")),
        ],
        &[
            (" with ", Kept),
            ("\n        with ", Kept),
            ("\n        // A comment.\n        with ", Kept),
        ],
        &[
            ("get () = 1", Kept),
            ("get() = 1", Kept),
            ("get () : int = 1", Kept),
            ("get () = (1 : int)", Kept),
            ("get (()) = 1", Kept),
            ("get a = 1", Kept),
            ("get _ = 1", Kept),
            ("get (a : int) = a", Kept),
            ("get (a : int, b : int) = a", Kept),
            ("get ((a : int, b : int)) = a", Kept),
            ("get (a : int, (b : int, c : int)) = a", Kept),
            ("get (1 | _) = 1", Kept),
            ("get (a as b) = 1", Kept),
            ("get () = fun (1 | _) -> 1", Kept),
            ("get () = (fun (1 | _) -> 1)", Kept),
            ("get (a : int) = match a with 1 -> 2 | b -> b", Kept),
            ("set (a : int) = ()", Kept),
            ("set a = ()", Kept),
            ("set (a : int) : unit = ()", Kept),
            ("set (_ : int) = ()", Kept),
            ("set () = ()", ONE_PAIR),
            ("set (()) = ()", Kept),
            ("set (a : int, b : int) = ()", ONE_PAIR),
            ("set ((a : int, b : int)) = ()", Kept),
            ("set (a : int) (b : int) = ()", Kept),
            ("set a b = ()", Kept),
            ("set (a : int, b : int) (c : int) = ()", Kept),
            ("set (a : int, b : int) c = ()", Kept),
            ("set ((a : int, b : int)) (c : int) = ()", Kept),
            ("set (a : int) (b : int, c : int) = ()", Kept),
            ("set (a : int) ((b : int, c : int)) = ()", Kept),
            ("set () (a : int) = ()", Kept),
            ("set (a : int) () = ()", Kept),
            ("get () = 1 and set (a : int) = ()", Kept),
            ("get () = 1\n                 and set (a : int) = ()", Kept),
            ("set (a : int) = () and get () = 1", SETTER_FIRST),
            (
                "get (a : int) = a and set (a : int) (b : int) = ignore (a + b)",
                Kept,
            ),
            (
                "get () =\n                    let rec f x = g x\n                    and g x = 1\n                    f 1\n                 and set (a : int) =\n                    match a with\n                    | 1 -> ()\n                    | _ -> ignore a",
                Kept,
            ),
            ("private get () = 1", ACCESS),
            ("get () = 1 and private set (a : int) = ()", ACCESS),
            ("inline get () = 1", INLINE),
            ("[<System.Obsolete>] get () = 1", OWN),
            ("get () = 1 and [<System.Obsolete>] set (a : int) = ()", OWN),
        ],
        &[
            ("\n", Kept),
            ("\n    member this.After = 1\n", Kept),
            (
                "\n    interface System.IDisposable with\n        member this.Dispose () = ()\n",
                Kept,
            ),
        ],
    ]
};

#[test]
fn a_property_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&PROPERTY, types_of);
}

/// How many patterns a getter has, if there is one; and how many a setter's index has, if there is
/// one.
type Shape = (Option<usize>, Option<usize>);

/// The accessors of a property, and their shape in the tree.
const SHAPES: &[(&str, Shape)] = &[
    ("get () = 1", (Some(0), None)),
    ("get (()) = 1", (Some(1), None)),
    ("get (i : int) = 1", (Some(1), None)),
    ("get i = 1", (Some(1), None)),
    ("get (i : int, j : int) = 1", (Some(2), None)),
    ("get ((i : int, j : int)) = 1", (Some(1), None)),
    ("set (v : int) = ()", (None, Some(0))),
    ("set v = ()", (None, Some(0))),
    ("set ((v : int, w : int)) = ()", (None, Some(0))),
    ("set (i : int) (v : int) = ()", (None, Some(1))),
    ("set i v = ()", (None, Some(1))),
    ("set () (v : int) = ()", (None, Some(1))),
    ("set (i : int) ((v : int, w : int)) = ()", (None, Some(1))),
    ("set (i : int, j : int) (v : int) = ()", (None, Some(2))),
    ("set ((i : int, j : int)) (v : int) = ()", (None, Some(1))),
    (
        "get (i : int) = 1 and set (i : int) (v : int) = ()",
        (Some(1), Some(1)),
    ),
];

/// F# infers types in the order of the accessors, so a setter before its getter can't be printed
/// after it.
#[test]
fn a_setter_before_its_getter_is_declined() {
    let set = "set (v : int) = ignore<string> this.Q";
    let get = "get () = this.Q.Length";
    let property = |first: &str, second: &str| {
        format!("{RECORD}    member this.P with {first} and {second}\n    member this.Q = \"\"\n")
    };
    let lang = DefaultVersion::LANGUAGE;
    let setter_first = property(set, get);
    clean(&setter_first);
    let lowered = lower_file_strict::<DefaultVersion>(&reading(&setter_first, lang));
    let why = lowered.expect_err("the setter is first");
    assert_eq!(why.0, "member: a setter before the getter");
    let errors = check_standalone_errors(&property(get, set), lang);
    assert!(errors.iter().any(|(_, code, _)| *code == 72), "{errors:?}");
}

#[test]
fn an_accessors_patterns_are_read_as_they_are_grouped() {
    for (accessors, shape) in SHAPES {
        let text = format!("{RECORD}    member this.P with {accessors}\n");
        let FileContents::AnonModule(decls) = tree_of::<DefaultVersion>(&text).contents else {
            panic!("a header: {text}")
        };
        let [ModuleDecl::Types(types)] = decls.decls() else {
            panic!("not one type: {text}")
        };
        let [TypeMember::Member(member)] = types.as_slice()[0].repr().members() else {
            panic!("not one member: {text}")
        };
        let MemberBody::Accessors(accessors) = &member.defn().body else {
            panic!("no accessors: {text}")
        };
        let (get, set) = match &**accessors {
            Accessors::Get(get) => (Some(get), None),
            Accessors::Set(set) => (None, Some(set)),
            Accessors::GetSet { get, set } => (Some(get), Some(set)),
        };
        let read = (
            get.map(|get| get.index.pats().len()),
            set.map(|set| set.params.index().len()),
        );
        assert_eq!(read, *shape, "{text}");
    }
}

/// A type with a property for each of the arguments it is given. `accessors` is the accessors of
/// one, in which `ARG` stands for the argument.
fn properties_taking(accessors: &str) -> impl Fn(&[&String]) -> String + Sync {
    move |arguments| {
        let mut text = RECORD.to_owned();
        for (i, argument) in arguments.iter().enumerate() {
            let accessors = accessors.replace("ARG", argument);
            text += &format!("    member this.P{i} with {accessors}\n");
        }
        text
    }
}

#[test]
fn an_index_keeps_its_parentheses_or_is_declined() {
    reads_aliases(&arguments_kept(properties_taking(
        "get (ARG) = 1 and set (ARG) (z : int) = ()",
    )));
}

/// The value is one pattern, so what F# reads as two arguments of a method is a pair here.
#[test]
fn a_setters_value_keeps_its_parentheses_or_is_declined() {
    for accessors in ["set ((ARG)) = ()", "set (z : int) (ARG) = ()"] {
        let kept = arguments_kept(properties_taking(accessors));
        let is_kept = |s: &str| kept.iter().any(|k| k == s);
        for s in ["a as b", "(a as b)", "a, b", "(a, b)", "()", "(())"] {
            assert!(is_kept(s), "{accessors}: {s} is not kept");
        }
        for s in ["a as (b)", "(a as (b)) : _"] {
            assert!(!is_kept(s), "{accessors}: {s} is kept");
        }
    }
}

/// Every setter of up to two indices over these patterns, and every getter of them.
fn accessor_lists() -> Vec<String> {
    const PATS: &[&str] = &[
        "x", "y", "_", "(_ as x)", "(Some x)", "(x, y)", "(x | x)", "(x | _)", "_arg1", "unitVar0",
    ];
    let mut indices = vec![String::new()];
    for a in PATS {
        indices.push(format!("({a})"));
        indices.extend(PATS.iter().map(|b| format!("({a}, {b})")));
    }
    let set = |index: &String| {
        let index = index.clone();
        PATS.iter()
            .map(move |value| format!("set {index} ({value}) = ()"))
    };
    let sets = indices.iter().flat_map(set);
    let gets = indices[1..].iter().map(|index| format!("get {index} = 1"));
    sets.chain(gets).collect()
}

fn names_at<V: Version>() {
    let lists = accessor_lists();
    let texts: Vec<String> = lists
        .iter()
        .map(|list| format!("{RECORD}    member this.P with {list}\n"))
        .collect();
    let refused = lists
        .iter()
        .zip(admitted_and_accepted::<V>(&texts))
        // `(x | _)` is refused for its sides (FS0018).
        .filter(|(list, (admitted, _))| {
            !admitted && !spells_twice(list) && !list.contains("(x | _)")
        })
        .map(|(list, _)| format!("the tree refuses {list} at {}", V::LANGUAGE))
        .collect();
    report(refused);
}

#[test]
fn no_admitted_accessor_is_refused_at_the_oldest_version() {
    names_at::<V4_6>();
}

#[test]
fn no_admitted_accessor_is_refused_at_the_newest_version() {
    names_at::<Preview>();
}

/// Interfaces that [`USES`] implement.
const DECLARATIONS: &str = "type IStore =
    abstract Name : string with get, set
    abstract Sink : int with set
    abstract Source : int with get
    abstract Plain : int
    abstract Pair : int * string with get, set
    abstract Fun : (int -> int) with get, set
    abstract Item : string -> int with get, set
type ITable =
    abstract Item : int * int -> string with get, set
    abstract Of : (int * int) -> string with get, set
    abstract Write : key : string -> int with set
type IBox<'t> =
    abstract Value : 't with get, set
    abstract Item : int -> 't with get, set
";

/// Files that use [`DECLARATIONS`].
const USES: &[&str] = &[
    // A mock's own shape: a record with a function for each accessor.
    "type Mock =
    { Name : unit -> string
      SetName : string -> unit
      Item : string -> int
      SetItem : string -> int -> unit }
    interface IStore with
        member this.Name
            with get () : string = this.Name ()
            and set (value : string) : unit = this.SetName value
        member this.Item
            with get (key : string) : int = this.Item key
            and set (key : string) (value : int) : unit = this.SetItem key value
        member this.Sink with set (value : int) : unit = ()
        member this.Source with get () : int = 1
        member this.Plain with get () = 2
        member this.Pair with get () = 1, \"\" and set ((a, b)) = ignore<string> b
        member this.Fun with get () = (fun a -> a + 1) and set (f) = ignore<int> (f 1)
let f (s : IStore) =
    s.Name <- s.Name + s.Name
    s.Sink <- s.[\"b\"] + s.Source + s.Plain
    s.Sink <- 1
    s.Pair <- (3, \"\")
    s.Fun <- (fun a -> a)
",
    "type T =
    | A
    | B of string
    interface ITable with
        member this.Item
            with get (i, j) = match this with A -> \"\" | B b -> b + string i
            and set (i, j) (value) = ()
        member this.Of
            with get ((i, j)) = string (i + j)
            and set ((i, j)) (value) = ()
        member this.Write with set (_) (_) = ()
let f (t : ITable) = t.Of ((3, 4))
",
    // The two accessors of one slot as two members.
    "type T =
    { X : int }
    interface IBox<int> with
        member this.Value with get () = this.X
        member this.Value with set (v) = ignore v
        member this.Item with set (i) (v) = ignore (i + v)
        member this.Item with get (i) = i
",
    "let make (x : 't) =
    { new IBox<'t> with
        member this.Value
            with get () = x
            and set (v) = ignore v
        member this.Item
            with get (i) = this.Value
            and set (i) (v) =
                if i = 0 then
                    this.Value <- v }
let v = (make 1).[2] + (make 2).Value
",
    // The type's own, a static one, and ones that an extension adds.
    "type T =
    { mutable X : int }
    member this.P with get () = this.X and set (v) = this.X <- v
    member this.Item with get (i : int) = this.X + i and set (i : int) (v : int) = this.X <- i + v
    static member S with get () = 1 and set (v : int) = ignore v
    static member I with get (i : int) = i and set (i : int) (v : int) = ignore (i + v)
    [<System.Obsolete \"no\">]
    member this.Old with get () = 1 and set (v : int) = ()
type T with
    member this.Q with get () = this.P and set (v) = this.P <- v
    static member R with get () = T.S
let f (t : T) =
    t.P <- t.P + t.Q
    t.Q <- t.[1]
    T.S <- T.R + T.I 1
",
    "type System.Text.StringBuilder with
    member this.Size with get () = this.Length and set (n : int) = this.Length <- n
    member this.Nth with get (i : int) = this.[i]
let f (s : System.Text.StringBuilder) =
    s.Size <- s.Size + 1
    s.Nth 1
",
];

/// Each of [`USES`]' printings checks as the use does.
#[test]
fn a_use_checks_as_its_printing() {
    uses_check_as_their_printings(DECLARATIONS, USES);
}

/// At `V`, FCS's checker accepts the plainest of each spelling that [`PROPERTY`] keeps, each of
/// [`USES`], and every one's printing.
fn properties_at<V: Version>() {
    let mut files: Vec<(&str, String)> = plain_with(&PROPERTY)
        .iter()
        .filter(|text| V::LANGUAGE > V4_6::LANGUAGE || !text.contains("member _."))
        .map(|text| ("", types_of(&[text])))
        .collect();
    files.extend(USES.iter().map(|text| (DECLARATIONS, (*text).to_owned())));
    accepted_at::<V>(&files);
}

/// An interface with each kind of property. The tree doesn't hold a slot with accessors, so this
/// is not printed.
const SLOTS: &str = "type I =
    abstract Both : int with get, set
    abstract Set : int with set
    abstract Get : int with get
    abstract Plain : int
    abstract Pair : int * string with get, set
    abstract Item : string -> int with get, set
    abstract Two : int * int -> string with get, set
    abstract One : (int * int) -> string with get, set
";

/// Implements [`SLOTS`] in a type and in an object expression. Each accessor says that it is called
/// and what with.
const PROGRAM: &str = "type Log =
    { Say : string -> unit }
    interface I with
        member this.Both with get () = this.Say \"Both.get\"; 1 and set (v) = this.Say (sprintf \"Both.set %d\" v)
        member this.Set with set (v) = this.Say (sprintf \"Set.set %d\" v)
        member this.Get with get () = this.Say \"Get.get\"; 2
        member this.Plain with get () = this.Say \"Plain.get\"; 3
        member this.Pair with get () = this.Say \"Pair.get\"; (4, \"p\") and set ((a, b)) = this.Say (sprintf \"Pair.set %d %s\" a b)
        member this.Item with get (k) = this.Say (sprintf \"Item.get %s\" k); 5 and set (k) (v) = this.Say (sprintf \"Item.set %s %d\" k v)
        member this.Two with get (i, j) = this.Say (sprintf \"Two.get %d %d\" i j); \"t\" and set (i, j) (v) = this.Say (sprintf \"Two.set %d %d %s\" i j v)
        member this.One with get ((i, j)) = this.Say (sprintf \"One.get %d %d\" i j); \"o\" and set ((i, j)) (v) = this.Say (sprintf \"One.set %d %d %s\" i j v)
    static member Shared with get () = 6 and set (v : int) = printfn \"Shared.set %d\" v
let object (say : string -> unit) =
    { new I with
        member _.Both with get () = say \"Both.get\"; 1 and set (v) = say (sprintf \"Both.set %d\" v)
        member _.Set with set (v) = say (sprintf \"Set.set %d\" v)
        member _.Get with get () = say \"Get.get\"; 2
        member _.Plain with get () = say \"Plain.get\"; 3
        member _.Pair with get () = say \"Pair.get\"; (4, \"p\") and set ((a, b)) = say (sprintf \"Pair.set %d %s\" a b)
        member _.Item with get (k) = say (sprintf \"Item.get %s\" k); 5 and set (k) (v) = say (sprintf \"Item.set %s %d\" k v)
        member _.Two with get (i, j) = say (sprintf \"Two.get %d %d\" i j); \"t\" and set (i, j) (v) = say (sprintf \"Two.set %d %d %s\" i j v)
        member _.One with get ((i, j)) = say (sprintf \"One.get %d %d\" i j); \"o\" and set ((i, j)) (v) = say (sprintf \"One.set %d %d %s\" i j v) }
";

/// Uses each property of what [`PROGRAM`] declares. The tree has no indexed set, so this is not
/// printed.
const CALLER: &str = "let use' (name : string) (i : I) =
    printfn \"%s\" name
    i.Both <- i.Both + 10
    i.Set <- i.Get + i.Plain
    i.Pair <- (fst i.Pair, \"q\")
    i.[\"a\"] <- i.[\"b\"] + 10
    i.Two (1, 2) <- i.Two (3, 4) + \"!\"
    i.One ((5, 6)) <- i.One ((7, 8)) + \"!\"
let say (text : string) = printfn \"%s\" text
use' \"record\" { Say = say }
use' \"object\" (object say)
Log.Shared <- Log.Shared + 1
";

/// What [`CALLER`] prints for each of the two objects, after the object's name.
const CALLS: &str = "Both.get
Both.set 11
Get.get
Plain.get
Set.set 5
Pair.get
Pair.set 4 q
Item.get b
Item.set a 15
Two.get 3 4
Two.set 1 2 t!
One.get 7 8
One.set 5 6 o!
";

/// F# compiles and runs the printing of [`PROGRAM`], and each use of a property calls the accessor
/// it should, with the arguments it was given.
#[test]
fn a_printed_program_calls_the_right_accessors() {
    let printed = print_impl_file(&tree_of::<DefaultVersion>(PROGRAM));
    let directory = tempfile::tempdir().expect("a directory");
    let script = directory.path().join("program.fsx");
    std::fs::write(&script, format!("{SLOTS}{printed}{CALLER}")).expect("write the program");
    let mut command = Command::new("dotnet");
    command
        .args(["fsi", "--nologo", "--exec"])
        .arg(&script)
        .current_dir(directory.path());
    let output = BoundedCommand::new(command).run_ok("dotnet fsi");
    let said = String::from_utf8(output.stdout).expect("UTF-8");
    let expected = format!("record\n{CALLS}object\n{CALLS}Shared.set 7\n");
    assert_eq!(said, expected, "{printed}");
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            properties_at::<$version>();
        }
    )*};
}

per_version! {
    properties_check_at_v4_6: V4_6;
    properties_check_at_v4_7: V4_7;
    properties_check_at_v5_0: V5_0;
    properties_check_at_v6_0: V6_0;
    properties_check_at_v7_0: V7_0;
    properties_check_at_v8_0: V8_0;
    properties_check_at_v9_0: V9_0;
    properties_check_at_v10_0: V10_0;
    properties_check_at_v11_0: V11_0;
    properties_check_at_preview: Preview;
}
