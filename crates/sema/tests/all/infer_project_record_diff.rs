//! Field access on the project's own records (`r.A`, `r.I.X`), graded
//! against FCS checking the same files as one project.
//!
//! A field's type comes from its declaration: its written type, read in the
//! record's own type-parameter scope, instantiated at the receiver's type
//! arguments. FCS looks a field up by the receiver's type when it knows that
//! type at the access, and through the record-label environment when it
//! does not; inference reads a field only through a receiver it knows, so a
//! program on which the two lookups differ is one FCS rejects.
//!
//! The grid crosses record declarations (plain, generic, nested, mutable,
//! struct, a function-typed field, one with a constrained
//! parameter, two records sharing a field name, a
//! measured field, an obsolete field, a private representation, members, a
//! spread, which reads nothing, a class with a property) with where the record is declared (the using
//! file, the using file with no header, an earlier file reached by an
//! `open`, by module-qualified paths, behind a signature) and with how the
//! receiver is typed (an annotated
//! parameter, a parameter annotated with a generic record's type at type
//! variables, an earlier annotated value, a case's payload, nothing at all —
//! the label alone, through FCS's record-label table). Every node and
//! binder inference types in any file must be FCS's, and so must each field that
//! it says a name refers to; each modelled cell FCS
//! checks cleanly must commit, and nothing may commit on a line FCS rejects.

use crate::common::project_grade::{Cell, Tally, assert_clean, check};

/// A record declaration and the accesses made on it.
struct Record {
    id: &'static str,
    /// The declaration(s), at the top level of their file. `{T}` in a
    /// context is `ty`.
    decl: &'static str,
    /// A ground instance of the record, as written where it is declared.
    ty: &'static str,
    /// For a generic record, its type with a type variable for each argument
    /// (`G<'x>`), which annotates the receiver in the `openParam` context.
    open_ty: Option<&'static str>,
    /// `(access, modelled)`: the field path after the receiver (`.A`).
    accesses: &'static [(&'static str, bool)],
}

const fn r(
    id: &'static str,
    decl: &'static str,
    ty: &'static str,
    accesses: &'static [(&'static str, bool)],
) -> Record {
    Record {
        id,
        decl,
        ty,
        open_ty: None,
        accesses,
    }
}

/// A generic record ([`r`]), whose type with variable arguments is `open_ty`.
const fn g(
    id: &'static str,
    decl: &'static str,
    ty: &'static str,
    open_ty: &'static str,
    accesses: &'static [(&'static str, bool)],
) -> Record {
    Record {
        id,
        decl,
        ty,
        open_ty: Some(open_ty),
        accesses,
    }
}

