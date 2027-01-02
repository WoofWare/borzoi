//! The tree admits a list of declarations only when FCS's checker accepts it
//! as far as its names go, and refuses one certainly only when FCS reports a
//! clash of names in it (FS0037).
//!
//! Two harnesses hold it there. The pair table takes two declarations of
//! every kind that declares a name, sharing one, in every container a list
//! sits in, and holds the tree's verdict to FCS's cell by cell; [`over_refused`]
//! names the cells where the tree refuses a pair FCS accepts. The list
//! generator draws lists of up to four declarations over a pool of names in
//! which each is another's derived spelling (`x` and `get_x`, `X` and
//! `XException` and `XModule`, `+` and `op_Addition` and `(+)`), with the
//! attributes that rename a declaration (`CompiledName`,
//! `CompilationRepresentation`, passed their argument by position or by
//! name) and one that does not, on a `_` binding too, which F# gives a value
//! where it is recursive, and holds every admission to FCS, and every
//! certain refusal in a list that is not recursive. A declaration the tree
//! declines wherever it is ([`declined`]) claims nothing, and a list whose
//! container's own rules refuse one of its declarations is graded by none of
//! its names. Every list the generator draws that the tree builds must print
//! and read back as itself, and, built by `push`ing its declarations one by
//! one, must be the list `new` builds from them.

use borzoi_print::names::{
    EntityName, EntityPath, EntityRef, ExceptionName, Ident, LongIdent, Operator, TyparName,
    UnionCaseName, ValueName, ValueRef, VarName,
};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    Args, AsAlias, Attribute, Binding, BindingHead, Const, ConstructorArgs, DeclRefusal,
    ExceptionDefn, Expr, FileContents, ImplFile, LetBindings, ModuleBindings, ModuleBody,
    ModuleDecl, ModuleDecls, NamedArgs, Namespace, NamespaceName, NestedModule, Pat, RecDecls,
    Type, TypeDefn, TypeRepr, UnionCase,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

use super::check::check_standalone_errors;
use super::{linear_pat, parameters, round_trips};
use crate::common::par_map;

pub(super) fn ident(s: &str) -> Ident {
    Ident::new(s).expect("an identifier")
}

pub(super) fn entity(s: &str) -> EntityName {
    EntityName::new(ident(s)).expect("an entity's name")
}

fn one<V: Version>() -> Expr<V> {
    Expr::Const(Const::Int32(1))
}

fn group<V: Version>(bindings: LetBindings<V>) -> ModuleDecl<V> {
    ModuleDecl::Let(ModuleBindings::new(bindings).expect("a module's group"))
}

fn bind<V: Version>(
    attributes: Vec<Attribute<V>>,
    head: BindingHead<V>,
    body: Expr<V>,
) -> Binding<V> {
    super::binding(attributes, false, head, body)
}

fn binding<V: Version>(head: BindingHead<V>) -> Binding<V> {
    bind(Vec::new(), head, one())
}

fn let_name<V: Version>(name: ValueName, is_mutable: bool) -> ModuleDecl<V> {
    group(LetBindings::NonRec(Box::new(binding(BindingHead::Name {
        is_mutable,
        access: None,
        name,
    }))))
}

fn function_head<V: Version>(name: ValueName, params: usize) -> BindingHead<V> {
    BindingHead::Function {
        access: None,
        name,
        params: parameters(Vec1::from_vec(vec![Pat::Wildcard; params]).expect("a parameter")),
    }
}

fn function<V: Version>(name: ValueName, params: usize) -> Binding<V> {
    binding(function_head(name, params))
}

fn typars(names: &[&str]) -> Vec<TyparName> {
    names
        .iter()
        .map(|t| TyparName::new(t).expect("a type variable"))
        .collect()
}

pub(super) fn types<V: Version>(defs: Vec<(&str, Vec<&str>, TypeRepr<V>)>) -> ModuleDecl<V> {
    let defs = defs
        .into_iter()
        .map(|(name, vars, repr)| {
            TypeDefn::new(Vec::new(), None, entity(name), typars(&vars), repr)
                .expect("a definition")
        })
        .collect();
    ModuleDecl::Types(Vec1::from_vec(defs).expect("a definition"))
}

pub(super) fn union<V: Version>(cases: &[&str]) -> TypeRepr<V> {
    let cases = cases
        .iter()
        .map(|c| {
            let name = UnionCaseName::new(ident(c)).expect("a case's name");
            UnionCase::new(name, Vec::new()).expect("a case")
        })
        .collect();
    TypeRepr::Union {
        cases: Vec1::from_vec(cases).expect("a case"),
        members: Vec::new(),
    }
}

pub(super) fn int() -> Type {
    Type::Name(EntityRef::single(ident("int")))
}

pub(super) fn list_of_a<V: Version>() -> TypeRepr<V> {
    TypeRepr::Abbrev(Type::App {
        head: EntityRef::single(ident("list")),
        args: Vec1::new(
            Type::Var(TyparName::new("a").expect("a type variable")),
            Vec::new(),
        ),
    })
}

pub(super) fn exception<V: Version>(name: &str) -> ModuleDecl<V> {
    ModuleDecl::Exception(
        ExceptionDefn::new(
            ExceptionName::new(ident(name)).expect("an exception's name"),
            Vec::new(),
        )
        .expect("an exception"),
    )
}

pub(super) fn module<V: Version>(
    name: &str,
    attributes: Vec<Attribute<V>>,
    value: &str,
) -> ModuleDecl<V> {
    ModuleDecl::NestedModule(NestedModule {
        doc: None,
        attributes,
        access: None,
        name: entity(name),
        body: ModuleBody::NonRec(super::one_list(vec![let_name(
            ValueName::Ident(ident(value)),
            false,
        )])),
    })
}

