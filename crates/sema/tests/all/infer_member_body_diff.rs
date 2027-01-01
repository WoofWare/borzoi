//! Compare with F# what we publish inside the bodies of members.
//!
//! ```fsharp
//! type C(k: int) =
//!     member _.M(s: string) = s.Length + k
//! ```
//!
//! F# checks the members of a type together, after everything else in it, and
//! before the declarations after the type. A member can use what stands outside
//! it: the type itself, its constructor's parameters, its `let`s and its other
//! members. We don't know the types of those.
//!
//! The programs combine a type ([`TYPES`]), a member ([`HEADS`]) and its body
//! ([`BODIES`]). Everything that we publish in the file must be F#'s: each type,
//! binder, member and receiver. And if we claim to read such a member, we must
//! publish the member that its body names first.

use borzoi_oracle_harness::par_map::par_map;

use crate::common::infer_answers::{Grade, Kind, answers};

/// Declarations of a type `T`, with `{M}` for its members, and whether we read
/// members of such a type.
const TYPES: [(&str, bool); 17] = [
    (
        "type T(k: int, u) =\n    let z = \"z\"\n    let help (h: string) = h.Length\n{M}",
        true,
    ),
    ("type T() =\n{M}", true),
    ("type T() as self =\n{M}", true),
    ("type T =\n    { N: int; Text: string }\n{M}", true),
    ("type T =\n    | One of int\n    | Two\n{M}", true),
    ("type T() =\n    inherit System.Exception()\n{M}", true),
    (
        "type T() =\n    interface System.IDisposable with\n        member _.Dispose() = ()\n{M}",
        true,
    ),
    (
        "[<AbstractClass>]\ntype T() =\n    abstract Slot: int -> int\n{M}",
        true,
    ),
    ("[<Struct>]\ntype T =\n    { N: int }\n{M}", true),
    ("[<Struct>]\ntype T =\n    val N: int\n{M}", true),
    ("type Before() =\n    member _.B = 1\nand T() =\n{M}", true),
    ("module Inner =\n  type T() =\n{M}", true),
    ("type T<'a>(v: 'a) =\n{M}", false),
    ("type T() = class end\ntype T with\n{M}", false),
    ("type System.String with\n{M}", false),
    ("module rec Inner =\n  type T() =\n{M}", false),
    // F# reports these names, and uses them all the same.
    (
        "exception low of int\ntype L =\n    | lower of int\n    | High\ntype T() =\n{M}",
        true,
    ),
];

/// Members, with `{B}` for the body, and whether we read them. Each body can use
/// `s` and `b`.
const HEADS: [(&str, bool); 24] = [
    ("member this.M(s: string, b: bool) = {B}", true),
    ("member _.M (s: string) (b: bool) = {B}", true),
    ("static member M(s: string, b: bool) = {B}", true),
    ("member this.M(s: string, b: bool) : int = {B}", true),
    ("member this.M(s: string, b: bool) : obj = {B}", true),
    ("member this.M(s: string, b: bool) : string = {B}", true),
    ("member private this.M(s: string, b: bool) = {B}", true),
    ("member inline this.M(s: string, b: bool) = {B}", true),
    (
        "[<System.Obsolete>]\n    member this.M(s: string, b: bool) = {B}",
        true,
    ),
    ("member this.M((s: string), (b: bool)) = {B}", true),
    (
        "member this.P = (let s = \"s\" in let b = true in {B})",
        true,
    ),
    (
        "static member P = (let s = \"s\" in let b = true in {B})",
        true,
    ),
    (
        "member this.M() = (let s = \"s\" in let b = true in {B})",
        true,
    ),
    // The types of these are not all written, or they have type variables.
    ("member this.M(s, b) = {B}", false),
    ("member this.M(s: string, b) = {B}", false),
    ("member this.M(s: string, b: bool, ?o: int) = {B}", false),
    ("member this.M(s: string, b: bool, o: 'c) = {B}", false),
    ("member this.M<'c>(s: string, b: bool, o: 'c) = {B}", false),
    ("member this.M(s: string, b: Missing) = {B}", false),
    // F# knows the type of the result before it checks these.
    (
        "override this.ToString() = (let s = \"s\" in let b = true in {B})",
        false,
    ),
    (
        "override this.Equals(s: obj) = (let s = \"s\" in let b = true in {B})",
        false,
    ),
    // Accessors and constructors.
    (
        "member this.P with get() = (let s = \"s\" in let b = true in {B})",
        false,
    ),
    (
        "member val P = (let s = \"s\" in let b = true in {B})",
        false,
    ),
    (
        "member this.P with get (s: string, b: bool) = {B} and set (s: string, b: bool) (v: int) = ()",
        false,
    ),
];

