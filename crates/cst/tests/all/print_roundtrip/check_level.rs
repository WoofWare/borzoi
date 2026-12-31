//! The check-level comparison: what FCS's checker says of a text against what
//! it says of a printing of it.
//!
//! The round trip ([`super::check_printed`]) compares parses, and the lowering
//! strips parentheses, so a printing that parses back to its tree and means
//! something else passes it. The checked trees ([`super::check`]) are held
//! only to "no error", which a silent change of meaning passes too: `let f ()
//! = 1` written `let f (()) = 1` compiles with a real unit parameter, with
//! no diagnostic and equal types. Here both texts are checked, each once
//! ([`check`], `fcs-dump`'s `check-currencies`), and compared in every
//! currency of that record ([`compare`]): multisets that hold no source
//! position, so layout alone cannot move them.
//!
//! The comparison is one-sided. A [`Verdict`] that names a difference is a
//! difference between FCS's two checks. `same` says that no record of any
//! currency differs, and the records hold part of a check, their fields
//! picked by hand: it does not say that the two checks agree in what no
//! record holds (#1609, and #1594 for type parameters).
//!
//! The corpus sweep pins a [`Verdict`] per file ([`super::corpus`]). The table
//! here ([`PAIRS`]) holds the comparison itself to FCS: pairs of texts FCS's
//! checker tells apart, each with the exact verdict the two checks must
//! compare to, and pairs that must compare `same` (a program and its
//! printing, a program and itself laid out differently). A comparison too
//! weak to tell a pair apart fails there by the pair's name, where the sweep
//! would pin `same` for every file that holds the shape. Eight pairs are
//! ones the comparison is known not to tell apart, pinned `same` beside the
//! issue that owns them.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use borzoi_print::print_impl_file;
use serde::Deserialize;
use serde_json::Value;

use super::corpus::lower_whole;
use crate::common::{catch_unwind_silent, fcs_check_currencies, par_map};

/// A currency of a check that reports no error, other than its warnings: a
/// multiset of records with no position in them. `checkCurrencies` in
/// `tools/fcs-dump` says what each holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Currency {
    /// Each use name resolution reports.
    Uses,
    /// Each declaration, with its compiled shape.
    Definitions,
    /// Each value the typed tree binds.
    Binders,
    /// Each node of the typed tree.
    Exprs,
    /// Each member a node of the typed tree calls.
    Calls,
    /// Each symbol of the text that has a doc comment, with the comment.
    Documentation,
}

impl Currency {
    const ALL: [Currency; 6] = [
        Currency::Uses,
        Currency::Definitions,
        Currency::Binders,
        Currency::Exprs,
        Currency::Calls,
        Currency::Documentation,
    ];

    /// The currency's name in a verdict.
    fn name(self) -> &'static str {
        match self {
            Currency::Uses => "uses",
            Currency::Definitions => "definitions",
            Currency::Binders => "binders",
            Currency::Exprs => "exprs",
            Currency::Calls => "calls",
            Currency::Documentation => "documentation",
        }
    }
}

/// How many times each member occurs.
type Multiset<T> = BTreeMap<T, usize>;

fn multiset<T: Ord>(members: impl IntoIterator<Item = T>) -> Multiset<T> {
    let mut counts = Multiset::new();
    for member in members {
        *counts.entry(member).or_default() += 1;
    }
    counts
}

/// The records of one currency, each by its JSON text.
fn records(values: Vec<Value>) -> Multiset<String> {
    multiset(values.iter().map(Value::to_string))
}

/// What FCS's checker said of a text it reports no error in.
#[derive(Debug)]
pub struct Clean {
    /// The code of each diagnostic.
    warnings: Multiset<i64>,
    uses: Multiset<String>,
    definitions: Multiset<String>,
    binders: Multiset<String>,
    exprs: Multiset<String>,
    calls: Multiset<String>,
    documentation: Multiset<String>,
}

impl Clean {
    fn records(&self, currency: Currency) -> &Multiset<String> {
        match currency {
            Currency::Uses => &self.uses,
            Currency::Definitions => &self.definitions,
            Currency::Binders => &self.binders,
            Currency::Exprs => &self.exprs,
            Currency::Calls => &self.calls,
            Currency::Documentation => &self.documentation,
        }
    }

    /// The records of `currency` this check has more of than `other` does,
    /// each as many times as it has more, in order.
    pub fn beyond(&self, other: &Clean, currency: Currency) -> Vec<Value> {
        let theirs = other.records(currency);
        self.records(currency)
            .iter()
            .flat_map(|(record, &n)| {
                let more = n.saturating_sub(theirs.get(record).copied().unwrap_or(0));
                let value: Value = serde_json::from_str(record).expect("a record is JSON");
                std::iter::repeat_n(value, more)
            })
            .collect()
    }
}

/// What FCS's checker said of a text.
#[derive(Debug)]
pub enum Check {
    /// It reports errors, with these codes.
    Rejected(BTreeSet<i64>),
    /// It reports none.
    Clean(Clean),
}

/// A `check-currencies` record of a text with errors.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub(super) struct RejectedRecord {
    pub(super) errors: Vec<i64>,
}

/// A `check-currencies` record of a text with no error.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub(super) struct CleanRecord {
    warnings: Vec<i64>,
    uses: Vec<Value>,
    definitions: Vec<Value>,
    binders: Vec<Value>,
    exprs: Vec<Value>,
    calls: Vec<Value>,
    documentation: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Record {
    Rejected(RejectedRecord),
    Clean(CleanRecord),
}

/// Whether a text is checked as a source file or as a script, which FCS
/// reads differently: a script may discard an expression's value where a
/// file is warned (FS0020), and holds directives a file may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind {
    /// A `.fs` file.
    File,
    /// A `.fsx` script.
    Script,
}

thread_local! {
    /// Where this thread's texts are checked. Every text is checked under one
    /// file name, as a text with no module header is the module its file
    /// names, so two texts compared must not differ in it.
    static CHECK_DIRECTORY: tempfile::TempDir =
        tempfile::tempdir().expect("a temporary directory");
}

/// FCS's check of `text` at the default language version, alone, as a file of
/// `kind`.
///
/// # Panics
///
/// Panics if the oracle has no answer for the text, as it has none for a file
/// holding a directive that is a script's (`#time`): its failure is not a
/// verdict.
pub fn check(text: &str, kind: SourceKind) -> Check {
    let json = CHECK_DIRECTORY.with(|directory| {
        let path = directory.path().join(match kind {
            SourceKind::File => "Checked.fs",
            SourceKind::Script => "Checked.fsx",
        });
        std::fs::write(&path, text).expect("write the text to check");
        fcs_check_currencies(&path)
    });
    let record: Record = serde_json::from_str(&json).unwrap_or_else(|e| {
        let shown: String = json.chars().take(400).collect();
        panic!("no check-currencies record ({e}): {shown}")
    });
    match record {
        Record::Rejected(RejectedRecord { errors }) => {
            assert!(!errors.is_empty(), "a rejected text has an error");
            Check::Rejected(errors.into_iter().collect())
        }
        Record::Clean(record) => Check::Clean(Clean {
            warnings: multiset(record.warnings),
            uses: records(record.uses),
            definitions: records(record.definitions),
            binders: records(record.binders),
            exprs: records(record.exprs),
            calls: records(record.calls),
            documentation: records(record.documentation),
        }),
    }
}

/// How the check of a printing compares with the check of the text it prints,
/// which has no error.
#[derive(Debug)]
pub enum Verdict {
    /// The printing has errors, with these codes. Nothing else is compared:
    /// what FCS's recovery makes of such a text is not its meaning.
    PrintingRejected(BTreeSet<i64>),
    /// The printing has none. All three empty is `same`: no record of any
    /// currency differs, which is less than that the two checks agree.
    Compared {
        /// The codes of the warnings the printing has fewer of.
        lost: BTreeSet<i64>,
        /// The codes of the warnings the printing has more of.
        gained: BTreeSet<i64>,
        /// The currencies whose multisets differ.
        differ: BTreeSet<Currency>,
    },
}

/// The verdict as a manifest pins it: `same`, `printing-errors FS0039`, or
/// `differ` and what differs, `differ warnings(-FS3189) uses definitions`.
/// It names codes and currencies and counts nothing, so it moves only when
/// what differs does.
impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Verdict::PrintingRejected(codes) => {
                f.write_str("printing-errors")?;
                codes.iter().try_for_each(|code| write!(f, " FS{code:04}"))
            }
            Verdict::Compared {
                lost,
                gained,
                differ,
            } => {
                if lost.is_empty() && gained.is_empty() && differ.is_empty() {
                    return f.write_str("same");
                }
                f.write_str("differ")?;
                if !(lost.is_empty() && gained.is_empty()) {
                    let codes: Vec<String> = lost
                        .iter()
                        .map(|code| format!("-FS{code:04}"))
                        .chain(gained.iter().map(|code| format!("+FS{code:04}")))
                        .collect();
                    write!(f, " warnings({})", codes.join(","))?;
                }
                differ
                    .iter()
                    .try_for_each(|currency| write!(f, " {}", currency.name()))
            }
        }
    }
}

/// The members `a` holds more of than `b` does.
fn more_of(a: &Multiset<i64>, b: &Multiset<i64>) -> BTreeSet<i64> {
    a.iter()
        .filter(|&(code, n)| n > b.get(code).unwrap_or(&0))
        .map(|(&code, _)| code)
        .collect()
}

/// `printing`'s check against `original`'s.
pub fn compare(original: &Clean, printing: &Check) -> Verdict {
    let printing = match printing {
        Check::Rejected(codes) => return Verdict::PrintingRejected(codes.clone()),
        Check::Clean(printing) => printing,
    };
    Verdict::Compared {
        lost: more_of(&original.warnings, &printing.warnings),
        gained: more_of(&printing.warnings, &original.warnings),
        differ: Currency::ALL
            .into_iter()
            .filter(|&currency| original.records(currency) != printing.records(currency))
            .collect(),
    }
}

