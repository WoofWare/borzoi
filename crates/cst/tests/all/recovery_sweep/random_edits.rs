//! Small random damage: a source made of random declaration, member and expression
//! lines, or a valid file with a few random edits, must not be read worse than the
//! parser on `main` reads it, at the base file's revision.
//!
//! The recovery grids cross the shapes that somebody thought of. A change to one
//! production's recovery also changes what every production after it is handed,
//! and the shape that shows it is usually one nobody did: a `begin … end` module
//! round the type, a line one column in, a second broken declaration after the
//! first. This sweep draws such shapes.
//!
//! [`CASES`] sources come from [`SEED`], so the sweep is the same on every run.
//! Each finding is one line of the manifest, keyed by the case's number: the
//! verdict, the tree of a source that both accept, and what we have where each of
//! FCS's module-level declarations starts.
//! [`check_sources_no_worse_than_on_main`] says which are held to the base file, and
//! what is not compared.
//!
//! `BORZOI_RANDOM_EDITS_EXPLAIN=<n>` prints case `n` and its findings.

use super::super::common::recovery::{Compared, check_sources_no_worse_than_on_main};

/// How many sources the sweep grades.
const CASES: u64 = 12_000;
const SEED: u64 = 1;

/// Lines that start or make up a declaration, a member or an expression, whole
/// and cut short.
#[rustfmt::skip]
const LINES: &[&str] = &[
    // Declarations.
    "let x = 1", "let f a = a + 1", "let g () =", "let w =", "let", "let rec h x = h x", "let a, b = 1, 2",
    "use d = 1", "do ()", "do", "open System", "open", "type T = int", "type B =", "type", "type T() =",
    "type U = { X: int }", "type U = {", "type V = | A | B of int", "type V = |", "type W = | A", "| C",
    "| D of int", "and Q = int", "and R() =", "and", "module M =", "module M = begin", "module",
    "module N = let q = 1", "namespace P", "exception E", "exception F of int with", "exception",
    "extern int f(int x)", "[<A>]", "[<A", "[<A>] let k = 1", "[<A>] do ()", "[<A>] type S = int",
    // Type bodies and members.
    "type T with", "type T with member _.P = 1", "type T with member _.P = 1; member _.Q = 2",
    "type T() = class", "type T() = member _.P = 1", "end", "begin", "class", "struct", "interface",
    "member _.M = 1", "member _.M = 1; member _.N = 2", "member _.M x =", "member _.M", "member this.M x",
    "member this.", "member", "member x.M (a) : int", "static member S = 1", "static member S", "static",
    "override _.ToString() = \"\"", "override", "default _.D = 1", "default", "abstract G: int",
    "abstract G: int with get", "abstract", "val F: int", "val mutable F: int", "val", "member val V = 1",
    "member val V = 1 with get, set", "member val V", "member _.P with get () = 1 and set v = ()",
    "member _.P with get () = 1", "member _.P with", "new() = T()", "new() =", "new", "inherit C()",
    "inherit", "interface I with", "interface I", "interface I with member _.M = 1", "with",
    "let private p = 1", "member private _.R = 1", "member inline _.I = 1",
    // Expressions, and the pieces of them.
    "if a then b", "if a then", "else c", "match a with", "| A -> 1", "| _ ->", "try a", "with _ -> 1",
    "for i in xs do", "while a do", "fun x ->", "fun x -> x", "(", ")", "[", "]", "{", "}", "[|", "|]",
    "f x", "x.", "x +", "|> g", "1", "\"s\"", "f (fun y ->", "{ new I with", "member _.J = 1 }",
    "{ X = 1", "Y = 2 }", "async {", "return 1", "let! y = z", "()", ";", ";;", "; let y = 1", "in", "=",
    "->", ":", ",", "@",
];

/// Valid sources for the edits, one for each kind of body a declaration sits in.
const VALID: &[&str] = &[
    "module M
type T() =
    let a = 1
    do ()
    member _.M = a; member _.N = 2
    interface I with
        member _.P = 3
let after = T()
",
    "module A =
    type T() =
        member _.M = 1
    type B = int
    let y = 1
    module C =
        let v = 2
let z = 3
",
    "module A = begin
    type T with
        member _.M = 1
        static member N x = x
    let y = 1
end
let z = 3
",
    "namespace N
type U = { X: int } with member _.P = 1; member _.Q = 2
exception E of int with
    override _.Message = \"\"
module B =
    let f a =
        match a with
        | 1 -> 2
        | _ -> 3
    let g = { new I with member _.M = 1 }
",
    "module M
type R =
    | A
    | B of int
    member val V = 1 with get, set
    member _.P with get () = 1 and set v = ()
and S(a: int) =
    inherit R()
    new() = S(1)
    abstract G: int
    default _.G = a
[<A>]
let k =
    let q = fun x -> x
    if q then 1 else 2
do ()
",
];

const HEADS: &[&str] = &[
    "module M",
    "namespace N",
    "module A =",
    "module A = begin",
    "type T() =",
    "type T with",
];
const LASTS: &[&str] = &[
    "let z = 3",
    "type B = int",
    "end",
    "    let y = 1",
    "    type C = int",
];