const RECORDS: &[Record] = &[
    r(
        "plain",
        "type R = { A: int; B: string }\n",
        "R",
        &[(".A", true), (".B", true)],
    ),
    g(
        "generic",
        "type G<'a> = { V: 'a; N: int; L: 'a list }\n",
        "G<string>",
        "G<'x>",
        &[(".V", true), (".N", true), (".L", true)],
    ),
    g(
        "twoParams",
        "type P2<'a, 'b> = { Fst: 'a; Snd: 'b }\n",
        "P2<int, string>",
        "P2<'x, 'y>",
        &[(".Fst", true), (".Snd", true)],
    ),
    g(
        "genericNested",
        "type GIn<'a> = { X: 'a }\ntype GOut<'a, 'b> = { I: GIn<'b>; Y: 'a }\n",
        "GOut<int, string>",
        "GOut<'x, 'y>",
        &[(".I", true), (".I.X", true), (".Y", true)],
    ),
    g(
        "genericFnField",
        "type GF<'a> = { Fn: 'a -> 'a; Tag: int }\n",
        "GF<int>",
        "GF<'x>",
        &[(".Fn", true), (".Tag", true)],
    ),
    g(
        "constrained",
        // A constrained parameter is not read, so nothing of the record is.
        "type Cn<'a when 'a : equality> = { E: 'a }\n",
        "Cn<int>",
        "Cn<'x>",
        &[(".E", false)],
    ),
    r(
        "nested",
        "type In = { X: int }\ntype Out = { I: In; Y: string }\n",
        "Out",
        &[(".I", true), (".I.X", true), (".Y", true)],
    ),
    r(
        "recursive",
        "type Node = { Val: int; Next: Node option }\n",
        "Node",
        &[(".Val", true), (".Next", true)],
    ),
    r(
        "mutual",
        "type Tree = { Kids: Forest; Label: string }\nand Forest = { Trees: Tree list }\n",
        "Tree",
        &[(".Kids", true), (".Kids.Trees", true), (".Label", true)],
    ),
    r(
        "mutable",
        "type Mu = { mutable C: int; D: bool }\n",
        "Mu",
        &[(".C", true), (".D", true)],
    ),
    r(
        "struct",
        "[<Struct>]\ntype S = { P: float; Q: char }\n",
        "S",
        &[(".P", true), (".Q", true)],
    ),
    r(
        "fnField",
        "type F = { Fn: int -> int; Name: string }\n",
        "F",
        // `r.Fn 1` applies the field: a method-call access, not read here.
        &[(".Fn", true), (".Name", true), (".Fn 1", false)],
    ),
    r(
        "sharedName",
        // `K` is a field of both; a receiver of `R1` reads `R1`'s.
        "type R1 = { K: int; Only1: bool }\ntype R2 = { K: string }\n",
        "R1",
        &[(".K", true), (".Only1", true)],
    ),
    r(
        "sharedNameLater",
        "type R3 = { K: int }\ntype R4 = { K: string; Only4: bool }\n",
        "R3",
        &[(".K", true)],
    ),
    r(
        "objField",
        "type Ob = { O: obj; Arr: int[] }\n",
        "Ob",
        &[(".O", true), (".Arr", true)],
    ),
    r(
        "assemblyFields",
        "type As = { Opt: int option; Res: Result<int, string>; M: Map<string, int> }\n",
        "As",
        // `Map<string, int>` is not bridged.
        &[(".Opt", true), (".Res", true), (".M", false)],
    ),
    r(
        "measured",
        "[<Measure>] type m\ntype Me = { Dist: float<m>; E: int }\n",
        "Me",
        &[(".Dist", false), (".E", true)],
    ),
    r(
        "obsoleteField",
        "type Ob2 = { [<System.Obsolete(\"no\", true)>] Old: int; New: int }\n",
        "Ob2",
        &[(".Old", false), (".New", true)],
    ),
    r(
        "privateRepr",
        // Accessible only in the record's module: from another file FCS
        // rejects every access, and nothing may commit there.
        "type PR = private { Hidden: int }\n",
        "PR",
        &[(".Hidden", true)],
    ),
    r(
        "withMembers",
        "type WM =\n    { Z: int }\n    member this.Twice = this.Z * 2\n",
        "WM",
        &[(".Z", true), (".Twice", false)],
    ),
    r(
        "escaped",
        "type Esc = { ``my field``: int; ``type``: string }\n",
        "Esc",
        &[(".``my field``", true), (".``type``", true)],
    ),
    r(
        "duplicateField",
        // FCS rejects the second `A` and keeps the first.
        "type DF = { A: int; A: string; Other: bool }\n",
        "DF",
        &[(".A", false), (".Other", true)],
    ),
    r(
        "generatedMemberName",
        // A record's generated `Equals` and `ToString` methods win over a
        // field of their name.
        "type GM = { Equals: int; ToString: string; Ok: bool }\n",
        "GM",
        &[(".Equals", false), (".ToString", false), (".Ok", true)],
    ),
    r(
        "fieldAndMethod",
        "type FM =\n    { Get: int; Keep: bool }\n    member this.Get(i: int) = i\n",
        "FM",
        &[(".Get", false), (".Keep", true)],
    ),
    r(
        "interfaceImpl",
        "type IR =\n    { N: int }\n    interface System.IComparable with\n        member this.CompareTo _ = 0\n",
        "IR",
        &[(".N", true)],
    ),
    r(
        "spread",
        // A spread copies fields inference does not read, so it reads none.
        "type Sp0 = { A: int; B: string }\ntype Sp = { ...Sp0; C: bool }\n",
        "Sp",
        &[(".A", false), (".B", false), (".C", false)],
    ),
    r(
        "spreadShadows",
        // The spread after `K` replaces it: `K` is `Sh0`'s `int`.
        "type Sh0 = { K: int }\ntype Sh = { K: string; L: bool; ...Sh0 }\n",
        "Sh",
        &[(".K", false), (".L", false)],
    ),
    r(
        "classProperty",
        "type C() =\n    member _.Prop = 1\n",
        "C",
        &[(".Prop", false)],
    ),
];

