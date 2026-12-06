//! The tree admits a list of declarations exactly when FCS's checker accepts
//! it as far as its names go (FS0037): two declarations of every kind that
//! declares a name, sharing one, in every container a list sits in.
//!
//! The kinds and the containers are closed sets: every [`ModuleDecl`] that
//! declares a name, in each shape whose name F# keys differently (a value, a
//! type of each generic arity, an exception, a module, a module
//! abbreviation, an operator), and every body a list is (an anonymous
//! module, a nested or named module, a namespace, each recursive or not).
//! [`OverRefused`] names the cells where the tree refuses a pair FCS
//! accepts, and the test holds those to FCS too.

use borzoi_print::names::{
    EntityName, ExceptionName, Ident, LongIdent, Operator, ValueName, VarName,
};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AsAlias, Binding, BindingHead, Const, ExceptionDefn, Expr, ImplFile, LetBindings,
    ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, NestedModule, Pat, RecDecls, Type,
    TypeDefn, TypeRepr, UnionCase,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{DefaultVersion, LanguageVersion, Version};

use super::check::check_standalone_errors;
use crate::common::fcs_record::on_deep_stack;

type V = DefaultVersion;
type D = ModuleDecl<V>;

fn ident(s: &str) -> Ident {
    Ident::new(s).expect("an identifier")
}

fn entity(s: &str) -> EntityName {
    EntityName::new(ident(s)).expect("an entity's name")
}

fn one() -> Expr<V> {
    Expr::Const(Const::Int32(1))
}

fn group(bindings: LetBindings<V>) -> D {
    D::Let(ModuleBindings::new(bindings).expect("a module's group"))
}

fn binding(head: BindingHead<V>) -> Binding<V> {
    Binding {
        attributes: Vec::new(),
        is_inline: false,
        head,
        body: one(),
    }
}

fn let_name(name: ValueName, is_mutable: bool) -> D {
    group(LetBindings::NonRec(Box::new(binding(BindingHead::Name {
        is_mutable,
        access: None,
        name,
    }))))
}

fn function(name: ValueName, params: usize) -> Binding<V> {
    binding(BindingHead::Function {
        access: None,
        name,
        params: Vec1::from_vec(vec![Pat::Wildcard; params]).expect("a parameter"),
    })
}

fn types(defs: Vec<(&str, Vec<&str>, TypeRepr)>) -> D {
    let defs = defs
        .into_iter()
        .map(|(name, typars, repr)| {
            let typars = typars
                .into_iter()
                .map(|t| borzoi_print::names::TyparName::new(t).expect("a type variable"))
                .collect();
            TypeDefn::new(Vec::new(), None, entity(name), typars, repr).expect("a definition")
        })
        .collect();
    D::Types(Vec1::from_vec(defs).expect("a definition"))
}

fn union(cases: &[&str]) -> TypeRepr {
    let cases = cases
        .iter()
        .map(|c| {
            let name = borzoi_print::names::UnionCaseName::new(ident(c)).expect("a case's name");
            UnionCase::new(name, Vec::new()).expect("a case")
        })
        .collect();
    TypeRepr::Union(Vec1::from_vec(cases).expect("a case"))
}

fn int() -> Type {
    Type::Name(LongIdent::single(ident("int")))
}