/// What a pair compares its original with.
enum Printing {
    /// This text: a spelling of the original a printer could write.
    Text(&'static str),
    /// What the printer writes for the original today, lowered whole as the
    /// corpus sweep lowers a file.
    Printer,
}

/// Two texts, and the verdict FCS's checks of them must compare to.
struct Pair {
    name: &'static str,
    original: &'static str,
    printing: Printing,
    verdict: &'static str,
}

/// Each pair is a text and a second spelling of it that FCS's checker tells
/// from it, or does not. Both texts of a pair that differs are fixed, so its
/// verdict does not move when the printer stops writing the second.
const PAIRS: &[Pair] = &[
    Pair {
        name: "a unit parameter in parentheses",
        original: "let f () = 1\n",
        printing: Printing::Text("let f (()) = 1\n"),
        verdict: "differ uses definitions binders",
    },
    Pair {
        name: "a unit parameter in parentheses before a function body",
        original: "let test () = function | 1 -> 'a' | _ -> 'b'\n",
        printing: Printing::Text("let test (()) = function | 1 -> 'a' | _ -> 'b'\n"),
        verdict: "differ uses definitions binders exprs",
    },
    Pair {
        name: "a lambda's unit parameter in parentheses",
        original: "let g = fun () -> 1\n",
        printing: Printing::Text("let g = fun (()) -> 1\n"),
        verdict: "differ uses definitions binders",
    },
    Pair {
        name: "a tuple parameter in a second pair of parentheses",
        original: "let f ((a: int, b: int)) = a + b\n",
        printing: Printing::Text("let f (a: int, b: int) = a + b\n"),
        verdict: "differ uses definitions binders exprs",
    },
    Pair {
        name: "a let's lambda in parentheses",
        original: "let x = fun (1.0 | 2.0) -> 1\n",
        printing: Printing::Text("let x = (fun (1.0 | 2.0) -> 1)\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "a let's lambda in parentheses, its parameters plain names",
        original: "let x = fun y (z: int) -> y + z\n",
        printing: Printing::Text("let x = (fun y (z: int) -> y + z)\n"),
        verdict: "same",
    },
    Pair {
        name: "a let's `function` in parentheses",
        original: "let x = function 1.0 | 2.0 -> 1\n",
        printing: Printing::Text("let x = (function 1.0 | 2.0 -> 1)\n"),
        verdict: "same",
    },
    Pair {
        name: "an index on a receiver in parentheses, written as an application",
        original: "let r (a: int list) = (a : int list)[0]\n",
        printing: Printing::Text("let r (a: int list) = (a : int list) [0]\n"),
        verdict: "printing-errors FS3217",
    },
    Pair {
        name: "a function's lambda in parentheses",
        original: "let f (a: int) = fun (1.0 | 2.0) -> a\n",
        printing: Printing::Text("let f (a: int) = (fun (1.0 | 2.0) -> a)\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "lets' lambdas as the printer writes them",
        original: "\
let x = fun (1.0 | 2.0) -> 1
let f (a: int) = fun (1.0 | 2.0) -> a
let g = fun (1.0 | 2.0) (3 | 4) -> fun (5 | 6) -> 1
let rec h = fun (1 | 2) -> 1
and i = fun (3 | 4) -> h 1
let j = function 1.0 | 2.0 -> 1
let k = let l = fun (1 | 2) -> 1 in l 1
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "an application head in parentheses, redundant arguments",
        original: "let r : int = failwith \"Used\" \"Ignored\"\n",
        printing: Printing::Text("let r : int = (failwith \"Used\") \"Ignored\"\n"),
        verdict: "differ warnings(-FS3189)",
    },
    Pair {
        name: "an application head in parentheses, a format's arguments",
        original: "let s = sprintf \"%d %d\" 1 2\n",
        printing: Printing::Text("let s = (sprintf \"%d %d\" 1) 2\n"),
        verdict: "differ exprs",
    },
    // The two that follow differ only in how many of a record there are: each
    // record of the printing is one the original has.
    Pair {
        name: "one application head of two in parentheses, redundant arguments",
        original: "\
let r : int = failwith \"Used\" \"Ignored\"
let q : int = failwith \"Used\" \"Ignored\"
",
        printing: Printing::Text(
            "\
let r : int = failwith \"Used\" \"Ignored\"
let q : int = (failwith \"Used\") \"Ignored\"
",
        ),
        verdict: "differ warnings(-FS3189)",
    },
    Pair {
        name: "the second application head of two in parentheses, a format's arguments",
        original: "\
let s = (sprintf \"%d %d\" 1) 2
let t = sprintf \"%d %d\" 1 2
",
        printing: Printing::Text(
            "\
let s = (sprintf \"%d %d\" 1) 2
let t = (sprintf \"%d %d\" 1) 2
",
        ),
        verdict: "differ exprs",
    },
    Pair {
        name: "application heads as the printer writes them",
        original: "\
let r : int = failwith \"Used\" \"Ignored\"
let s = sprintf \"%d %d\" 1 2
let t = Seq.append [ 1 ] [| 2 |]
let u = (fun x y -> x + y) 1 2
let v = System.String('a', 2).Substring 1
",
        printing: Printing::Printer,
        verdict: "same",
    },
    // An operator that is only ever prefix binds tighter than the application
    // it heads. Applied to a byref-like value, it must be applied to all its
    // arguments at once.
    Pair {
        name: "a prefix operator's application as a head, in parentheses",
        original: "\
let (!) (x: int) (y: System.ReadOnlySpan<int>) = x + y.Length
let r (f: int) (a: System.ReadOnlySpan<int>) = !f a
",
        printing: Printing::Text(
            "\
let (!) (x: int) (y: System.ReadOnlySpan<int>) = x + y.Length
let r (f: int) (a: System.ReadOnlySpan<int>) = (!f) a
",
        ),
        verdict: "printing-errors FS0418",
    },
    Pair {
        name: "every kind of head that takes a byref-like argument, as the printer writes it",
        original: "\
let (!) (x: int) (y: System.ReadOnlySpan<int>) = x + y.Length
let (~~) (x: int) (y: System.ReadOnlySpan<int>) = x + y.Length
let (+!) (x: int) (y: System.ReadOnlySpan<int>) = x + y.Length
let g (x: int) (y: System.ReadOnlySpan<int>) = x + y.Length
let h (x: int, z: int) (y: System.ReadOnlySpan<int>) = x + z + y.Length
let r (f: int) (a: System.ReadOnlySpan<int>) = !f a
let s (f: int) (a: System.ReadOnlySpan<int>) = ~~f a
let t (f: int) (a: System.ReadOnlySpan<int>) = (+!) f a
let u (f: int) (a: System.ReadOnlySpan<int>) = g f a
let v (f: int) (a: System.ReadOnlySpan<int>) = h (f, 1) a
",
        printing: Printing::Printer,
        verdict: "same",
    },
    // The heads F# takes only in parentheses, as the printer writes them.
    Pair {
        name: "heads that need their parentheses, as the printer writes them",
        original: "\
let (~-) (x: int) (y: int) = x + y
let (++) (x: int) (y: int) (z: int) = x + y + z
let r (f: int) = (-f) 1
let s (f: int) = (f ++ f) 1
let t = (async { return 1 }) |> ignore
let u (b: bool) (f: int -> int) (g: int -> int) = (if b then f else g) 1
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a prefix operator's application as a head, as the printer writes it",
        original: "\
let (~~) (f: 'a) : 'a = f
let add x y = x + y
let r = ref add
let s = !r 1 2
let t = ~~add 1 2
let u = ~~(fun (x: obj) -> x) 1
let v : int = !(ref failwith) \"Used\"
let w = ~~sprintf \"%d %d\" 1 2
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a custom operation's application head in parentheses",
        original: "let q = query { for x in [ 1; 2 ] do groupValBy x x }\n",
        printing: Printing::Text("let q = query { for x in [ 1; 2 ] do (groupValBy x) x }\n"),
        verdict: "printing-errors FS3095 FS3145",
    },
    Pair {
        name: "a custom operation as the printer writes it",
        original: "let q = query { for x in [ 1; 2 ] do groupValBy x x }\n",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a custom operation's into read as an argument",
        original: "\
let q =
    query {
        for x in [ 1; 2 ] do
        groupBy x into g
        select g
    }
",
        printing: Printing::Text(
            "\
let q =
    query {
        for x in [ 1; 2 ] do
        groupBy x (into) (g)
        select g
    }
",
        ),
        verdict: "printing-errors FS0001 FS3099",
    },
    Pair {
        name: "a prefix operator read as the operator's function, its result discarded",
        original: "+ -86\n",
        printing: Printing::Text("(+) -86\n"),
        verdict: "differ warnings(-FS0020,+FS0193) uses binders exprs calls",
    },
    Pair {
        name: "a prefix operator read as the operator's function",
        original: "let p = 1\nlet n = -p\n",
        printing: Printing::Text("let p = 1\nlet n = (-) p\n"),
        verdict: "differ uses definitions binders exprs calls",
    },
    Pair {
        name: "a prefix operator as the printer writes it, its result discarded",
        original: "+ -86\n",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a prefix operator as the printer writes it",
        original: "let p = 1\nlet n = -p\n",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a type test in parentheses under as",
        original: "let g (o: obj) = match o with | :? string as s -> box s | _ -> null\n",
        printing: Printing::Text(
            "let g (o: obj) = match o with | (:? string) as s -> box s | _ -> null\n",
        ),
        verdict: "differ uses binders exprs calls",
    },
    Pair {
        name: "a lambda body in parentheses, given to an overloaded method",
        original: "\
type T =
    static member M (f: int -> string -> int) = 1
    static member M (f: int -> int) = 2
let r = T.M (fun x -> fun y -> y.Length)
",
        printing: Printing::Text(
            "\
type T =
    static member M (f: int -> string -> int) = 1
    static member M (f: int -> int) = 2
let r = T.M (fun x -> (fun y -> y.Length))
",
        ),
        verdict: "printing-errors FS0072",
    },
    Pair {
        name: "lambdas whose bodies are functions, given to overloaded methods, \
               as the printer writes them",
        original: "\
open System.Linq
let r = Enumerable.Select ([ \"a\" ], fun x -> fun i -> x.Length + i)
let s = Enumerable.Select ([ \"a\" ], fun x -> function 0 -> x.Length | i -> i)
let t = Enumerable.Aggregate ([ \"a\" ], 0, fun n -> _.Length)
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "an annotated name in parentheses, given to nameof",
        original: "let x = 1\nlet s = nameof (x : int)\n",
        printing: Printing::Text("let x = 1\nlet s = nameof ((x) : int)\n"),
        verdict: "printing-errors FS3250",
    },
    Pair {
        name: "annotated names and an operator, given to nameof, as the printer writes them",
        original: "\
let x = \"a\"
let s = nameof (x : string)
let t = nameof (x.Length : int)
let u = nameof ((+) : int -> int -> int)
let v = nameof (System.String : string)
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a unit argument in parentheses, given to an overloaded method",
        original: "\
type T =
    static member H () : int = 0
    static member H (x: obj) : int = 1
let a = T.H ()
",
        printing: Printing::Text(
            "\
type T =
    static member H () : int = 0
    static member H (x: obj) : int = 1
let a = T.H (())
",
        ),
        verdict: "differ warnings(+FS3397) uses exprs calls",
    },
    Pair {
        name: "a copied struct record in parentheses",
        original: "\
[<Struct>]
type R = { mutable A: int; mutable B: string }
let mutable t = { A = 1; B = \"1\" }
let c = { t with A = 2 }
",
        printing: Printing::Text(
            "\
[<Struct>]
type R = { mutable A: int; mutable B: string }
let mutable t = { A = 1; B = \"1\" }
let c = { (t) with A = 2 }
",
        ),
        verdict: "differ binders exprs",
    },
    Pair {
        name: "a copied record that is a path in parentheses",
        original: "\
type R = { A: int; B: string }
module M =
    let t = { A = 1; B = \"1\" }
let c = { M.t with A = 2 }
",
        printing: Printing::Text(
            "\
type R = { A: int; B: string }
module M =
    let t = { A = 1; B = \"1\" }
let c = { (M.t) with A = 2 }
",
        ),
        verdict: "same",
    },
    Pair {
        name: "a copied record that is an active pattern's name",
        original: "\
type R = { A: int; B: string }
let f (``|X|``: R) = { ``|X|`` with A = 2 }
",
        printing: Printing::Text(
            "\
type R = { A: int; B: string }
let f (``|X|``: R) = { (|X|) with A = 2 }
",
        ),
        verdict: "differ binders exprs",
    },
    Pair {
        name: "copied records as the printer writes them",
        original: "\
type R = { mutable A: int; B: string }
module M =
    let t = { A = 1; B = \"1\" }
let mutable t = { A = 1; B = \"1\" }
let f (x: int) = t
let c = { t with A = 2 }
let d = { M.t with A = 2 }
let e = { (f 1) with A = 2 }
let g = { ({ t with A = 2 }) with A = 3 }
let h = { (t: R) with A = 2 }
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a union case's fields in parentheses",
        original: "type U = | A of int * string\n",
        printing: Printing::Text("type U = | A of (int * string)\n"),
        verdict: "differ definitions binders exprs calls",
    },
    Pair {
        name: "a recursive function's return type as an annotation on its body",
        original: "let rec h (x: int) : float = if x = 0 then 1.0 else 2.0 * h (x - 1)\n",
        printing: Printing::Text(
            "let rec h (x: int) = (if x = 0 then 1.0 else 2.0 * h (x - 1) : float)\n",
        ),
        verdict: "differ uses",
    },
    Pair {
        name: "a polymorphically recursive function's return type as an annotation on its body",
        original: "let rec f<'a> (x: 'a) : string = if true then \"\" else f 1 + f \"s\"\n",
        printing: Printing::Text(
            "let rec f<'a> (x: 'a) = (if true then \"\" else f 1 + f \"s\" : string)\n",
        ),
        verdict: "printing-errors FS0001 FS0043",
    },
    // How a type's parameters were declared is no part of a type, though FCS
    // displays each type as it was. A value a match has narrowed to one union
    // case is the one here whose type only FCS's display can render.
    Pair {
        name: "a type's postfix parameter declared in angle brackets",
        original: "type 'a node = INT of int | ALPHA of 'a\n",
        printing: Printing::Text("type node<'a> = INT of int | ALPHA of 'a\n"),
        verdict: "same",
    },
    Pair {
        name: "a type's two postfix parameters declared in angle brackets",
        original: "type ('a, 'b) node = INT of 'b | ALPHA of 'a\n",
        printing: Printing::Text("type node<'a, 'b> = INT of 'b | ALPHA of 'a\n"),
        verdict: "same",
    },
    Pair {
        name: "a postfix type under itself, declared in angle brackets",
        original: "\
type 'a node = INT of int | ALPHA of 'a
let f (x: int node node) = match x with ALPHA (ALPHA n) -> n | _ -> 0
",
        printing: Printing::Text(
            "\
type node<'a> = INT of int | ALPHA of 'a
let f (x: int node node) = match x with ALPHA (ALPHA n) -> n | _ -> 0
",
        ),
        verdict: "same",
    },
    // The two that follow change nothing a program computes, and FCS's
    // checks differ all the same.
    Pair {
        name: "a misplaced documentation comment dropped",
        original: "let f x =\n    /// misplaced\n    x + 1\n",
        printing: Printing::Text("let f x =\n    x + 1\n"),
        verdict: "differ warnings(-FS3520)",
    },
    // F# shows each of these comments, and dropping, moving or changing one
    // changes nothing else in its check.
    Pair {
        name: "a local value's documentation comment dropped",
        original: "\
let f () =
    /// one
    let x = 1
    x
",
        printing: Printing::Text("let f () =\n    let x = 1\n    x\n"),
        verdict: "differ documentation",
    },
    Pair {
        name: "a union case's field's documentation comment dropped",
        original: "\
type U =
    | A of
        /// one
        x: int
",
        printing: Printing::Text("type U =\n    | A of x: int\n"),
        verdict: "differ documentation",
    },
    Pair {
        name: "a documentation comment moved from a union's case to the next",
        original: "\
type U =
    /// one
    | A
    | B
",
        printing: Printing::Text(
            "\
type U =
    | A
    /// one
    | B
",
        ),
        verdict: "differ documentation",
    },
    Pair {
        name: "a word of a documentation comment changed",
        original: "/// one\nlet x = 1\n",
        printing: Printing::Text("/// two\nlet x = 1\n"),
        verdict: "differ documentation",
    },
    Pair {
        name: "the documentation comments of two values of one name exchanged",
        original: "\
let f () =
    /// one
    let x = 1
    /// two
    let x = 2
    x
",
        printing: Printing::Text(
            "\
let f () =
    /// two
    let x = 1
    /// one
    let x = 2
    x
",
        ),
        verdict: "differ documentation",
    },
    // The comments stay where they are in these two, and the declarations under
    // them are exchanged. Every other record is one that both texts have.
    Pair {
        name: "two slots exchanged under their documentation comments, by their parentheses",
        original: "\
type I =
    /// one
    abstract M: int * int -> int
    /// two
    abstract M: (int * int) -> int
",
        printing: Printing::Text(
            "\
type I =
    /// one
    abstract M: (int * int) -> int
    /// two
    abstract M: int * int -> int
",
        ),
        verdict: "differ documentation",
    },
    Pair {
        name: "two values of one name exchanged under their documentation comments",
        original: "\
let f () =
    /// one
    let x = 1
    /// two
    let x = 'a'
    ()
",
        printing: Printing::Text(
            "\
let f () =
    /// one
    let x = 'a'
    /// two
    let x = 1
    ()
",
        ),
        verdict: "differ documentation",
    },
    // F# ignores a comment on a type extension.
    Pair {
        name: "a type extension's documentation comment dropped",
        original: "\
type T = { A: int }
/// one
type T with
    member t.B = t.A
",
        printing: Printing::Text(
            "\
type T = { A: int }
type T with
    member t.B = t.A
",
        ),
        verdict: "same",
    },
    Pair {
        name: "documentation comments as the printer writes them",
        original: "\
/// module
module M =
    /// record
    type R =
        {
            /// field
            /// <c>of two lines</c>
            A: int
        }
        /// member
        member r.B = r.A
    /// union
    type U =
        /// case
        | C of int
    /// function
    let f (r: R) = C r.B
/// value
let v = M.f { A = 1 }
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a reserved identifier quoted",
        original: "let component = 1\n",
        printing: Printing::Text("let ``component`` = 1\n"),
        verdict: "differ warnings(-FS0046)",
    },
    Pair {
        name: "a let! binder's annotation dropped",
        original: "let a = async { let! res: int = async { return 1 } in return res }\n",
        printing: Printing::Text("let a = async { let! res = async { return 1 } in return res }\n"),
        verdict: "differ uses",
    },
    Pair {
        name: "a #nowarn dropped",
        original: "\
#nowarn \"44\"
[<System.Obsolete \"old\">]
let old = 1
let y = old
",
        printing: Printing::Text(
            "\
[<System.Obsolete \"old\">]
let old = 1
let y = old
",
        ),
        verdict: "differ warnings(+FS0044)",
    },
    // The two that follow differ in a part of the typed tree its own list of
    // a node's parts leaves out: a handler's filter, where a guard is read,
    // and the parameters of an object expression's member.
    Pair {
        name: "a negation moved from a handler's guard to its result",
        original: "let f (a: bool) (b: bool) = try failwith \"x\" with _ when not a -> b\n",
        printing: Printing::Text(
            "let f (a: bool) (b: bool) = try failwith \"x\" with _ when a -> not b\n",
        ),
        verdict: "differ exprs calls",
    },
    Pair {
        name: "an object expression's parameter discarded",
        original: "\
let o = { new System.Collections.Generic.IComparer<int> with member _.Compare(x, y) = 0 }
",
        printing: Printing::Text(
            "\
let o = { new System.Collections.Generic.IComparer<int> with member _.Compare(x, _) = 0 }
",
        ),
        verdict: "differ uses binders",
    },
    Pair {
        name: "a type parameter's equality constraint made a comparison one",
        original: "let f<'a when 'a : equality> (x: 'a) = ()\n",
        printing: Printing::Text("let f<'a when 'a : comparison> (x: 'a) = ()\n"),
        verdict: "differ binders",
    },
    // A field's record holds the types of its attributes, and so which field
    // each is on.
    Pair {
        name: "an attribute moved from a record's field to the next",
        original: "type R = { [<System.Obsolete>] F: int; G: int }\n",
        printing: Printing::Text("type R = { F: int; [<System.Obsolete>] G: int }\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "an attribute moved from a class's field to the next",
        original: "\
type C() =
    [<DefaultValue; System.Obsolete>]
    val mutable F: int
    [<DefaultValue>]
    val mutable G: int
",
        printing: Printing::Text(
            "\
type C() =
    [<DefaultValue>]
    val mutable F: int
    [<DefaultValue; System.Obsolete>]
    val mutable G: int
",
        ),
        verdict: "differ definitions",
    },
    Pair {
        name: "an attribute moved from a field to its property",
        original: "type R = { [<field: System.Obsolete>] F: int }\n",
        printing: Printing::Text("type R = { [<property: System.Obsolete>] F: int }\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "a record field's attributes in one list and in two",
        original: "type R = { [<System.Obsolete \"a\"; System.CLSCompliant false>] mutable F: int }\n",
        printing: Printing::Text(
            "type R = { [<System.Obsolete(\"a\")>] [<System.CLSCompliant(false)>] mutable F: int }\n",
        ),
        verdict: "same",
    },
    // F# makes up the name of a parameter whose pattern has a modifier.
    Pair {
        name: "a parameter's access modifier removed",
        original: "let f (private None) = 1\n",
        printing: Printing::Text("let f (None) = 1\n"),
        verdict: "differ uses definitions binders",
    },
    // An abstract slot has a record as a member with a body does, whose
    // parameters say how its signature groups them.
    Pair {
        name: "a slot's two arguments in parentheses, which make them one",
        original: "type I =\n    abstract M : int * string -> int\n",
        printing: Printing::Text("type I =\n    abstract M : (int * string) -> int\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "a slot's second parameter in parentheses with its result",
        original: "type I =\n    abstract M : int -> string -> int\n",
        printing: Printing::Text("type I =\n    abstract M : int -> (string -> int)\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "a slot's parameter renamed",
        original: "type I =\n    abstract M : a: int -> int\n",
        printing: Printing::Text("type I =\n    abstract M : b: int -> int\n"),
        verdict: "differ uses definitions",
    },
    Pair {
        name: "a class's slot whose arguments are in parentheses",
        original: "[<AbstractClass>]\ntype C() =\n    abstract M : int * string -> int\n    abstract N : int\n    default _.N = 1\n",
        printing: Printing::Text(
            "[<AbstractClass>]\ntype C() =\n    abstract M : (int * string) -> int\n    abstract N : int\n    default _.N = 1\n",
        ),
        verdict: "differ definitions",
    },
    Pair {
        name: "a delegate's arguments in parentheses",
        original: "type D = delegate of int * string -> int\n",
        printing: Printing::Text("type D = delegate of (int * string) -> int\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "a slot's types, each in parentheses",
        original: "type I =\n    abstract M : int * string -> int -> unit\n",
        printing: Printing::Text(
            "type I =\n    abstract M : (int) * (string) -> (int) -> (unit)\n",
        ),
        verdict: "same",
    },
    // A parameter's record holds the types of its attributes, and so which
    // parameter each is on: F# puts one on a parameter that is optional.
    Pair {
        name: "an attribute moved from a slot's parameter to the next",
        original: "type I =\n    abstract M : [<System.Diagnostics.CodeAnalysis.NotNull>] a: string * b: string -> string\n",
        printing: Printing::Text(
            "type I =\n    abstract M : a: string * [<System.Diagnostics.CodeAnalysis.NotNull>] b: string -> string\n",
        ),
        verdict: "differ definitions",
    },
    Pair {
        name: "an attribute moved from a slot's parameter to its result",
        original: "type I =\n    abstract M : [<System.Diagnostics.CodeAnalysis.NotNull>] a: string -> string\n",
        printing: Printing::Text(
            "type I =\n    abstract M : a: string -> [<System.Diagnostics.CodeAnalysis.NotNull>] string\n",
        ),
        verdict: "differ definitions",
    },
    Pair {
        name: "a slot's optional parameter made one of an option",
        original: "type I =\n    abstract M : ?a: int -> int\n",
        printing: Printing::Text("type I =\n    abstract M : a: int option -> int\n"),
        verdict: "differ uses definitions",
    },
    Pair {
        name: "a slot's optional parameter exchanged with one of an option",
        original: "type I =\n    abstract M : a: int option * ?b: int -> int\n",
        printing: Printing::Text("type I =\n    abstract M : ?a: int * b: int option -> int\n"),
        verdict: "differ definitions",
    },
    Pair {
        name: "an attribute moved from a member's parameter to the next",
        original: "type C() =\n    member _.M ([<System.Diagnostics.CodeAnalysis.NotNull>] a: string, b: string) = a + b\n",
        printing: Printing::Text(
            "type C() =\n    member _.M (a: string, [<System.Diagnostics.CodeAnalysis.NotNull>] b: string) = a + b\n",
        ),
        verdict: "differ definitions",
    },
    Pair {
        name: "a member's optional parameter made one of an option",
        original: "type C() =\n    member _.M (?a: int) = a.IsSome\n",
        printing: Printing::Text("type C() =\n    member _.M (a: int option) = a.IsSome\n"),
        verdict: "differ uses definitions",
    },
    Pair {
        name: "an attribute moved from a function's parameter to the next",
        original: "let f ([<System.Diagnostics.CodeAnalysis.NotNull>] a: string) (b: string) = a + b\n",
        printing: Printing::Text(
            "let f (a: string) ([<System.Diagnostics.CodeAnalysis.NotNull>] b: string) = a + b\n",
        ),
        verdict: "differ definitions",
    },
    Pair {
        name: "an attribute moved from a delegate's parameter to the next",
        original: "type D = delegate of [<System.Diagnostics.CodeAnalysis.NotNull>] a: string * b: string -> string\n",
        printing: Printing::Text(
            "type D = delegate of a: string * [<System.Diagnostics.CodeAnalysis.NotNull>] b: string -> string\n",
        ),
        verdict: "differ definitions",
    },
    // A slot's record says it is one, as its default's is otherwise the same.
    Pair {
        name: "the names of a slot's parameters exchanged with its default's",
        original: "[<AbstractClass>]\ntype C() =\n    abstract M : a: string * b: string -> unit\n    default this.M (b, a) = ()\n",
        printing: Printing::Text(
            "[<AbstractClass>]\ntype C() =\n    abstract M : b: string * a: string -> unit\n    default this.M (a, b) = ()\n",
        ),
        verdict: "differ definitions",
    },
    Pair {
        name: "an attribute moved from a slot's parameter to its default's",
        original: "[<AbstractClass>]\ntype C() =\n    abstract M : [<System.Diagnostics.CodeAnalysis.NotNull>] a: string -> unit\n    default this.M (a: string) = ()\n",
        printing: Printing::Text(
            "[<AbstractClass>]\ntype C() =\n    abstract M : a: string -> unit\n    default this.M ([<System.Diagnostics.CodeAnalysis.NotNull>] a: string) = ()\n",
        ),
        verdict: "differ uses definitions",
    },
    // A list of type parameters that declares none is not the absence of one.
    Pair {
        name: "a function's empty list of type parameters removed",
        original: "let f< > x = x\n",
        printing: Printing::Text("let f x = x\n"),
        verdict: "differ uses definitions binders exprs",
    },
    Pair {
        name: "an inline value's open list of type parameters removed",
        original: "let inline z< .. > = 1\n",
        printing: Printing::Text("let inline z = 1\n"),
        verdict: "printing-errors FS0832",
    },
    // FCS's checker tells the two texts of each of the eight that follow
    // apart, and no currency does: each is pinned `same`, so a currency that
    // comes to hold what it shows moves it. The first three differ in what no
    // record's fields hold (#1609): what an attribute is given, a field's
    // mutability, and which of two members an object expression overrides and
    // which a `nameof` reads.
    Pair {
        name: "the arguments of two fields' attributes exchanged",
        original: "type R = { [<System.Obsolete \"a\">] F: int; [<System.Obsolete \"b\">] G: int }\n",
        printing: Printing::Text(
            "type R = { [<System.Obsolete \"b\">] F: int; [<System.Obsolete \"a\">] G: int }\n",
        ),
        verdict: "same",
    },
    Pair {
        name: "a record field's mutable removed",
        original: "type R = { mutable F: int; G: int }\n",
        printing: Printing::Text("type R = { F: int; G: int }\n"),
        verdict: "same",
    },
    Pair {
        name: "an override and a name exchanged between two members",
        original: "\
type C() =
    abstract A : unit -> int
    default _.A() = 1
    abstract B : unit -> int
    default _.B() = 2
let x = { new C() with member _.A() = 3 }
let n = nameof x.B
",
        printing: Printing::Text(
            "\
type C() =
    abstract A : unit -> int
    default _.A() = 1
    abstract B : unit -> int
    default _.B() = 2
let x = { new C() with member _.B() = 3 }
let n = nameof x.A
",
        ),
        verdict: "same",
    },
    // The other five differ in type parameters (#1594). Four exchange two
    // type parameters where a definition reads them and use each as often as
    // before, and a currency renders each type alone. The last exchanges two
    // functions' bodies and with them the constraints of a parameter FCS
    // names as it does the one written beside it, and a binder's constraints
    // are read once per parameter name.
    Pair {
        name: "a generic record's field types exchanged",
        original: "type R<'a, 'b> = { X: 'a; Y: 'b }\n",
        printing: Printing::Text("type R<'a, 'b> = { X: 'b; Y: 'a }\n"),
        verdict: "same",
    },
    Pair {
        name: "a generic union's field types exchanged",
        original: "type U<'a, 'b> = | A of 'a | B of 'b\n",
        printing: Printing::Text("type U<'a, 'b> = | A of 'b | B of 'a\n"),
        verdict: "same",
    },
    Pair {
        name: "a generic abbreviation's arguments exchanged",
        original: "type M<'a, 'b> = System.Collections.Generic.Dictionary<'a, 'b>\n",
        printing: Printing::Text(
            "type M<'a, 'b> = System.Collections.Generic.Dictionary<'b, 'a>\n",
        ),
        verdict: "same",
    },
    Pair {
        name: "a generic class's static property types exchanged",
        original: "\
type C<'a, 'b>() =
    static member P : 'a = Unchecked.defaultof<'a>
    static member Q : 'b = Unchecked.defaultof<'b>
",
        printing: Printing::Text(
            "\
type C<'a, 'b>() =
    static member P : 'b = Unchecked.defaultof<'b>
    static member Q : 'a = Unchecked.defaultof<'a>
",
        ),
        verdict: "same",
    },
    Pair {
        name: "two functions' inferred constraints exchanged",
        original: "let f (x: 'a) y = y = y\nlet g (x: 'a) y = y < y\n",
        printing: Printing::Text("let f (x: 'a) y = y < y\nlet g (x: 'a) y = y = y\n"),
        verdict: "same",
    },
    // The names FCS makes for the six that follow hold a line each or, for
    // an active pattern's result and a spread's source, a number that differs
    // from one check to the next. The fourth writes such a name itself, one
    // that starts with the name FCS compiles it to on line 1, and the fifth
    // gives a module the name FCS makes for the `do` in it.
    Pair {
        name: "a recursive module's do bindings, laid out lower",
        original: "\
module rec M
printfn \"hello\"
let x = 1
do printfn \"again\"
",
        printing: Printing::Text(
            "\
module rec M

printfn \"hello\"

let x = 1

do printfn \"again\"
",
        ),
        verdict: "same",
    },
    Pair {
        name: "a spread's source, checked again",
        original: "\
type N = { A: string; B: string }
type O = { Nested: N; Other: N }
let orig () = { Nested = { A = \"a\"; B = \"b\" }; Other = { A = \"c\"; B = \"d\" } }
let actual = { ...orig (); Nested.B = \"e\" }
",
        printing: Printing::Text(
            "\
type N = { A: string; B: string }
type O = { Nested: N; Other: N }
let orig () = { Nested = { A = \"a\"; B = \"b\" }; Other = { A = \"c\"; B = \"d\" } }
let actual = { ...orig (); Nested.B = \"e\" }
",
        ),
        verdict: "same",
    },
    Pair {
        name: "a class's static let, laid out lower",
        original: "\
type C() =
    static let a = System.DateTime.Now
    static member A = a
",
        printing: Printing::Text(
            "\
// The same program.

type C() =

    static let a = System.DateTime.Now
    static member A = a
",
        ),
        verdict: "same",
    },
    Pair {
        name: "a name written as FCS writes one it makes, laid out lower",
        original: "let ``x@12`` = 1\nlet y = ``x@12`` + 1\n",
        printing: Printing::Text("\n\n\nlet ``x@12`` = 1\nlet y = ``x@12`` + 1\n"),
        verdict: "same",
    },
    Pair {
        name: "a recursive module named as FCS names its do binding, laid out lower",
        original: "module rec ``doval@2``\ndo printfn \"hello\"\n",
        printing: Printing::Text("module rec ``doval@2``\n\n\n\ndo printfn \"hello\"\n"),
        verdict: "same",
    },
    Pair {
        name: "a module's pattern bindings and active patterns, laid out lower",
        original: "\
let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
let (a, b) = (1, 2)
let (Even | Odd) = a
let f = function | (x, y) -> x + y
",
        printing: Printing::Text(
            "\
// The same program.

let (|Even|Odd|) n =
    if n % 2 = 0 then Even else Odd

let (a, b) =
    (1, 2)

let (Even | Odd) = a
let f =
    function
    | (x, y) -> x + y
",
        ),
        verdict: "same",
    },
    Pair {
        name: "an incomplete match, which both texts are warned of",
        original: "let f x = match x with | 1 -> 0\n",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "functions, a match, a record and a union",
        original: "\
type R = { A: int; B: string }
type U =
    | X of int * string
    | Y
let add (a: int) (b: int) = a + b
let pair (a: int, b: string) = (a, b)
let rec fact n = if n <= 1 then 1 else n * fact (n - 1)
let describe u =
    match u with
    | X (n, s) -> s + string n
    | Y -> \"y\"
let r = { A = add 1 2; B = \"b\" }
let xs = [ 1; 2; 3 ] |> List.map (fun x -> x * 2) |> List.filter (fun x -> x > 2)
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "a type test under as, a unit argument and an operator's function",
        original: "\
let size (o: obj) =
    match o with
    | :? string as s -> s.Length
    | _ -> 0
let now = System.DateTime.Now.ToString ()
let sum = List.fold (+) 0 [ 1; 2 ]
",
        printing: Printing::Printer,
        verdict: "same",
    },
    Pair {
        name: "computation expressions",
        original: "\
let evens = seq { for x in [ 1; 2; 3 ] do if x % 2 = 0 then yield x }
let work = async {
    let! a = async { return 1 }
    return a + 1
}
",
        printing: Printing::Printer,
        verdict: "same",
    },
];

#[test]
fn the_comparison_tells_each_pair_as_fcs_does() {
    let verdicts = par_map(PAIRS.len(), |i| {
        let pair = &PAIRS[i];
        let Check::Clean(original) = check(pair.original, SourceKind::File) else {
            panic!("{}: FCS reports an error in the original", pair.name)
        };
        let printing = match pair.printing {
            Printing::Text(text) => text.to_owned(),
            Printing::Printer => {
                let tree = lower_whole(pair.original, SourceKind::File)
                    .unwrap_or_else(|| panic!("{}: the original does not lower whole", pair.name));
                print_impl_file(&tree)
            }
        };
        compare(&original, &check(&printing, SourceKind::File)).to_string()
    });
    let wrong: Vec<String> = PAIRS
        .iter()
        .zip(&verdicts)
        .filter(|(pair, verdict)| pair.verdict != *verdict)
        .map(|(pair, verdict)| {
            format!(
                "{}: FCS's checks compare `{verdict}`, the table says `{}`",
                pair.name, pair.verdict
            )
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An application whose list argument starts where its receiver ends is
/// what F#'s checker reads as an index, which the tree has no form for, so
/// it is declined; with a space before the `[` it is an application.
#[test]
fn the_lowering_declines_an_index_on_a_receiver_that_is_not_atomic() {
    const TEXTS: &[(&str, bool)] = &[
        ("let r (a: int list) = (a : int list)[0]\n", false),
        ("let r (a: int list) = (a : int list) [0]\n", true),
        ("let r (a: int list) = (a)[0]\n", false),
        ("let r (f: int list -> int) = (f)[0; 1]\n", false),
        (
            "let r (a: int list) = (a : int list)[for x in 1 .. 2 -> x]\n",
            false,
        ),
        // A curried call is declined too, as F# warns there.
        ("let r (f: int -> int list) = f (0)[0]\n", false),
        // An array argument is no index.
        ("let r (f: int[] -> int) = (f : int[] -> int)[|0|]\n", true),
        // An operator applied to one operand may be a list too, as in
        // `let (!!) = [ 1 ]`; that it is a function is what the checker finds.
        ("let r (x: int list) = x @[1]\n", false),
        ("let r (x: int list) = x @ [1]\n", true),
        ("let r = !![0]\n", false),
        ("let r = !! [0]\n", true),
        // An atomic indexer is declined by its own mark (`bracket_indexer`).
        ("let r (a: int list) = a[0]\n", false),
    ];
    let wrong: Vec<&str> = TEXTS
        .iter()
        .filter(|(text, lowers)| lower_whole(text, SourceKind::File).is_some() != *lowers)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "misread: {wrong:#?}");
}

/// Which spellings of an application lower. The printer writes a head that is
/// a name, a member access or an application bare (a prefix operator's too, if
/// it is only ever prefix), and FCS's checker can tell
/// one in parentheses from it, so the lowering must decline the second or the
/// tree would be printed as another program; and `e into p` as a statement of
/// a builder's braces is no application at all.
#[test]
fn the_lowering_declines_a_head_the_printer_would_not_write() {
    const TEXTS: &[(&str, bool)] = &[
        ("let x = f a b\n", true),
        ("let x = f (a) (b)\n", true),
        ("let x = (f a) b\n", false),
        ("let x = ((f a)) b\n", false),
        ("let x = (f a b) c\n", false),
        ("let x = (f a) b c\n", false),
        ("let x = f (a, b) c\n", true),
        ("let x = (f (a, b)) c\n", false),
        ("let x = (f a) (b, c)\n", false),
        ("let x = (f ()) a\n", false),
        ("let x = (f) a\n", false),
        ("let x = ((f)) a\n", false),
        ("let x = (y.F) a\n", false),
        ("let x = ((f a).F) b\n", false),
        ("let x = (f a).F b\n", true),
        ("let x = !f a\n", true),
        ("let x = (!f) a\n", false),
        ("let x = (~~~f) a\n", false),
        // An operator that is also infix negates the whole of `f a`.
        ("let x = -f a\n", true),
        ("let x = (-f) a\n", true),
        ("let x = (!f a) b\n", false),
        // Heads that the printer writes in parentheses.
        ("let x = (a + b) c\n", true),
        ("let x = (+) a b\n", true),
        ("let x = (fun y -> y) a b\n", true),
        ("let x = (async { return f }) a b\n", true),
        ("let x = (if a then f else g) b\n", true),
        ("let x = query { for y in ys do groupBy y into g }\n", false),
        (
            "let x = query { for y in ys do groupBy y (into) (g) }\n",
            true,
        ),
        ("let x = query { for y in ys do op into g }\n", false),
        ("let x = query { for y in ys do op y z into g }\n", false),
        ("let x = query { for y in ys do op y into (g) }\n", false),
        ("let x = query { for y in ys do op y into (g, h) }\n", false),
        // A custom operation may be a prefix operator's function.
        ("let x = picker { !1 into g }\n", false),
        ("let x = picker { !into g }\n", false),
        // F# binds nothing here, by what `max` is or by what follows `into`,
        // neither of which the lowering reads.
        ("let x = seq { max into g }\n", false),
        ("let x = seq { max into 2 }\n", false),
        ("let x = seq { Operators.max into g }\n", false),
        // Nothing is applied to `into` and then to another.
        ("let x = seq { f into }\n", true),
        ("let x = seq { max g.into g }\n", true),
        ("let x = seq { max (into) g }\n", true),
        (
            "let x = query { for y in ys do groupJoin z in zs on (y = z) into g }\n",
            false,
        ),
        // Anywhere else `into` is a name.
        ("let x = f into g\n", true),
        ("let x = async { return f into g }\n", true),
        // A list has no custom operations.
        ("let x = [ for y in ys do max into y ]\n", true),
        ("let x = [| for y in ys do max into y |]\n", true),
    ];
    let wrong: Vec<&str> = TEXTS
        .iter()
        .filter(|(text, lowers)| lower_whole(text, SourceKind::File).is_some() != *lowers)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "misread: {wrong:#?}");
}

/// No binding or pattern whose head has a list of type parameters lowers, an
/// empty list included: the tree has none, and F# generalises a binding that
/// has no list as it does not one whose list declares nothing.
#[test]
fn the_lowering_declines_a_list_of_type_parameters() {
    // A place for a head, and a head with no list there.
    const PLACES: &[(&str, &str, &str)] = &[
        ("let ", "f", " x = x\n"),
        ("let ", "f", " = 1\n"),
        ("let inline ", "f", " x = x\n"),
        ("let rec ", "f", " x = x\nand g y = f y\n"),
        ("let y = let ", "f", " x = x in f 1\n"),
        ("let y = async { let ", "f", " x = x in return f 1 }\n"),
        ("let f x = match x with | ", "Some", " y -> y\n"),
        ("let f x = match x with | ", "None", " -> 1\n"),
        ("let f (", "Some", " x) = x\n"),
    ];
    const LISTS: &[&str] = &[
        "< >",
        "< .. >",
        "<'a>",
        "<'a, .. >",
        "<'a, 'b>",
        "<'a when 'a : equality>",
        "<'a, .. when 'a : equality>",
    ];
    let mut wrong = Vec::new();
    for (before, head, after) in PLACES {
        let text = format!("{before}{head}{after}");
        if lower_whole(&text, SourceKind::File).is_none() {
            wrong.push(format!("declined: {text}"));
        }
        for list in LISTS {
            let text = format!("{before}{head}{list}{after}");
            if lower_whole(&text, SourceKind::File).is_some() {
                wrong.push(format!("lowered: {text}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join(""));
}

/// No pattern with an access modifier inside it lowers: the tree has none, and
/// F# reads one. A binding's own, on its head, the tree holds.
#[test]
fn the_lowering_declines_an_access_modifier_in_a_pattern() {
    const TEXTS: &[(&str, bool)] = &[
        ("let private f x = 1\n", true),
        ("let private x = 1\n", true),
        ("let (private x) = 1\n", false),
        ("let x, private y = 1, 2\n", false),
        ("let f (private x) = 1\n", false),
        ("let f (private None) = 1\n", false),
        ("let f private None = 1\n", false),
        ("let f (Some private x) = 1\n", false),
        ("let f (Some (internal x)) = 1\n", false),
        ("let f = fun (public x) -> 1\n", false),
        ("let f x = match x with | private y -> 1\n", false),
        ("let f = function private None -> 1 | _ -> 2\n", false),
        (
            "let x = async { let! (private y) = z in return 1 }\n",
            false,
        ),
    ];
    let wrong: Vec<&str> = TEXTS
        .iter()
        .filter(|(text, lowers)| lower_whole(text, SourceKind::File).is_some() != *lowers)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "misread: {wrong:#?}");
}

/// Which spellings of a lambda whose body is a function lower: the printer
/// writes that body bare, and FCS's checker can tell one in parentheses from
/// it.
#[test]
fn the_lowering_declines_a_lambda_body_the_printer_would_not_write() {
    const TEXTS: &[(&str, bool)] = &[
        ("let x = fun a -> fun b -> b\n", true),
        ("let x = fun a -> (fun b -> b)\n", false),
        ("let x = fun a -> ((fun b -> b))\n", false),
        ("let x = fun a -> function b -> b\n", true),
        ("let x = fun a -> (function b -> b)\n", false),
        ("let x = fun a -> _.B\n", true),
        ("let x = fun a -> (_.B)\n", false),
        // Under the match F# makes of a parameter that is a pattern.
        ("let x = fun (Some a) -> fun b -> b\n", true),
        ("let x = fun (Some a) -> (fun b -> b)\n", false),
        // A body that is no function, whose parentheses say nothing.
        ("let x = fun a -> (a)\n", true),
        ("let x = fun a -> (f a)\n", true),
        ("let x = fun a -> ((fun b -> b) : int -> int)\n", true),
        // A function that is no lambda's body.
        ("let x = f (fun b -> b)\n", true),
        ("let x = function a -> (fun b -> b)\n", true),
    ];
    let wrong: Vec<&str> = TEXTS
        .iter()
        .filter(|(text, lowers)| lower_whole(text, SourceKind::File).is_some() != *lowers)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "misread: {wrong:#?}");
}

/// Which spellings of a binding's body lower: the printer writes a lambda
/// bare there, and FCS names a parameter of one in parentheses otherwise.
#[test]
fn the_lowering_declines_a_bound_lambda_the_printer_would_not_write() {
    const TEXTS: &[(&str, bool)] = &[
        ("let x = fun (1 | 2) -> 1\n", true),
        ("let x = (fun (1 | 2) -> 1)\n", false),
        ("let x = ((fun (1 | 2) -> 1))\n", false),
        ("let f a = (fun b -> b)\n", false),
        ("let rec f = fun a -> a\nand g = (fun b -> b)\n", false),
        ("let x = let y = (fun a -> a) in y\n", false),
        (
            "let x = async { let y = (fun a -> a) in return y }\n",
            false,
        ),
        // A body that is no lambda, whose parentheses say nothing.
        ("let x = (function 1 | 2 -> 1)\n", true),
        ("let x = (_.B)\n", true),
        ("let x = (a)\n", true),
        ("let x = ((fun a -> a) : int -> int)\n", true),
        // A lambda that is no binding's body.
        ("let x = f (fun a -> a)\n", true),
        ("do (fun a -> a)\n", true),
        (
            "let x = async { let! y = (fun a -> a) in return y }\n",
            true,
        ),
        ("let x = async { use y = (fun a -> a) in return y }\n", true),
    ];
    let wrong: Vec<&str> = TEXTS
        .iter()
        .filter(|(text, lowers)| lower_whole(text, SourceKind::File).is_some() != *lowers)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "misread: {wrong:#?}");
}

/// Which spellings of an annotated expression lower: the printer writes a
/// name and an operator's value bare there, and FCS's checker can tell one in
/// parentheses from it.
#[test]
fn the_lowering_declines_an_annotated_name_the_printer_would_not_write() {
    const TEXTS: &[(&str, bool)] = &[
        ("let x = (a : int)\n", true),
        ("let x = ((a) : int)\n", false),
        ("let x = (((a)) : int)\n", false),
        ("let x = (a.B : int)\n", true),
        ("let x = ((a.B) : int)\n", false),
        ("let x = ((+) : int -> int -> int)\n", true),
        ("let x = (((+)) : int -> int -> int)\n", false),
        ("let x = nameof (a : int)\n", true),
        ("let x = nameof ((a : int))\n", true),
        ("let x = nameof ((a) : int)\n", false),
        // What has no name, whose parentheses say nothing.
        ("let x = ((f a) : int)\n", true),
        ("let x = ((1) : int)\n", true),
        ("let x = ((f a).B : int)\n", true),
        ("let x = (((f a).B) : int)\n", true),
        ("let x = ((a : int) : int)\n", true),
        // No annotation.
        ("let x = ((a) :> obj)\n", true),
        ("let x = ((a) :? int)\n", true),
    ];
    let wrong: Vec<&str> = TEXTS
        .iter()
        .filter(|(text, lowers)| lower_whole(text, SourceKind::File).is_some() != *lowers)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "misread: {wrong:#?}");
}

/// Which spellings of a copy-and-update lower: the printer writes the record
/// copied bare where it is a name, and FCS copies one in parentheses to a
/// local first.
#[test]
fn the_lowering_declines_a_copied_record_the_printer_would_not_write() {
    const TEXTS: &[(&str, bool)] = &[
        ("let x = { t with A = 2 }\n", true),
        ("let x = { (t) with A = 2 }\n", false),
        ("let x = { ((t)) with A = 2 }\n", false),
        // An active pattern's name is no single name to FCS, but is one quoted.
        ("let x = { (|X|) with A = 2 }\n", false),
        ("let x = { ``|X|`` with A = 2 }\n", true),
        // FCS copies any other to a local however it is written.
        ("let x = { M.t with A = 2 }\n", true),
        ("let x = { (M.t) with A = 2 }\n", true),
        ("let x = { (f a) with A = 2 }\n", true),
        ("let x = { f a with A = 2 }\n", true),
        // A field's value is no record copied.
        ("let x = { t with A = (b) }\n", true),
    ];
    let wrong: Vec<&str> = TEXTS
        .iter()
        .filter(|(text, lowers)| lower_whole(text, SourceKind::File).is_some() != *lowers)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "misread: {wrong:#?}");
}

/// No currency holds a line: each pair's original, written three lines
/// lower, checks as it does where it stands.
#[test]
fn a_text_checks_the_same_three_lines_lower() {
    let verdicts = par_map(PAIRS.len(), |i| {
        let text = PAIRS[i].original;
        let Check::Clean(original) = check(text, SourceKind::File) else {
            panic!("{}: FCS reports an error in the original", PAIRS[i].name)
        };
        compare(
            &original,
            &check(&format!("\n\n\n{text}"), SourceKind::File),
        )
        .to_string()
    });
    let moved: Vec<String> = PAIRS
        .iter()
        .zip(&verdicts)
        .filter(|(_, verdict)| *verdict != "same")
        .map(|(pair, verdict)| format!("{}: `{verdict}`", pair.name))
        .collect();
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}

/// Texts beside the signature of each record `Definitions` holds of a value, a
/// member or a slot, in order. A slot is of the type that declares it alone:
/// one that inherits, implements, extends or abbreviates that type adds none.
/// A property has a record of each accessor, an event one of each of its three
/// methods, and a slot with a default body one of the slot and one of the
/// body.
const DECLARED: &[(&str, &[&str])] = &[
    (
        "type I =\n    abstract M : int * string -> int\n    abstract N : (int * string) -> int\n",
        &[
            "M:Checked.I.M(System.Int32,System.String)",
            "M:Checked.I.N(System.Tuple{System.Int32,System.String})",
        ],
    ),
    (
        "type I =\n    abstract M : unit -> int\n    abstract M : int -> int\n",
        &["M:Checked.I.M", "M:Checked.I.M(System.Int32)"],
    ),
    (
        "type I =\n    abstract G<'a> : 'a -> 'a\n    static abstract S : int -> int\n",
        &["M:Checked.I.G``1(``0)", "M:Checked.I.S(System.Int32)"],
    ),
    ("type I =\n    abstract P : int\n", &["P:Checked.I.P"]),
    (
        "type I =\n    abstract Q : int with get, set\n",
        &["P:Checked.I.Q", "P:Checked.I.Q(System.Int32)"],
    ),
    (
        "type I =\n    abstract Item : int -> string with get\n",
        &["P:Checked.I.Item(System.Int32)"],
    ),
    (
        "type I =\n    [<CLIEvent>]\n    abstract E : IEvent<int>\n",
        &[
            "E:Checked.I.E",
            "M:Checked.I.add_E(Microsoft.FSharp.Control.FSharpHandler{System.Int32})",
            "M:Checked.I.remove_E(Microsoft.FSharp.Control.FSharpHandler{System.Int32})",
        ],
    ),
    (
        "type I =\n    abstract M : int -> int\ntype J =\n    inherit I\n    abstract N : int -> int\n",
        &["M:Checked.I.M(System.Int32)", "M:Checked.J.N(System.Int32)"],
    ),
    (
        "type I =\n    abstract M : int -> int\n    abstract P : int\ntype A = I\n",
        &["M:Checked.I.M(System.Int32)", "P:Checked.I.P"],
    ),
    (
        "type I<'a> =\n    abstract M : 'a -> 'a\n    abstract P : 'a\ntype A = I<int>\n",
        &["M:Checked.I`1.M(`0)", "P:Checked.I`1.P"],
    ),
    ("type A = System.Collections.Generic.IList<int>\n", &[]),
    (
        "type A = System.ComponentModel.INotifyPropertyChanged\n",
        &[],
    ),
    (
        "type D = delegate of int * string -> int\ntype A = D\n",
        &["M:Checked.D.Invoke(System.Int32,System.String)"],
    ),
    (
        "[<AbstractClass>]\ntype C() =\n    abstract M : int -> int\n    default _.M a = a\n    abstract N : int -> int\n",
        &[
            "M:Checked.C.#ctor",
            "M:Checked.C.M(System.Int32)",
            "M:Checked.C.M(System.Int32)",
            "M:Checked.C.N(System.Int32)",
        ],
    ),
    (
        "type I =\n    abstract M : int -> int\n    abstract P : int\ntype C() =\n    interface I with\n        member _.M a = a\n        member _.P = 1\n",
        &[
            "M:Checked.C.#ctor",
            "M:Checked.C.Checked.I.M(System.Int32)",
            "M:Checked.I.M(System.Int32)",
            "P:Checked.C.P",
            "P:Checked.I.P",
        ],
    ),
    (
        "type C() =\n    override _.ToString() = \"\"\n",
        &["M:Checked.C.#ctor", "M:Checked.C.ToString"],
    ),
    (
        "type System.IDisposable with\n    member _.A = 1\n    member _.B () = 1\n",
        &[
            "M:Checked.IDisposable.B(System.IDisposable)",
            "M:Checked.IDisposable.get_A(System.IDisposable)",
        ],
    ),
    (
        "type I =\n    abstract P : int\ntype I with\n    member _.A = 1\n    member _.B () = 1\n",
        &[
            "M:Checked.I.B(Checked.I)",
            "M:Checked.I.get_A(Checked.I)",
            "P:Checked.I.P",
        ],
    ),
    (
        "[<Interface>]\ntype I =\n    abstract P : int\n    static member A = 1\n",
        &["P:Checked.I.A", "P:Checked.I.P"],
    ),
    (
        "module M =\n    let (|A|) x = x\n    let f x = x\n",
        &["M:Checked.M.f``1(``0)", "M:Checked.M.|A|``1(``0)"],
    ),
];

/// `Definitions` holds a record for each slot a text declares, and for no
/// other.
#[test]
fn definitions_hold_the_slots_a_text_declares() {
    let found = par_map(DECLARED.len(), |i| {
        let text = DECLARED[i].0;
        let Check::Clean(clean) = check(text, SourceKind::File) else {
            panic!("FCS reports an error in:\n{text}")
        };
        let mut signatures: Vec<String> = clean
            .definitions
            .iter()
            .filter_map(|(record, &n)| {
                let value: Value = serde_json::from_str(record).expect("a record is JSON");
                // An entity's record has no parameters.
                value.get("Parameters")?;
                let signature = value["Signature"].as_str().expect("a signature");
                Some(vec![signature.to_owned(); n])
            })
            .flatten()
            .collect();
        signatures.sort();
        signatures
    });
    let wrong: Vec<String> = DECLARED
        .iter()
        .zip(&found)
        .filter(|((_, want), got)| !got.iter().eq(want.iter()))
        .map(|((text, want), got)| format!("{text}holds {got:?}, the table says {want:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A text is checked as the kind of file it is given as: a file is warned of
/// the value it discards, and a script is not.
#[test]
fn a_script_is_checked_as_a_script() {
    let text = "1 + 1\n";
    let Check::Clean(file) = check(text, SourceKind::File) else {
        panic!("FCS reports an error in the file")
    };
    let script = check(text, SourceKind::Script);
    assert_eq!(
        compare(&file, &script).to_string(),
        "differ warnings(-FS0020)"
    );
}

/// What F#'s checker makes of a comment in a text of [`COMMENTED`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comment {
    /// It documents a symbol.
    Shown,
    /// It documents no symbol that F# reports, and F# doesn't say so.
    Ignored,
    /// It documents no symbol, and F# warns of it (FS3520).
    Misplaced,
}

/// Every place where F#'s syntax tree has a doc comment, each in a text with
/// two such places, `<1>` and `<2>`, or one if a file can have no more. The
/// two declarations have the same name wherever F# allows it, so that a record
/// must say which one it is of.
///
/// The syntax tree's nodes that have a comment (`PreXmlDoc`, in
/// `SyntaxTree.fsi`) are `SynBinding`, `SynField`, `SynEnumCase`,
/// `SynUnionCase`, `SynComponentInfo`, `SynValSig`, `SynExceptionDefnRepr`,
/// `ImplicitCtor`, `AutoProperty` and `SynModuleOrNamespace`.
const COMMENTED: &[(Comment, &str)] = &[
    // `SynModuleOrNamespace`.
    (Comment::Shown, "<1>\nmodule M\nlet x = 1\n"),
    (
        Comment::Misplaced,
        "<1>\nnamespace N\ntype T = { X: int }\n",
    ),
    // `SynComponentInfo`.
    (
        Comment::Shown,
        "module P =\n  <1>\n  module A =\n    let x = 1\nmodule Q =\n  <2>\n  module A =\n    let x = 1\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  type T = { X: int }\nmodule Q =\n  <2>\n  type T = { X: int }\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  type T = A | B\nmodule Q =\n  <2>\n  type T = A | B\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  type T = int\nmodule Q =\n  <2>\n  type T = int\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  type T() = class end\nmodule Q =\n  <2>\n  type T() = class end\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  type T = delegate of int -> int\nmodule Q =\n  <2>\n  type T = delegate of int -> int\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  [<Measure>]\n  type T\nmodule Q =\n  <2>\n  [<Measure>]\n  type T\n",
    ),
    (
        Comment::Shown,
        "<1>\ntype T = { X: int }\n<2>\nand T<'a> = { Y: int }\n",
    ),
    (
        Comment::Ignored,
        "type T = { X: int }\n<1>\ntype T with\n  member t.A = 1\n<2>\ntype T with\n  member t.B = 1\n",
    ),
    // `SynExceptionDefnRepr`.
    (
        Comment::Shown,
        "module P =\n  <1>\n  exception E of int\nmodule Q =\n  <2>\n  exception E of int\n",
    ),
    // `SynField`.
    (
        Comment::Shown,
        "type T =\n  {\n    <1>\n    X: int\n  }\ntype U =\n  {\n    <2>\n    X: int\n  }\n",
    ),
    (
        Comment::Shown,
        "type T =\n  | A of\n    <1>\n    x: int\n  | B of\n    <2>\n    x: int\n",
    ),
    (
        Comment::Shown,
        "type T =\n  | A of\n    <1>\n    int\n  | B of\n    <2>\n    int\n",
    ),
    (
        Comment::Shown,
        "type T =\n  | A of\n    <1>\n    int *\n    <2>\n    int\n",
    ),
    (
        Comment::Shown,
        "exception E of\n  <1>\n  x: int\nexception F of\n  <2>\n  x: int\n",
    ),
    (
        Comment::Shown,
        "exception E of\n  <1>\n  int\nexception F of\n  <2>\n  int\n",
    ),
    (
        Comment::Shown,
        "type T =\n  <1>\n  val X: int\n  new() = { X = 1 }\ntype U =\n  <2>\n  val X: int\n  new() = { X = 1 }\n",
    ),
    // `SynUnionCase` and `SynEnumCase`.
    (
        Comment::Shown,
        "type T =\n  <1>\n  | A\ntype U =\n  <2>\n  | A\n",
    ),
    (
        Comment::Shown,
        "type T =\n  <1>\n  | A = 1\ntype U =\n  <2>\n  | A = 1\n",
    ),
    // `SynValSig`.
    (
        Comment::Shown,
        "type T =\n  <1>\n  abstract M: int -> int\n  <2>\n  abstract M: string -> int\n",
    ),
    (
        Comment::Shown,
        "type T =\n  <1>\n  abstract P: int with get, set\ntype U =\n  <2>\n  abstract P: int with get, set\n",
    ),
    // `ImplicitCtor`.
    (
        Comment::Shown,
        "type T\n  <1>\n  (x: int) =\n  member _.X = x\ntype U\n  <2>\n  (x: int) =\n  member _.X = x\n",
    ),
    // `AutoProperty`.
    (
        Comment::Shown,
        "type T() =\n  <1>\n  member val P = 1\ntype U() =\n  <2>\n  member val P = 1\n",
    ),
    // `SynBinding`: of a module, of an expression, of a class and of its members.
    (
        Comment::Shown,
        "module P =\n  <1>\n  let x = 1\nmodule Q =\n  <2>\n  let x = 1\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  let x, y = 1, 2\nmodule Q =\n  <2>\n  let x, y = 1, 2\n",
    ),
    (
        Comment::Shown,
        "<1>\nlet rec f (x: int) : int = g x\n<2>\nand g (x: int) : int = f x\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  let (|A|) (x: int) = x\nmodule Q =\n  <2>\n  let (|A|) (x: int) = x\n",
    ),
    (
        Comment::Shown,
        "module P =\n  <1>\n  [<System.Runtime.InteropServices.DllImport \"a\">]\n  extern int f(int x)\nmodule Q =\n  <2>\n  [<System.Runtime.InteropServices.DllImport \"a\">]\n  extern int f(int x)\n",
    ),
    (
        Comment::Shown,
        "let f () =\n  <1>\n  let x = 1\n  ()\nlet g () =\n  <2>\n  let x = 1\n  ()\n",
    ),
    (
        Comment::Shown,
        "let f (d: System.IDisposable) =\n  <1>\n  use x = d\n  ()\nlet g (d: System.IDisposable) =\n  <2>\n  use x = d\n  ()\n",
    ),
    (
        Comment::Shown,
        "let f = async {\n  <1>\n  let x = 1\n  return ()\n}\nlet g = async {\n  <2>\n  let x = 1\n  return ()\n}\n",
    ),
    (
        Comment::Shown,
        "type T() =\n  <1>\n  let x = 1\n  member _.X = x\ntype U() =\n  <2>\n  let x = 1\n  member _.X = x\n",
    ),
    (
        Comment::Shown,
        "type T() =\n  <1>\n  member _.M(x: int) = 1\n  <2>\n  member _.M(x: string) = 1\n",
    ),
    (
        Comment::Shown,
        "type T() =\n  <1>\n  static member M(x: int) = 1\n  <2>\n  static member M(x: string) = 1\n",
    ),
    (
        Comment::Shown,
        "type T(x: int) =\n  <1>\n  new(x: string) = T 1\n  <2>\n  new(x: char) = T 1\n",
    ),
    (
        Comment::Misplaced,
        "type T() =\n  member _.P\n    <1>\n    with get () = 1\n    <2>\n    and set (x: int) = ()\n",
    ),
    (
        Comment::Shown,
        "type T = { X: int }\ntype T with\n  <1>\n  member _.M(x: int) = 1\n  <2>\n  member _.M(x: string) = 1\n",
    ),
    (
        Comment::Shown,
        "type System.Int32 with\n  <1>\n  member _.M(x: int) = 1\n  <2>\n  member _.M(x: string) = 1\n",
    ),
    (
        Comment::Shown,
        "type T() =\n  <1>\n  override _.ToString() = \"\"\ntype U() =\n  <2>\n  override _.ToString() = \"\"\n",
    ),
    (
        Comment::Shown,
        "type T() =\n  interface System.IDisposable with\n    <1>\n    member _.Dispose() = ()\ntype U() =\n  interface System.IDisposable with\n    <2>\n    member _.Dispose() = ()\n",
    ),
    (
        Comment::Ignored,
        "let x =\n  { new System.IDisposable with\n      <1>\n      member _.Dispose() = () }\nlet y =\n  { new System.IDisposable with\n      <2>\n      member _.Dispose() = () }\n",
    ),
];

/// Dropping a comment, or moving it to the other place, is a difference in
/// `Documentation` exactly where the comment documents a symbol.
#[test]
fn a_comment_on_each_kind_of_declaration_is_compared() {
    let wrong = par_map(COMMENTED.len(), |i| {
        let (comment, template) = COMMENTED[i];
        // Every variant has the same lines, so that only the comments differ.
        let text = |one: &str, two: &str| template.replace("<1>", one).replace("<2>", two);
        let clean = |text: &str| match check(text, SourceKind::File) {
            Check::Clean(clean) => clean,
            Check::Rejected(codes) => panic!("F# reports {codes:?} in:\n{text}"),
        };
        let (dropped, moved) = match comment {
            Comment::Shown => ("differ documentation", "differ documentation"),
            Comment::Ignored => ("same", "same"),
            Comment::Misplaced => ("differ warnings(-FS3520)", "same"),
        };
        let without = text("", "");
        let on_first = text("/// one", "");
        let on_second = text("", "/// one");
        let mut comparisons = vec![(&on_first, &without, dropped)];
        if template.contains("<2>") {
            comparisons.push((&on_second, &without, dropped));
            comparisons.push((&on_first, &on_second, moved));
        }
        comparisons
            .into_iter()
            .filter_map(|(original, other, wanted)| {
                let verdict = compare(&clean(original), &Check::Clean(clean(other))).to_string();
                (verdict != wanted)
                    .then(|| format!("`{verdict}`, not `{wanted}`:\n{original}\n{other}"))
            })
            .collect::<String>()
    });
    let wrong: String = wrong.concat();
    assert!(wrong.is_empty(), "{wrong}");
}

/// The oracle refuses a file that holds a script's directive, and a refusal
/// is no check.
#[test]
fn a_text_the_oracle_refuses_has_no_check() {
    let text = "#time \"on\"\nlet x = 1\n";
    assert!(catch_unwind_silent(|| check(text, SourceKind::File)).is_err());
    assert!(matches!(check(text, SourceKind::Script), Check::Clean(_)));
}

/// Every part of a verdict is one some pair's verdict has, so each currency
/// tells some pair apart and each spelling of [`Verdict`] is one FCS grades.
#[test]
fn every_part_of_a_verdict_is_in_some_pair() {
    let parts: BTreeSet<&str> = PAIRS
        .iter()
        .flat_map(|pair| pair.verdict.split(' '))
        .map(|part| part.split('(').next().expect("a first piece"))
        .collect();
    let wanted: BTreeSet<&str> = ["same", "printing-errors", "differ", "warnings"]
        .into_iter()
        .chain(Currency::ALL.map(Currency::name))
        .collect();
    let missing: Vec<&&str> = wanted.difference(&parts).collect();
    assert!(missing.is_empty(), "no pair's verdict has {missing:?}");
}
