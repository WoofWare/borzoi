//! A friend's view of an assembly is its public view with its `internal`
//! declarations made public
//! ([`EcmaView::enumerate_type_defs_as_friend_with_skips`]).
//!
//! Each library here is written with its access modifiers as holes and
//! compiled twice: once with them as written, granting a friend its
//! internals, and once with each `internal` replaced by public (`public  `
//! in F#, as wide as `internal`, so the signature's source ranges don't
//! move). The first's friend view must equal the second's public view,
//! entity for entity, but for the names it marks unread, which are set aside
//! on both sides and pinned. `private` declarations stay in both, and a
//! friend mustn't see them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use borzoi_assembly::{Access, AssemblyProjectionSkips, Ecma335Assembly, EcmaView, Entity, Member};

use crate::common::{Lang, compile_generated};

/// `{i}` is `internal` as written and public when erased; in C#, `{pi}` is
/// `protected internal` and `{pp}` is `private protected`, which erase to
/// `public` and `protected`.
fn instantiate(lang: Lang, template: &str, erased: bool) -> String {
    let holes: &[(&str, &str, &str)] = match lang {
        Lang::FSharp => &[("{i}", "internal", "public  ")],
        Lang::CSharp => &[
            ("{pi}", "protected internal", "public"),
            ("{pp}", "private protected", "protected"),
            ("{i}", "internal", "public"),
        ],
    };
    let mut text = template.to_string();
    for (hole, written, public) in holes {
        text = text.replace(hole, if erased { public } else { written });
    }
    text
}

/// A DLL's entities in its friend view or its public one, with what the
/// projection couldn't read.
type View = (Vec<Entity>, AssemblyProjectionSkips);

fn load(path: &Path, as_friend: bool) -> Result<View, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let assembly = Ecma335Assembly::parse(&bytes).map_err(|e| format!("parse: {e}"))?;
    if as_friend {
        assembly.enumerate_type_defs_as_friend_with_skips()
    } else {
        assembly.enumerate_type_defs_with_skips()
    }
    .map_err(|e| e.to_string())
}

/// `view` printed, with the build directory's path taken out.
fn render(view: &View, path: &Path) -> String {
    let dir = path
        .ancestors()
        .nth(4)
        .expect("a build's DLL is four folders down")
        .display()
        .to_string();
    format!("{:#?}\n{:#?}", view.0, view.1).replace(&dir, "<dir>")
}

/// Whether a member answers to a name a friend's view marked unread: its
/// own, or its property's or event's where it is an accessor.
fn answers_to(member: &Member, marked: &str) -> bool {
    let name = match member {
        Member::Method(m) => &m.name,
        Member::Field(f) => &f.name,
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
    };
    let bare = |n: &str| {
        ["get_", "set_", "add_", "remove_"]
            .iter()
            .find_map(|p| n.strip_prefix(p))
            .unwrap_or(n)
            .to_string()
    };
    bare(name) == bare(marked)
}

/// What a friend's view marks unread is its answer of "I can't say": set
/// aside, on both sides, the members of each name `friend` marks, and the
/// marks, and name them (`Type.member`). The two trees are walked side by side; where they
/// differ in shape, the comparison that follows shows it.
fn set_aside_marked(friend: &mut [Entity], public: &mut [Entity]) -> Vec<String> {
    let mut marks = Vec::new();
    for (f, p) in friend.iter_mut().zip(public.iter_mut()) {
        // A friend's view's marks, and any other name it records unread
        // that the erased build doesn't (a value a signature file hides,
        // which `--realsig+` compiles public): each a lookup gives no answer.
        let marked_here = |x: &borzoi_assembly::SkippedMember| {
            x.reason.contains("friend's view") || !p.skipped_members.contains(x)
        };
        let marked: Vec<String> = f
            .skipped_members
            .iter()
            .filter(|x| marked_here(x))
            .map(|x| x.name.clone())
            .collect();
        marks.extend(marked.iter().map(|name| format!("{}.{name}", f.name)));
        f.skipped_members.retain(|x| !marked_here(x));
        for e in [&mut *f, &mut *p] {
            e.members
                .retain(|m| !marked.iter().any(|name| answers_to(m, name)));
        }
        marks.extend(set_aside_marked(&mut f.nested_types, &mut p.nested_types));
    }
    marks
}

/// Compare the friend view of the DLL `written` with the public view of the
/// DLL `erased`: equal once what the friend view marks is set aside. The
/// marks, or a message naming the first line where they differ.
fn compare(written: &Path, erased: &Path) -> Result<Vec<String>, String> {
    let mut friend = load(written, true)?;
    let mut public = load(erased, false)?;
    if render(&friend, written) == render(&load(written, false)?, written) {
        return Err("a friend sees nothing more than anyone: the library tests nothing".into());
    }
    let mut leaked = Vec::new();
    leaks(&friend.0, &public.0, "", &mut leaked);
    if !leaked.is_empty() {
        return Err(format!(
            "public to a friend but not in the erased build: {leaked:?}"
        ));
    }
    let marks = set_aside_marked(&mut friend.0, &mut public.0);
    // A case maker is hidden by design where the cases are a friend's: the
    // cases come from the signature, and the check above holds the makers.
    // So is what the signature says of internal members' types.
    for side in [&mut friend.0, &mut public.0] {
        without_case_makers(side);
    }
    let (friend, public) = (render(&friend, written), render(&public, erased));
    if friend == public {
        return Ok(marks);
    }
    let (f, p): (Vec<&str>, Vec<&str>) = (friend.lines().collect(), public.lines().collect());
    let at = f
        .iter()
        .zip(&p)
        .position(|(a, b)| a != b)
        .unwrap_or(f.len().min(p.len()));
    let from = at.saturating_sub(12);
    Err(format!(
        "the views differ at line {at}\n--- friend view of the written library ---\n{}\n\
         --- public view of the erased library ---\n{}",
        f[from..(at + 6).min(f.len())].join("\n"),
        p[from..(at + 6).min(p.len())].join("\n"),
    ))
}