/// Where the record is declared, and how the using file reaches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// Above its uses, in the using file.
    InFile,
    /// Above its uses, in a using file with no header, whose contents FCS
    /// puts in an implicit module named after the file.
    Headerless,
    /// In an earlier file, `open`ed.
    EarlierOpened,
    /// In an earlier file, every name qualified by its module.
    EarlierQualified,
    /// In an earlier file that has a signature: inference reads nothing of
    /// a screened file, so nothing is obligated.
    EarlierSignatured,
}

const PLACEMENTS: &[Placement] = &[
    Placement::InFile,
    Placement::Headerless,
    Placement::EarlierOpened,
    Placement::EarlierQualified,
    Placement::EarlierSignatured,
];

/// `(id, template, needs an annotation)`: how the receiver of `{a}` is
/// typed. `{L}` qualifies a name the record's file declares; `{LT}` is the
/// record's type there, and `{LO}` its type with variable arguments (a
/// context using it is left out for a record that is not generic). An annotation is not bridged under an `open` of a
/// project module or through a qualified path to a project type
/// (`docs/sema-phase3-impl-plan.md`, *Earlier files' types*).
const CONTEXTS: &[(&str, &str, bool)] = &[
    ("param", "let f{i} (r: {LT}) = r{a}\n", true),
    ("openParam", "let f{i} (r: {LO}) = r{a}\n", true),
    // FCS generalises the declared variable alone, so a generic record's
    // arguments are `obj`, whether or not the declaration is read.
    ("declaredTypar", "let f{i}<'q> r = r{a}\n", false),
    (
        "constrainedTypar",
        "let f{i}<'q when 'q : equality> r = r{a}\n",
        false,
    ),
    ("value", "let f{i} () = ({L}r0){a}\n", false),
    ("bareValue", "let f{i} () = {L}r0{a}\n", false),
    (
        "payload",
        "let f{i} w = match w with {L}W r -> r{a} | _ -> failwith \"d\"\n",
        false,
    ),
    // Nothing types the receiver: FCS reads the label's record off its
    // record-label table.
    ("label", "let f{i} r = r{a}\n", false),
];

/// The declarations the record's file adds: an annotated value of the
/// record's type, and a union carrying one.
fn support(record: &Record) -> String {
    format!(
        "let r0 : {t} = failwith \"r0\"\ntype W = W of {t} | WN\n",
        t = record.ty
    )
}

/// The signature of [`support`] and of the record's declarations.
fn signature(record: &Record) -> String {
    format!(
        "{}val r0 : {t}\ntype W = W of {t} | WN\n",
        record
            .decl
            .replace("member this.Twice = this.Z * 2", "member Twice : int")
            .replace("member this.Get(i: int) = i", "member Get : i: int -> int")
            .replace(
                "    interface System.IComparable with\n        member this.CompareTo _ = 0\n",
                "    interface System.IComparable\n"
            )
            .replace(
                "type C() =\n    member _.Prop = 1\n",
                "type C =\n    new : unit -> C\n    member Prop : int\n"
            ),
        t = record.ty
    )
}

impl Placement {
    fn qualifier(self) -> &'static str {
        match self {
            Placement::EarlierQualified => "Lib.",
            _ => "",
        }
    }

    /// Whether a cell in context `cid` (needing an annotation or not) must
    /// commit here. Through module-qualified paths, the resolver does not
    /// resolve a case pattern across files (`| Lib.W r ->`), and inference
    /// does not split a module value from the members after it in one path
    /// (`Lib.r0.A`).
    fn obligates(self, cid: &str, annotated: bool, record: &Record) -> bool {
        // The resolver answers a label only from the file's own records.
        let own_file = matches!(self, Placement::InFile | Placement::Headerless);
        match cid {
            "label" => return own_file,
            // A generic record's arguments are left open, and not declared.
            "declaredTypar" | "constrainedTypar" => {
                return own_file && record.open_ty.is_none();
            }
            _ => {}
        }
        match self {
            Placement::InFile | Placement::Headerless => true,
            Placement::EarlierSignatured => false,
            Placement::EarlierOpened => !annotated,
            Placement::EarlierQualified => !annotated && !matches!(cid, "payload" | "bareValue"),
        }
    }
}

