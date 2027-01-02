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

use borzoi_cst::parser::parse;
use borzoi_oracle_harness::par_map::par_map;

use crate::common::infer_answers::{Answer, Grade, Kind, answers};
use crate::common::{fixture_file, invoke_fcs_dump, parse_fcs_uses};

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
const BODIES: [(&str, bool); 67] = [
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
    // F# rejects every use of this name, and skips what follows its dot.
    ("gone.Length", false),
    ("both gone.Length s.Length", false),
    ("gone.Chars(s.Length)", false),
    ("(ignore gone; s.Length)", false),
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
const BEFORE: &str = "let open1 = (if true then None else None)\n\
                      [<CompilerMessage(\"gone\", 1234, IsError = true)>]\n\
                      let gone = \"g\"\n";

/// What stands after the type. A member's body may have fixed the type of
/// `open1`.
const AFTER: &str = "let after (q: string) = (q.Length, open1)\nlet afterGone () = gone.Length\n";

/// How many programs go in one file, each in a module of its own.
const PER_FILE: usize = 40;

/// Types at which an earlier member uses this one. That fixes the type of the
/// result before F# checks the body, if it isn't written. The first is no use.
const USED_AT: [&str; 4] = ["", "System.Uri", "int * int * int", "string -> int"];

/// Kinds of type, and whether we read their members: those of a class, a struct, a
/// record and a union. F# checks no body of a member of an interface. But a type
/// that doesn't say what it is isn't an interface, if it has a member with a body.
const KINDS: [(&str, bool); 40] = [
    ("type T() =\n{M}", true),
    ("type T(k: int) as self =\n{M}", true),
    ("type T() =\n    class\n{M}    end\n", true),
    ("type T() = class end with\n{M}", true),
    ("type T(k: int) =\n    struct\n{M}    end\n", true),
    ("type T =\n    { N: int }\n{M}", true),
    ("type T =\n    private { N: int }\n{M}", true),
    ("type T =\n    { N: int }\n    with\n{M}", true),
    ("type T =\n    | One of int\n    | Two\n{M}", true),
    ("type T =\n    | One of int\n    | Two\n    with\n{M}", true),
    ("[<Class>]\ntype T() =\n{M}", true),
    ("[<AbstractClass>]\ntype T() =\n{M}", true),
    ("[<Struct>]\ntype T(k: int) =\n{M}", true),
    ("[<Struct>]\ntype T =\n    { N: int }\n{M}", true),
    ("[<Sealed>]\ntype T() =\n{M}", true),
    ("[<Sealed; AllowNullLiteral>]\ntype T() =\n{M}", true),
    // The type of an attribute can have another name.
    ("type A = InterfaceAttribute\n[<A>]\ntype T() =\n{M}", false),
    (
        "type StructAttribute = InterfaceAttribute\n[<Struct>]\ntype T() =\n{M}",
        false,
    ),
    ("[<Missing>]\ntype T() =\n{M}", true),
    ("[<Interface>]\ntype T() =\n{M}", false),
    ("[<Interface>]\ntype T =\n    { N: int }\n{M}", false),
    (
        "[<Interface>]\ntype T =\n    | One of int\n    | Two\n{M}",
        false,
    ),
    ("[<Interface>]\ntype T =\n{M}", false),
    (
        "type T =\n  interface\n    abstract A: int\n{M}  end\n",
        false,
    ),
    ("type T = interface end with\n{M}", false),
    ("type T =\n{M}", true),
    ("type T =\n    class\n{M}    end\n", true),
    ("type T =\n    struct\n{M}    end\n", true),
    ("type T =\n    | One = 1\n    | Two = 2\n{M}", false),
    ("type T = int\n    with\n{M}", false),
    ("[<Measure>]\ntype T =\n{M}", true),
    ("[<Measure>]\ntype T\n    with\n{M}", false),
    ("exception T of int\n    with\n{M}", false),
    // Type extensions.
    ("type T() = class end\ntype T with\n{M}", false),
    ("type T = { N: int }\ntype T with\n{M}", false),
    ("type T = { N: int }\nand T with\n{M}", false),
    (
        "type T() = class end\nmodule E =\n  type T with\n{M}",
        false,
    ),
    (
        "module D =\n  type T() = class end\nmodule E =\n  type D.T with\n{M}",
        false,
    ),
    ("type System.String with\n{M}", false),
    ("type T<'a>() =\n{M}", false),
];

/// Everything that can stand before a member's name.
const KEYWORDS: [&str; 19] = [
    "member",
    "static member",
    "member inline",
    "static member inline",
    "member private",
    "static member private",
    "[<System.Obsolete>] member",
    "override",
    "default",
    "static override",
    "abstract",
    "abstract member",
    "static abstract",
    "static abstract member",
    "member val",
    "static member val",
    "static let",
    "let",
    "static",
];

/// Names of a member, of one, two and three parts.
const NAMES: [&str; 18] = [
    "M",
    "``M M``",
    "_.M",
    "this.M",
    "T.M",
    "``this``.``M M``",
    "_._",
    "_.M.Y",
    "this.M.Y",
    "T.M.Y",
    "(+)",
    "_.(+)",
    "(|M|_|)",
    "_.(|M|_|)",
    "_.(|M|_|).Y",
    "this.M.(|A|_|)",
    "M.(|A|_|)",
    "new",
];

/// What follows the name.
const TAILS: [&str; 7] = [
    "(s: string) = s.Length",
    "(s: string) (b: bool) : int = s.Length",
    "= (let s = \"s\" in s.Length)",
    "<'c>(s: string) = s.Length",
    " with get (s: string) = s.Length",
    " with get () = (let s = \"s\" in s.Length)",
    " with set (s: string) = ignore s.Length",
];

/// Whether we read a member that starts with `keyword` and has the name `name`. An
/// instance's name has two parts, and a static one's has one.
fn reads_a_name(keyword: &str, name: &str) -> bool {
    let parts: &[&str] = match keyword {
        "member" | "member inline" | "member private" | "[<System.Obsolete>] member" => {
            &["_.M", "this.M", "T.M", "``this``.``M M``"]
        }
        "static member" | "static member inline" | "static member private" => {
            &["M", "``M M``", "(+)"]
        }
        _ => &[],
    };
    parts.contains(&name)
}

/// What F# calls `member _.M`, followed by each of [`TAILS`].
const MEMBERS_OF_TAILS: [&str; 7] = [
    "M:Members.Program0.T.M(System.String)",
    "M:Members.Program0.T.M(System.String,System.Boolean)",
    "P:Members.Program0.T.M",
    "M:Members.Program0.T.M``1(System.String)",
    "P:Members.Program0.T.M(System.String)",
    "P:Members.Program0.T.M",
    "P:Members.Program0.T.M(System.String)",
];

/// The grid would prove nothing about a getter if `with get` were read as part of
/// the name before it.
#[test]
fn each_tail_makes_the_member_that_it_should() {
    for (tail, expected) in TAILS.into_iter().zip(MEMBERS_OF_TAILS) {
        let text = format!("type T() =\n    member _.M{tail}\n");
        let (source, ..) = source_of(&[&text]);
        let path = fixture_file("member_tail", &source);
        let uses = parse_fcs_uses(&invoke_fcs_dump("uses", &path), &source);
        let member = source.find("_.M").expect("the member") + "_.".len();
        let mut defined: Vec<_> = uses
            .iter()
            .filter(|u| u.is_from_definition && u.start == member)
            .filter_map(|u| u.doc_id.as_deref())
            .collect();
        defined.dedup();
        assert_eq!(defined, [expected], "{text}");
    }
}

/// Every keyword with every name, in every kind of type. This leaves out what
/// doesn't parse.
fn declarations() -> Vec<Program> {
    let mut programs = Vec::new();
    for (kind, reads_kind) in KINDS {
        let before = programs.len();
        for keyword in KEYWORDS {
            // F# crashes on these in many of the other types.
            if keyword.ends_with("val") && kind != KINDS[0].0 {
                continue;
            }
            for name in NAMES {
                for (i, tail) in TAILS.into_iter().enumerate() {
                    let member = format!("{keyword} {name}{tail}");
                    let text = kind.replace("{M}", &format!("    {member}\n"));
                    if !parse(&source_of(&[&text]).0).errors.is_empty() {
                        continue;
                    }
                    // We read no property with an operator's name.
                    let is_read = i < 2 || i == 2 && name != "(+)";
                    let must = reads_kind && reads_a_name(keyword, name) && is_read;
                    let start = text.find(&member).expect("the member");
                    let at = text[start..].find("s.Length").expect("its body");
                    programs.push(Program {
                        text,
                        // What isn't on the list gets no answer, right or wrong.
                        length: Some((start + at, must)),
                        alone: kind.contains("T with") || kind.contains("String with"),
                    });
                }
            }
        }
        assert!(programs.len() > before, "none of these parse: {kind}");
    }
    programs
}

struct Program {
    text: String,
    /// Whether we must publish that a `Length` is a string's, and where that stands,
    /// as an offset into the text.
    length: Option<(usize, bool)>,
    /// Whether to put it in a file of its own. A type extension makes its type's
    /// name, and every name in the type, uncertain for the rest of the file.
    alone: bool,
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
                    let length = at.filter(|_| must).map(|at| (start + at, true));
                    programs.push(Program {
                        text,
                        length,
                        alone: false,
                    });
                }
            }
        }
    }
    programs
}

