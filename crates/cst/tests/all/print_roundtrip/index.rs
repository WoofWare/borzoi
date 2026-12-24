//! An indexed get, `e.[i]`: how one is written, and what the index is given.
//!
//! The printer writes `(e).[(i)]`, and its parentheses decide what F# reads.
//! Bare, `e.[i, j]` is two indices and `e.[x = i]` names an argument, and
//! neither is what the text in parentheses is; no diagnostic need tell them
//! apart. Three things are held.
//!
//! * **How it is spelled** ([`GET`]). Every expression one or two spellings
//!   away from a plain get, over what may be indexed, what may stand in the
//!   brackets, and what may stand before and after, is kept whole, and prints
//!   as a program that checks as it does, or is declined for what it holds
//!   ([`super::head`]).
//! * **What names an argument** ([`EQUALITIES`]). Each spelling of `x = e`, in a
//!   get and in the calls and attributes the lowering reads by the same rule,
//!   over members that differ by whether it is an argument's name or a
//!   comparison.
//! * **What a member is given** ([`USES`]). Indexers that tell a pair from two
//!   arguments, convert a function, take no argument or change the value they
//!   are called on: each use and its printing check alike.
//!
//! FCS's checker accepts every text the tree keeps, and its printing, at every
//! version.

use borzoi_print::print_impl_file;
use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::{check_standalone_errors, check_text_errors};
use super::check_level::{SourceKind, check, compare};
use super::head::Reading::{Declined, Kept};
use super::head::{Part, Reading, hold};
use super::lower::lower_file_strict;
use super::members::{clean, reading, report, tree_of};
use crate::common::par_map;

/// The values a spelling reads: an array and a list of numbers, an array of
/// arrays, of functions and of records, a function to an array, a string,
/// dictionaries of a number and of a pair, an array of two dimensions, and a
/// collection indexed by a name or a number.
const HOST: &str = "\
type R = { X : int[]; Y : int }
module M =
    let a = [| 0; 1 |]
let a = [| 0; 1 |]
let l = [ 0; 1 ]
let aa = [| a; a |]
let fs = [| (fun x -> x + 1) |]
let r = { X = a; Y = 0 }
let rs = [| r; r |]
let f (x : int) = a
let g (x : int) = x
let s = \"abc\"
let i = 0
let d = dict [ (0, 1); (1, 2) ]
let dp = dict [ ((0, 1), 2) ]
let m = Array2D.create 2 2 0
let nv = System.Collections.Specialized.NameValueCollection ()
";