/// Each row, member and case maker that `friend` marks public and the erased
/// build's `public` doesn't, by path: what a friend's view must never show.
/// The two trees are walked side by side, as the two builds project the same
/// declarations in the same order.
fn leaks(friend: &[Entity], public: &[Entity], at: &str, out: &mut Vec<String>) {
    let is_public = |access: Access| access == Access::Public;
    let member_public = |m: &Member| match m {
        Member::Method(m) => is_public(m.access),
        Member::Field(f) => is_public(f.access),
        Member::Property(p) => is_public(p.access) || p.getter_access.is_some_and(is_public),
        Member::Event(e) => is_public(e.access),
    };
    if friend.len() != public.len() {
        out.push(format!(
            "{at}: {} rows against {}",
            friend.len(),
            public.len()
        ));
    }
    for (f, p) in friend.iter().zip(public) {
        let here = format!("{at}/{}", f.name);
        if is_public(f.access) && !is_public(p.access) {
            out.push(here.clone());
        }
        // Members by kind, name and, for a method, staticness, type
        // parameters and parameters, for a property its staticness and
        // index parameters (the two builds can project a different number of
        // members the signature hides): a public one needs a public one alike
        // in the erased build.
        let key = |m: &Member| match m {
            Member::Method(m) => (
                'm',
                format!(
                    "{}{}{}{:?}",
                    m.name,
                    m.is_static,
                    m.generic_parameters.len(),
                    m.signature.parameters
                ),
            ),
            Member::Field(f) => ('f', f.name.clone()),
            Member::Property(p) => ('p', format!("{}{}{:?}", p.name, p.is_static, p.parameters)),
            Member::Event(e) => ('e', e.name.clone()),
        };
        let property_getter = |m: &Member| match m {
            Member::Property(p) => p.getter_access.is_some_and(is_public),
            _ => false,
        };
        for fm in &f.members {
            if !member_public(fm) && !property_getter(fm) {
                continue;
            }
            let partner = p.members.iter().any(|pm| {
                key(pm) == key(fm)
                    && (!member_public(fm) || member_public(pm))
                    && (!property_getter(fm) || property_getter(pm))
            });
            if !partner {
                out.push(format!("{here}.{}", key(fm).1));
            }
        }
        // Case makers by the case each makes; one the erased build hasn't
        // is a leak whatever its access.
        for fm in &f.union_case_makers {
            match p
                .union_case_makers
                .iter()
                .find(|pm| pm.declaration_index == fm.declaration_index)
            {
                Some(pm) if !is_public(fm.method.access) || is_public(pm.method.access) => {}
                _ => out.push(format!("{here}.{}", fm.method.name)),
            }
        }
        leaks(&f.nested_types, &p.nested_types, &here, out);
    }
}

/// Drop what a friend's view leaves hidden by design, which the leak check
/// holds instead: every row's case makers and case classes, its extension
/// members, and what it says of its members' types
/// ([`Entity::member_measures`], read from the members the signature shows
/// everyone): a friend's view shows no type member, and marks the ones it
/// might.
fn without_case_makers(entities: &mut [Entity]) {
    for e in entities {
        e.union_case_makers.clear();
        e.member_measures = borzoi_assembly::MemberMeasures::Unknowable;
        // The classes fsc generates for a union's cases, which the cases
        // stand for.
        if let borzoi_assembly::UnionCases::Known(cases) = &e.union_cases {
            let cases: Vec<String> = cases.iter().map(|c| c.name.clone()).collect();
            e.nested_types.retain(|n| !cases.contains(&n.name));
        }
        // A row no one outside may name (fsc's debugger proxies, a private
        // module): what it holds is looked up by no one. Nor is a member no
        // one outside may name, which the two builds can project
        // differently (a value the signature hides).
        if e.access != Access::Public {
            e.members.clear();
            e.nested_types.clear();
        }
        e.members.retain(|m| match m {
            Member::Method(m) => m.access == Access::Public,
            Member::Field(f) => f.access == Access::Public,
            Member::Property(p) => {
                p.access == Access::Public || p.getter_access == Some(Access::Public)
            }
            Member::Event(e) => e.access == Access::Public,
        });
        // Extension members, which a friend's view leaves hidden and
        // unmarked: the module lists their names whatever their access.
        e.members.retain(|m| {
            !matches!(m, Member::Method(m)
                if !matches!(m.augmentation, borzoi_assembly::Augmentation::No))
        });
        without_case_makers(&mut e.nested_types);
    }
}

/// Compile `template` both ways and [`compare`] them.
fn friend_view_equals_erased_public_view(
    lang: Lang,
    template: &str,
) -> Result<Vec<String>, String> {
    let written = compile_generated(lang, &instantiate(lang, template, false))?;
    let erased = compile_generated(lang, &instantiate(lang, template, true))?;
    compare(&written, &erased)
}

const GRANT_FS: &str = "namespace Lib\n\
    module Grant =\n    \
    [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"App\")>]\n    \
    do ()\n";

/// Internal and private declarations of every kind F# has.
const LIBRARY_FS: &str = r#"
namespace Lib

type {i} Hidden() =
    member _.M() = 1

type Shown() =
    member {i} _.M() = 1
    member private _.P() = 2
    member {i} _.O(x: int) = x
    member {i} _.O(x: string) = x
    static member {i} S = 3
    member _.G with {i} get () = 5 and private set (_: int) = ()
    {i} new(x: int) = Shown()

type Fields =
    val {i} X: int
    val private Y: int
    new() = { X = 1; Y = 2 }

