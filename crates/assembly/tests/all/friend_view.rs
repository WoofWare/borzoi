//! A friend's view of an assembly is its public view with its `internal`
//! declarations made public
//! ([`EcmaView::enumerate_type_defs_as_friend_with_skips`]).
//!
//! Each library here is written with its access modifiers as holes and
//! compiled twice: once with them as written, granting a friend its
//! internals, and once with each `internal` replaced by public (white space of
//! the same width in F#, so the signature's source ranges don't move). The
//! first's friend view must equal the second's public view, entity for
//! entity. `private` declarations stay in both, and a friend mustn't see them.

use std::path::Path;

use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity};

use crate::common::{Lang, compile_generated};

/// `{i}` is `internal` as written and public when erased; in C#, `{pi}` is
/// `protected internal` and `{pp}` is `private protected`, which erase to
/// `public` and `protected`.
fn instantiate(lang: Lang, template: &str, erased: bool) -> String {
    let holes: &[(&str, &str, &str)] = match lang {
        Lang::FSharp => &[("{i}", "internal", "        ")],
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

/// The entities of the DLL at `path`, in its friend view or its public one,
/// printed with the build directory's path taken out.
fn view(path: &Path, as_friend: bool) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let assembly = Ecma335Assembly::parse(&bytes).map_err(|e| format!("parse: {e}"))?;
    let (entities, skips): (Vec<Entity>, _) = if as_friend {
        assembly.enumerate_type_defs_as_friend_with_skips()
    } else {
        assembly.enumerate_type_defs_with_skips()
    }
    .map_err(|e| e.to_string())?;
    let dir = path
        .ancestors()
        .nth(4)
        .expect("a build's DLL is four folders down")
        .display()
        .to_string();
    Ok(format!("{entities:#?}\n{skips:#?}").replace(&dir, "<dir>"))
}

/// Compile `template` both ways and compare the views; a message naming the
/// first line where they differ, or where the friend view is refused.
fn friend_view_equals_erased_public_view(lang: Lang, template: &str) -> Result<(), String> {
    let written = compile_generated(lang, &instantiate(lang, template, false))?;
    let erased = compile_generated(lang, &instantiate(lang, template, true))?;
    let friend = view(&written, true)?;
    let public = view(&erased, false)?;
    if friend == view(&written, false)? {
        return Err("a friend sees nothing more than anyone: the library tests nothing".into());
    }
    if friend == public {
        return Ok(());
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
        view(&written, true).expect("friend view"),
        view(&erased, false).expect("public view")
    );
}

#[test]
fn an_fsharp_library_s_friend_view_is_its_erased_public_view() {
    let template = format!(
        "{GRANT_FS}{}",
        LIBRARY_FS.trim_start_matches("\nnamespace Lib\n")
    );
    if let Err(e) = friend_view_equals_erased_public_view(Lang::FSharp, &template) {
        panic!("{e}");
    }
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

#[test]
fn a_csharp_library_s_friend_view_is_its_erased_public_view() {
    if let Err(e) = friend_view_equals_erased_public_view(Lang::CSharp, LIBRARY_CS) {
        panic!("{e}");
    }
}

/// Two overloads that compile to one slot, one `internal` and one `private`:
/// the reader can't tell which member is which without comparing their
/// signatures, so it refuses the view rather than guess.
#[test]
fn overloads_a_friend_sees_only_some_of_refuse_the_view() {
    let source = "namespace Lib\n\
        type Mixed() =\n    \
        member internal _.O(x: int) = x\n    \
        member private _.O(x: string) = x\n";
    let dll = compile_generated(Lang::FSharp, source).expect("compile the library");
    let bytes = std::fs::read(&dll).expect("read the DLL");
    let assembly = Ecma335Assembly::parse(&bytes).expect("parse the DLL");
    assert!(assembly.enumerate_type_defs_with_skips().is_ok());
    match assembly.enumerate_type_defs_as_friend_with_skips() {
        Err(borzoi_assembly::ImportError::FriendViewUnread { detail }) => {
            assert!(detail.contains("Mixed"), "{detail}");
        }
        other => panic!("the friend view should be refused, not {other:?}"),
    }
}