/// Where each line of a program's text starts: in the text, and in the file.
type Lines = Vec<(usize, usize)>;

/// A file with a module for each of `texts`, where each module starts, and where
/// each line of its text does: in the text, and in the file.
fn source_of(texts: &[&str]) -> (String, Vec<usize>, Vec<Lines>) {
    let mut source = HEADER.to_owned();
    let mut starts = Vec::new();
    let mut lines = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        starts.push(source.len());
        source.push_str(&format!("module Program{i} =\n"));
        for line in BEFORE.split_inclusive('\n') {
            source.push_str(&format!("  {line}"));
        }
        let mut offset = 0;
        let mut moved = Vec::new();
        for line in text.split_inclusive('\n') {
            source.push_str("  ");
            moved.push((offset, source.len()));
            source.push_str(line);
            offset += line.len();
        }
        lines.push(moved);
        for line in AFTER.split_inclusive('\n') {
            source.push_str(&format!("  {line}"));
        }
    }
    (source, starts, lines)
}

/// Compare one file of `programs` with F#. Returns what is wrong, and how many
/// answers are right.
fn grade(programs: &[Program]) -> (Vec<String>, usize) {
    let texts: Vec<&str> = programs.iter().map(|p| p.text.as_str()).collect();
    let (source, starts, lines) = source_of(&texts);
    let lengths = programs.iter().enumerate().filter_map(|(i, program)| {
        let (at, must) = program.length?;
        let line = lines[i].iter().rev().find(|(start, _)| *start <= at);
        let (start, moved) = line.expect("a line");
        Some((i, moved + at - start, must))
    });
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
    let published: Vec<usize> = answers
        .iter()
        .filter(|a| a.kind == Kind::Member && a.says == "P:System.String.Length")
        .map(|a| a.at.0)
        .collect();
    for (i, at, must) in lengths {
        if published.contains(&(at + "s.".len())) != must {
            let text = &programs[i].text;
            wrong.push(format!(
                "whether we publish `s.Length` isn't {must} in\n{text}"
            ));
        }
    }
    (wrong, right)
}