/// Every kind of declaration, each declaring the name `x` or `X` (and, at
/// index `i`, auxiliary names of its own, so two of one kind share only it).
pub(super) fn kinds<V: Version>(i: usize) -> Vec<(&'static str, ModuleDecl<V>)> {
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
            group(LetBindings::NonRec(Box::new(bind(
                Vec::new(),
                BindingHead::Pattern(linear_pat(Pat::Tuple(Vec2::new(
                    Pat::Name(ValueRef::single(ident("x"))),
                    Pat::Wildcard,
                    Vec::new(),
                )))),
                Expr::Tuple(Vec2::new(one(), one(), Vec::new())),
            )))),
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
                BindingHead::Pattern(linear_pat(Pat::As {
                    pat: Box::new(Pat::Wildcard),
                    alias: AsAlias::Var(VarName::new(ident("x")).expect("a variable")),
                })),
            )))),
        ),
        (
            "let (x as y)",
            group(LetBindings::NonRec(Box::new(binding(
                BindingHead::Pattern(linear_pat(Pat::As {
                    pat: Box::new(Pat::Name(ValueRef::single(ident("x")))),
                    alias: AsAlias::Var(VarName::new(ident(&format!("y{i}"))).expect("a variable")),
                })),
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
        ("type X<'a>", types(vec![("X", vec!["a"], list_of_a())])),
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
        ("exception X", exception("X")),
        ("module X", module("X", Vec::new(), &format!("v{i}"))),
        (
            "module X = List",
            ModuleDecl::ModuleAbbrev {
                name: ident("X"),
                target: EntityRef::single(ident("List")),
            },
        ),
        (
            "let get_x _",
            group(LetBindings::NonRec(Box::new(function(
                ValueName::Ident(ident("get_x")),
                1,
            )))),
        ),
        (
            "let set_x _",
            group(LetBindings::NonRec(Box::new(function(
                ValueName::Ident(ident("set_x")),
                1,
            )))),
        ),
        (
            "CompiledName x",
            group(LetBindings::NonRec(Box::new(bind(
                vec![string_attribute(&["CompiledName"], "x")],
                function_head(ValueName::Ident(ident(&format!("z{i}"))), 1),
                one(),
            )))),
        ),
        (
            "CompiledName x value",
            group(LetBindings::NonRec(Box::new(bind(
                vec![string_attribute(&["CompiledName"], "x")],
                BindingHead::Name {
                    is_mutable: false,
                    access: None,
                    name: ValueName::Ident(ident(&format!("u{i}"))),
                },
                one(),
            )))),
        ),
        (
            "union XException",
            types(vec![("XException", vec![], union(&["A"]))]),
        ),
        (
            "module XModule",
            module("XModule", Vec::new(), &format!("v{i}")),
        ),
        (
            "ModuleSuffix module X",
            module("X", vec![module_suffix()], &format!("v{i}")),
        ),
        (
            "CompiledName op_Addition",
            group(LetBindings::NonRec(Box::new(bind(
                vec![string_attribute(&["CompiledName"], "op_Addition")],
                function_head(ValueName::Ident(ident(&format!("w{i}"))), 1),
                one(),
            )))),
        ),
        (
            "CompiledName X type",
            ModuleDecl::Types(Vec1::new(
                TypeDefn::new(
                    vec![string_attribute(&["CompiledName"], "X")],
                    None,
                    entity(&format!("Z{i}")),
                    Vec::new(),
                    union(&["A"]),
                )
                .expect("a definition"),
                Vec::new(),
            )),
        ),
        (
            "Literal x",
            group(LetBindings::NonRec(Box::new(bind(
                vec![Attribute {
                    name: EntityRef::single(ident("Literal")),
                    args: ConstructorArgs::List(Args::Empty),
                }],
                BindingHead::Name {
                    is_mutable: false,
                    access: None,
                    name: x(),
                },
                one(),
            )))),
        ),
        (
            "let x = fun",
            group(LetBindings::NonRec(Box::new(bind(
                Vec::new(),
                BindingHead::Name {
                    is_mutable: false,
                    access: None,
                    name: x(),
                },
                Expr::Lambda {
                    params: parameters(Vec1::new(Pat::Wildcard, Vec::new())),
                    body: Box::new(one()),
                },
            )))),
        ),
        (
            "let ``x y``",
            let_name(ValueName::Ident(ident("x y")), false),
        ),
        (
            "let ``get_x y`` _",
            group(LetBindings::NonRec(Box::new(function(
                ValueName::Ident(ident("get_x y")),
                1,
            )))),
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

/// What the tree makes of a list in a container.
#[derive(Debug)]
enum Verdict {
    Admits,
    /// The list refuses it, saying why.
    Refuses(DeclRefusal),
    /// The container refuses the list, for a reason not its names'.
    Elsewhere,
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

    /// The tree's verdict on `decls` as this container's body. The
    /// container's own rules are read on each declaration alone too, as F#'s
    /// checker may report a breach of them in place of a clash.
    fn verdict<V: Version>(self, decls: Vec<ModuleDecl<V>>) -> Verdict {
        let breaks_rules = |d: &ModuleDecl<V>| matches!(ModuleDecls::new(vec![d.clone()]), Ok(list) if !self.holds(list.clone()));
        if decls.iter().any(breaks_rules) {
            return Verdict::Elsewhere;
        }
        match ModuleDecls::new(decls) {
            Ok(list) if self.holds(list.clone()) => Verdict::Admits,
            Ok(_) => Verdict::Elsewhere,
            Err(why) => Verdict::Refuses(why),
        }
    }

    /// Whether the tree takes `list` as this container's body.
    fn holds<V: Version>(self, list: ModuleDecls<V>) -> bool {
        let body = if self.is_rec() {
            match RecDecls::new(list) {
                Ok(group) => ModuleBody::Rec(group),
                Err(_) => return false,
            }
        } else {
            ModuleBody::NonRec(list)
        };
        match self {
            Container::Namespace | Container::NamespaceRec => {
                let name = NamespaceName::Named(EntityPath(Vec1::new(entity("P"), Vec::new())));
                Namespace::new(name, body).is_ok()
            }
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

/// Whether the tree refuses for a clash F#'s checker certainly reports,
/// rather than one it may.
fn certain(why: &DeclRefusal) -> bool {
    !matches!(
        why,
        DeclRefusal::MayDuplicateValue(_)
            | DeclRefusal::MayDuplicateEntity(_)
            | DeclRefusal::WildcardMayClaimValue
    ) && !declined(why)
}

/// Whether the tree refuses a declaration wherever it is, claiming nothing
/// about the list it was to join.
fn declined(why: &DeclRefusal) -> bool {
    matches!(
        why,
        DeclRefusal::UnreadableName(_) | DeclRefusal::UnmodelledName(_)
    )
}

/// Whether the tree declines one of `decls` wherever it is: a list holding
/// it claims nothing, and it prints in no list.
fn declines_one<V: Version>(decls: &[ModuleDecl<V>]) -> bool {
    decls
        .iter()
        .any(|d| matches!(ModuleDecls::new(vec![d.clone()]), Err(why) if declined(&why)))
}

/// Whether F#'s checker reports a clash of names (FS0037) among `errors`.
fn clashes(errors: &[(u64, i64, String)]) -> bool {
    errors.iter().any(|(_, code, _)| *code == 37)
}

/// The declarations' text, each printed as a list of its own.
fn text<V: Version>(decls: &[ModuleDecl<V>]) -> String {
    decls
        .iter()
        .map(|d| {
            print_impl_file(&ImplFile::<V>::from(FileContents::AnonModule(
                super::one_list(vec![d.clone()]),
            )))
        })
        .collect()
}

/// Whether what a kind claims depends on what the tree cannot see, so that
/// it refuses a pair of it only as one F# may refuse.
fn uncertain(a: &str, b: &str) -> bool {
    const KINDS: [&str; 9] = [
        "let (x, _)",
        "let (_ as x)",
        "let (x as y)",
        "CompiledName x",
        "CompiledName x value",
        "CompiledName op_Addition",
        "CompiledName X type",
        "ModuleSuffix module X",
        "let x = fun",
    ];
    // Two modules of one name clash by it, whatever their attributes.
    let modules = a.ends_with("module X") && b.ends_with("module X");
    // A value claims its getter and setter only as F# may, which spells the
    // value's name by rules the tree does not model.
    let accessor = |k: &str| matches!(k, "let get_x _" | "let set_x _");
    accessor(a) != accessor(b) || !modules && (KINDS.contains(&a) || KINDS.contains(&b))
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
    let module_name = |k: &str| match k {
        "module X" | "ModuleSuffix module X" => Some("X"),
        "module XModule" => Some("XModule"),
        _ => None,
    };
    let modules = module_name(a).is_some() && module_name(a) == module_name(b);
    if modules && container.is_rec() && lang < LanguageVersion::V8_0 {
        return Some("a recursive group before 8.0 takes two modules of one name");
    }
    if pair("module X", "exception X")
        && matches!(container, Container::NestedRec | Container::NamedRec)
    {
        return Some("a recursive module takes a module and an exception of one name");
    }
    // A recursive group checks its entities against each other only by the
    // names F# keys them by afterwards.
    if container.is_rec() && a == "union XException" && b == "exception X" {
        return Some("a recursive group does not check an exception's compiled name");
    }
    if container.is_rec() && pair("module XModule", "ModuleSuffix module X") {
        return Some("a recursive group does not check a module's suffixed name");
    }
    // A type's compiled name is checked only against the entities after it,
    // and against none of them in a recursive group.
    const ENTITY_X: [&str; 6] = [
        "union X",
        "abbreviation X",
        "type Y and X",
        "exception X",
        "module X",
        "ModuleSuffix module X",
    ];
    let x_entity = |k: &str| ENTITY_X.contains(&k) || k == "CompiledName X type";
    if (b == "CompiledName X type" && x_entity(a))
        || (container.is_rec() && a == "CompiledName X type" && x_entity(b))
    {
        return Some("a type whose attribute may rename it after an entity of that name");
    }
    if a == "CompiledName X type" && b == "ModuleSuffix module X" {
        return Some("a type whose attribute may rename it before a module it may suffix");
    }
    // A namespace refuses values (FS0201).
    let values = !matches!(container, Container::Namespace | Container::NamespaceRec);
    if values && pair("let x = fun", "let get_x _") {
        return Some("a value F# may compile as a function, with no getter");
    }
    if pair("ModuleSuffix module X", "exception X") {
        return Some("a module whose attribute may suffix its name beside an exception of it");
    }
    None
}

/// The kinds the tree declines wherever they are ([`declined`]), so that a
/// pair holding one is no cell: each names what F# spells by rules the tree
/// does not model.
const DECLINED_KINDS: [&str; 2] = ["let op_Addition", "let op_Foo"];

/// Whether what [`over_refused`] expects of a cell differs between language
/// versions.
fn depends_on_version(a: &str, b: &str, container: Container) -> bool {
    let at = |lang| over_refused(a, b, container, lang);
    let first = at(LanguageVersion::V4_6);
    LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .any(|lang| at(lang) != first)
}

/// Each pair of [`kinds`] in each [`Container`] that `cell` selects, at `V`:
/// the cells where the tree's verdict is not FCS's, and each kind the tree
/// declines on its own that [`DECLINED_KINDS`] does not name, or the
/// reverse.
fn disagreements<V: Version>(cell: fn(&str, &str, Container) -> bool) -> Vec<String> {
    let lang = V::LANGUAGE;
    let first = kinds::<V>(0);
    let second = kinds::<V>(1);
    let misdeclined: Vec<String> = first
        .iter()
        .chain(&second)
        .filter(|(k, d)| declines_one(std::slice::from_ref(d)) != DECLINED_KINDS.contains(k))
        .map(|(k, d)| {
            format!(
                "{k} at {lang:?}: the tree's verdict on it alone is {:?}",
                ModuleDecls::new(vec![d.clone()])
            )
        })
        .collect();
    let cells: Vec<(usize, usize, Container)> = (0..first.len())
        .flat_map(|a| (0..second.len()).flat_map(move |b| Container::ALL.map(|c| (a, b, c))))
        .filter(|&(a, b, c)| cell(first[a].0, second[b].0, c))
        .collect();
    par_map(cells.len(), |n| {
        let (i, j, container) = cells[n];
        let (a, da) = &first[i];
        let (b, db) = &second[j];
        let pair = vec![da.clone(), db.clone()];
        if DECLINED_KINDS.contains(a) || DECLINED_KINDS.contains(b) {
            return None;
        }
        let verdict = container.verdict(pair.clone());
        let source = container.source(&text(&pair));
        let errors = check_standalone_errors(&source, lang);
        let accepted = errors.is_empty();
        // Where F# reports a clash, the tree refuses certainly, but for a
        // kind whose claims it cannot see; where F# accepts, a refusal is a
        // loss, pinned in `over_refused`, and one of a list that is not
        // recursive says F# may refuse.
        let agrees = match (verdict, over_refused(a, b, container, lang)) {
            (Verdict::Admits, None) => accepted,
            (Verdict::Refuses(why), None) => {
                clashes(&errors) && (container.is_rec() || certain(&why) || uncertain(a, b))
            }
            (Verdict::Refuses(why), Some(_)) => accepted && (container.is_rec() || !certain(&why)),
            (Verdict::Admits, Some(_)) => false,
            (Verdict::Elsewhere, _) => !accepted,
        };
        (!agrees).then(|| {
            format!(
                "{a} then {b} in {container:?} at {lang:?}: FCS {}\n{source}{errors:?}",
                if accepted { "accepts" } else { "refuses" },
            )
        })
    })
    .into_iter()
    .flatten()
    .chain(misdeclined)
    .collect()
}

#[test]
fn every_pair_of_declarations_is_admitted_exactly() {
    let failures = disagreements::<DefaultVersion>(|_, _, _| true);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Value names, each another's derived spelling: a value's property getter
/// and setter (`get_x`, `set_x`), operators' compiled names, one of them a
/// name of [`OPERATORS`], and display names, quoted (``` ``x y`` ```, also
/// holding parentheses), quoted or not as F# decides (`type`, `params`) or
/// an operator's (`(+)`), with their getters'.
const VALUE_NAMES: &[&str] = &[
    "x",
    "get_x",
    "set_x",
    "X",
    "get_X",
    "x y",
    "get_x y",
    "op_Addition",
    "op_PipeRight",
    "op_PlusPlus",
    "get_op_Addition",
    "(+)",
    "get_(+)",
    "x (y)",
    "get_x (y)",
    "type",
    "get_type",
    "params",
    "get_params",
];

/// Lower-case value names, which no union case or exception of the pools
/// takes, so a pattern holding one binds it.
const PATTERN_NAMES: &[&str] = &["x", "get_x", "set_x"];

/// Operators, with special compiled names and spelled-out ones.
const OPERATORS: &[&str] = &["+", "|>", "++", "@", "<<<", "+++"];

/// Entity names, each another's derived spelling: an exception's compiled
/// name (`XException`) and a module's beside a type (`XModule`).
const ENTITY_NAMES: &[&str] = &["X", "XException", "XModule", "XModuleModule", "Y"];

/// The names an attribute's argument spells: any of the pools'.
fn attribute_target() -> impl Strategy<Value = &'static str> {
    prop::sample::select(
        VALUE_NAMES
            .iter()
            .chain(ENTITY_NAMES)
            .copied()
            .collect::<Vec<_>>(),
    )
}

/// `[<name(param = arg)>]`
pub(super) fn named_attribute<V: Version>(name: &str, param: &str, arg: Expr<V>) -> Attribute<V> {
    Attribute {
        name: EntityRef::single(ident(name)),
        args: ConstructorArgs::List(Args::Named {
            positional: Vec::new(),
            named: NamedArgs::one(ident(param), arg),
        }),
    }
}

pub(super) fn string_attribute<V: Version>(name: &[&str], arg: &str) -> Attribute<V> {
    let segments: Vec<Ident> = name.iter().map(|s| ident(s)).collect();
    Attribute {
        name: EntityRef::Plain(LongIdent(Vec1::from_vec(segments).expect("a name"))),
        args: ConstructorArgs::Value(Expr::Const(Const::String(arg.to_owned()))),
    }
}

/// No attribute, `CompiledName`, which renames, passed a name of the pools
/// by position or by name, or `Obsolete`, which does not.
fn value_attributes<V: Version>() -> impl Strategy<Value = Vec<Attribute<V>>> {
    let string = |n: &str| Expr::Const(Const::String(n.to_owned()));
    prop_oneof![
        3 => Just(Vec::new()),
        1 => attribute_target().prop_map(|n| vec![string_attribute(&["CompiledName"], n)]),
        1 => attribute_target()
            .prop_map(move |n| vec![named_attribute("CompiledName", "compiledName", string(n))]),
        1 => attribute_target().prop_map(|n| vec![string_attribute(&["System", "Obsolete"], n)]),
    ]
}

pub(super) fn module_suffix_flags<V: Version>() -> Expr<V> {
    Expr::Name(ValueRef::Plain(LongIdent(Vec1::new(
        ident("CompilationRepresentationFlags"),
        vec![ident("ModuleSuffix")],
    ))))
}

pub(super) fn module_suffix<V: Version>() -> Attribute<V> {
    Attribute {
        name: EntityRef::single(ident("CompilationRepresentation")),
        args: ConstructorArgs::Value(module_suffix_flags()),
    }
}

/// `CompilationRepresentation`, passed `ModuleSuffix` by position or by
/// name.
fn module_suffix_attribute<V: Version>() -> impl Strategy<Value = Attribute<V>> {
    prop_oneof![
        Just(module_suffix()),
        Just(named_attribute(
            "CompilationRepresentation",
            "flags",
            module_suffix_flags()
        )),
    ]
}

fn value_name() -> impl Strategy<Value = ValueName> {
    prop_oneof![
        3 => prop::sample::select(VALUE_NAMES).prop_map(|n| ValueName::Ident(ident(n))),
        1 => prop::sample::select(OPERATORS)
            .prop_map(|o| ValueName::Operator(Operator::new(o).expect("an operator"))),
    ]
}

/// `[attributes] _ = 1`
fn wildcard_binding<V: Version>(attributes: Vec<Attribute<V>>) -> Binding<V> {
    bind(
        attributes,
        BindingHead::Pattern(linear_pat(Pat::Wildcard)),
        one(),
    )
}

/// A declaration naming names of the pools.
fn declaration<V: Version>() -> impl Strategy<Value = ModuleDecl<V>> {
    let entity_name = || prop::sample::select(ENTITY_NAMES);
    prop_oneof![
        (
            value_name(),
            any::<bool>(),
            any::<bool>(),
            value_attributes()
        )
            .prop_map(|(name, is_mutable, lambda, attrs)| {
                let is_mutable = is_mutable && matches!(name, ValueName::Ident(_));
                // A lambda's value F# compiles as a function, with no getter.
                // A mutable one F# refuses generic (FS0030), so it takes a
                // constant.
                let body = if lambda && !is_mutable {
                    Expr::Lambda {
                        params: parameters(Vec1::new(Pat::Wildcard, Vec::new())),
                        body: Box::new(one()),
                    }
                } else {
                    one()
                };
                group(LetBindings::NonRec(Box::new(bind(
                    attrs,
                    BindingHead::Name {
                        is_mutable,
                        access: None,
                        name,
                    },
                    body,
                ))))
            },),
        (value_name(), value_attributes()).prop_map(|(name, attrs)| {
            let params = if matches!(name, ValueName::Operator(_)) {
                2
            } else {
                1
            };
            group(LetBindings::NonRec(Box::new(bind(
                attrs,
                function_head(name, params),
                one(),
            ))))
        }),
        prop::sample::select(PATTERN_NAMES).prop_map(|n| {
            group(LetBindings::NonRec(Box::new(bind(
                Vec::new(),
                BindingHead::Pattern(linear_pat(Pat::Tuple(Vec2::new(
                    Pat::Name(ValueRef::single(ident(n))),
                    Pat::Wildcard,
                    Vec::new(),
                )))),
                Expr::Tuple(Vec2::new(one(), one(), Vec::new())),
            ))))
        }),
        (value_name(), value_name()).prop_filter_map("F# refuses the group", |(a, b)| {
            let params = |n: &ValueName| {
                if matches!(n, ValueName::Operator(_)) {
                    2
                } else {
                    1
                }
            };
            let (pa, pb) = (params(&a), params(&b));
            let rec = LetBindings::Rec(Vec1::new(function(a, pa), vec![function(b, pb)]));
            ModuleBindings::new(rec).ok().map(ModuleDecl::Let)
        }),
        // A `_` binding, of a `let` or of a `let rec` group of its own. F#
        // gives a recursive one a value, which `CompiledName` renames.
        (any::<bool>(), value_attributes()).prop_map(|(is_rec, attrs)| {
            let wildcard = wildcard_binding(attrs);
            group(if is_rec {
                LetBindings::Rec(Vec1::new(wildcard, Vec::new()))
            } else {
                LetBindings::NonRec(Box::new(wildcard))
            })
        }),
        // A `_` binding beside a function in one `let rec` group, before it
        // or after. A group the tree refuses on its own prints in no list,
        // so none is drawn: `compiled_name_wildcard` holds FCS on those.
        (value_name(), value_attributes(), any::<bool>()).prop_filter_map(
            "the tree refuses the group",
            |(name, attrs, first)| {
                let params = if matches!(name, ValueName::Operator(_)) {
                    2
                } else {
                    1
                };
                let (wildcard, named) = (wildcard_binding(attrs), function(name, params));
                let (a, b) = if first {
                    (wildcard, named)
                } else {
                    (named, wildcard)
                };
                let both = group(LetBindings::Rec(Vec1::new(a, vec![b])));
                ModuleDecls::new(vec![both.clone()]).is_ok().then_some(both)
            },
        ),
        (entity_name(), prop::option::of(attribute_target())).prop_map(|(n, renamed)| {
            let attributes = renamed
                .map(|r| vec![string_attribute(&["CompiledName"], r)])
                .unwrap_or_default();
            let def = TypeDefn::new(attributes, None, entity(n), Vec::new(), union(&["A"]))
                .expect("a definition");
            ModuleDecl::Types(Vec1::new(def, Vec::new()))
        }),
        entity_name().prop_map(|n| types(vec![(n, vec![], TypeRepr::Abbrev(int()))])),
        entity_name().prop_map(|n| types(vec![(n, vec!["a"], list_of_a())])),
        entity_name().prop_map(exception),
        (entity_name(), prop::option::of(module_suffix_attribute()))
            .prop_map(|(n, suffix)| module(n, suffix.into_iter().collect(), "v")),
        entity_name().prop_map(|n| ModuleDecl::ModuleAbbrev {
            name: ident(n),
            target: EntityRef::single(ident("List")),
        }),
    ]
}

fn list<V: Version>() -> impl Strategy<Value = (Vec<ModuleDecl<V>>, Container)> {
    (
        prop::collection::vec(declaration::<V>(), 1..=4),
        prop::sample::select(Container::ALL.to_vec()),
    )
}

/// Case `i` of `seed`'s lists.
fn case<V: Version>(seed: u64, i: usize) -> (Vec<ModuleDecl<V>>, Container) {
    let mut bytes = [0u8; 32];
    bytes[..8].copy_from_slice(&seed.to_le_bytes());
    bytes[8..16].copy_from_slice(&(i as u64).to_le_bytes());
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::from_seed(RngAlgorithm::ChaCha, &bytes),
    );
    list::<V>()
        .new_tree(&mut runner)
        .unwrap_or_else(|e| panic!("list {i} of seed {seed}: {e}"))
        .current()
}

/// `cases` lists at `V` drawn from `seed`: those where the tree admits what
/// FCS refuses, or, in a list that is not recursive, certainly refuses what
/// it accepts.
fn list_disagreements<V: Version>(cases: usize, seed: u64) -> Vec<String> {
    let lang = V::LANGUAGE;
    par_map(cases, |i| {
        let (decls, container) = case::<V>(seed, i);
        if declines_one(&decls) {
            return None;
        }
        let verdict = container.verdict(decls.clone());
        if matches!(verdict, Verdict::Elsewhere) {
            return None;
        }
        let source = container.source(&text(&decls));
        let errors = check_standalone_errors(&source, lang);
        let accepted = errors.is_empty();
        // A list the tree builds prints, and reads back, as itself.
        if let Ok(list) = ModuleDecls::new(decls.clone())
            && let Err(why) = round_trips(&ImplFile::from(FileContents::AnonModule(list)))
        {
            return Some(format!("list {i} of seed {seed} does not round-trip: {why}"));
        }
        let agrees = match &verdict {
            Verdict::Admits => accepted,
            Verdict::Refuses(why) if certain(why) && !container.is_rec() => clashes(&errors),
            Verdict::Refuses(_) | Verdict::Elsewhere => true,
        };
        (!agrees).then(|| {
            format!(
                "list {i} of seed {seed} in {container:?} at {lang:?}: the tree {verdict:?}, FCS {}\n{source}{errors:?}",
                if accepted { "accepts" } else { "refuses" },
            )
        })
    })
    .into_iter()
    .flatten()
    .collect()
}

fn cases(default: usize) -> usize {
    std::env::var("BORZOI_PRINT_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn seed(default: u64) -> u64 {
    std::env::var("BORZOI_PRINT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

#[test]
fn every_drawn_list_is_admitted_soundly() {
    let failures = list_disagreements::<DefaultVersion>(cases(512), seed(1));
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            #[ignore = "deep twin of every_pair_of_declarations_is_admitted_exactly"]
            fn deep_every_pair_of_declarations_is_admitted_exactly() {
                let failures = disagreements::<$version>(|_, _, _| true);
                assert!(failures.is_empty(), "{}", failures.join("\n\n"));
            }

            /// The cells whose expectation depends on the version, at this
            /// one: the few CI runs at every version.
            #[test]
            fn each_version_dependent_pair_is_admitted_exactly() {
                let some = kinds::<$version>(0).iter().any(|(a, _)| {
                    kinds::<$version>(1).iter().any(|(b, _)| {
                        Container::ALL.into_iter().any(|c| depends_on_version(a, b, c))
                    })
                });
                assert!(some, "no cell's expectation depends on the version");
                let failures = disagreements::<$version>(depends_on_version);
                assert!(failures.is_empty(), "{}", failures.join("\n\n"));
            }

            #[test]
            #[ignore = "deep twin of every_drawn_list_is_admitted_soundly"]
            fn deep_every_drawn_list_is_admitted_soundly() {
                let fresh = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("after the epoch")
                    .as_nanos() as u64;
                let failures = list_disagreements::<$version>(cases(4096), seed(fresh));
                assert!(failures.is_empty(), "{}", failures.join("\n\n"));
            }
        }
    )*};
}

per_version! {
    v4_6: V4_6;
    v4_7: V4_7;
    v5_0: V5_0;
    v6_0: V6_0;
    v7_0: V7_0;
    v8_0: V8_0;
    v9_0: V9_0;
    v10_0: V10_0;
    v11_0: V11_0;
    preview: Preview;
}

/// A type group defining one name twice: F#'s checker refuses it (FS0037),
/// and so does the tree.
#[test]
fn a_type_group_defines_each_name_once() {
    let twice = types::<DefaultVersion>(vec![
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

/// A recursive group binding one name twice, or an operator beside its
/// compiled name: F#'s checker refuses it in a module and in an expression
/// (FS0037), and so does the tree.
#[test]
fn a_recursive_group_binds_each_name_once() {
    let x = || ValueName::Ident(ident("x"));
    let plus = || ValueName::Operator(Operator::new("+").expect("an operator"));
    let op_addition = || ValueName::Ident(ident("op_Addition"));
    for twice in [
        LetBindings::<DefaultVersion>::Rec(Vec1::new(function(x(), 1), vec![function(x(), 1)])),
        LetBindings::Rec(Vec1::new(
            function(plus(), 2),
            vec![function(op_addition(), 2)],
        )),
        LetBindings::Rec(Vec1::new(
            function(op_addition(), 2),
            vec![function(plus(), 2)],
        )),
    ] {
        assert!(ModuleBindings::new(twice.clone()).is_err(), "{twice:?}");
        assert!(
            borzoi_print::tree::LocalBindings::new(twice.clone()).is_err(),
            "{twice:?}"
        );
    }
    for source in [
        "let rec x _ = 1\nand x _ = 1\n",
        "let f () =\n    let rec x _ = 1\n    and x _ = 1\n    x 1\n",
        "let rec (+) a b = a\nand op_Addition a b = b\n",
        "let f () =\n    let rec op_Addition a b = a\n    and (+) a b = b\n    1 + 2\n",
    ] {
        let errors = check_standalone_errors(source, DefaultVersion::LANGUAGE);
        assert!(
            errors.iter().any(|(_, code, _)| *code == 37),
            "FCS accepts {source}: {errors:?}"
        );
    }
}

/// An attribute whose one argument the tree cannot read may be
/// `CompiledName` naming anything, so the value or type it marks is refused
/// even alone, and the declarations after it need not be.
#[test]
fn an_unreadable_attribute_refuses_what_it_marks() {
    let flags = Attribute::<DefaultVersion> {
        name: EntityRef::single(ident("MethodImpl")),
        args: ConstructorArgs::Value(Expr::Name(ValueRef::Plain(LongIdent(Vec1::new(
            ident("MethodImplOptions"),
            vec![ident("NoInlining")],
        ))))),
    };
    let marked = group(LetBindings::NonRec(Box::new(bind(
        vec![flags.clone()],
        function_head(ValueName::Ident(ident("f")), 1),
        one(),
    ))));
    assert_eq!(
        ModuleDecls::new(vec![marked]),
        Err(DeclRefusal::UnreadableName("MethodImpl".to_owned()))
    );
    let def = TypeDefn::new(vec![flags], None, entity("T"), Vec::new(), union(&["A"]))
        .expect("a definition");
    assert_eq!(
        ModuleDecls::new(vec![ModuleDecl::Types(Vec1::new(def, Vec::new()))]),
        Err(DeclRefusal::UnreadableName("MethodImpl".to_owned()))
    );
}

/// Every order of a type, a module of its name, and a module of the name F#
/// gives that one beside the type: the type suffixes the module wherever it
/// sits in the list, so the two modules clash in each order (FS0037).
#[test]
fn a_companion_module_claims_its_suffixed_name() {
    type V = DefaultVersion;
    let decls: [(&str, ModuleDecl<V>); 3] = [
        ("union X", types(vec![("X", vec![], union(&["A"]))])),
        ("module X", module("X", Vec::new(), "v0")),
        ("module XModule", module("XModule", Vec::new(), "v1")),
    ];
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let failures: Vec<String> = par_map(orders.len(), |n| {
        let list: Vec<ModuleDecl<V>> = orders[n].iter().map(|&k| decls[k].1.clone()).collect();
        let names: Vec<&str> = orders[n].iter().map(|&k| decls[k].0).collect();
        let source = text(&list);
        let errors = check_standalone_errors(&source, V::LANGUAGE);
        let refused = errors.iter().any(|(_, code, _)| *code == 37);
        let verdict = Container::Anon.verdict(list);
        let agrees = refused && matches!(&verdict, Verdict::Refuses(why) if certain(why));
        (!agrees).then(|| format!("{names:?}: the tree {verdict:?}\n{source}{errors:?}"))
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A declaration whose values claim each other's names: F#'s checker refuses
/// it (FS0037), and so does the tree, which reads `x` as claiming `get_x`.
#[test]
fn a_declaration_claims_no_name_twice() {
    let both = group::<DefaultVersion>(LetBindings::NonRec(Box::new(bind(
        Vec::new(),
        BindingHead::Pattern(linear_pat(Pat::Tuple(Vec2::new(
            Pat::Name(ValueRef::single(ident("x"))),
            Pat::Name(ValueRef::single(ident("get_x"))),
            Vec::new(),
        )))),
        Expr::Tuple(Vec2::new(one(), one(), Vec::new())),
    ))));
    assert!(ModuleDecls::new(vec![both]).is_err());
    let source = "let (x, get_x) = (1, 1)\n";
    let errors = check_standalone_errors(source, DefaultVersion::LANGUAGE);
    assert!(
        errors.iter().any(|(_, code, _)| *code == 37),
        "FCS accepts {source}: {errors:?}"
    );
}

/// A pattern's name that is a union case's matches the case rather than
/// binding, so F#'s checker takes a value of that name beside it, before or
/// after; the tree cannot see which, and refuses the list as one F# may
/// refuse.
#[test]
fn a_pattern_name_may_match_a_case() {
    type V = DefaultVersion;
    let union_y: ModuleDecl<V> = types(vec![("Y", vec![], union(&["X"]))]);
    let pattern: ModuleDecl<V> = group(LetBindings::NonRec(Box::new(bind(
        Vec::new(),
        BindingHead::Pattern(linear_pat(Pat::Name(ValueRef::single(ident("X"))))),
        Expr::Name(ValueRef::Plain(LongIdent(Vec1::new(
            ident("Y"),
            vec![ident("X")],
        )))),
    ))));
    let value: ModuleDecl<V> = let_name(ValueName::Ident(ident("X")), false);
    for list in [
        vec![union_y.clone(), pattern.clone(), value.clone()],
        vec![union_y, value, pattern],
    ] {
        let source = text(&list);
        let errors = check_standalone_errors(&source, V::LANGUAGE);
        assert!(errors.is_empty(), "FCS refuses {source}: {errors:?}");
        match ModuleDecls::new(list) {
            Err(why) => assert!(
                !certain(&why),
                "the tree refuses certainly: {why:?}\n{source}"
            ),
            Ok(_) => panic!("the tree admits a value beside a pattern binding it\n{source}"),
        }
    }
}

/// A type after a module of its name suffixes the module from the start
/// (F# reads the list's type names before checking it), so a clash with the
/// module's unsuffixed name, which a prefix of the list has, is none in the
/// whole list: F#'s checker takes it, and so does [`ModuleDecls::new`].
#[test]
fn a_later_type_suffixes_an_earlier_module() {
    type V = DefaultVersion;
    let list: Vec<ModuleDecl<V>> = vec![
        module("XException", Vec::new(), "v"),
        exception("X"),
        types(vec![("XException", vec![], TypeRepr::Abbrev(int()))]),
    ];
    let source = text(&list);
    let errors = check_standalone_errors(&source, V::LANGUAGE);
    assert!(errors.is_empty(), "FCS refuses {source}: {errors:?}");
    let prefix = text(&list[..2]);
    let errors = check_standalone_errors(&prefix, V::LANGUAGE);
    assert!(
        errors.iter().any(|(_, code, _)| *code == 37),
        "FCS accepts {prefix}: {errors:?}"
    );
    match ModuleDecls::new(list) {
        Ok(list) => {
            if let Err(why) = round_trips(&ImplFile::from(FileContents::AnonModule(list))) {
                panic!("{source} does not round-trip: {why}");
            }
        }
        Err(why) => panic!("the tree refuses {source}: {why:?}"),
    }
}

/// `CompiledName` and `CompilationRepresentation` passed their argument by
/// name rename as they do passed it by position: F#'s checker refuses a name
/// either gives beside a value or module claiming it (FS0037), and so does
/// the tree.
#[test]
fn a_named_attribute_argument_may_rename() {
    type V = DefaultVersion;
    let named = named_attribute::<V>;
    let renamed = |param: &str| {
        group(LetBindings::NonRec(Box::new(bind(
            vec![named(
                "CompiledName",
                param,
                Expr::Const(Const::String("X".to_owned())),
            )],
            function_head(ValueName::Ident(ident("y")), 1),
            one(),
        ))))
    };
    let suffixed = module(
        "X",
        vec![named(
            "CompilationRepresentation",
            "flags",
            module_suffix_flags(),
        )],
        "v0",
    );
    let big = || {
        group(LetBindings::NonRec(Box::new(function(
            ValueName::Ident(ident("X")),
            1,
        ))))
    };
    for list in [
        vec![renamed("compiledName"), big()],
        vec![suffixed, module("XModule", Vec::new(), "v1")],
    ] {
        let source = text(&list);
        let errors = check_standalone_errors(&source, V::LANGUAGE);
        assert!(
            errors.iter().any(|(_, code, _)| *code == 37),
            "FCS accepts {source}: {errors:?}"
        );
        assert!(ModuleDecls::new(list).is_err(), "the tree admits {source}");
    }
}

/// An attribute passed a string where neither `CompiledName` nor
/// `CompilationRepresentation` takes its argument, by a name of neither's or
/// beside another argument by position, gives no name: F#'s checker takes
/// the value it marks beside a value of that string's name, and so does the
/// tree.
#[test]
fn an_attribute_names_nothing_where_it_cannot_rename() {
    type V = DefaultVersion;
    let x = || Expr::Const(Const::String("x".to_owned()));
    let obsolete = || LongIdent(Vec1::new(ident("System"), vec![ident("Obsolete")]));
    for attribute in [
        Attribute::<V> {
            name: EntityRef::Plain(obsolete()),
            args: ConstructorArgs::List(Args::Named {
                positional: Vec::new(),
                named: NamedArgs::one(ident("DiagnosticId"), x()),
            }),
        },
        Attribute {
            name: EntityRef::Plain(obsolete()),
            args: ConstructorArgs::List(Args::Named {
                positional: vec![x()],
                named: NamedArgs::one(
                    ident("DiagnosticId"),
                    Expr::Const(Const::String("y".to_owned())),
                ),
            }),
        },
        Attribute {
            name: EntityRef::Plain(obsolete()),
            args: ConstructorArgs::List(Args::Positional(Vec2::new(
                x(),
                Expr::Const(Const::Bool(false)),
                Vec::new(),
            ))),
        },
    ] {
        let marked = group(LetBindings::NonRec(Box::new(bind(
            vec![attribute],
            BindingHead::Name {
                is_mutable: false,
                access: None,
                name: ValueName::Ident(ident("z")),
            },
            one(),
        ))));
        let list = vec![marked, let_name(ValueName::Ident(ident("x")), false)];
        let source = text(&list);
        let errors = check_standalone_errors(&source, V::LANGUAGE);
        assert!(errors.is_empty(), "FCS refuses {source}: {errors:?}");
        if let Err(why) = ModuleDecls::new(list) {
            panic!("the tree refuses {source}: {why:?}");
        }
    }
}

/// A `_` binding claims each name an attribute on it may give it, recursive
/// or not: of it and a value of that name in one list, or in one group, the
/// later is refused, the `_` binding as itself and the value as any value
/// that may claim another's name. One with no such attribute, or naming no
/// value of the list, claims nothing, and neither do two that share a name.
/// `print_roundtrip::compiled_name_wildcard` holds FCS to the rule this
/// reads soundly.
#[test]
fn a_marked_wildcard_binding_claims_what_its_attribute_may_name() {
    type V = DefaultVersion;
    let wildcard = wildcard_binding::<V>;
    let named = |n: &str| vec![string_attribute::<V>(&["CompiledName"], n)];
    let alone = |b: Binding<V>, is_rec: bool| {
        group(if is_rec {
            LetBindings::Rec(Vec1::new(b, Vec::new()))
        } else {
            LetBindings::NonRec(Box::new(b))
        })
    };
    let x = || ValueName::Ident(ident("x"));
    let plus = || ValueName::Operator(Operator::new("+").expect("an operator"));
    let value = |name: ValueName| alone(function(name, 2), false);
    let refusal = |list: Vec<ModuleDecl<V>>| ModuleDecls::new(list).err();
    for is_rec in [false, true] {
        let marked = |n: &str| alone(wildcard(named(n)), is_rec);
        for (name, spelled) in [(x(), "x"), (plus(), "op_Addition")] {
            assert_eq!(
                refusal(vec![value(name.clone()), marked(spelled)]),
                Some(DeclRefusal::WildcardMayClaimValue),
                "{spelled} after its value, is_rec {is_rec}"
            );
            assert_eq!(
                refusal(vec![marked(spelled), value(name.clone())]),
                Some(DeclRefusal::MayDuplicateValue(name)),
                "{spelled} before its value, is_rec {is_rec}"
            );
        }
        let obsolete = alone(
            wildcard(vec![string_attribute(&["System", "Obsolete"], "x")]),
            is_rec,
        );
        assert_eq!(
            refusal(vec![value(x()), obsolete]),
            Some(DeclRefusal::WildcardMayClaimValue),
            "an attribute that may be CompiledName, is_rec {is_rec}"
        );
        for (what, list) in [
            (
                "no attribute",
                vec![value(x()), alone(wildcard(Vec::new()), is_rec)],
            ),
            ("another name", vec![value(x()), marked("y")]),
            (
                "the getter of a value that may have one",
                vec![let_name(x(), false), marked("get_x")],
            ),
            ("two of one name", vec![marked("x"), marked("x")]),
            (
                "a value compiled as it",
                vec![
                    alone(
                        bind(
                            named("x"),
                            function_head(ValueName::Ident(ident("q")), 1),
                            one(),
                        ),
                        false,
                    ),
                    marked("x"),
                ],
            ),
        ] {
            assert_eq!(refusal(list), None, "{what}, is_rec {is_rec}");
        }
    }
    let grouped = |first: Binding<V>, second: Binding<V>| {
        vec![group(LetBindings::Rec(Vec1::new(first, vec![second])))]
    };
    assert_eq!(
        refusal(grouped(function(x(), 1), wildcard(named("x")))),
        Some(DeclRefusal::WildcardMayClaimValue)
    );
    assert_eq!(
        refusal(grouped(wildcard(named("x")), function(x(), 1))),
        Some(DeclRefusal::MayDuplicateValue(x()))
    );
    assert_eq!(
        refusal(grouped(wildcard(named("y")), function(x(), 1))),
        None
    );
}

/// A name F# certainly quotes claims only itself, with no getter, though it
/// holds a parenthesis at one end: F#'s checker takes ``` ``(x`` ``` beside
/// ``` ``get_(x`` ```, and so does the tree.
#[test]
fn a_quoted_name_claims_only_itself() {
    type V = DefaultVersion;
    for name in ["(x", "x)", "x y"] {
        let getter = format!("get_{name}");
        let list: Vec<ModuleDecl<V>> = vec![
            let_name(ValueName::Ident(ident(name)), false),
            group(LetBindings::NonRec(Box::new(function(
                ValueName::Ident(ident(&getter)),
                1,
            )))),
        ];
        let source = text(&list);
        let errors = check_standalone_errors(&source, V::LANGUAGE);
        assert!(errors.is_empty(), "FCS refuses {source}: {errors:?}");
        if let Err(why) = ModuleDecls::new(list) {
            panic!("the tree refuses {source}: {why:?}");
        }
    }
}

/// F#'s checker compares a value's display name, getter and compiled name,
/// which for a name that may be an operator's display name, or that starts
/// `op_`, the tree does not spell as F# does: ``` ``(+)`` ``` clashes with
/// `(+)`, a getter ``` ``get_(+)`` ``` with `let (+) = 1`, and
/// `get_op_Addition` with no `let op_Addition = 1` (whose display name is
/// `(+)`). The tree declines every value of such a name alone, so it claims
/// nothing about them.
#[test]
fn a_value_name_the_tree_cannot_spell_is_declined() {
    type V = DefaultVersion;
    let witnesses = [
        ("let (+) x y = x\nlet ``(+)`` x y = x\n", true),
        ("let (+) = 1\nlet ``get_(+)`` _ = 1\n", true),
        ("let op_Addition = 1\nlet get_op_Addition _ = 1\n", false),
    ];
    for (source, refused) in witnesses {
        let errors = check_standalone_errors(source, V::LANGUAGE);
        let clash = errors.iter().any(|(_, code, _)| *code == 37);
        assert_eq!(clash, refused, "{source}{errors:?}");
    }
    for name in ["(+)", "get_(+)", "op_Addition"] {
        let alone = let_name::<V>(ValueName::Ident(ident(name)), false);
        let in_pattern = group(LetBindings::NonRec(Box::new(bind(
            Vec::new(),
            BindingHead::Pattern(linear_pat(Pat::Tuple(Vec2::new(
                Pat::Name(ValueRef::single(ident(name))),
                Pat::Wildcard,
                Vec::new(),
            )))),
            Expr::Tuple(Vec2::new(one(), one(), Vec::new())),
        ))));
        for decl in [alone, in_pattern] {
            assert_eq!(
                ModuleDecls::new(vec![decl]),
                Err(DeclRefusal::UnmodelledName(ident(name))),
                "a value named {name:?}"
            );
        }
    }
}

/// F# quotes a value's display name by its own keyword list and identifier
/// rules, which are not the printer's, and a getter it derives from a quoted
/// one is no other value's name. F#'s checker takes some values beside the
/// getter from their names and refuses others (FS0037), even a constant
/// with a name the printer writes plainly (`not`), so the tree refuses each
/// as a pair F# may refuse.
#[test]
fn a_value_claims_its_getter_only_as_f_sharp_may() {
    type V = DefaultVersion;
    let witnesses = [
        ("x", true),
        ("not", false),
        ("type", false),
        ("params", true),
        ("__LINE__", true),
        ("é", true),
    ];
    for (name, refused) in witnesses {
        let list: Vec<ModuleDecl<V>> = vec![
            let_name(ValueName::Ident(ident(name)), false),
            group(LetBindings::NonRec(Box::new(function(
                ValueName::Ident(ident(&format!("get_{name}"))),
                1,
            )))),
        ];
        let source = text(&list);
        let errors = check_standalone_errors(&source, V::LANGUAGE);
        let clash = errors.iter().any(|(_, code, _)| *code == 37);
        assert_eq!(clash, refused, "{source}{errors:?}");
        assert_eq!(
            ModuleDecls::new(list),
            Err(DeclRefusal::MayDuplicateValue(ValueName::Ident(ident(
                &format!("get_{name}")
            )))),
            "{source}"
        );
    }
}

/// A value's refusal names the value refused, the later of the two, not
/// the name they share: `get_x` claimed by `x` and by itself.
#[test]
fn a_value_refusal_names_the_value_refused() {
    type V = DefaultVersion;
    let x = || let_name::<V>(ValueName::Ident(ident("x")), false);
    let get_x = || {
        group::<V>(LetBindings::NonRec(Box::new(function(
            ValueName::Ident(ident("get_x")),
            1,
        ))))
    };
    let may = |s: &str| Err(DeclRefusal::MayDuplicateValue(ValueName::Ident(ident(s))));
    assert_eq!(ModuleDecls::new(vec![get_x(), x()]), may("x"));
    assert_eq!(ModuleDecls::new(vec![x(), get_x()]), may("get_x"));
}

/// A named `flags` argument may suffix a module, so the tree reads it on
/// every attribute, and one it cannot read refuses what it marks: F#'s
/// checker takes a type marked so, but the tree declines it. The loss is
/// pinned here until the tree reads each named argument only where its
/// name may rename the declaration.
#[test]
fn a_flags_argument_the_tree_cannot_read_declines_a_type() {
    type V = DefaultVersion;
    let flags = Expr::Name(ValueRef::Plain(LongIdent(Vec1::new(
        ident("CompilationRepresentationFlags"),
        vec![ident("None")],
    ))));
    let marked = TypeDefn::new(
        vec![named_attribute::<V>(
            "CompilationRepresentation",
            "flags",
            flags,
        )],
        None,
        entity("T"),
        Vec::new(),
        union(&["A"]),
    )
    .expect("a definition");
    let list: Vec<ModuleDecl<V>> = vec![ModuleDecl::Types(Vec1::new(marked, Vec::new()))];
    let source = "[<CompilationRepresentation(flags = CompilationRepresentationFlags.None)>]\ntype T = | A\n";
    let errors = check_standalone_errors(source, V::LANGUAGE);
    assert!(errors.is_empty(), "FCS refuses {source}: {errors:?}");
    assert_eq!(
        ModuleDecls::new(list),
        Err(DeclRefusal::UnreadableName(
            "CompilationRepresentation".to_owned()
        )),
        "{source}"
    );
}

/// A type with type parameters suffixes no module: F#'s checker takes a
/// module `X`, a generic type `X`, and a module `XModule` in one list, and
/// so does the tree.
#[test]
fn a_generic_type_suffixes_no_module() {
    type V = DefaultVersion;
    let list: Vec<ModuleDecl<V>> = vec![
        module("X", Vec::new(), "v"),
        types(vec![("X", vec!["a"], list_of_a())]),
        module("XModule", Vec::new(), "w"),
    ];
    let source = text(&list);
    let errors = check_standalone_errors(&source, V::LANGUAGE);
    assert!(errors.is_empty(), "FCS refuses {source}: {errors:?}");
    if let Err(why) = ModuleDecls::new(list) {
        panic!("the tree refuses {source}: {why:?}");
    }
}

/// `decls` pushed one by one onto an empty list.
fn pushed<V: Version>(decls: Vec<ModuleDecl<V>>) -> Result<ModuleDecls<V>, DeclRefusal> {
    let mut list = ModuleDecls::default();
    for d in decls {
        list.push(d).map_err(|(why, _)| why)?;
    }
    Ok(list)
}

proptest! {
    // A failure persisted would be replayed against the next change to the
    // tree, whatever it was.
    #![proptest_config(Config {
        failure_persistence: None,
        ..Config::with_cases(cases(20_000) as u32)
    })]

    /// Pushing declarations one by one builds the list [`ModuleDecls::new`]
    /// builds from them when `new` admits each prefix of them, the lists
    /// `push` makes on the way, and refuses otherwise: `push` reads the type
    /// names of the declaration it adds, which suffix a module before it,
    /// where `new` reads the whole list's first.
    #[test]
    fn pushing_each_declaration_builds_what_new_builds(
        decls in prop::collection::vec(declaration::<DefaultVersion>(), 1..=4),
    ) {
        let prefixes_admitted =
            (1..decls.len()).all(|k| ModuleDecls::new(decls[..k].to_vec()).is_ok());
        let built = ModuleDecls::new(decls.clone()).ok().filter(|_| prefixes_admitted);
        let by_push = pushed(decls.clone()).ok();
        prop_assert_eq!(&built, &by_push, "{:?}", decls);
    }
}

/// A namespace holds no value (FS0201), and F#'s checker reports that alone
/// of two values of one name there, so the pair is the container's to
/// refuse, and grading it by its names would take FS0201 for FS0037.
#[test]
fn a_container_refusing_a_declaration_grades_nothing() {
    type V = DefaultVersion;
    let x = || let_name::<V>(ValueName::Ident(ident("x")), false);
    let verdict = Container::Namespace.verdict(vec![x(), x()]);
    assert!(matches!(verdict, Verdict::Elsewhere), "{verdict:?}");
}