/// SplitMix64.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    pub(super) fn pick(&mut self, xs: &[&'static str]) -> &'static str {
        xs[self.below(xs.len())]
    }
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// Lines from [`LINES`], each at a column an earlier one opened or near it, with
/// a header before them or not.
fn random_lines(rng: &mut Rng) -> Vec<String> {
    let mut columns = vec![0];
    let mut lines = Vec::new();
    if rng.below(3) != 0 {
        let head = rng.pick(HEADS);
        lines.push(head.to_string());
        if !matches!(head, "module M" | "namespace N") {
            columns.push(4);
        }
    }
    for _ in 0..3 + rng.below(5) {
        let line = rng.pick(LINES);
        let column = if rng.below(8) == 0 {
            columns[rng.below(columns.len())] + 1 + rng.below(3)
        } else {
            columns[columns.len() - 1 - rng.below(columns.len().min(3))]
        };
        lines.push(format!("{:column$}{line}", ""));
        let opens = ["=", "with", "begin", "class", "->", "then", "do", "{"];
        let deeper = if opens.iter().any(|o| line.ends_with(o)) {
            4
        } else {
            0
        };
        columns.push((column + deeper).min(16));
    }
    if rng.below(2) == 0 {
        lines.push(rng.pick(LASTS).to_string());
    }
    lines
}

/// One edit: a line deleted, repeated, moved, shifted, or replaced by one of
/// [`LINES`]; a token deleted or repeated; the file cut; or a module put round it.
fn edit(rng: &mut Rng, lines: &mut Vec<String>) {
    if lines.is_empty() {
        return;
    }
    let at = rng.below(lines.len());
    let by = 1 + rng.below(4);
    match rng.below(12) {
        0 => {
            lines.remove(at);
        }
        1 => lines.insert(at, lines[at].clone()),
        2 => {
            let other = rng.below(lines.len());
            lines.swap(at, other);
        }
        3 => lines[at].insert_str(0, &" ".repeat(by)),
        4 | 5 => {
            let by = by.min(indent_of(&lines[at]));
            lines[at].drain(..by);
        }
        6 | 7 => {
            let column = (indent_of(&lines[at]) + rng.below(9)).saturating_sub(4);
            let line = format!("{:column$}{}", "", rng.pick(LINES));
            if rng.below(2) == 0 {
                lines.insert(at, line);
            } else {
                lines[at] = line;
            }
        }
        8 | 9 => {
            // A token here is a word, or one character that is not in one.
            let line = &lines[at];
            let mut bounds: Vec<usize> = line
                .char_indices()
                .zip(line.chars().skip(1))
                .filter(|((_, a), b)| !(a.is_alphanumeric() && b.is_alphanumeric()))
                .map(|((i, a), _)| i + a.len_utf8())
                .collect();
            bounds.insert(0, 0);
            bounds.push(line.len());
            let k = rng.below(bounds.len() - 1);
            let token = bounds[k]..bounds[k + 1];
            let text = line[token.clone()].to_string();
            if rng.below(2) == 0 {
                lines[at].insert_str(token.start, &text);
            } else {
                lines[at].drain(token);
            }
        }
        10 => {
            lines.truncate(at + 1);
            let line = &mut lines[at];
            let mut cut = rng.below(line.len() + 1);
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            line.truncate(cut);
        }
        _ => {
            for line in lines.iter_mut() {
                line.insert_str(0, &" ".repeat(by));
            }
            let explicit = rng.below(2) == 0;
            let head = if explicit {
                "module O = begin"
            } else {
                "module O ="
            };
            lines.insert(0, head.to_string());
            if explicit {
                lines.push("end".to_string());
            }
        }
    }
}

fn case(number: u64) -> String {
    let mut rng = Rng(SEED << 32 | number);
    let mut lines = if rng.below(2) == 0 {
        random_lines(&mut rng)
    } else {
        let valid = rng.pick(VALID);
        let mut lines = valid.lines().map(str::to_string).collect();
        for _ in 0..1 + rng.below(3) {
            edit(&mut rng, &mut lines);
        }
        lines
    };
    lines.push(String::new());
    lines.join("\n")
}

#[test]
#[ignore = "asks FCS about thousands of sources; run by tools/ci/corpus-sweeps.sh recovery"]
fn random_edits_recover_no_worse_than_on_main() {
    let cases: Vec<(String, String)> = (0..CASES).map(|n| (n.to_string(), case(n))).collect();
    check_sources_no_worse_than_on_main(
        "random_edits_recovery",
        Compared::Everything,
        super::UPDATE,
        &cases,
        ACCEPTED,
        std::env::var("BORZOI_RANDOM_EDITS_EXPLAIN").ok().as_deref(),
    );
}

/// Keys of sources that FCS rejects which the base file does not have, each with its
/// reason and its issue.
///
/// Each has a member with no `=`, or two on a line. The parser at the base revision
/// runs the type on over what follows, so it never meets the second fault below, and
/// has it as well once the member is whole and alone on its line.
const ACCEPTED: &[&str] = &[
    // #2118: after `[<A>] let k = 1`, FCS gives the next line an FS0058.
    "688 | FCS rejects, we accept",
    // #647: a `let` in a class, one column right of the one before it.
    "9445 | FCS rejects, we accept",
    // #2524: a `type` in the body of a class, which FCS reports and keeps. The second
    // follows debris that we now read a definition after, as FCS does.
    "6040 | loses Types@88",
    "728 | loses Types@65",
    // An `exception` with no name, after the same kind of debris.
    "9327 | loses Exception@45",
    // A `namespace` further right than an attributed `let`. We read it as a header,
    // which takes what is before it out of its module, and FCS doesn't.
    "7732 | loses Types@0",
];