/// Bodies, and whether we must publish the first `s.Length` in it. We read none
/// with a lambda, a tuple, a union case, a method call or a local function.
///
/// We leave two kinds of body out. F# checks the members of a type that has
/// `s.Length + b` in one of them, and then gives no types for any of them
/// (#2461). And it gives no receiver for a member that doesn't exist (#2139).
const BODIES: [(&str, bool); 63] = [
    ("s.Length", true),
    ("s.Trim().Length", false),
    ("s.Substring 1", false),
    ("s.PadLeft(s.Length)", false),
    ("(s.Length, b)", false),
    ("(if b then s.Length else 1)", true),
    ("(if b then \"x\" else s.Length)", false),
    ("(if s.Length = 1 then b else false)", false),
    ("(let n = s.Length in n + 1)", true),
    ("(let f x = x in f s.Length)", false),
    ("(fun x -> s.Length)", false),
    ("(fun (x: int) -> (x, s.Length))", false),
    ("(match s.Length with 1 -> s | _ -> \"x\")", true),
    ("ignore s.Length", true),
    ("id s", false),
    ("[]", false),
    ("None", false),
    ("(fun x -> x)", false),
    ("undefinedName", false),
    ("(s.Length; b)", true),
    // F# may check these only after it has compared the result's type.
    ("(Some s.Length)", false),
    ("(Choice1Of2 (s.Length, 1))", false),
    ("(Failure s.Length)", false),
    ("(low s.Length)", false),
    ("(lower s.Length)", false),
    ("(if b then ignore s.Length)", false),
    ("(while b do ignore s.Length)", false),
    ("(s.PadLeft(3, 'c'))", false),
    ("(id (fun x -> s.Length))", false),
    ("(both (1, s.Length) (1, 2))", false),
    ("(id (Some s.Length))", false),
    (
        "(match s with \"\" -> (fun x -> 1) | _ -> (fun x -> s.Length))",
        false,
    ),
    ("(let n = s.Length in (fun x -> s.Length + n))", false),
    ("(if b then (fun x -> x) else (fun x -> s.Length))", false),
    ("(s |> (fun x -> x.Length))", false),
    ("(id (s.PadLeft(3, 'c')))", false),
    // F# rejects each of these patterns, and skips what follows.
    ("(let (x: string, y) = 1 in s.Length)", false),
    ("(let inline (x, y) = (1, 2) in s.Length)", false),
    ("(let g<'t> x = x in s.Length)", false),
    // And these whatever the type is.
    ("(id (id s.Length))", true),
    ("(both s.Length 1)", true),
    ("(s.Length |> id)", true),
    ("(ignore s.Length; s)", true),
    ("(List.head [ s.Length ])", false),
    ("(not (isNull s))", false),
    // What stands outside the member.
    ("(earlier.Length, s.Length)", false),
    ("(open1, s.Length)", false),
    ("(both open1 (Some s), s.Length)", false),
    ("(poly s, s.Length)", false),
    ("this", false),
    ("(this, s.Length)", false),
    ("this.Other", false),
    ("(this.Other.Length, s.Length)", false),
    ("(this.M(s, b), s.Length)", false),
    ("(k, s.Length)", false),
    ("(both k 1, s.Length)", false),
    ("(both u 1, u)", false),
    ("(z.Length, s.Length)", false),
    ("(help s, s.Length)", false),
    ("(self, s.Length)", false),
    ("(T.Stat s, s.Length)", false),
    ("(this.N, s.Length)", false),
    ("(base.ToString(), s.Length)", false),
];

const HEADER: &str = "module Members\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let poly x = x\n\
                      let earlier = \"e\"\n";

/// What stands before the type, in its module.
const BEFORE: &str = "let open1 = (if true then None else None)\n";

/// What stands after the type. A member's body may have fixed the type of
/// `open1`.
const AFTER: &str = "let after (q: string) = (q.Length, open1)\n";

/// How many programs go in one file, each in a module of its own.
const PER_FILE: usize = 40;

/// Types at which an earlier member uses this one. That fixes the type of the
/// result before F# checks the body, if it isn't written. The first is no use.
const USED_AT: [&str; 4] = ["", "System.Uri", "int * int * int", "string -> int"];

struct Program {
    text: String,
    /// Where we must publish that `Length` is a string's, as an offset into the
    /// text.
    must: Option<usize>,
}

/// How another member uses a member that starts with `head`.
fn use_of(head: &str) -> Option<&'static str> {
    Some(match head {
        _ if head.contains("?o") || head.contains("o: 'c") || head.contains("Missing") => {
            return None;
        }
        _ if head.contains("get (s") || head.contains("new(") => return None,
        _ if head.contains("ToString") => "this.ToString()",
        _ if head.contains("Equals") => "this.Equals(1)",
        _ if head.contains("static member M") => "T.M(\"u\", true)",
        _ if head.contains("static member P") => "T.P",
        _ if head.contains(" P ") || head.contains(".P ") => "this.P",
        _ if head.contains("M (s: string) (b") => "this.M \"u\" true",
        _ if head.contains("M()") => "this.M()",
        _ => "this.M(\"u\", true)",
    })
}