type Cases = {i} | C1 | C2 of int
type Labels = {i} { A: int; B: string }
type private PrivateCases = | P1

type {i} Alias = int
type private PrivateAlias = string

exception {i} Oops of int

module {i} Inner =
    let v = 1
    type T() =
        member _.M() = 1

module Outer =
    let {i} v = 1
    let private w = 2
    let {i} f x = x + 1
    [<Literal>]
    let {i} L = 3
    let {i} (|Even|Odd|) x = if x % 2 = 0 then Even else Odd
    type Shown with
        member {i} _.Ext() = 6

module private Secret =
    let s = 1

type Single = {i} | Single of int * name: string
type Generic<'a> = {i} | G1 of 'a | G2
type GenericLabels<'a> = {i} { Value: 'a }
[<Struct>]
type StructCases = {i} | S1 of s1: int | S2 of s2: string
type {i} IThing =
    abstract M: int -> int
type {i} Colour = Red = 0 | Blue = 1
type {i} Handler = delegate of int -> unit
[<Struct>]
type {i} Point =
    val X: int
    new(x) = { X = x }
[<Measure>]
type {i} metre
type Counter() =
    let mutable n = 0
    static let shared = 1
    [<DefaultValue>]
    val mutable {i} Slot: int
    member {i} _.Next() = n <- n + 1; n
    member {i} _.Item with get (i: int) = i
    abstract member Virtual: unit -> int
    default _.Virtual() = 1
    interface IThing with
        member _.M x = x
module {i} Deep =
    module Deeper =
        let {i} d = 1
        let private e = 2
[<AutoOpen>]
module {i} Opened =
    let o = 1
type {i} Made private () =
    member _.M() = 1
    static member Make() = Made()
type {i} Second() =
    private new(x: int) = Second()
module {i} Holder =
    type Inside private () =
        static member Make() = Inside()
"#;

/// A library whose signature file makes a declaration internal, and hides
/// one the source has.
const SIGNATURE_FSI: &str = r#"namespace Lib
type Shown =
    new: unit -> Shown
    member {i} M: unit -> int
    member N: unit -> int
module Values =
    val {i} v: int
    val w: int
type U =
    {i} | A | B of int
"#;

const SIGNATURE_FS: &str = r#"namespace Lib
type Shown() =
    member _.M() = 1
    member _.N() = 2
    member _.Hidden() = 3
module Values =
    let v = 1
    let w = 2
    let hidden = 3
type U =
    | A
    | B of int
"#;

#[test]
fn a_signature_file_s_internal_declarations_are_a_friend_s() {
    let compile = |erased: bool| {
        crate::common::compile_generated_with_signature(
            &instantiate(Lang::FSharp, SIGNATURE_FSI, erased),
            SIGNATURE_FS,
            "",
        )
    };
    let written = compile(false).expect("compile the written library");
    let erased = compile(true).expect("compile the erased library");
    assert_eq!(
        compare(&written, &erased),
        Ok(vec![
            "Shown.M".to_string(),
            "U.CompareTo".to_string(),
            "U.IsA".to_string(),
            "U.IsB".to_string(),
            "U.Item".to_string(),
            "U.get_IsA".to_string(),
            "U.get_IsB".to_string()
        ])
    );
}

#[test]
fn an_fsharp_library_s_friend_view_is_its_erased_public_view() {
    let template = format!(
        "{GRANT_FS}{}",
        LIBRARY_FS.trim_start_matches("\nnamespace Lib\n")
    );
    let marks = friend_view_equals_erased_public_view(Lang::FSharp, &template)
        .unwrap_or_else(|e| panic!("{e}"));
    let actual = borzoi_oracle_harness::manifest::Manifest::from_entries(marks)
        .unwrap_or_else(|e| panic!("{e}"));
    borzoi_oracle_harness::manifest::check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests/friend_view_library_marks.txt"),
        &actual,
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-assembly --test all \
         friend_view::an_fsharp_library",
    );
}

/// C#'s `internal`, `protected internal` and `private protected`, which a
/// friend reads from the metadata.
const LIBRARY_CS: &str = r#"
[assembly: System.Runtime.CompilerServices.InternalsVisibleTo("App")]
namespace Lib
{
    {i} class Hidden
    {
        public int M() => 1;
        {i} class Nested { }
    }
    public class Shown
    {
        {i} int M() => 1;
        private int P() => 2;
        {pi} int Q() => 3;
        {pp} int R() => 4;
        {i} int F;
        {i} int Prop { get; private set; }
        {i} event System.Action E;
        {i} Shown(int x) { }
        public Shown() { }
    }
}
"#;

/// A library without an F# signature is read as anyone reads it: what a
/// friend sees of one is future work (F#, for one, lets a friend see even a
/// C# library's private nested types).
#[test]
fn a_csharp_library_is_read_as_anyone_reads_it() {
    let dll = compile_generated(Lang::CSharp, &instantiate(Lang::CSharp, LIBRARY_CS, false))
        .expect("compile the library");
    assert_eq!(
        render(&load(&dll, true).expect("the friend view"), &dll),
        render(&load(&dll, false).expect("the public view"), &dll)
    );
}

/// Two overloads that compile to one slot, one `internal` and one `private`:
/// the reader can't tell which member is which without comparing their
/// signatures, so the friend's view hides both and marks the name unread.
#[test]
fn overloads_a_friend_sees_only_some_of_are_marked_unread() {
    let source = "namespace Lib\n\
        type Mixed() =\n    \
        member internal _.O(x: int) = x\n    \
        member private _.O(x: string) = x\n";
    let dll = compile_generated(Lang::FSharp, source).expect("compile the library");
    let (entities, _) = load(&dll, true).expect("the friend view");
    let mixed = entities
        .iter()
        .find(|e| e.name == "Mixed")
        .expect("the type");
    assert!(
        mixed
            .skipped_members
            .iter()
            .any(|s| s.name == "O" && s.reason.contains("friend's view"))
    );
    for member in &mixed.members {
        if let Member::Method(m) = member
            && m.name == "O"
        {
            assert_ne!(m.access, borzoi_assembly::Access::Public, "{m:?}");
        }
    }
}

