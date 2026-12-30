//! What the `access` accessors answer (WoofWare/borzoi#2234), held to FCS.
//!
//! A table gives each place where F# takes an access modifier, and the node whose
//! accessor is to answer it. The normaliser reads every declaration's access through
//! those accessors, so that an answer is FCS's `SynAccess` is the comparison of the two
//! trees; and the table says that the node is the one named and no other answers.

use borzoi_cst::parser::{Parse, parse, parse_sig};
use borzoi_cst::syntax::{
    AstNode, AutoProperty, Binding, ExceptionDefnDecl, ExternDecl, GetSetAccessor, GetSetMember,
    ImplicitCtor, MemberSig, ModuleOrNamespace, NestedModuleDecl, RecordRepr, SyntaxNode, TypeDefn,
    UnionRepr, ValField, ValSig,
};

use crate::common::{assert_asts_match, assert_sig_asts_match};

/// Where a modifier may be, as `@`, and whose it is there, in the order of the text.
const IMPL: &[(&str, &[&str])] = &[
    ("module @ M\nlet x = 1\n", &["ModuleOrNamespace"]),
    ("module @ rec M\nlet x = 1\n", &["ModuleOrNamespace"]),
    ("module @ N =\n  let x = 1\n", &["NestedModuleDecl"]),
    ("module @ rec N =\n  let x = 1\n", &["NestedModuleDecl"]),
    ("type @ T = int\n", &["TypeDefn"]),
    ("type @ T<'a> = 'a list\n", &["TypeDefn"]),
    ("type @ 'a T = 'a list\n", &["TypeDefn"]),
    ("type [<A>] @ T = int\n", &["TypeDefn"]),
    ("type T = int\nand @ U = int\n", &["TypeDefn"]),
    ("type @ E =\n  | A = 1\n", &["TypeDefn"]),
    ("type @ T = @ { A : int }\n", &["TypeDefn", "RecordRepr"]),
    (
        "type @ T = @ { A : int } with\n  member @ _.M = 1\n",
        &["TypeDefn", "RecordRepr", "Binding"],
    ),
    ("type @ U = @ | A | B of int\n", &["TypeDefn", "UnionRepr"]),
    ("type @ U = @ A | B of int\n", &["TypeDefn", "UnionRepr"]),
    (
        "type @ C @ () =\n  class end\n",
        &["TypeDefn", "ImplicitCtor"],
    ),
    (
        "type @ C [<A>] @ (x : int) as this =\n  member @ _.P = x\n",
        &["TypeDefn", "ImplicitCtor", "Binding"],
    ),
    ("exception @ E of int\n", &["ExceptionDefnDecl"]),
    ("exception @ E = F\n", &["ExceptionDefnDecl"]),
    ("let @ x = 1\n", &["Binding"]),
    ("let inline @ f x = x\n", &["Binding"]),
    ("let mutable @ x = 1\n", &["Binding"]),
    (
        "let rec @ f x = g x\nand @ g x = f x\n",
        &["Binding", "Binding"],
    ),
    ("let @ (|P|_|) x = None\n", &["Binding"]),
    ("let @ (+.) a b = a\n", &["Binding"]),
    ("extern int @ f(int x)\n", &["ExternDecl"]),
    (
        "type T() =\n  member @ _.M () = 1\n  static member @ N = 1\n  override @ _.O () = 1\n",
        &["Binding", "Binding", "Binding"],
    ),
    (
        "type T =\n  val @ x : int\n  val mutable @ y : int\n  @ new () = { x = 1; y = 2 }\n",
        &["ValField", "ValField", "Binding"],
    ),
    (
        "type T() =\n  member val @ P = 1\n  static member val @ Q = 1 with get, set\n",
        &["AutoProperty", "AutoProperty"],
    ),
    (
        "type T() =\n  member @ _.P with get () = 1 and set (v : int) = ()\n",
        &["GetSetMember"],
    ),
    (
        "type T() =\n  member _.P with @ get () = 1 and @ set (v : int) = ()\n",
        &["GetSetAccessor", "GetSetAccessor"],
    ),
    (
        "type T() =\n  member _.P with @ set (v : int) = () and @ get () = 1\n",
        &["GetSetAccessor", "GetSetAccessor"],
    ),
];