/// The parts of an expression that holds a get: what is before it, what is
/// indexed, the dot, the index, and what is after.
const GET: [Part; 5] = {
    const SEVERAL: Reading = Declined("expr: several indices");
    const NAMED: Reading = Declined("expr: a named index");
    const RANGE: Reading = Declined("expr: index range");
    const UNDOTTED: Reading = Declined("expr: indexer application");
    const ADJACENT: Reading = Declined("expr: application to an adjacent list");
    [
        &[
            ("", Kept),
            ("g ", Kept),
            ("g <| ", Kept),
            ("- ", Kept),
            ("1 + ", Kept),
            ("ignore ", Kept),
            ("box ", Kept),
            ("id <| fun () -> ", Kept),
            ("let j = 0 in ", Kept),
            ("lazy ", Kept),
        ],
        &[
            ("a", Kept),
            ("(a)", Kept),
            ("((a))", Kept),
            ("M.a", Kept),
            ("(M.a)", Kept),
            ("l", Kept),
            ("aa", Kept),
            ("aa.[0]", Kept),
            ("(aa.[0])", Kept),
            ("(aa).[(0)]", Kept),
            ("fs", Kept),
            ("rs", Kept),
            ("r.X", Kept),
            ("(r).X", Kept),
            ("rs.[0].X", Kept),
            ("f(0)", Kept),
            ("(f 0)", Kept),
            ("(f aa.[0].[0])", Kept),
            ("(a : int[])", Kept),
            ("(id a)", Kept),
            ("(a |> id)", Kept),
            ("(if true then a else a)", Kept),
            ("[| 0; 1 |]", Kept),
            ("[ 0; 1 ]", Kept),
            ("\"abc\"", Kept),
            ("s", Kept),
            ("d", Kept),
            ("dp", Kept),
            ("m", Kept),
            ("nv", Kept),
            ("aa[0]", UNDOTTED),
        ],
        &[(".", Kept), (" .", Kept), (". ", Kept), (" . ", Kept)],
        &[
            ("[0]", Kept),
            ("[ 0 ]", Kept),
            ("[(0)]", Kept),
            ("[((0))]", Kept),
            ("[-1]", Kept),
            ("[- 1]", Kept),
            ("[i]", Kept),
            ("[(i)]", Kept),
            ("[M.a.[0]]", Kept),
            ("[i + 1]", Kept),
            ("[g 0]", Kept),
            ("[g(0)]", Kept),
            ("[g a.[0]]", Kept),
            ("[a.[a.[0]]]", Kept),
            ("[r.Y]", Kept),
            ("[(i : int)]", Kept),
            ("[if true then 0 else 1]", Kept),
            ("[let j = 0 in j]", Kept),
            ("[0 |> g]", Kept),
            ("[(ignore 1; 0)]", Kept),
            ("[a[0]]", UNDOTTED),
            ("[\"x\"]", Kept),
            ("[(0, 1)]", Kept),
            ("[((0, 1))]", Kept),
            ("[0, 1]", SEVERAL),
            ("[(0), (1)]", SEVERAL),
            ("[key = 0]", NAMED),
            ("[key = (0, 1)]", NAMED),
            ("[name = \"x\"]", NAMED),
            ("[(=) key 0]", NAMED),
            ("[0 .. 1]", RANGE),
            ("[0 ..]", RANGE),
            ("[.. 1]", RANGE),
            ("[*]", RANGE),
            ("[0, *]", SEVERAL),
        ],
        &[
            ("", Kept),
            (" 1", Kept),
            (" (1)", Kept),
            (" + 1", Kept),
            (" : int", Kept),
            (" |> g", Kept),
            (", 1", Kept),
            (".Y", Kept),
            (".X.[0]", Kept),
            (".[0]", Kept),
            (".ToString()", Kept),
            (".ToString ()", Kept),
            (".Equals(1)", Kept),
            (".Equals((1))", Kept),
            ("[0]", ADJACENT),
            (".ToString()[0]", ADJACENT),
        ],
    ]
};

/// [`HOST`] and each of `gets`, the value of a name of its own.
fn values_of(gets: &[&String]) -> String {
    let mut text = String::from(HOST);
    for (n, get) in gets.iter().enumerate() {
        text.push_str(&format!("let v{n} = ({get})\n"));
    }
    text
}

/// Every get one or two spellings of [`GET`] away from a plain one is kept
/// whole or declined for what it holds ([`hold`]).
#[test]
fn a_get_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&GET, values_of);
}

/// Types whose indexers read their argument as a call does, before each of
/// [`USES`] and its printing alike, as the tree has no class.
const DECLARATIONS: &str = "\
type Pairs () =
    member this.Item with get (i : int, j : int) = i
    member this.Item with get (p : int * int) = \"\"
type Pair () =
    member this.Item with get (p : int * int) = 1
type Convert () =
    member this.Item with get (f : System.Func<int, int>) = f.Invoke 1
type Overloaded () =
    member this.Item with get (i : int) = i
    member this.Item with get (s : string) = s
    member this.Item with get (o : obj) = [ o ]
type OfUnit () =
    member this.Item with get (u : unit) = 1
type Optional () =
    member this.Item with get (i : int, ?j : int) = i