/// Compile a signature and a source both ways (the holes of both filled)
/// and [`compare`] them.
fn with_signature(signature: &str, source: &str) -> Result<Vec<String>, String> {
    let compile = |erased: bool| {
        crate::common::compile_generated_with_signature(
            &instantiate(Lang::FSharp, signature, erased),
            &instantiate(Lang::FSharp, source, erased),
            "",
        )
    };
    compare(&compile(false)?, &compile(true)?)
}

/// A signature file that leaves out an internal class's constructor: fsc
/// compiles the constructor public, as the class hides it, and a friend
/// can't call it.
#[test]
fn a_constructor_the_signature_leaves_out_is_not_a_friend_s() {
    let signature = "namespace Lib\n[<Class>]\ntype {i} Hidden =\n    member M: unit -> int\n";
    let source = "namespace Lib\ntype {i} Hidden() =\n    member _.M() = 1\n";
    assert_eq!(
        with_signature(signature, source),
        Ok(vec!["Hidden..ctor".to_string(), "Hidden.M".to_string()])
    );
}

/// A module's extension members, one private and one internal, stay hidden
/// and unmarked: the module lists their names whatever their access.
#[test]
fn a_module_s_extension_members_stay_hidden() {
    let signature = "namespace Lib\nmodule Ext =\n    \
        type System.String with\n        \
        member {i} Test: string -> int\n    \
        type System.String with\n        \
        member private Test: int -> int\n";
    let source = "namespace Lib\nmodule Ext =\n    \
        type System.String with\n        \
        member private s.Test(x: int) = x\n    \
        type System.String with\n        \
        member {i} s.Test(x: string) = x.Length\n";
    let dll = crate::common::compile_generated_with_signature(
        &instantiate(Lang::FSharp, signature, false),
        &instantiate(Lang::FSharp, source, false),
        "",
    )
    .expect("compile the library");
    let (entities, _) = load(&dll, true).expect("the friend view");
    let ext = entities
        .iter()
        .find(|e| e.name == "Ext")
        .expect("the module");
    assert!(
        ext.skipped_members
            .iter()
            .all(|s| !s.reason.contains("friend's view"))
    );
    for member in &ext.members {
        if let Member::Method(m) = member {
            assert_ne!(m.access, Access::Public, "{}", m.name);
        }
    }
}

/// A record's `static let` is in the signature's field list, and isn't a
/// field a friend sees. (Erased, the record loses its `internal` and the
/// white space with it, as the layout has no room for it.)
#[test]
fn a_record_s_static_let_is_not_a_field() {
    let source = |access: &str| {
        format!(
            "{GRANT_FS}type R =\n    {access}{{ Data: int }}\n    \
             static let s = 1\n    member _.S = s\n"
        )
    };
    let written = compile_generated(Lang::FSharp, &source("internal ")).expect("compile");
    let erased = compile_generated(Lang::FSharp, &source("")).expect("compile");
    assert_eq!(
        compare(&written, &erased),
        Ok(vec!["R.CompareTo".to_string(), "R.Data".to_string()])
    );
}

/// The method the signature lists is filtered out of the projection, and a
/// hidden overload of the same slot is left: the slot's physical methods
/// are two for one val, so it is marked, not raised.
#[test]
fn a_hidden_overload_beside_a_filtered_one_is_marked() {
    let signature = "namespace Lib\ntype R =\n    { A: int }\n    \
        member {i} M: int -> int\n";
    let source = "namespace Lib\ntype R =\n    { A: int }\n    \
        [<System.Runtime.CompilerServices.CompilerGenerated>]\n    \
        member {i} _.M(x: int) = x\n    \
        member _.M(x: string) = x.Length\n";
    assert_eq!(
        with_signature(signature, source),
        Ok(vec!["R.M".to_string()])
    );
}

/// A type with a unit-of-measure parameter, whose members the reader
/// doesn't match against the signature: its internal field is marked.
#[test]
fn an_internal_field_of_a_measure_type_is_marked() {
    let source = "namespace Lib\ntype T<[<Measure>] 'u>(x: float<'u>) =\n    \
        member {i} _.X = x\n";
    let template = format!("{GRANT_FS}{}", source.trim_start_matches("namespace Lib\n"));
    assert_eq!(
        friend_view_equals_erased_public_view(Lang::FSharp, &template),
        Ok(vec!["T.X".to_string(), "T.get_X".to_string()])
    );
}

/// An access a generated declaration is written with: each spelling is as
/// wide as `internal`, so that erasing it moves no range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Acc {
    Public,
    Internal,
    Private,
}

impl Acc {
    const ALL: [Acc; 3] = [Acc::Public, Acc::Internal, Acc::Private];

    fn hole(self) -> &'static str {
        match self {
            Acc::Public => "public  ",
            Acc::Internal => "{i}",
            Acc::Private => "private ",
        }
    }

    fn tag(self) -> char {
        match self {
            Acc::Public => 'P',
            Acc::Internal => 'I',
            Acc::Private => 'V',
        }
    }
}

/// `--realsig` on and off: four of the third review's five findings needed
/// it on.
const REALSIG: [&str; 2] = ["--realsig+", "--realsig-"];