const SIG: &[(&str, &[&str])] = &[
    ("module @ M\nval x : int\n", &["ModuleOrNamespace"]),
    (
        "namespace N\nmodule @ M =\n  val @ x : int\n",
        &["NestedModuleDecl", "ValSig"],
    ),
    ("module M\nval inline @ f : int -> int\n", &["ValSig"]),
    ("module M\nval mutable @ x : int\n", &["ValSig"]),
    ("module M\nval @ (+.) : int -> int\n", &["ValSig"]),
    ("module M\nval @ (|P|_|) : int -> int option\n", &["ValSig"]),
    (
        "module M\ntype @ T = @ { A : int }\n",
        &["TypeDefn", "RecordRepr"],
    ),
    (
        "module M\ntype @ U = @ | A | B\n",
        &["TypeDefn", "UnionRepr"],
    ),
    ("module M\nexception @ E of int\n", &["ExceptionDefnDecl"]),
    // The accessor of the `MEMBER_SIG` and that of the `VAL_SIG` in it both answer.
    (
        "module M\ntype T =\n  member @ M : int -> int\n",
        &["MemberSig+ValSig"],
    ),
    ("module M\ntype T =\n  @ new : unit -> T\n", &["MemberSig"]),
];

/// A modifier that is there and is no declaration's own: F# ignores it, or gives it to an
/// accessor of a property that has no body.
const NOBODYS: &[&str] = &[
    "type T @ = int\n",
    "type T() =\n  member val P = 1 with @ get\n",
    "type T() =\n  member val P = 1 with get, @ set\n",
];

const MODIFIERS: [&str; 4] = ["", "private", "internal", "public"];

/// What every accessor of `node` that is there answers.
fn answers(node: &SyntaxNode, out: &mut Vec<(&'static str, String)>) {
    macro_rules! of {
        ($($ty:ident)*) => {
            $(if let Some(t) = $ty::cast(node.clone()).and_then(|n| n.access()) {
                out.push((stringify!($ty), t.text().to_owned()));
            })*
        };
    }
    of!(AutoProperty Binding ExceptionDefnDecl ExternDecl GetSetAccessor GetSetMember
        ImplicitCtor MemberSig ModuleOrNamespace NestedModuleDecl RecordRepr TypeDefn UnionRepr
        ValField ValSig);
    for child in node.children() {
        answers(&child, out);
    }
}

/// Every way to give each `@` of `text` a modifier or none, with the ones given.
fn fillings(text: &str) -> Vec<(String, Vec<&'static str>)> {
    let mut parts = text.split('@');
    let first = parts.next().unwrap().to_owned();
    parts.fold(vec![(first, Vec::new())], |filled, part| {
        let one = |(text, given): &(String, Vec<&'static str>)| {
            MODIFIERS.map(|modifier| {
                let mut given = given.clone();
                given.push(modifier);
                (format!("{text}{modifier}{part}"), given)
            })
        };
        filled.iter().flat_map(one).collect()
    })
}

fn check(table: &[(&str, &[&str])], parse: fn(&str) -> Parse, matches: fn(&str)) {
    for (text, owners) in table {
        assert_eq!(text.matches('@').count(), owners.len(), "{text}");
        for (source, given) in fillings(text) {
            let parsed = parse(&source);
            assert!(parsed.errors.is_empty(), "{source}: {:?}", parsed.errors);
            let mut wanted: Vec<(&str, String)> = owners
                .iter()
                .zip(given)
                .filter(|(_, modifier)| !modifier.is_empty())
                .flat_map(|(owner, modifier)| {
                    owner.split('+').map(|one| (one, modifier.to_owned()))
                })
                .collect();
            let mut answered = Vec::new();
            answers(&parsed.root, &mut answered);
            // A walk meets a binding's node before what the text has before it.
            wanted.sort();
            answered.sort();
            assert_eq!(answered, wanted, "{source}");
            matches(&source);
        }
    }
}

#[test]
fn an_access_modifier_is_answered_by_the_node_it_is_of() {
    check(IMPL, parse, assert_asts_match);
}

#[test]
fn an_access_modifier_in_a_signature_is_answered_by_the_node_it_is_of() {
    check(SIG, parse_sig, assert_sig_asts_match);
}

#[test]
fn a_modifier_that_is_no_declarations_is_answered_by_none() {
    for text in NOBODYS {
        for (source, _) in fillings(text) {
            let parsed = parse(&source);
            assert!(parsed.errors.is_empty(), "{source}: {:?}", parsed.errors);
            let mut answered = Vec::new();
            answers(&parsed.root, &mut answered);
            assert_eq!(answered, [], "{source}");
            assert_asts_match(&source);
        }
    }
}
