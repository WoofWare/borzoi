//! The attributes of a record's fields.
//!
//! [`fields`] is a closed list of what may stand before a field's name, each
//! spelled several ways, and a cell puts one at the first or the last of a
//! record's fields. FCS and our parser must read the cell's text alike, and
//! the lowering turns it into a tree that holds each attribute on its own
//! field, or declines it. FCS's checker accepts the text and its printing at
//! every version, and its check of the two at the version the comparison is
//! made at is the same ([`super::check_level`]).
//!
//! That comparison says which field an attribute is on and which constructor
//! it calls. The expected argument values here cover what the checker omits (#1609).

use super::duplicates::{ident, int};
use borzoi_print::names::ValueRef;
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    Args, Const, ConstructorArgs, Expr, FileContents, ImplFile, ListBody, ModuleDecl, NamedArgs,
    TypeRepr,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{
    DefaultVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check_level::{Check, SourceKind, check, compare};
use super::lower::{Decline, lower_file_strict};
use super::members::{all_check, clean, reading, report, tree_of};
use crate::common::par_map;

/// The argument values of each field prefix, built independently of lowering.
fn fields<V: Version>() -> Vec<(&'static str, Vec<ConstructorArgs<V>>)> {
    use ConstructorArgs::{List, Value};
    let one = || Expr::Const(Const::Int32(1));
    let two = || Expr::Const(Const::Int32(2));
    let string = |s: &str| Expr::Const(Const::String(s.to_owned()));
    let empty = || List(Args::Empty);
    let pair = |a, b| List(Args::Positional(Vec2::new(a, b, vec![])));
    let named = |positional, name: &str, value| {
        List(Args::Named {
            positional,
            named: NamedArgs::one(ident(name), value),
        })
    };
    vec![
        ("", vec![]),
        ("mutable ", vec![]),
        ("[<A>] ", vec![empty()]),
        ("[<A>]\n      ", vec![empty()]),
        ("[<A>] mutable ", vec![empty()]),
        ("[<A>]\n      mutable ", vec![empty()]),
        ("[<A ()>] ", vec![empty()]),
        ("[<AAttribute>] ", vec![empty()]),
        ("[<System.Obsolete>] ", vec![empty()]),
        ("[<System.Obsolete \"a\">] ", vec![Value(string("a"))]),
        ("[<System.Obsolete(\"a\")>] ", vec![Value(string("a"))]),
        ("[<System.Obsolete((\"a\"))>] ", vec![Value(string("a"))]),
        (
            "[<System.Obsolete(\"a\", false)>] ",
            vec![pair(string("a"), Expr::Const(Const::Bool(false)))],
        ),
        (
            "[<System.Obsolete((\"a\"), (false))>] ",
            vec![pair(string("a"), Expr::Const(Const::Bool(false)))],
        ),
        (
            "[<System.Obsolete(\"a\", DiagnosticId = \"b\")>] ",
            vec![named(vec![string("a")], "DiagnosticId", string("b"))],
        ),
        ("[<B 1>] ", vec![Value(one())]),
        ("[<B(1)>] ", vec![Value(one())]),
        (
            "[<B(1 : int)>] ",
            vec![Value(Expr::Typed {
                expr: Box::new(one()),
                ty: int(),
            })],
        ),
        (
            "[<B (x)>] ",
            vec![Value(Expr::Name(ValueRef::single(ident("x"))))],
        ),
        ("[<N(P = 1)>] ", vec![named(vec![], "P", one())]),
        ("[<N(1, P = 1)>] ", vec![named(vec![one()], "P", one())]),
        ("[<N(1, 2)>] ", vec![pair(one(), two())]),
        (
            "[<N([| 1; 2 |])>] ",
            vec![Value(Expr::Array(Some(Box::new(ListBody::Elements(
                Vec1::new(one(), vec![two()]),
            )))))],
        ),
        ("[<A; B 1>] ", vec![empty(), Value(one())]),
        (
            "[<A; B(1); A>] mutable ",
            vec![empty(), Value(one()), empty()],
        ),
        ("[<A>] [<B 1>] ", vec![empty(), Value(one())]),
        (
            "[<A>]\n      [<B 1>]\n      mutable ",
            vec![empty(), Value(one())],
        ),
        ("[<CompiledName \"Y\">] ", vec![Value(string("Y"))]),
        ("[<CompiledName \"Z\">] ", vec![Value(string("Z"))]),
    ]
}

/// What the texts' attributes need, before each text and its printing alike,
/// as the tree has no class: `A` and `B` as the checker's prelude has them, and
/// `N`, whose constructors take each argument the table writes.
const DECLARATIONS: &str = "\
[<System.AttributeUsage(System.AttributeTargets.All, AllowMultiple = true)>]
type AAttribute () =
    inherit System.Attribute ()
[<System.AttributeUsage(System.AttributeTargets.All, AllowMultiple = true)>]
type BAttribute (x: int) =
    inherit System.Attribute ()
[<System.AttributeUsage(System.AttributeTargets.All, AllowMultiple = true)>]
type NAttribute () =
    inherit System.Attribute ()
    new (x: int) = NAttribute ()
    new (x: int, y: int) = NAttribute ()
    new (x: int[]) = NAttribute ()
    member val P = 0 with get, set
[<Literal>]
let x = 1
";

type Cell<V> = (String, [Vec<ConstructorArgs<V>>; 2]);

/// Each of [`fields`] before the first of a record's two fields and before the
/// last, with the attributes each of the two then has.
fn cells<V: Version>() -> Vec<Cell<V>> {
    fields::<V>()
        .into_iter()
        .flat_map(|(before, args)| {
            [
                (
                    format!("type T =\n    {{ {before}X : int\n      Y : string }}\n"),
                    [args.clone(), vec![]],
                ),
                (
                    format!("type T =\n    {{ X : int\n      {before}Y : string }}\n"),
                    [vec![], args],
                ),
            ]
        })
        .collect()
}

/// Each field's attribute arguments in declaration order.
fn attributes_of<V: Version>(tree: &ImplFile<V>) -> Vec<Vec<ConstructorArgs<V>>> {
    let FileContents::AnonModule(decls) = &tree.contents else {
        panic!("a header: {tree:?}")
    };
    let [ModuleDecl::Types(defs)] = decls.decls() else {
        panic!("not one type: {tree:?}")
    };
    let [def] = defs.as_slice() else {
        panic!("not one type: {tree:?}")
    };
    let TypeRepr::Record { fields, .. } = def.repr() else {
        panic!("not a record: {tree:?}")
    };
    fields
        .as_slice()
        .iter()
        .map(|field| field.attributes.iter().map(|a| a.args.clone()).collect())
        .collect()
}

fn declared(record: &str) -> String {
    format!("{DECLARATIONS}{record}")
}

/// Each cell's printing checks as the cell does.
#[test]
fn a_fields_attributes_check_as_their_printing() {
    let cells = cells::<DefaultVersion>();
    let failures = par_map(cells.len(), |i| {
        let (text, _) = &cells[i];
        let printed = print_impl_file(&tree_of::<DefaultVersion>(text));
        let verdict = compare(
            &clean(&declared(text)),
            &check(&declared(&printed), SourceKind::File),
        )
        .to_string();
        (verdict != "same").then(|| format!("{verdict}:\n{text}--- printed ---\n{printed}"))
    });
    report(failures.into_iter().flatten().collect());
}

/// Parentheses F# reads in an attribute's arguments: around a named argument,
/// which is then a comparison, and around a list of two, which is then one
/// tuple. No attribute takes either, so F# refuses each, and its printing for
/// the same reason.
#[test]
fn a_fields_attribute_f_sharp_refuses_prints_as_one_it_refuses() {
    for before in ["[<N((P = 1))>]", "[<N(1, (P = 1))>]", "[<N((1, 2))>]"] {
        let text = format!("type T = {{ {before} X : int }}\n");
        let printed = print_impl_file(&tree_of::<DefaultVersion>(&text));
        let errors =
            [&text, &printed].map(|record| match check(&declared(record), SourceKind::File) {
                Check::Rejected(codes) => codes,
                Check::Clean(_) => panic!("FCS accepts:\n{record}"),
            });
        assert_eq!(errors[0], errors[1], "{text}--- printed ---\n{printed}");
    }
}

/// An attribute with a target is another program, `[<field: A>]` putting `A`
/// on the field where `[<A>]` puts it on the property, and is declined.
#[test]
fn a_fields_targeted_attribute_is_declined() {
    for target in ["field", "property"] {
        let text = format!("type T = {{ [<{target}: A>] X : int }}\n");
        clean(&declared(&text));
        assert_eq!(
            lower_file_strict::<DefaultVersion>(&reading(&text, DefaultVersion::LANGUAGE)).err(),
            Some(Decline("attribute target")),
            "{text}"
        );
    }
}

/// At `V`, each cell lowers to a tree with its attributes on its own field,
/// and FCS's checker accepts its text and its printing.
fn fields_at<V: Version>() {
    let cells = cells::<V>();
    let texts = par_map(cells.len(), |i| {
        let (text, attributes) = &cells[i];
        let tree = tree_of::<V>(text);
        assert_eq!(attributes_of(&tree), *attributes, "{text}");
        [declared(text), declared(&print_impl_file(&tree))]
    });
    all_check(&texts.concat(), V::LANGUAGE);
}

macro_rules! per_version {
    ($($name:ident: $version:ty;)*) => {$(
        #[test]
        fn $name() {
            fields_at::<$version>();
        }
    )*};
}

per_version! {
    fields_read_and_check_at_v4_6: V4_6;
    fields_read_and_check_at_v4_7: V4_7;
    fields_read_and_check_at_v5_0: V5_0;
    fields_read_and_check_at_v6_0: V6_0;
    fields_read_and_check_at_v7_0: V7_0;
    fields_read_and_check_at_v8_0: V8_0;
    fields_read_and_check_at_v9_0: V9_0;
    fields_read_and_check_at_v10_0: V10_0;
    fields_read_and_check_at_v11_0: V11_0;
    fields_read_and_check_at_preview: Preview;
}