/// The declarations of one container: for each access of a declaration
/// and each access of what it holds, a class (members and a second
/// constructor), a record and a union (representation and member), an
/// exception and an exception abbreviation, an abbreviation, a
/// unit-of-measure class, and a module (values, a function, a literal, a
/// renamed function, two functions renamed alike, and a nested type). Each
/// name ends with the container's tag and the two accesses', and `indent`
/// starts each line.
fn generated_container(c: char, indent: &str) -> String {
    let mut out = String::new();
    for t in Acc::ALL {
        for a in Acc::ALL {
            let n = format!("{c}{}{}", t.tag(), a.tag());
            let (t, a) = (t.hole(), a.hole());
            let text = format!(
                "type {t} C{n}() =\n    \
                 static let s = 1\n    \
                 {a} new(x: int) = C{n}()\n    \
                 member {a} _.M(x: int) = x + s\n    \
                 member {a} _.P = 1\n    \
                 static member {a} S = 2\n\
                 type {t} R{n} =\n    \
                 {a} {{ F{n}: int }}\n    \
                 member {a} _.M(x: int) = x\n\
                 type {t} U{n} =\n    \
                 {a} | A{n}\n    \
                 | B{n} of int\n    \
                 member {a} _.M(x: int) = x\n\
                 exception {t} E{n} of int\n\
                 exception {t} EA{n} = E{n}\n\
                 type {t} Ab{n} = int\n\
                 type {t} Me{n}<[<Measure>] 'u>(x: float<'u>) =\n    \
                 member {a} _.X = x\n\
                 module {t} Mod{n} =\n    \
                 let {a} v = 1\n    \
                 let {a} f (x: int) = x\n    \
                 [<Literal>]\n    \
                 let {a} L = 3\n    \
                 [<CompiledName(\"Renamed{n}\")>]\n    \
                 let {a} r (x: string) = x.Length\n    \
                 [<CompiledName(\"Same{n}\")>]\n    \
                 let {a} sf (x: int) = x\n    \
                 [<CompiledName(\"Same{n}\")>]\n    \
                 let {a} sg (x: string) = x.Length\n    \
                 type {a} N{n}() =\n        \
                 member _.M() = 1\n"
            );
            for line in text.lines() {
                out.push_str(indent);
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// A library of [`generated_container`]s: its namespace (`N`), a public
/// module (`OP`, tag `P`) and an internal one (`OI`, tag `I`). Its holes for
/// [`instantiate`].
fn generated_library() -> String {
    let mut out = GRANT_FS.to_string();
    out.push_str(&generated_container('N', ""));
    for t in [Acc::Public, Acc::Internal] {
        out.push_str(&format!("module {} O{} =\n", t.hole(), t.tag()));
        out.push_str(&generated_container(t.tag(), "    "));
    }
    out
}

/// A library whose signature file gives the access of a class's and a
/// module's members (a literal among them), public, internal or private, or
/// leaves them out, in a public and an internal container: the source
/// declares the containers so and their members public, so only the
/// signature hides what it does. The signature's holes
/// for [`instantiate`], and the source.
fn generated_signature_library() -> (String, String) {
    let mut signature = "namespace Lib\nmodule Grant = begin end\n".to_string();
    let mut source = GRANT_FS.to_string();
    for t in [Acc::Public, Acc::Internal] {
        for a in [
            Some(Acc::Public),
            Some(Acc::Internal),
            Some(Acc::Private),
            None,
        ] {
            let n = format!("{}{}", t.tag(), a.map_or('O', Acc::tag));
            let line = |text: &str| {
                a.map_or(String::new(), |a| {
                    format!("    {text}\n").replace("{a}", a.hole())
                })
            };
            signature.push_str(&format!(
                "type {} C{n} =\n    new: unit -> C{n}\n    member K: int\n{}{}\
                 module {} Mod{n} =\n    val w: int\n{}{}",
                t.hole(),
                line("member {a} M: x: int -> int"),
                line("member {a} P: int"),
                t.hole(),
                line("val {a} f: x: int -> int"),
                line("val {a} v: int") + &line("[<Literal>]") + &line("val {a} L: int = 42"),
            ));
            source.push_str(&format!(
                "type {t} C{n}() =\n    \
                 member _.K = 0\n    \
                 member _.M(x: int) = x\n    \
                 member _.P = 1\n\
                 module {t} Mod{n} =\n    \
                 let w = 0\n    \
                 let f (x: int) = x\n    \
                 let v = 1\n    \
                 [<Literal>]\n    \
                 let L = 42\n",
                t = t.hole(),
            ));
        }
    }
    (signature, source)
}

/// [`generated_build`]'s DLLs, by the flags, whether erased, and whether the
/// signature library.
type Builds = HashMap<(&'static str, bool, bool), PathBuf>;

/// The builds of the generated libraries, each once however many tests ask
/// for it: by the flags, whether erased, and whether the signature library.
fn generated_build(flags: &'static str, erased: bool, signature: bool) -> PathBuf {
    static BUILDS: OnceLock<Mutex<Builds>> = OnceLock::new();
    let mut builds = BUILDS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    builds
        .entry((flags, erased, signature))
        .or_insert_with(|| {
            if signature {
                let (fsi, fs) = generated_signature_library();
                crate::common::compile_generated_with_signature(
                    &instantiate(Lang::FSharp, &fsi, erased),
                    &instantiate(Lang::FSharp, &fs, erased),
                    flags,
                )
            } else {
                crate::common::compile_generated_with_flags(
                    Lang::FSharp,
                    &instantiate(Lang::FSharp, &generated_library(), erased),
                    flags,
                )
            }
            .unwrap_or_else(|e| panic!("{flags}: {e}"))
        })
        .clone()
}

/// The generated libraries' friend views, with `--realsig` on and off, show
/// nothing the erased builds hide, equal them but for what they mark, and
/// mark what is pinned.
#[test]
fn generated_declarations_are_a_friend_s_or_marked() {
    let mut marks = Vec::new();
    for flags in REALSIG {
        for signature in [false, true] {
            let found = compare(
                &generated_build(flags, false, signature),
                &generated_build(flags, true, signature),
            )
            .unwrap_or_else(|e| panic!("{flags} (signature: {signature}): {e}"));
            let kind = if signature { " signature" } else { "" };
            marks.extend(found.into_iter().map(|m| format!("{flags}{kind} {m}")));
        }
    }
    let actual = borzoi_oracle_harness::manifest::Manifest::from_entries(marks)
        .unwrap_or_else(|e| panic!("{e}"));
    borzoi_oracle_harness::manifest::check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/friend_view_marks.txt"),
        &actual,
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-assembly --test all \
         friend_view::generated",
    );
}

/// A private static member of a union whose `[<CompiledName>]` is a case
/// maker's name isn't a case maker.
#[test]
fn a_member_named_like_a_case_maker_is_not_one() {
    let source = format!(
        "{GRANT_FS}type {{i}} Pet =\n    | Cat of int\n    \
         [<CompiledName(\"get_Cat\")>]\n    static member private Secret = 1\n"
    );
    assert_eq!(
        friend_view_equals_erased_public_view(Lang::FSharp, &source),
        Ok(vec![
            "Pet.Cat".to_string(),
            "Pet.CompareTo".to_string(),
            "Pet.Equals".to_string(),
            "Pet.GetHashCode".to_string(),
            "Pet.Item".to_string(),
            "Pet.Secret".to_string(),
            "Pet.get_Cat".to_string(),
            "Pet.get_Secret".to_string(),
            "Pet.item".to_string()
        ])
    );
}

/// An exception abbreviation has no row of its own, and doesn't keep a
/// friend from reading the library.
#[test]
fn an_internal_exception_abbreviation_reads() {
    let source = format!(
        "{GRANT_FS}exception Ex of int\nexception {{i}} Alias = Ex\ntype {{i}} T() =\n    member _.M() = 1\n"
    );
    assert_eq!(
        friend_view_equals_erased_public_view(Lang::FSharp, &source),
        Ok(vec!["T..ctor".to_string(), "T.M".to_string()])
    );
}

/// Overloads renamed alike by `[<CompiledName>]`, one internal and one
/// private, are marked under the name F# looks them up by as well.
#[test]
fn renamed_overloads_are_marked_under_their_source_name() {
    let source = format!(
        "{GRANT_FS}type Shown() =\n    \
         [<CompiledName(\"Other\")>]\n    member {{i}} _.M(x: string) = x\n    \
         [<CompiledName(\"Other\")>]\n    member private _.M(x: int) = x\n    \
         member _.M(x: obj) = x\n"
    );
    let marks = friend_view_equals_erased_public_view(Lang::FSharp, &source);
    assert_eq!(
        marks,
        Ok(vec!["Shown.M".to_string(), "Shown.Other".to_string()])
    );
}

/// A signature's internal property whose implementation a
/// `[<CompiledName>]` renames: its slot has no member, and the names F#
/// looks it up by are marked. (The renamed property itself stays as the
/// metadata has it, where the erased build makes it public; F# never looks
/// a property up by its compiled name, so the views aren't compared.)
#[test]
fn a_property_renamed_behind_the_signature_is_marked() {
    let signature = "namespace Lib\ntype T =\n    new: unit -> T\n    member {i} P: int\n";
    let source =
        "namespace Lib\ntype T() =\n    [<CompiledName(\"Another\")>]\n    member _.P = 1\n";
    let dll = crate::common::compile_generated_with_signature(
        &instantiate(Lang::FSharp, signature, false),
        source,
        "",
    )
    .expect("compile the library");
    let (entities, _) = load(&dll, true).expect("the friend view");
    let t = entities.iter().find(|e| e.name == "T").expect("the type");
    let marked: Vec<&str> = t
        .skipped_members
        .iter()
        .filter(|s| s.reason.contains("friend's view"))
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(marked, ["P", "get_P"]);
}

/// Build a project named `App`, which the generated library's
/// `InternalsVisibleTo` names, of the one file `program` referencing the DLL
/// at `library`: whether F# itself lets a friend use what `program` does.
fn build_friend_app(library: &Path, program: &str) -> Result<(), String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (library, program).hash(&mut hasher);
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("friend-view-app")
        .join(format!("{:016x}", hasher.finish()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let project = format!(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <AssemblyName>App</AssemblyName>
    <DebugType>none</DebugType>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="Program.fs" />
    <Reference Include="Generated"><HintPath>{}</HintPath></Reference>
  </ItemGroup>
</Project>
"#,
        library.display()
    );
    std::fs::write(dir.join("App.fsproj"), project).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Program.fs"), program).map_err(|e| e.to_string())?;
    crate::common::dotnet_build_captured(&dir)
}

/// F# itself, on a few names of the generated library: a friend may use an
/// internal type, module, value, literal, nested type, union case, exception
/// and abbreviation, and an abbreviation and an exception abbreviation
/// beneath an internal module, which the friend view shows public; and may
/// not use a private value or literal, which the view hides without a mark.
#[test]
fn fsharp_agrees_on_what_a_friend_sees() {
    let library = generated_build("--realsig+", false, false);
    build_friend_app(
        &library,
        "module App\nopen Lib\n\
         let private a = Unchecked.defaultof<CNIP>\n\
         let private b = ModNIP.v\n\
         let private c = ModNPI.v\n\
         let private d = UNPI.ANPI\n\
         let private e = ENIP 1\n\
         let private f : AbNIP = 1\n\
         let private g = Unchecked.defaultof<ModNPI.NNPI>\n\
         let private h = ModNPI.L\n\
         let private i : OI.AbIPP = 1\n\
         let private j = OI.EAIPP 1\n",
    )
    .expect("F# lets a friend use these");
    for private in ["let private x = ModNIV.v", "let private x = ModNPV.L"] {
        // Refused as inaccessible (FS1094), not for some other reason.
        let refusal = build_friend_app(&library, &format!("module App\nopen Lib\n{private}\n"));
        assert!(
            refusal.as_ref().is_err_and(|e| e.contains("FS1094")),
            "F# should refuse `{private}` as inaccessible: {refusal:?}"
        );
    }
    let (entities, _) = load(&library, true).expect("the friend view");
    let row = |rows: &[Entity], name: &str| -> Entity {
        rows.iter()
            .find(|e| e.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("no row {name}"))
    };
    let member = |row: &Entity, name: &str| {
        row.members
            .iter()
            .find(|m| match m {
                Member::Method(m) => m.name == name,
                Member::Field(f) => f.name == name,
                _ => false,
            })
            .cloned()
            .unwrap_or_else(|| panic!("no member {name} of {}", row.name))
    };
    let public = |m: &Member| match m {
        Member::Method(m) => m.access == Access::Public,
        Member::Field(f) => f.access == Access::Public,
        _ => false,
    };
    let marked = |row: &Entity, name: &str| {
        row.skipped_members
            .iter()
            .any(|s| s.name == name && s.reason.contains("friend's view"))
    };
    for name in ["CNIP", "ModNIP", "ModNPI", "ENIP", "AbNIP"] {
        assert_eq!(row(&entities, name).access, Access::Public, "{name}");
    }
    let oi = row(&entities, "OI");
    for name in ["AbIPP", "EAIPP"] {
        assert_eq!(
            row(&oi.nested_types, name).access,
            Access::Public,
            "OI.{name}"
        );
    }
    assert!(public(&member(&row(&entities, "ModNIP"), "v")));
    assert!(public(&member(&row(&entities, "ModNPI"), "v")));
    assert!(public(&member(&row(&entities, "ModNPI"), "L")));
    let nested = row(&row(&entities, "ModNPI").nested_types, "NNPI");
    assert_eq!(nested.access, Access::Public);
    let borzoi_assembly::UnionCases::Known(cases) = &row(&entities, "UNPI").union_cases else {
        panic!("UNPI's cases unread");
    };
    assert!(cases.iter().any(|c| c.name == "ANPI"));
    for (module, name) in [("ModNIV", "v"), ("ModNPV", "L")] {
        let m = member(&row(&entities, module), name);
        assert!(
            !public(&m) && !marked(&row(&entities, module), name),
            "{module}.{name}"
        );
    }
}

/// The leak check itself: a public case maker with no partner in the erased
/// build is a leak, whatever the other side's makers are.
#[test]
fn a_case_maker_without_a_partner_is_a_leak() {
    let (friend, _) = load(&generated_build("--realsig+", false, false), true).expect("view");
    let mut public = friend.clone();
    let union = public
        .iter_mut()
        .find(|e| e.name == "UNPP")
        .expect("a public union");
    assert!(!union.union_case_makers.is_empty());
    union.union_case_makers.remove(0);
    let mut leaked = Vec::new();
    leaks(&friend, &public, "", &mut leaked);
    assert_eq!(leaked.len(), 1, "{leaked:?}");
}

/// F# itself, on what only a signature file hides: under `--realsig+` a
/// private literal the signature declares can be a public field, and a
/// private value a public method, in the metadata. F# refuses a friend
/// both, and the view hides them without a mark; the internal ones it shows.
#[test]
fn fsharp_agrees_on_what_a_signature_hides() {
    let library = generated_build("--realsig+", false, true);
    build_friend_app(
        &library,
        "module App\nopen Lib\n\
         let private a = ModII.L\n\
         let private b = ModII.v\n\
         let private c = ModPI.L\n",
    )
    .expect("F# lets a friend use these");
    let (entities, _) = load(&library, true).expect("the friend view");
    let row = |name: &str| {
        entities
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("no row {name}"))
    };
    let access = |module: &str, name: &str| {
        row(module)
            .members
            .iter()
            .find_map(|m| match m {
                Member::Method(m) if m.name == name => Some(m.access),
                Member::Field(f) if f.name == name => Some(f.access),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no member {name} of {module}"))
    };
    for (module, name) in [("ModII", "L"), ("ModII", "v"), ("ModPI", "L")] {
        assert_eq!(access(module, name), Access::Public, "{module}.{name}");
    }
    for (module, name) in [
        ("ModIV", "L"),
        ("ModIV", "v"),
        ("ModPV", "L"),
        ("ModPV", "v"),
    ] {
        let refusal = build_friend_app(
            &library,
            &format!("module App\nopen Lib\nlet private x = {module}.{name}\n"),
        );
        assert!(
            refusal.as_ref().is_err_and(|e| e.contains("FS1094")),
            "F# should refuse `{module}.{name}` as inaccessible: {refusal:?}"
        );
        assert_ne!(access(module, name), Access::Public, "{module}.{name}");
        assert!(
            !row(module).skipped_members.iter().any(|s| s.name == name),
            "{module}.{name} marked"
        );
    }
}

/// The fifth review's case: a literal of an internal module that the
/// signature file declares private, under `--realsig+`, is a public field in
/// the metadata; F# refuses it a friend, and the view hides it.
#[test]
fn a_literal_a_signature_makes_private_is_hidden() {
    let signature = "namespace Lib\nmodule Grant = begin end\n\
        module internal M =\n    [<Literal>]\n    val private Secret: int = 42\n    \
        [<Literal>]\n    val Shown: int = 7\n";
    let source = format!(
        "{GRANT_FS}module internal M =\n    [<Literal>]\n    let Secret = 42\n    \
         [<Literal>]\n    let Shown = 7\n"
    );
    let library = crate::common::compile_generated_with_signature(signature, &source, "--realsig+")
        .expect("compile the library");
    build_friend_app(&library, "module App\nopen Lib\nlet private a = M.Shown\n")
        .expect("F# lets a friend use `M.Shown`");
    let refusal = build_friend_app(&library, "module App\nopen Lib\nlet private a = M.Secret\n");
    assert!(
        refusal.as_ref().is_err_and(|e| e.contains("FS1094")),
        "F# should refuse `M.Secret`: {refusal:?}"
    );
    let (entities, _) = load(&library, true).expect("the friend view");
    let m = entities.iter().find(|e| e.name == "M").expect("the module");
    let field = |name: &str| {
        m.members
            .iter()
            .find_map(|x| match x {
                Member::Field(f) if f.name == name => Some(f.access),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no field {name}"))
    };
    assert_eq!(field("Shown"), Access::Public);
    assert_ne!(field("Secret"), Access::Public);
}

/// An extension member an internal module declares without an access of its
/// own: F# lets a friend open the module and call it, under `--realsig` on
/// and off; the claim leaves extension members out, and the view hides it,
/// unmarked, under both (under `--realsig+` fsc compiles it public).
#[test]
fn an_extension_in_an_internal_module_is_hidden() {
    let source = format!(
        "{GRANT_FS}module internal M =\n    type System.String with\n        member s.Test() = 1\n"
    );
    for flags in REALSIG {
        let dll = crate::common::compile_generated_with_flags(
            Lang::FSharp,
            &instantiate(Lang::FSharp, &source, false),
            flags,
        )
        .expect("compile");
        build_friend_app(
            &dll,
            "module App\nopen Lib\nopen Lib.M\nlet private a = \"\".Test()\n",
        )
        .unwrap_or_else(|e| panic!("{flags}: F# lets a friend call the extension: {e}"));
        let (entities, _) = load(&dll, true).expect("the friend view");
        let m = entities.iter().find(|e| e.name == "M").expect("the module");
        assert_eq!(m.access, Access::Public, "{flags}");
        for member in &m.members {
            if let Member::Method(x) = member
                && x.name.contains("Test")
            {
                assert_ne!(x.access, Access::Public, "{flags}: {}", x.name);
            }
        }
        assert!(
            m.skipped_members
                .iter()
                .all(|s| !s.reason.contains("friend's view"))
        );
    }
}

/// The leak check itself: a public overload can't stand in for another of
/// its name; each needs its like, by parameters, in the erased build.
#[test]
fn an_overload_is_checked_against_its_like() {
    let (friend, _) = load(&generated_build("--realsig+", false, false), true).expect("view");
    let mut public = friend.clone();
    let class = public
        .iter_mut()
        .find(|e| e.name == "CNPP")
        .expect("a public class");
    let constructors: Vec<usize> = class
        .members
        .iter()
        .enumerate()
        .filter(|(_, m)| matches!(m, Member::Method(m) if m.name == ".ctor" && m.access == Access::Public))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(constructors.len(), 2, "two public constructors");
    let Member::Method(m) = &mut class.members[constructors[1]] else {
        unreachable!()
    };
    m.access = Access::Internal;
    let mut leaked = Vec::new();
    leaks(&friend, &public, "", &mut leaked);
    assert_eq!(leaked.len(), 1, "{leaked:?}");
}

/// The leak check itself: an overload that differs only in its type
/// parameters, or an indexer only in its index parameters, needs its own
/// like in the erased build.
#[test]
fn generic_overloads_and_indexers_are_checked_against_their_like() {
    let (friend, _) = load(&generated_build("--realsig+", false, false), true).expect("view");
    let public = friend.clone();
    let with_extra = |extra: &dyn Fn(&Entity) -> Member| {
        let mut friend = friend.clone();
        let class = friend
            .iter_mut()
            .find(|e| e.name == "CNPP")
            .expect("a public class");
        let member = extra(class);
        class.members.push(member);
        let mut leaked = Vec::new();
        leaks(&friend, &public, "", &mut leaked);
        leaked
    };
    // `M<'T>(int)` beside `M(int)`.
    let leaked = with_extra(&|class| {
        let mut m = class
            .members
            .iter()
            .find_map(|m| match m {
                Member::Method(m) if m.name == "M" && m.access == Access::Public => Some(m.clone()),
                _ => None,
            })
            .expect("a public M");
        m.generic_parameters.extend(friend_typar());
        Member::Method(m)
    });
    assert_eq!(leaked.len(), 1, "{leaked:?}");
    // `P[int]` beside `P`.
    let leaked = with_extra(&|class| {
        let mut p = class
            .members
            .iter()
            .find_map(|m| match m {
                Member::Property(p) if p.name == "P" && p.access == Access::Public => {
                    Some(p.clone())
                }
                _ => None,
            })
            .expect("a public P");
        p.parameters.push(borzoi_assembly::IndexParameter {
            name: Some("i".to_string()),
            ty: borzoi_assembly::NullableType::oblivious(p.ty.clone()),
            is_param_array: false,
        });
        Member::Property(p)
    });
    assert_eq!(leaked.len(), 1, "{leaked:?}");
}

/// A type parameter `'T` with no constraint.
fn friend_typar() -> Option<borzoi_assembly::TypeParameter> {
    Some(borzoi_assembly::TypeParameter {
        name: "T".to_string(),
        variance: borzoi_assembly::Variance::Invariant,
        reference_type_constraint: false,
        value_type_constraint: false,
        default_constructor_constraint: false,
        is_unmanaged: false,
        allows_ref_struct: false,
        nullability: borzoi_assembly::Nullability::Oblivious,
        type_constraints: Vec::new(),
        fsharp_constraints: borzoi_assembly::FSharpConstraints::Unknowable,
    })
}