fn files(record: &Record, placement: Placement, body: &str) -> Vec<(String, String)> {
    let decls = format!("{}{}", record.decl, support(record));
    match placement {
        Placement::InFile => vec![("Use.fs".into(), format!("module M\n{decls}{body}"))],
        Placement::Headerless => vec![("Use.fs".into(), format!("{decls}{body}"))],
        Placement::EarlierOpened | Placement::EarlierQualified => {
            let open = if placement == Placement::EarlierOpened {
                "open Lib\n"
            } else {
                ""
            };
            vec![
                ("Lib.fs".into(), format!("module Lib\n{decls}")),
                ("Use.fs".into(), format!("module M\n{open}{body}")),
            ]
        }
        Placement::EarlierSignatured => vec![
            (
                "Lib.fsi".into(),
                format!("module Lib\n{}", signature(record)),
            ),
            ("Lib.fs".into(), format!("module Lib\n{decls}")),
            ("Use.fs".into(), format!("module M\nopen Lib\n{body}")),
        ],
    }
}

fn header_lines(record: &Record, placement: Placement) -> u32 {
    match placement {
        Placement::InFile => {
            1 + format!("{}{}", record.decl, support(record))
                .matches('\n')
                .count() as u32
        }
        Placement::Headerless => format!("{}{}", record.decl, support(record))
            .matches('\n')
            .count() as u32,
        Placement::EarlierOpened | Placement::EarlierSignatured => 2,
        Placement::EarlierQualified => 1,
    }
}

fn program(record: &Record, placement: Placement) -> (Vec<(String, String)>, Vec<Cell>) {
    let mut body = String::new();
    let mut cells = Vec::new();
    let first = header_lines(record, placement) + 1;
    let q = placement.qualifier();
    for (i, (access, modelled)) in record.accesses.iter().enumerate() {
        for (j, (cid, template, annotated)) in CONTEXTS.iter().enumerate() {
            let open_ty = match (template.contains("{LO}"), record.open_ty) {
                (false, _) => "",
                (true, Some(open_ty)) => open_ty,
                (true, None) => continue,
            };
            let n = i * CONTEXTS.len() + j;
            let line = first + body.matches('\n').count() as u32;
            body.push_str(
                &template
                    .replace("{LT}", &format!("{q}{}", record.ty))
                    .replace("{LO}", &format!("{q}{open_ty}"))
                    .replace("{L}", q)
                    .replace("{a}", access)
                    .replace("{i}", &n.to_string()),
            );
            cells.push((
                line,
                format!("f{n}"),
                *modelled && placement.obligates(cid, *annotated, record),
                format!("{}/{placement:?}/{cid}/{access}", record.id),
            ));
        }
    }
    (files(record, placement, &body), cells)
}

#[test]
fn project_record_fields_agree_with_fcs_by_declaration_and_placement() {
    let mut tally = Tally::default();
    for record in RECORDS {
        for &placement in PLACEMENTS {
            let (sources, cells) = program(record, placement);
            check(&sources, &cells, &mut tally);
            // We only say which field it is if this file declares the record.
            let is_own = matches!(placement, Placement::InFile | Placement::Headerless);
            let unnamed = std::mem::take(&mut tally.unnamed);
            assert!(!is_own || unnamed.is_empty(), "{unnamed:?} name no field");
        }
    }
    assert_eq!(
        tally.committed_erroring, 0,
        "cells committed on lines FCS rejects: {tally:?}"
    );
    assert_clean(&tally, 150);
}