/// Every kind of declaration, each declaring the name `x` or `X` (and, at
/// index `i`, auxiliary names of its own, so two of one kind share only it).
fn kinds(i: usize) -> Vec<(&'static str, D)> {
    let x = || ValueName::Ident(ident("x"));
    let big = || ValueName::Ident(ident("X"));
    let op = || ValueName::Operator(Operator::new("+").expect("an operator"));
    let aux = format!("Y{i}");
    vec![
        ("let x", let_name(x(), false)),
        ("let mutable x", let_name(x(), true)),
        (
            "let x _",
            group(LetBindings::NonRec(Box::new(function(x(), 1)))),
        ),
        (
            "let (x, _)",
            group(LetBindings::NonRec(Box::new(Binding {
                body: Expr::Tuple(Vec2::new(one(), one(), Vec::new())),
                ..binding(BindingHead::Pattern(Pat::Tuple(Vec2::new(
                    Pat::Name(LongIdent::single(ident("x"))),
                    Pat::Wildcard,
                    Vec::new(),
                ))))
            }))),
        ),
        (
            "let rec y _ and x",
            group(LetBindings::Rec(Vec1::new(
                function(ValueName::Ident(ident(&format!("y{i}"))), 1),
                vec![function(x(), 1)],
            ))),
        ),
        (
            "let (_ as x)",
            group(LetBindings::NonRec(Box::new(binding(
                BindingHead::Pattern(Pat::As {
                    pat: Box::new(Pat::Wildcard),
                    alias: AsAlias::Var(VarName::new(ident("x")).expect("a variable")),
                }),
            )))),
        ),
        (
            "let (x as y)",
            group(LetBindings::NonRec(Box::new(binding(
                BindingHead::Pattern(Pat::As {
                    pat: Box::new(Pat::Name(LongIdent::single(ident("x")))),
                    alias: AsAlias::Var(VarName::new(ident(&format!("y{i}"))).expect("a variable")),
                }),
            )))),
        ),
        ("let X", let_name(big(), false)),
        (
            "let (+)",
            group(LetBindings::NonRec(Box::new(function(op(), 2)))),
        ),
        (
            "let op_Addition",
            group(LetBindings::NonRec(Box::new(function(
                ValueName::Ident(ident("op_Addition")),
                2,
            )))),
        ),
        (
            "let op_Foo",
            group(LetBindings::NonRec(Box::new(function(
                ValueName::Ident(ident("op_Foo")),
                2,
            )))),
        ),
        ("union X", types(vec![("X", vec![], union(&["A", "B"]))])),
        (
            "abbreviation X",
            types(vec![("X", vec![], TypeRepr::Abbrev(int()))]),
        ),
        (
            "type X<'a>",
            types(vec![(
                "X",
                vec!["a"],
                TypeRepr::Abbrev(Type::App {
                    head: LongIdent::single(ident("list")),
                    args: Vec1::new(
                        Type::Var(
                            borzoi_print::names::TyparName::new("a").expect("a type variable"),
                        ),
                        Vec::new(),
                    ),
                }),
            )]),
        ),
        (
            "type Y and X",
            types(vec![
                (&aux, vec![], union(&["B"])),
                ("X", vec![], union(&["A"])),
            ]),
        ),
        (
            "union with case X",
            types(vec![(&aux, vec![], union(&["X"]))]),
        ),
        (
            "exception X",
            D::Exception(
                ExceptionDefn::new(
                    ExceptionName::new(ident("X")).expect("an exception's name"),
                    Vec::new(),
                )
                .expect("an exception"),
            ),
        ),
        (
            "module X",
            D::NestedModule(NestedModule {
                attributes: Vec::new(),
                access: None,
                name: entity("X"),
                body: ModuleBody::NonRec(super::one_list(vec![let_name(
                    ValueName::Ident(ident(&format!("v{i}"))),
                    false,
                )])),
            }),
        ),
        (
            "module X = List",
            D::ModuleAbbrev {
                name: ident("X"),
                target: LongIdent::single(ident("List")),
            },
        ),
    ]
}

/// A body the list sits in, and how its text wraps the list's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    Anon,
    Nested,
    NestedRec,
    Named,
    NamedRec,
    Namespace,
    NamespaceRec,
}

impl Container {
    const ALL: [Container; 7] = [
        Container::Anon,
        Container::Nested,
        Container::NestedRec,
        Container::Named,
        Container::NamedRec,
        Container::Namespace,
        Container::NamespaceRec,
    ];

    fn is_rec(self) -> bool {
        matches!(
            self,
            Container::NestedRec | Container::NamedRec | Container::NamespaceRec
        )
    }

    /// Whether the tree admits `decls` as this container's body.
    fn admits(self, decls: Vec<D>) -> bool {
        let Ok(list) = ModuleDecls::new(decls) else {
            return false;
        };
        let body = if self.is_rec() {
            match RecDecls::new(list) {
                Ok(group) => ModuleBody::Rec(group),
                Err(_) => return false,
            }
        } else {
            ModuleBody::NonRec(list)
        };
        match self {
            Container::Namespace | Container::NamespaceRec => borzoi_print::tree::Namespace::new(
                borzoi_print::tree::NamespaceName::Named(borzoi_print::names::EntityPath(
                    Vec1::new(entity("P"), Vec::new()),
                )),
                body,
            )
            .is_ok(),
            _ => true,
        }
    }

    /// The source of a file whose list's declarations print as `decls`.
    fn source(self, decls: &str) -> String {
        let indented: String = decls.lines().map(|l| format!("    {l}\n")).collect();
        match self {
            Container::Anon => decls.to_owned(),
            Container::Nested => format!("module P\n\nmodule M =\n{indented}"),
            Container::NestedRec => format!("module P\n\nmodule rec M =\n{indented}"),
            Container::Named => format!("module P\n\n{decls}"),
            Container::NamedRec => format!("module rec P\n\n{decls}"),
            Container::Namespace => format!("namespace P\n\n{decls}"),
            Container::NamespaceRec => format!("namespace rec P\n\n{decls}"),
        }
    }
}