fn programs() -> Vec<Program> {
    let mut programs = Vec::new();
    for (i, (ty, reads_type)) in TYPES.into_iter().enumerate() {
        for (head, reads_head) in HEADS {
            // F# rejects a `member val` in a type without a constructor.
            if head.starts_with("member val") && !ty.contains("T(") {
                continue;
            }
            for used_at in USED_AT {
                // The kind of type makes no difference to this, so four will do.
                let user = match use_of(head) {
                    _ if used_at.is_empty() => String::new(),
                    Some(call) if [0, 1, 3, 16].contains(&i) => {
                        format!("    member this.User() : {used_at} = {call}\n")
                    }
                    _ => continue,
                };
                for (body, publishes) in BODIES {
                    // F# gives no typed tree at all for a file with this.
                    if head.contains("(s, b)") && body.contains("s.Length + n") {
                        continue;
                    }
                    let member = head.replace("{B}", body);
                    let mut members = format!("{user}    {member}\n");
                    // The other members that a body can name.
                    if !ty.contains("System.String") {
                        members.push_str("    member _.Other = \"other\"\n");
                        members.push_str("    static member Stat(t: string) = t\n");
                    }
                    let text = ty.replace("{M}", &members);
                    // F# reports these before it checks any body.
                    let is_valid = !(head.contains("P =") && body.contains("this.M"));
                    let must =
                        reads_type && reads_head && publishes && is_valid && used_at.is_empty();
                    let start = text.find(&member).expect("the member");
                    let at = text[start..].find("s.Length");
                    let must = at.filter(|_| must).map(|at| start + at);
                    programs.push(Program { text, must });
                }
            }
        }
    }
    programs
}

/// Compare one file of `programs` with F#. Returns what is wrong, and how many
/// answers are right.
fn grade(programs: &[Program]) -> (Vec<String>, usize) {
    let mut source = HEADER.to_owned();
    let mut starts = Vec::new();
    let mut musts = Vec::new();
    for (i, program) in programs.iter().enumerate() {
        starts.push(source.len());
        source.push_str(&format!("module Program{i} =\n"));
        let mut offset = 0;
        for line in [BEFORE, &program.text, AFTER]
            .concat()
            .split_inclusive('\n')
        {
            source.push_str("  ");
            let must = program.must.map(|at| BEFORE.len() + at);
            if let Some(at) = must.filter(|at| (offset..offset + line.len()).contains(at)) {
                musts.push((i, source.len() + at - offset));
            }
            offset += line.len();
            source.push_str(line);
        }
    }
    let program_at = |at: usize| {
        let i = starts.partition_point(|&s| s <= at).checked_sub(1);
        i.map_or("the header", |i| &programs[i].text)
    };
    let (answers, _) = answers(&source);
    let mut wrong = Vec::new();
    let mut right = 0;
    for answer in &answers {
        match &answer.grade {
            Grade::Right => right += 1,
            Grade::Ungraded => {}
            Grade::Wrong(theirs) => wrong.push(format!(
                "{:?} `{}`: ours {}, F# {theirs}, in\n{}",
                answer.kind,
                &source[answer.at.0..answer.at.1],
                answer.says,
                program_at(answer.at.0)
            )),
        }
    }
    let lengths = answers
        .iter()
        .filter(|a| a.kind == Kind::Member && a.says == "P:System.String.Length");
    let published: Vec<usize> = lengths.map(|a| a.at.0).collect();
    for (i, at) in musts {
        if !published.contains(&(at + "s.".len())) {
            let text = &programs[i].text;
            wrong.push(format!("`s.Length` isn't published in\n{text}"));
        }
    }
    (wrong, right)
}

/// Compare every `step`th program with F#.
fn grade_every(step: usize) {
    let programs: Vec<Program> = programs().into_iter().step_by(step).collect();
    let files: Vec<&[Program]> = programs.chunks(PER_FILE).collect();
    let results = par_map(files.len(), |i| grade(files[i]));
    let right: usize = results.iter().map(|r| r.1).sum();
    let wrong: Vec<&str> = results.iter().flat_map(|r| &r.0).map(|w| &**w).collect();
    println!("{} programs, {right} answers right", programs.len());
    assert!(
        wrong.is_empty(),
        "{} wrong, the first of them:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(12)].join("\n")
    );
}

/// The step has no factor in common with the number of bodies, heads, types or
/// uses, so it doesn't keep landing on the same ones.
#[test]
fn answers_inside_the_bodies_of_members_match_fsharp() {
    for count in [BODIES.len(), HEADS.len(), TYPES.len(), USED_AT.len()] {
        assert_ne!(count % 11, 0, "choose another step");
    }
    grade_every(11);
}

#[test]
#[ignore = "asks FCS about tens of thousands of members; run with --ignored under nix develop"]
fn answers_inside_the_bodies_of_members_match_fsharp_in_the_whole_grid() {
    grade_every(1);
}