/// Compare every `step`th of `programs` with F#.
fn grade_every(programs: Vec<Program>, step: usize) {
    let programs: Vec<Program> = programs.into_iter().step_by(step).collect();
    let count = programs.len();
    let (alone, together): (Vec<Program>, Vec<Program>) =
        programs.into_iter().partition(|p| p.alone);
    let files: Vec<&[Program]> = together.chunks(PER_FILE).chain(alone.chunks(1)).collect();
    let results = par_map(files.len(), |i| grade(files[i]));
    let right: usize = results.iter().map(|r| r.1).sum();
    let wrong: Vec<&str> = results.iter().flat_map(|r| &r.0).map(|w| &**w).collect();
    println!("{count} programs, {right} answers right");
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
    grade_every(programs(), 11);
}

#[test]
#[ignore = "asks FCS about tens of thousands of members; run with --ignored under nix develop"]
fn answers_inside_the_bodies_of_members_match_fsharp_in_the_whole_grid() {
    grade_every(programs(), 1);
}

#[test]
fn only_members_that_fsharp_checks_get_answers() {
    for count in [KINDS.len(), KEYWORDS.len(), NAMES.len(), TAILS.len()] {
        assert_ne!(count % 11, 0, "choose another step");
    }
    grade_every(declarations(), 11);
}

#[test]
#[ignore = "asks FCS about thousands of members; run with --ignored under nix develop"]
fn only_members_that_fsharp_checks_get_answers_in_the_whole_grid() {
    grade_every(declarations(), 1);
}

/// An attribute can make F# reject every use of a function, or of what a module
/// declares. That doesn't concern the function's parameters, nor the names that an
/// expression in the module binds.
#[test]
fn names_inside_what_has_a_rejecting_attribute_keep_their_answers() {
    let gone = "[<CompilerMessage(\"gone\", 1234, IsError = true)>]";
    for (program, lengths) in [
        (format!("{gone}\nlet f (s: string) = s.Length\n"), 1),
        (
            format!("{gone}\nlet f () = (let s = \"s\" in s.Length)\n"),
            1,
        ),
        (
            format!("{gone}\nmodule N =\n    let f (s: string) = s.Length\n"),
            1,
        ),
        (
            format!("{gone}\nmodule N =\n    let f () = (let s = \"s\" in s.Length)\n"),
            1,
        ),
        (
            format!("let f () =\n    let {gone} s = \"s\"\n    s.Length\n"),
            0,
        ),
        (
            format!("{gone}\nlet s, t = \"s\", \"t\"\nlet f () = (s.Length, t.Length)\n"),
            0,
        ),
        (
            format!("{gone}\nmodule N =\n    let s = \"s\"\nlet f () = N.s.Length\n"),
            0,
        ),
        (
            format!("{gone}\nmodule N =\n    let s = \"s\"\nopen N\nlet f () = s.Length\n"),
            0,
        ),
    ] {
        let source = format!("module Gone\n{program}");
        let (answers, _) = answers(&source);
        let wrong = |a: &&Answer| matches!(a.grade, Grade::Wrong(_));
        let wrong: Vec<_> = answers.iter().filter(wrong).collect();
        assert!(wrong.is_empty(), "{wrong:#?} in\n{source}");
        let members = answers.iter().filter(|a| a.kind == Kind::Member);
        assert_eq!(members.count(), lengths, "{source}");
    }
}