/// Accesses FCS rejects or resolves through the label environment: a field
/// the receiver's record lacks, a receiver known only after the access (FCS
/// looks the label up then, and a later annotation of another record
/// contradicts it), a field of a record shadowed by a later one sharing its
/// label, a private field from another module. Graded for agreement only.
const ILL_TYPED: &[(&str, &str)] = &[
    ("type R = { A: int }\n", "let f0 (r: R) = r.Nope\n"),
    (
        "type R = { A: int }\ntype R2 = { A: string }\n",
        "let f1 r = (r.A, (r: R))\n",
    ),
    (
        "type R = { A: int }\ntype R2 = { B: string }\n",
        "let f2 r = (r.A, (r: R2))\n",
    ),
    ("type R = { A: int }\n", "let f3 (r: R) = r.A + \"s\"\n"),
    (
        "module Inner =\n    type H = private { Secret: int }\n    let h0 : H = failwith \"h\"\n",
        "let f4 () = Inner.h0.Secret\n",
    ),
    ("type R = { A: int }\n", "let f5 (r: R) = r.A.B\n"),
];

/// Files where a field's name could mean more than one thing. Inference must say
/// which field it is for as many of the names as the number says, and be right
/// about each. It says nothing where the resolver doesn't say which type the
/// parameter has: `P.R` where another `R` is nearer, an `R` that an
/// `open` brings after the file's own, and a recursive module.
const AMBIGUOUS: &[(&str, usize)] = &[
    // The same field name in several records.
    (
        "type R = { A: int }\ntype S = { A: string }\nlet f (r: R) = r.A\nlet g (s: S) = s.A\n",
        2,
    ),
    (
        "type S = { A: string; B: int }\ntype R = { B: string; A: int }\nlet f (r: R) = (r.A, r.B)\n",
        2,
    ),
    // The record's name means another type later on.
    (
        "module P =\n    type R = { A: int }\n    let f (r: R) = r.A\nmodule Q =\n    type R = { A: string }\n    let g (r: R) = r.A\n    let h (r: P.R) = r.A\n",
        2,
    ),
    (
        "module P =\n    type R = { A: int }\ntype R = { A: string }\nlet f (r: R) = r.A\nopen P\nlet g (r: R) = r.A\n",
        1,
    ),
    // Different numbers of type parameters.
    (
        "type R = { A: int }\ntype R<'a> = { A: 'a }\nlet f (r: R) = r.A\nlet g (r: R<string>) = r.A\n",
        2,
    ),
    // Members beside the fields.
    (
        "type R =\n    { A: int }\n    member this.B = this.A\n    static member C = 1\nlet f (r: R) = r.A\n",
        1,
    ),
    (
        "type R = { A: int }\ntype R with\n    member this.B = 1\nlet f (r: R) = r.A\n",
        1,
    ),
    // In the bodies of members.
    (
        "type R = { A: int }\ntype C() =\n    member _.M(r: R) = r.A\n",
        1,
    ),
    (
        "type R =\n    { A: int }\n    member _.M(r: R) = r.A\n    member _.A = \"s\"\n",
        0,
    ),
    (
        "type R =\n    { A: int }\n    static member M(r: R) = r.A\n",
        1,
    ),
    // An extension with a field's name. F# prefers the field.
    (
        "type R = { A: int }\nmodule E =\n    type R with\n        member this.A = \"s\"\nopen E\nlet f (r: R) = r.A\n",
        0,
    ),
    // Other names for the record.
    ("type R = { A: int }\ntype T = R\nlet f (r: T) = r.A\n", 0),
    (
        "[<RequireQualifiedAccess>]\ntype R = { A: int }\nlet f (r: R) = r.A\n",
        1,
    ),
    // Records inside each other, and names in backticks.
    (
        "type R = { A: int }\ntype S = { R: R; A: string }\nlet f (s: S) = (s.R.A, s.A, s.R)\n",
        4,
    ),
    ("type R = { ``A b``: int }\nlet f (r: R) = r.``A b``\n", 1),
    ("type R = { ``A``: int }\nlet f (r: R) = r.A\n", 1),
    ("type R = { A: int }\nlet f (r: R) = r.``A``\n", 1),
    // Names bound to values with the names of fields.
    (
        "type R = { A: int }\nlet A = \"s\"\nlet f (r: R) A = (r.A, A)\n",
        1,
    ),
    // Types that refer to each other, and a recursive module.
    (
        "type R = { S: S }\nand S = { R: R; S: int }\nlet f (r: R) = (r.S.R.S.S, r.S)\n",
        5,
    ),
    (
        "module rec P =\n    let f (r: R) = r.A\n    type R = { A: int }\n",
        0,
    ),
    // A union case's field, an anonymous record and a class aren't records.
    (
        "type U = A of B: int\ntype C() =\n    member _.A = 1\nlet f (c: C) = c.A\nlet g (r: {| A: int |}) = r.A\n",
        0,
    ),
];