type Many () =
    member this.Item with get ([<System.ParamArray>] xs : int[]) = xs.Length
[<System.Reflection.DefaultMember \"At\">]
type Renamed () =
    member this.At with get (i : int) = i
type Named () =
    member this.P with get (i : int) = i
    member this.Q = [| 1; 2 |]
[<Struct>]
type Counter =
    val mutable N : int
    member c.Item with get (i : int) = c.N <- c.N + i; c.N
type Host () =
    [<DefaultValue>]
    val mutable C : Counter
type Extended () =
    member this.Z = 1
type Extended with
    member this.Item with get (i : int) = i
";

/// Each a file's declarations after [`DECLARATIONS`].
const USES: &[&str] = &[
    "let v (o : Pairs) = o.[(1, 2)]\n",
    "let v (o : Pairs) (p : int * int) = o.[p]\n",
    "let v (o : Pair) = o.[(1, 2)]\n",
    "let v (o : Pair) (p : int * int) = o.[p]\n",
    "let v (o : Convert) = o.[fun x -> x + 1]\n",
    "let v (o : Convert) = o.[(fun x -> x + 1)]\n",
    "let v (o : Convert) (f : System.Func<int, int>) = o.[f]\n",
    "let v (o : Overloaded) = o.[1]\n",
    "let v (o : Overloaded) = o.[\"\"]\n",
    "let v (o : Overloaded) = o.[1.0]\n",
    "let v (o : Overloaded) (x : obj) = o.[x]\n",
    "let v (o : Overloaded) = o.[(1, 2)]\n",
    "let v (o : OfUnit) = o.[()]\n",
    "let v (o : OfUnit) = o.[(())]\n",
    "let v (o : OfUnit) (u : unit) = o.[u]\n",
    "let v (o : Optional) = o.[1]\n",
    "let v (o : Many) = o.[1]\n",
    "let v (o : Many) (xs : int[]) = o.[xs]\n",
    "let v (o : Renamed) = o.[1]\n",
    "let v (o : Named) = o.Q.[1]\n",
    "let v (o : Extended) = o.[1]\n",
    "let v (c : Counter) = c.[1]\n",
    "let v () =\n    let mutable c = Counter ()\n    ignore c.[1]\n    c.[1]\n",
    "let v () =\n    let mutable c = Counter ()\n    ignore ((c).[1])\n    c.N\n",
    "let v (cs : Counter[]) =\n    ignore cs.[0].[1]\n    cs.[0].N\n",
    "let v (cs : Counter[]) =\n    ignore (cs.[0]).[1]\n    (cs.[0]).N\n",
    "let v (h : Host) =\n    ignore h.C.[1]\n    h.C.N\n",
    "let v (h : Host) =\n    ignore (h.C).[1]\n    h.C.N\n",
    "let v (hs : Host[]) = hs.[0].C.[1]\n",
    "let v (xs : 'a[]) = xs.[0]\n",
    "let v (xs : string[]) = xs |> Array.mapi (fun i x -> xs.[i].Length)\n",
    "let v (xs : (int * string)[]) = let (a, b) = xs.[0] in a\n",
    "let v (xs : (unit -> int)[]) = xs.[0] ()\n",
    "let v (xs : (int -> int -> int)[]) = xs.[0] 1 2\n",
    "let v (xs : (int -> int -> int)[]) = (xs.[0]) 1 2\n",
    "let v (xs : (int * int -> int)[]) = xs.[0] (1, 2)\n",
    "let v (xs : int[]) = [ xs.[0]; xs.[1] ]\n",
    "let v (xs : int[]) = [ xs.[0] .. xs.[1] ]\n",
    "let v (xs : int[]) = seq { yield xs.[0] }\n",
    "let v (xs : int[][]) = [ for x in xs.[0] -> x ]\n",
    "let v (xs : int[]) = match xs.[0] with 0 -> xs.[1] | n -> xs.[n]\n",
    "let v (xs : string[]) = System.String.Concat (xs.[0], xs.[1])\n",
    "let v (xs : string[]) = System.String.Join (\",\", values = xs.[0 + 1])\n",
];

fn declared(uses: &str) -> String {
    format!("{DECLARATIONS}{uses}")
}

/// Each of [`USES`]' printings checks as the use does.
#[test]
fn a_get_of_a_member_checks_as_its_printing() {
    let failures = par_map(USES.len(), |i| {
        let printed = print_impl_file(&tree_of::<DefaultVersion>(USES[i]));
        let verdict = compare(
            &clean(&declared(USES[i])),
            &check(&declared(&printed), SourceKind::File),
        )
        .to_string();
        (verdict != "same").then(|| format!("{verdict}:\n{}--- printed ---\n{printed}", USES[i]))
    });
    report(failures.into_iter().flatten().collect());
}

/// A type whose calls and indexers are of a number or of a truth value, before
/// each of [`EQUALITIES`] in place: where an argument is misread, the two
/// readings are of different members.
const TELL_APART: &str = "\
type AtAttribute (x : int) =
    inherit System.Attribute ()
    new (x : bool) = AtAttribute 0
    new (z : int, x : int) = AtAttribute z
    new (z : int, x : bool) = AtAttribute z
type T () =
    member this.M (x : int) = 1
    member this.M (x : bool) = \"\"
    member this.M (z : int, x : int) = 1
    member this.M (z : int, x : bool) = \"\"
    member this.O (?x : int) = x
    member this.O (x : bool) = \"\"
    member this.Item with get (x : int) = 1
    member this.Item with get (x : bool) = \"\"
type O () =
    member this.Item with get (?x : int) = x
type R = { x : int }
[<Literal>]
let x = 1
let r = { x = 1 }
";

/// Texts that are, or look like, `x` compared with something, each with how the
/// lowering reads it as a call's argument and as an index. F# reads some as the
/// argument named `x`, which the tree holds in a call and not in a get.
const EQUALITIES: &[(&str, Reading, Reading)] = {
    const NAMED: Reading = Declined("expr: a named index");
    const OPTIONAL: Reading = Declined("expr: an optional argument");
    const HEAD: Reading = Declined("expr: application of a parenthesised application");
    &[
        ("x = 1", Kept, NAMED),
        ("``x`` = 1", Kept, NAMED),
        ("x = r.x", Kept, NAMED),
        ("x = (x = 1)", Kept, NAMED),
        ("(=) x 1", Kept, NAMED),
        ("( = ) x 1", Kept, NAMED),
        ("(=) x (x = 1)", Kept, NAMED),
        ("op_Equality x 1", Kept, NAMED),
        ("?x = Some 1", OPTIONAL, NAMED),
        ("?x = None", OPTIONAL, NAMED),
        ("(x = 1)", Kept, Kept),
        ("((=) x 1)", Kept, Kept),
        ("(x) = 1", Kept, Kept),
        ("(=) (x) 1", Kept, Kept),
        ("((=) x) 1", HEAD, HEAD),
        ("1 = x", Kept, Kept),
        ("(=) 1 x", Kept, Kept),
        ("r.x = 1", Kept, Kept),
        ("(=) r.x 1", Kept, Kept),
        ("x <> 1", Kept, Kept),
        ("x = 1 && true", Kept, Kept),
        ("x = 1 |> not", Kept, Kept),
    ]
};

/// F# reads each of [`EQUALITIES`] as the table says, in a call and in a get
/// alike: a member that takes a truth value, by another name than `x`, accepts
/// a comparison and nothing that names an argument.
#[test]
fn an_equality_names_an_argument_where_the_table_says() {
    const COMPARED: &str = "\
type Compared () =
    member this.M (b : bool) = 1
    member this.Item with get (b : bool) = 1
type R = { x : int }
let x = 1
let r = { x = 1 }
";
    const PLACES: [(&str, &str); 2] = [("o.M (", ")"), ("o.[", "]")];
    let cells: Vec<(&str, bool, String)> = EQUALITIES
        .iter()
        .flat_map(|(text, _, as_index)| {
            let names = matches!(as_index, Declined("expr: a named index"));
            PLACES.map(|(before, after)| {
                let place = format!("{before}{text}{after}");
                (
                    *text,
                    names,
                    format!("{COMPARED}let v (o : Compared) = {place}\n"),
                )
            })
        })
        .collect();
    let texts: Vec<String> = cells.iter().map(|(.., file)| file.clone()).collect();
    let errors = check_text_errors(&texts, DefaultVersion::LANGUAGE);
    let failures = cells
        .iter()
        .zip(&errors)
        .filter(|((_, names, _), errors)| {
            // FS0495: the member has no argument of that name.
            let is_named = errors.iter().any(|(code, _)| *code == 495);
            is_named != *names || errors.is_empty() == *names
        })
        .map(|((text, names, _), errors)| {
            format!("{text}: the table says it names an argument: {names}; FCS: {errors:?}")
        })
        .collect();
    report(failures);
}

/// Each of [`EQUALITIES`] that F# accepts in a call, an attribute or a get is
/// kept, and its printing checks as it does, or is declined for the reason the
/// table gives; and F# accepts each in a call and in a get.
#[test]
fn an_equality_is_an_argument_where_fsharp_reads_one() {
    const CALLS: usize = 5;
    const PLACES: [(&str, &str); 7] = [
        ("let v (o : T) = o.M(", ")\n"),
        ("let v (o : T) = o.M (0, ", ")\n"),
        ("let v (o : T) = o.O (", ")\n"),
        ("[<At(", ")>]\nlet v = 1\n"),
        ("[<At (0, ", ")>]\nlet v = 1\n"),
        ("let v (o : T) = o.[", "]\n"),
        ("let v (o : O) = o.[", "]\n"),
    ];
    let cells: Vec<(usize, usize)> = (0..EQUALITIES.len())
        .flat_map(|e| (0..PLACES.len()).map(move |p| (e, p)))
        .collect();
    let uses: Vec<String> = cells
        .iter()
        .map(|&(e, p)| format!("{}{}{}", PLACES[p].0, EQUALITIES[e].0, PLACES[p].1))
        .collect();
    let texts: Vec<String> = uses.iter().map(|u| format!("{TELL_APART}{u}")).collect();
    let errors = check_text_errors(&texts, DefaultVersion::LANGUAGE);
    let graded = par_map(cells.len(), |i| {
        let (e, p) = cells[i];
        if !errors[i].is_empty() {
            return None;
        }
        let expected = if p < CALLS {
            EQUALITIES[e].1
        } else {
            EQUALITIES[e].2
        };
        let read = reading(&uses[i], DefaultVersion::LANGUAGE);
        let of = &uses[i];
        Some(
            match (lower_file_strict::<DefaultVersion>(&read), expected) {
                (Err(why), Declined(expected)) if why.0 == expected => String::new(),
                (Err(why), _) => format!("declined for {:?}: {of}", why.0),
                (Ok(_), Declined(expected)) => format!("kept, not declined for {expected:?}: {of}"),
                (Ok(tree), Kept) => {
                    let printed = print_impl_file(&tree);
                    let verdict = compare(
                        &clean(&texts[i]),
                        &check(&format!("{TELL_APART}{printed}"), SourceKind::File),
                    )
                    .to_string();
                    if verdict == "same" {
                        String::new()
                    } else {
                        format!("{verdict}:\n{of}--- printed ---\n{printed}")
                    }
                }
            },
        )
    });
    let mut failures: Vec<String> = Vec::new();
    for (e, (text, ..)) in EQUALITIES.iter().enumerate() {
        for (place, places) in [("call", 0..CALLS), ("get", CALLS..PLACES.len())] {
            let taken = |i: usize| cells[i].0 == e && places.contains(&cells[i].1);
            if !(0..cells.len()).any(|i| taken(i) && graded[i].is_some()) {
                failures.push(format!("FCS accepts no {place} of {text}"));
            }
        }
    }
    failures.extend(graded.into_iter().flatten().filter(|f| !f.is_empty()));
    report(failures);
}

/// Several indices, a named one and a set are no get of one index, and the tree
/// holds none of them, though F# accepts each.
#[test]
fn what_is_not_one_index_is_declined() {
    let texts = [
        ("let v (o : Pairs) = o.[1, 2]\n", "expr: several indices"),
        ("let v (o : Pair) = o.[1, 2]\n", "expr: several indices"),
        ("let v (o : Many) = o.[1, 2]\n", "expr: several indices"),
        (
            "let v (o : Overloaded) = o.[i = 1]\n",
            "expr: a named index",
        ),
        (
            "let v (o : Overloaded) = o.[s = \"\"]\n",
            "expr: a named index",
        ),
        (
            "let v (xs : int[]) = xs.[0] <- 1\n",
            "expr: dot indexed set",
        ),
    ];
    for (text, why) in texts {
        clean(&declared(text));
        let read = reading(text, DefaultVersion::LANGUAGE);
        let lowered = lower_file_strict::<DefaultVersion>(&read);
        assert_eq!(lowered.expect_err(text).0, why, "{text}");
    }
}

/// At `V`, FCS's checker accepts the plainest get of each thing [`GET`]
/// indexes and by each index, where it does at the default version, each of
/// [`USES`], and every one's printing.
fn gets_at<V: Version>() {
    let plain = |i: usize, spelling: &str| -> String {
        (0..GET.len())
            .map(|part| if part == i { spelling } else { GET[part][0].0 })
            .collect()
    };
    let gets: Vec<String> = [1, 3]
        .iter()
        .flat_map(|&part| {
            GET[part]
                .iter()
                .filter(|(_, reading)| matches!(reading, Kept))
                .map(move |&(spelling, _)| (part, spelling))
        })
        .map(|(part, spelling)| plain(part, spelling))
        .collect();
    let mut files: Vec<(String, String)> = gets
        .iter()
        .map(|get| (String::new(), values_of(&[get])))
        .collect();
    files.extend(
        USES.iter()
            .map(|uses| (DECLARATIONS.to_owned(), (*uses).to_owned())),
    );
    let failures = par_map(files.len(), |i| {
        let (before, text) = &files[i];
        let of_text = check_standalone_errors(&format!("{before}{text}"), V::LANGUAGE);
        if !of_text.is_empty() {
            // An index the array does not take, as `["x"]`, is one at no
            // version.
            let refused = before.is_empty()
                && !check_standalone_errors(text, DefaultVersion::LANGUAGE).is_empty();
            return (!refused).then(|| format!("{of_text:?}\n{text}"));
        }
        let printed = print_impl_file(&tree_of::<V>(text));
        let errors = check_standalone_errors(&format!("{before}{printed}"), V::LANGUAGE);
        (!errors.is_empty()).then(|| format!("{errors:?}\n{text}--- printed ---\n{printed}"))
    });
    report(failures.into_iter().flatten().collect());
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            gets_at::<$version>();
        }
    )*};
}

per_version! {
    gets_check_at_v4_6: V4_6;
    gets_check_at_v4_7: V4_7;
    gets_check_at_v5_0: V5_0;
    gets_check_at_v6_0: V6_0;
    gets_check_at_v7_0: V7_0;
    gets_check_at_v8_0: V8_0;
    gets_check_at_v9_0: V9_0;
    gets_check_at_v10_0: V10_0;
    gets_check_at_v11_0: V11_0;
    gets_check_at_preview: Preview;
}