/// A cell where the tree refuses a pair FCS accepts, sound but losing a
/// program, with why the tree does not admit it.
fn over_refused(
    a: &str,
    b: &str,
    container: Container,
    lang: LanguageVersion,
) -> Option<&'static str> {
    let pair = |p: &str, q: &str| (a == p && b == q) || (a == q && b == p);
    // The compilers before 8.0 miss a recursive group's sibling modules of one
    // name (dotnet/fsharp#6694, fixed for every version by #19913).
    if pair("module X", "module X")
        && matches!(
            container,
            Container::NestedRec | Container::NamedRec | Container::NamespaceRec
        )
        && lang < LanguageVersion::V8_0
    {
        return Some("a recursive group before 8.0 takes two modules of one name");
    }
    if pair("module X", "exception X")
        && matches!(container, Container::NestedRec | Container::NamedRec)
    {
        return Some("a recursive module takes a module and an exception of one name");
    }
    // A namespace refuses both as values (FS0201).
    if pair("let (+)", "let op_Foo")
        && !matches!(container, Container::Namespace | Container::NamespaceRec)
    {
        return Some("an operator beside a name starting op_, which may be its compiled name");
    }
    None
}

/// Each pair of [`kinds`] in each [`Container`], at `lang`: the cells where
/// the tree's verdict is not FCS's.
fn disagreements(lang: LanguageVersion) -> Vec<String> {
    let first = kinds(0);
    let second = kinds(1);
    let mut out = Vec::new();
    for (a, da) in &first {
        for (b, db) in &second {
            let text = |d: &D| {
                print_impl_file(&ImplFile::<V>::AnonModule(super::one_list(vec![d.clone()])))
            };
            let decls = format!("{}{}", text(da), text(db));
            for container in Container::ALL {
                let admitted = container.admits(vec![da.clone(), db.clone()]);
                let source = container.source(&decls);
                let errors = check_standalone_errors(&source, lang);
                let accepted = errors.is_empty();
                let expected = match over_refused(a, b, container, lang) {
                    Some(_) => (false, true),
                    None => (accepted, accepted),
                };
                if (admitted, accepted) != expected {
                    out.push(format!(
                        "{a} then {b} in {container:?} at {lang:?}: the tree {}, FCS {}\n{source}{errors:?}",
                        if admitted { "admits" } else { "refuses" },
                        if accepted { "accepts" } else { "refuses" },
                    ));
                }
            }
        }
    }
    out
}

#[test]
fn every_pair_of_declarations_is_admitted_exactly() {
    let failures = on_deep_stack(|| disagreements(DefaultVersion::LANGUAGE));
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The table at every version F# names.
#[test]
#[ignore]
fn deep_every_pair_of_declarations_is_admitted_exactly_at_every_version() {
    let failures: Vec<String> = LanguageVersion::NUMBERED
        .iter()
        .flat_map(|&lang| on_deep_stack(move || disagreements(lang)))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A type group defining one name twice: F#'s checker refuses it (FS0037),
/// and so does the tree.
#[test]
fn a_type_group_defines_each_name_once() {
    let twice = types(vec![
        ("X", vec![], union(&["A"])),
        ("X", vec![], union(&["B"])),
    ]);
    assert!(ModuleDecls::new(vec![twice]).is_err());
    let source = "type X =\n  | A\nand X =\n  | B\n";
    let errors = check_standalone_errors(source, DefaultVersion::LANGUAGE);
    assert!(
        errors.iter().any(|(_, code, _)| *code == 37),
        "FCS accepts {source}: {errors:?}"
    );
}

/// A recursive group binding one name twice: F#'s checker refuses it in a
/// module and in an expression (FS0037), and so does the tree.
#[test]
fn a_recursive_group_binds_each_name_once() {
    let x = || ValueName::Ident(ident("x"));
    let twice = LetBindings::<V>::Rec(Vec1::new(function(x(), 1), vec![function(x(), 1)]));
    assert!(ModuleBindings::new(twice.clone()).is_err());
    assert!(borzoi_print::tree::LocalBindings::new(twice).is_err());
    for source in [
        "let rec x _ = 1\nand x _ = 1\n",
        "let f () =\n    let rec x _ = 1\n    and x _ = 1\n    x 1\n",
    ] {
        let errors = check_standalone_errors(source, DefaultVersion::LANGUAGE);
        assert!(
            errors.iter().any(|(_, code, _)| *code == 37),
            "FCS accepts {source}: {errors:?}"
        );
    }
}