#[test]
fn a_field_name_with_several_meanings_is_the_receivers_field() {
    let mut wrong = Vec::new();
    for (text, named) in AMBIGUOUS {
        let mut tally = Tally::default();
        let sources = vec![("Use.fs".to_string(), format!("module M\n{text}"))];
        check(&sources, &[], &mut tally);
        wrong.append(&mut tally.wrong);
        if tally.members != *named {
            wrong.push(format!("{} names, not {named}, in\n{text}", tally.members));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Declarations of records, each with how many of its fields get a definition.
/// F# must put each of those at the same place.
const DECLARED: &[(&str, usize)] = &[
    ("type R = { A: int; mutable B: string }\n", 2),
    ("type R<'a> = { A: 'a; B: 'a list }\n", 2),
    ("type R = private { A: int }\n", 1),
    ("type R = { [<System.Obsolete>] A: int }\n", 1),
    ("[<Struct>]\ntype R = { A: int }\n", 1),
    ("type R = { S: S }\nand S = { R: R }\n", 2),
    ("module rec P =\n    type R = { A: int }\n", 1),
    ("type R =\n    { A: int }\n    member _.B = 1\n", 1),
    ("type R =\n    { A: int }\n    member _.A = 1\n", 1),
    ("type R = { ``A b``: int; ``C``: int }\n", 2),
    // F# says that the second field of a name is the first one.
    ("type R = { A: int; A: string }\n", 0),
    ("type R = { A: int; B: int; ``A``: string }\n", 1),
    ("type R = { A: int; A: string; A: int }\n", 0),
    // A spread copies fields of other types, and a later one can replace the
    // fields before it.
    ("type T = { A: int }\ntype R = { ...T; B: int }\n", 2),
    ("type T = { A: int }\ntype R = { A: string; ...T }\n", 1),
    ("type T = { A: int }\ntype R = { ...T; A: string }\n", 2),
    (
        "type T = { A: int }\ntype R = { A: string; ...T; B: int }\n",
        2,
    ),
    // F# rejects these, but keeps the fields.
    ("type R = { A: Missing }\n", 1),
    ("type R<'a, 'a> = { A: 'a }\n", 1),
    ("type R = { A: 'a }\n", 1),
    // F# keeps only one of two types with the same name.
    ("type R = { A: int }\ntype R = { A: string }\n", 0),
    ("type R = { A: int }\nand R = { B: string }\n", 0),
    ("type R = class end\ntype R = { A: string }\n", 0),
    ("type R = B | C\ntype R = { A: string }\n", 0),
    ("type R = int\ntype R = { A: string }\n", 0),
    ("type R = { A: string }\ntype R = int\n", 0),
    ("exception R\ntype R = { A: string }\n", 0),
    ("type R = { A: string }\nexception R\n", 0),
    ("type R = { A: int }\ntype R with\n    member _.B = 1\n", 1),
    (
        "type R = { A: int }\nmodule R =\n    type R = { A: int }\n",
        2,
    ),
    ("module R =\n    let x = 1\ntype R = { A: int }\n", 1),
    ("type R = { A: int }\ntype R<'a> = { A: 'a }\n", 2),
    ("[<Measure>]\ntype R = { A: int }\n", 1),
    ("[<Interface>]\ntype R = { A: int }\n", 1),
    ("[<Class>]\ntype R = { A: int }\n", 1),
    ("[<AbstractClass>]\ntype R = { A: int }\n", 1),
    ("type R = { A: R2 }\nand R2 = R\n", 1),
    ("[<Missing>]\ntype R = { A: int }\n", 1),
    (
        "type R =\n    { A: int }\n    interface System.Missing\n",
        1,
    ),
];

/// Two files with a record of the same name in the same place. F# keeps both.
#[test]
fn the_fields_of_a_record_that_two_files_declare_are_fsharps() {
    for head in ["namespace N", "module N.M", "module M"] {
        let file = |name: &str, ty| {
            let text = format!(
                "{head}\ntype R = {{ A: {ty} }}\nmodule In{ty} =\n    let f (r: R) = r.A\n"
            );
            (name.to_string(), text)
        };
        let mut tally = Tally::default();
        check(
            &[file("Lib.fs", "int"), file("Use.fs", "string")],
            &[],
            &mut tally,
        );
        assert!(tally.wrong.is_empty(), "{}", tally.wrong.join("\n"));
        assert!(tally.declared > 0, "{head}");
    }
}

#[test]
fn the_fields_that_a_record_declares_are_fsharps() {
    let mut wrong = Vec::new();
    for (text, declared) in DECLARED {
        let mut tally = Tally::default();
        let text = format!("module M\n{text}");
        check(&[("Use.fs".to_string(), text.clone())], &[], &mut tally);
        wrong.append(&mut tally.wrong);
        if tally.declared != *declared {
            wrong.push(format!(
                "{} fields, not {declared}, in\n{text}",
                tally.declared
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// F# gives no types for a file that a signature pairs with, but it does say what
/// each name in it refers to.
#[test]
fn a_field_in_a_file_with_a_signature_is_fsharps() {
    let text = "module M\ntype R = { A: int }\nlet f (r: R) = r.A\n";
    for signature in [
        "module M\ntype R = { A: int }\nval f: R -> int\n",
        "module M\ntype R\nval f: R -> int\n",
    ] {
        let sources = [
            ("Use.fsi".to_string(), signature.to_string()),
            ("Use.fs".to_string(), text.to_string()),
        ];
        let mut tally = Tally::default();
        check(&sources, &[], &mut tally);
        assert!(tally.wrong.is_empty(), "{}", tally.wrong.join("\n"));
        assert_eq!((tally.declared, tally.members), (1, 1), "{signature}");
    }
}

/// F# doesn't look at the arguments of a method that the record doesn't have.
#[test]
fn a_field_in_an_argument_that_fsharp_skips_gets_no_answer() {
    for call in [
        "r.Missing(r.N)",
        "r.Missing(1, r.N)",
        "r.N.Missing(r.N)",
        "r.Missing(r.N, fun y -> y)",
        "r.Missing(fun (s: R) -> s.N)",
        "r.Missing(a = r.N)",
        "r.Missing r.N",
        "r.Missing((r.N, 1))",
        "r.N(r.N)",
        "(r.Missing(r.N)).ToString()",
    ] {
        let text = format!("module M\ntype R = {{ N: R }}\nlet f (r: R) = {call}\n");
        let mut tally = Tally::default();
        check(&[("Use.fs".to_string(), text)], &[], &mut tally);
        assert!(tally.wrong.is_empty(), "{}", tally.wrong.join("\n"));
    }
}

#[test]
fn ill_typed_record_field_accesses_commit_only_what_fcs_kept() {
    let mut tally = Tally::default();
    for (decl, body) in ILL_TYPED {
        let sources = vec![("Use.fs".to_string(), format!("module M\n{decl}{body}"))];
        check(&sources, &[], &mut tally);
        let sources = vec![
            ("Lib.fs".to_string(), format!("module Lib\n{decl}")),
            ("Use.fs".to_string(), format!("module M\nopen Lib\n{body}")),
        ];
        check(&sources, &[], &mut tally);
    }
    assert_clean(&tally, 0);
}

/// A `private` record representation inside a nested module: its fields are
/// read inside the module, and nothing commits where FCS rejects an access
/// from outside it.
#[test]
fn a_private_record_representation_is_read_only_in_its_module() {
    let src = "module M\n\
               module Hidden =\n    \
                   type HR = private { S: int }\n    \
                   let mk () : HR = failwith \"h\"\n    \
                   let inside () = (mk ()).S\n\
               open Hidden\n\
               let outside () = (mk ()).S\n";
    let sources = vec![("Use.fs".to_string(), src.to_string())];
    let cells: Vec<Cell> = vec![
        (5, "inside".into(), true, "inside".into()),
        (7, "outside".into(), false, "outside".into()),
    ];
    let mut tally = Tally::default();
    check(&sources, &cells, &mut tally);
    assert_eq!(
        tally.committed_erroring, 0,
        "a field committed where FCS rejects it: {tally:?}"
    );
    assert_clean(&tally, 1);
}

/// A type FCS rejects as a duplicate (FS0037, or FS0249 across files) and
/// recovers by keeping one declaration: a use between or after the two
/// reads neither, a field access or a case alike.
#[test]
fn a_type_declared_twice_types_nothing_of_either() {
    let mut tally = Tally::default();
    for src in [
        "type R = { A: int }\nlet f (r: R) = r.A\ntype R = { A: string }\nlet g (r: R) = r.A\n",
        "type U = UA of int | UB\nlet f () = UA 1\ntype U = UC of string\nlet g () = UC \"s\"\nlet h u = match u with UA n -> n | _ -> 0\n",
        "type R = { A: int }\ntype U = W of R\nlet f w = match w with W r -> r.A\ntype R = { A: string }\n",
        "exception R\ntype R = { A: int }\nlet f (r: R) = r.A\n",
        "type R = { A: int }\nexception R\nlet f (r: R) = r.A\n",
        "exception R of int\ntype R = { A: int }\nlet f (r: R) = r.A\n",
    ] {
        let sources = vec![("Use.fs".to_string(), format!("module M\n{src}"))];
        check(&sources, &[], &mut tally);
    }
    // Two blocks of one namespace in a file are one container.
    let blocks = "namespace N\n\
                  type R = { A: int }\n\
                  module First =\n    \
                      let f (r: R) = r.A\n\
                  namespace N\n\
                  type R = { A: string }\n";
    check(
        &[("Use.fs".to_string(), blocks.to_string())],
        &[],
        &mut tally,
    );
    // Across files, the later file redeclaring the earlier one's type.
    let sources = vec![
        (
            "A.fs".to_string(),
            "module M\ntype R = { A: int }\nlet r0 : R = failwith \"r\"\n".to_string(),
        ),
        (
            "B.fs".to_string(),
            "module M\ntype R = { A: string }\nlet f () = r0.A\n".to_string(),
        ),
    ];
    check(&sources, &[], &mut tally);
    assert_clean(&tally, 0);
}

/// A field read woken at a binding's end decides the members chained on it in
/// the same pass of the solve as the field, before the argument checks after
/// them in the source fire: FCS reads `r.F` and then `.Length` at the access,
/// knowing `r`'s annotated type, whatever `idf 1` beside it does. A member
/// resolved only after a check that ends later in the source would be one FCS
/// could not resolve (FS0072), and the solve would then fire no check at all,
/// leaving `idf 1` and the function untyped.
///
/// The grid crosses access chains (a member on a field, on a field of a
/// field, a field of a field, a method on a field, and a control with no
/// record) with where a polymorphic argument check sits (after the access,
/// before it, nested in a later tuple) and what it checks. Each function must
/// commit, and what it commits must be FCS's.
#[test]
fn a_member_chained_on_a_field_is_resolved_before_later_checks() {
    const ACCESSES: &[(&str, &str)] = &[
        ("r: R", "r.F.Length"),
        ("q: Q", "q.G.F.Length"),
        ("q: Q", "q.G.N"),
        ("r: R", "r.F.ToUpper()"),
        ("s: string", "s.Length"),
    ];
    const CHECKS: &[&str] = &["idf 1", "idf \"s\"", "idf (idf 2.0)"];
    let mut src = String::from(
        "module M\n\
         type R = { F: string; N: int }\n\
         type Q = { G: R }\n\
         let idf x = x\n",
    );
    let mut cells: Vec<Cell> = Vec::new();
    for (param, access) in ACCESSES {
        for arg in CHECKS {
            for body in [
                format!("({access}, {arg})"),
                format!("({arg}, {access})"),
                format!("({access}, ({arg}, 0))"),
            ] {
                let line = src.matches('\n').count() as u32 + 1;
                let name = format!("f{}", cells.len());
                src.push_str(&format!("let {name} ({param}) = {body}\n"));
                cells.push((line, name, true, body));
            }
        }
    }
    let sources = vec![("Use.fs".to_string(), src)];
    let mut tally = Tally::default();
    check(&sources, &cells, &mut tally);
    assert_clean(&tally, cells.len());
}
