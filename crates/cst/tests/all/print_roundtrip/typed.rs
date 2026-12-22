//! Generating well-typed `borzoi_print` trees, for FCS's checker to grade.
//!
//! [`super::generate`] draws every value the tree's types allow, but over
//! arbitrary names, so only F#'s parser can grade its trees: the checker would
//! report the names unbound. Here each expression is drawn for a type, out of
//! [`super::check::PRELUDE`]'s names and the binders in scope, so FCS's
//! checker must accept the file. The syntax around those leaves is drawn as
//! freely as the tree allows: every binding modifier in every combination,
//! every statement in every body, names that need quoting. What F#'s checker
//! refuses of a declaration list, a `let` group, a pattern's names, a type
//! definition or a statement, the generator keeps out by rules of its own
//! ([`declares_apart`], [`group_admitted`], [`rec_body_admitted`],
//! [`binds_apart`], [`compiled_name_fits`], [`defn_admitted`],
//! [`case_fields_apart`], [`exception_fields_apart`], [`statement_fits`],
//! [`alias_reads_one_way`], and the statement table's
//! [`refused_before_implicit_yields`](super::statements::refused_before_implicit_yields)
//! for a list's body before F# 4.7), and every constructor it calls is expected to
//! take what they admit, so that a draw that relied on a constructor's
//! refusal panics naming itself. Two refusals it still asks of the tree, as
//! they keep out text that would read back as another tree: a body of a
//! literal's elements ([`ListComp::new`]) and a single name after `as`
//! ([`AliasPat::new`]). A checker error is then a value F# cannot express
//! that the rules let through, or a printer bug.
//!
//! The generator does not draw what F#'s checker refuses for reasons the tree
//! cannot see, which are name resolution's and inference's, not syntax's: it
//! keeps names in scope and of the right type, a name bound once per pattern
//! and per module, a recursive group's
//! names clear of what its bodies see, an inline body clear of less
//! accessible values (FS1113), and every type fixed before the checker reads
//! it: a parameter annotated whole, a lookup's receiver and a runtime test's
//! subject annotated, and `null` never left to an operator's resolution.
//!
//! A pattern is drawn in the scope around it, and applies the prelude's
//! active patterns ([`Active`]) to arguments drawn out of that scope as
//! expressions of their parameters' types ([`arg`]): a name in one is a use,
//! which F# reads before the pattern binds anything. A function's or a
//! lambda's parameters are read otherwise, so among them no argument names
//! what the parameters bind (#1680); and no last argument that F# reads as an
//! expression holds a single name, which the tree reads as a binder (#1449).
//!
//! [`run`] draws each tree on a runner of its own, capped in filter
//! rejections: a filter whose predicate cannot pass by redrawing what it
//! filters fails there, naming itself, rather than spinning.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Debug;
use std::rc::Rc;

use borzoi_print::names::{
    EntityName, ExceptionName, Ident, InfixOperator, LongIdent, Operator, PrefixOperator,
    UnionCaseName, ValueName, VarName,
};
use borzoi_print::tree::{
    Access, AliasPat, AndBang, Args, ArrayRank, AsAlias, Attribute, AttributeArgs, Binding,
    BindingHead, Comp, CompClause, CompItem, Const, Context, ExceptionDefn, Expr, ExprArg,
    ForDirection, ForSource, ImplFile, InBuilder, InCollection, LetBang, LetBindings, LinearPat,
    ListBody, ListComp, LocalBindings, MatchClause, ModuleBindings, ModuleBody, ModuleDecl,
    ModuleDecls, NestedModule, Params, Pat, Range, RecDecls, RecordField, Stmt, StmtExpr, Type,
    TypeArgs, TypeDefn, TypeRepr, UnionCase, UnionField, UseBang, UseBinding, UseName,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{Gate, Version};
use proptest::prelude::*;
use proptest::strategy::{BoxedStrategy, Union};

/// The types the generator draws expressions of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Int,
    Bool,
    Unit,
    Str,
    Obj,
    Exn,
    Disposable,
    /// The prelude's record `R`, with fields `A` and `mutable C`, both `int`.
    Record,
    /// The prelude's builder type `B`.
    Builder,
    List(Box<Ty>),
    Array(Box<Ty>),
    Seq(Box<Ty>),
    Option(Box<Ty>),
    Lazy(Box<Ty>),
    Tuple(Vec<Ty>),
    Fun(Box<Ty>, Box<Ty>),
}

impl Ty {
    fn list(t: Ty) -> Ty {
        Ty::List(Box::new(t))
    }

    fn fun(a: Ty, b: Ty) -> Ty {
        Ty::Fun(Box::new(a), Box::new(b))
    }

    /// Whether F#'s `=` takes values of the type.
    fn has_equality(&self) -> bool {
        match self {
            Ty::Fun(..) => false,
            Ty::List(t) | Ty::Array(t) | Ty::Option(t) => t.has_equality(),
            Ty::Tuple(ts) => ts.iter().all(Ty::has_equality),
            _ => true,
        }
    }
}

fn ident(s: &str) -> Ident {
    Ident::new(s).expect("an identifier")
}

fn path(s: &str) -> LongIdent {
    LongIdent(Vec1::from_vec(s.split('.').map(ident).collect()).expect("non-empty"))
}

fn name<V: Version>(s: &str) -> Expr<V> {
    Expr::Name(path(s))
}

fn named(s: &str) -> Type {
    Type::Name(path(s))
}

fn app(head: &str, arg: Type) -> Type {
    Type::App {
        head: path(head),
        args: TypeArgs::Angle(Vec1::new(arg, Vec::new())),
    }
}

/// The type as F# spells it.
pub fn type_of(ty: &Ty) -> Type {
    match ty {
        Ty::Int => named("int"),
        Ty::Bool => named("bool"),
        Ty::Unit => named("unit"),
        Ty::Str => named("string"),
        Ty::Obj => named("obj"),
        Ty::Exn => named("exn"),
        Ty::Disposable => named("System.IDisposable"),
        Ty::Record => named("R"),
        Ty::Builder => named("B"),
        Ty::List(t) => app("list", type_of(t)),
        Ty::Array(t) => Type::Array {
            rank: ArrayRank::new(1).expect("rank 1"),
            elem: Box::new(type_of(t)),
        },
        Ty::Seq(t) => app("seq", type_of(t)),
        Ty::Option(t) => app("option", type_of(t)),
        Ty::Lazy(t) => app("Lazy", type_of(t)),
        Ty::Tuple(ts) => {
            Type::Tuple(Vec2::from_vec(ts.iter().map(type_of).collect()).expect("two"))
        }
        Ty::Fun(a, b) => Type::Fun {
            arg: Box::new(type_of(a)),
            ret: Box::new(type_of(b)),
        },
    }
}

/// A value in scope: its path, its type, and what may be done with it.
#[derive(Debug, Clone)]
pub struct Var {
    path: LongIdent,
    ty: Ty,
    /// Whether it is a mutable an assignment may target.
    mutable: bool,
    /// Whether it is not visible outside its module: `private`, or brought
    /// into scope by an `open`.
    private: bool,
    /// Whether it is less accessible than public, `private` or `internal`
    /// itself or through its module, so an inline value may not use it
    /// (FS1113).
    restricted: bool,
}

/// What is in scope: the values, innermost last, a shadowed one dropped.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    vars: Vec<Var>,
    /// Nested modules defined so far, which `open` and module abbreviations
    /// may name.
    modules: Vec<Ident>,
}

type Sc = Rc<Scope>;

impl Scope {
    /// The scope with `new` bound, each hiding what it shadows: a variable of
    /// its path, and, for a value `n`, every `n.x` through a module `n`, as
    /// F# reads a dotted name's head as a value first.
    fn with(&self, new: impl IntoIterator<Item = Var>) -> Scope {
        let mut out = self.clone();
        for v in new {
            let head = &v.path.segments()[0];
            let single = v.path.segments().len() == 1;
            out.vars.retain(|w| {
                w.path != v.path
                    && !(single && w.path.segments().len() > 1 && &w.path.segments()[0] == head)
            });
            out.vars.push(v);
        }
        out
    }

    /// Whether `n` heads a value's path or names a module in scope.
    fn names(&self, n: &Ident) -> bool {
        self.vars.iter().any(|v| &v.path.segments()[0] == n) || self.modules.contains(n)
    }

    fn of_type(&self, ty: &Ty) -> Vec<LongIdent> {
        self.vars
            .iter()
            .filter(|v| v.ty == *ty)
            .map(|v| v.path.clone())
            .collect()
    }
}

/// One of the prelude's active patterns ([`super::check::PRELUDE`]), each
/// taking expressions before the value it matches. A tree cannot define one,
/// so the prelude does, in text every version reads; a use is the same
/// syntax at every version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Active {
    /// `(|DivBy|_|) (n: int) (x: int) : unit option`: partial, and matching
    /// nothing after its expression, so its last argument may be left out.
    DivBy,
    /// `(|Keep|_|) (k: bool) (x: 'x) : 'x option`: partial, over every type.
    Keep,
    /// `(|Given|) (ns: int list * string array) (o: exn option) (x: string)
    /// : string`: total, of two expressions.
    Given,
}

/// How F# reads the last argument of an active pattern's application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Last {
    /// As a pattern of what the active pattern gives.
    Pattern,
    /// As the last of its expressions: it gives nothing to match.
    Expression,
}

impl Active {
    pub const ALL: [Active; 3] = [Active::DivBy, Active::Keep, Active::Given];

    pub fn name(self) -> &'static str {
        match self {
            Active::DivBy => "DivBy",
            Active::Keep => "Keep",
            Active::Given => "Given",
        }
    }

    /// The active pattern `name` names, if it names one. No name the
    /// generator binds hides one (`no_drawn_name_hides_an_active_pattern`).
    pub fn named(name: &LongIdent) -> Option<Active> {
        Active::ALL.into_iter().find(|a| *name == path(a.name()))
    }

    /// The types of the expressions it takes, in order.
    fn params(self) -> Vec<Ty> {
        match self {
            Active::DivBy => vec![Ty::Int],
            Active::Keep => vec![Ty::Bool],
            Active::Given => vec![
                Ty::Tuple(vec![Ty::list(Ty::Int), Ty::Array(Box::new(Ty::Str))]),
                Ty::Option(Box::new(Ty::Exn)),
            ],
        }
    }

    /// The type of what it gives of a value of `ty`, if it matches one.
    fn gives(self, ty: &Ty) -> Option<Ty> {
        match self {
            Active::DivBy => (*ty == Ty::Int).then_some(Ty::Unit),
            Active::Keep => Some(ty.clone()),
            Active::Given => (*ty == Ty::Str).then_some(Ty::Str),
        }
    }

    /// How heavily a pattern's alternatives draw it. `Keep` matches at every
    /// type and the others at one each, where they weigh more, for the
    /// default run to hold each (`reach`'s census of arguments).
    fn weight(self) -> u32 {
        match self {
            Active::DivBy => 3,
            Active::Keep => 1,
            Active::Given => 6,
        }
    }

    /// Whether its last argument may be left out, as it gives `unit`: F#
    /// then reads every argument as an expression.
    fn omits_last(self) -> bool {
        matches!(self, Active::DivBy)
    }

    /// How F# reads the last argument after `before` others, if it accepts
    /// that many.
    fn last(self, before: usize) -> Option<Last> {
        let params = self.params().len();
        if before == params {
            Some(Last::Pattern)
        } else if self.omits_last() && before + 1 == params {
            Some(Last::Expression)
        } else {
            None
        }
    }
}

/// Whether F# reads the last argument of `name` applied after `exprs` as an
/// expression: every argument of an active pattern that gives nothing.
pub fn last_is_expression<V: Version>(name: &LongIdent, exprs: &[ExprArg<V>]) -> bool {
    Active::named(name).is_some_and(|a| a.last(exprs.len()) == Some(Last::Expression))
}

fn local(name: &Ident, ty: Ty) -> Var {
    Var {
        path: LongIdent::single(name.clone()),
        ty,
        mutable: false,
        private: false,
        restricted: false,
    }
}

/// The prelude's values, by type.
pub fn prelude_scope() -> Scope {
    let v = |p: &str, ty: Ty| local(&ident(p), ty);
    Scope {
        vars: vec![
            v("builder", Ty::Builder),
            v("c", Ty::Bool),
            v("u", Ty::Unit),
            v("e", Ty::Obj),
            v("a", Ty::Int),
            v("b", Ty::Int),
            v("v", Ty::Disposable),
            v("t", Ty::Tuple(vec![Ty::Int, Ty::Int])),
            v("xs", Ty::Seq(Box::new(Ty::Obj))),
            v("ss", Ty::Seq(Box::new(Ty::Str))),
            v("w", Ty::Str),
            v("ls", Ty::list(Ty::Int)),
            v("rv", Ty::Record),
        ],
        modules: Vec::new(),
    }
}

/// Binder names: plain, quoted, primed, and the prelude's own, shadowing it.
pub const BINDERS: &[&str] = &[
    "x", "y", "p", "q", "x'", "a b", "val", "c", "t", "rec'", "Item", "Item2", "Data0",
];

/// Names in the type namespace: types, exceptions, union cases, modules. Some
/// start lower case, which F# refuses of a union case or an exception. None
/// is a name F# generates (`Tags`, a case's tester `IsT`). Not `op_Nil` or
/// `op_ColonColon`, which a union
/// case may be named but which then shadow `[]` and `::`. None is a value's
/// name ([`BINDERS`], [`prelude_scope`]), as a value shadows a module of its
/// name in a dotted path, which the scope does not follow.
pub const TYPE_NAMES: &[&str] = &["T", "U", "E", "N", "Q", "t1", "type", "Ä", "A.B"];

#[test]
fn value_and_type_names_are_disjoint() {
    let values: Vec<String> = BINDERS
        .iter()
        .map(|s| (*s).to_owned())
        .chain(
            prelude_scope()
                .vars
                .iter()
                .map(|v| v.path.segments()[0].as_str().to_owned()),
        )
        .collect();
    for t in TYPE_NAMES {
        assert!(
            !values.iter().any(|v| v == t),
            "{t:?} names a value and a module"
        );
    }
}

fn binder() -> BoxedStrategy<Ident> {
    prop::sample::select(BINDERS).prop_map(ident).boxed()
}

fn type_name() -> BoxedStrategy<Ident> {
    prop::sample::select(TYPE_NAMES)
        .prop_filter_map("not an identifier", |s| Ident::new(s).ok())
        .boxed()
}

/// `f`'s strategy, built only when drawn: the generator's strategies depend on
/// what is drawn above them, so building them eagerly would build every branch
/// at every depth.
fn defer<T: Debug + Clone + 'static>(
    f: impl Fn() -> BoxedStrategy<T> + 'static,
) -> BoxedStrategy<T> {
    Just(()).prop_flat_map(move |()| f()).boxed()
}

/// Weighted alternatives, for [`weighted`].
type Alts<T> = Vec<(u32, BoxedStrategy<T>)>;

fn weighted<T: Debug + 'static>(items: Alts<T>) -> BoxedStrategy<T> {
    Union::new_weighted(items).boxed()
}

fn access() -> BoxedStrategy<Option<Access>> {
    prop_oneof![
        3 => Just(None),
        1 => Just(Some(Access::Public)),
        1 => Just(Some(Access::Internal)),
        1 => Just(Some(Access::Private)),
    ]
    .boxed()
}

/// A type to draw a subexpression at, `depth` levels of type constructors
/// deep at most.
pub fn arb_ty(depth: u32) -> BoxedStrategy<Ty> {
    let leaf = prop_oneof![
        4 => Just(Ty::Int),
        2 => Just(Ty::Bool),
        2 => Just(Ty::Str),
        1 => Just(Ty::Unit),
        1 => Just(Ty::Obj),
        1 => Just(Ty::Record),
        1 => Just(Ty::Exn),
        1 => Just(Ty::Disposable),
    ];
    leaf.prop_recursive(depth, 8, 2, |inner| {
        prop_oneof![
            inner.clone().prop_map(Ty::list),
            inner.clone().prop_map(|t| Ty::Array(Box::new(t))),
            inner.clone().prop_map(|t| Ty::Seq(Box::new(t))),
            inner.clone().prop_map(|t| Ty::Option(Box::new(t))),
            inner.clone().prop_map(|t| Ty::Lazy(Box::new(t))),
            prop::collection::vec(inner.clone(), 2..=3).prop_map(Ty::Tuple),
            (inner.clone(), inner).prop_map(|(a, b)| Ty::fun(a, b)),
        ]
    })
    .boxed()
}

fn int_const<V: Version>() -> BoxedStrategy<Expr<V>> {
    int32().prop_map(|n| Expr::Const(Const::Int32(n))).boxed()
}

fn int32() -> BoxedStrategy<i32> {
    prop_oneof![Just(0), Just(1), Just(-1), Just(i32::MIN), any::<i32>()].boxed()
}

/// Constants of the type, if it has any.
fn constants<V: Version>(ty: &Ty) -> Option<BoxedStrategy<Expr<V>>> {
    Some(const_of(ty)?.prop_map(Expr::Const).boxed())
}

/// The constants [`constants`] draws, as constants.
fn const_of(ty: &Ty) -> Option<BoxedStrategy<Const>> {
    Some(match ty {
        Ty::Int => int32().prop_map(Const::Int32).boxed(),
        Ty::Bool => any::<bool>().prop_map(Const::Bool).boxed(),
        Ty::Unit => Just(Const::Unit).boxed(),
        Ty::Str => prop_oneof!["[a-z]{0,3}", ".{0,3}"]
            .prop_map(Const::String)
            .boxed(),
        _ => return None,
    })
}

/// The binders a pattern binds, with their types.
type Bound = Vec<(Ident, Ty)>;

/// `(p, bound)` at a site of one pattern, if it binds apart
/// ([`binds_apart`]).
fn linear<V: Version>((p, bound): (Pat<V>, Bound)) -> Option<(LinearPat<V>, Bound)> {
    if !binds_apart([&p]) {
        return None;
    }
    Some((LinearPat::new(p), bound))
}

/// What a constructor is expected to take, as the generator draws only what
/// its own rules admit.
const OWN_RULE: &str = "the generator's own rule";

/// The tree's parameters `pats`, which the caller has checked that it admits
/// and that F# reads as drawn ([`params_read_as_drawn`]): every parameter
/// list the generator draws.
fn admitted_params<V: Version>(pats: Vec<Pat<V>>) -> Params<V> {
    Params::new(Vec1::from_vec(pats).expect("non-empty")).expect(OWN_RULE)
}

/// Why a draw of parameters is refused by [`params_read_as_drawn`].
const ARGUMENT_READ_OTHERWISE: &str = "an argument F# reads in the parameters' scope otherwise";

/// Whether `pats` bind apart as one list of parameters ([`binds_apart`]) and
/// the tree admits them as one ([`Params::new`]).
fn admits_params<V: Version>(pats: Vec<Pat<V>>) -> bool {
    binds_apart(&pats) && Params::new(Vec1::from_vec(pats).expect("non-empty")).is_ok()
}

/// `pat` annotated with `t` unless it is already: a first clause's pattern
/// fixes the scrutinee's type before the clauses' bodies are read.
fn annotated<V: Version>(pat: LinearPat<V>, t: &Ty) -> LinearPat<V> {
    if matches!(pat.pat(), Pat::Typed { .. }) {
        return pat;
    }
    LinearPat::new(Pat::Typed {
        pat: Box::new(pat.into_pat()),
        ty: type_of(t),
    })
}

fn vars(bound: &Bound) -> Vec<Var> {
    bound.iter().map(|(n, t)| local(n, t.clone())).collect()
}

/// `e`, a pattern [`arg`] drew, as an argument before a constructor
/// pattern's last.
fn expr_arg<V: Version>(e: Pat<V>) -> ExprArg<V> {
    ExprArg::new(e)
}

/// How deep an active pattern's argument is drawn.
const ARG_DEPTH: u32 = 1;

/// An expression of `ty` over `sc`, in the syntax of the pattern F# parses
/// an active pattern's argument as ([`ExprArg`]), if the syntax has one: a
/// value in scope by its name, a constant, `null`, a tuple, a list or an
/// array of such, `Some` or `Failure` applied to one, and, `depth` levels
/// deep at most, one annotated or a function in scope applied to one or two.
/// A name here is a use of a value, where everywhere else in a pattern it is
/// a binder. With `singles` off no single name is drawn but an applied
/// function's: the tree reads one in a constructor's last argument as a
/// binder (#1449).
fn arg<V: Version>(ty: &Ty, sc: &Sc, depth: u32, singles: bool) -> Option<BoxedStrategy<Pat<V>>> {
    let mut alts: Alts<Pat<V>> = Vec::new();
    let names: Vec<LongIdent> = sc
        .of_type(ty)
        .into_iter()
        .filter(|n| singles || n.segments().len() > 1)
        .collect();
    if !names.is_empty() {
        alts.push((4, prop::sample::select(names).prop_map(Pat::Name).boxed()));
    }
    if let Some(c) = const_of(ty) {
        alts.push((2, c.prop_map(Pat::Const).boxed()));
    }
    let applied = |f: &'static str, x: BoxedStrategy<Pat<V>>| {
        x.prop_map(move |x| Pat::Ctor {
            name: path(f),
            exprs: Vec::new(),
            last: Box::new(x),
        })
        .boxed()
    };
    let part = |t: &Ty| arg::<V>(t, sc, depth, singles);
    match ty {
        Ty::Str | Ty::Obj => alts.push((1, Just(Pat::Null).boxed())),
        Ty::Exn => {
            if let Some(message) = part(&Ty::Str) {
                alts.push((2, applied("Failure", message)));
            }
        }
        Ty::Option(t) => {
            if singles {
                alts.push((1, Just(Pat::Name(path("None"))).boxed()));
            }
            if let Some(x) = part(t) {
                alts.push((2, applied("Some", x)));
            }
        }
        Ty::Tuple(ts) => {
            if let Some(parts) = ts.iter().map(part).collect::<Option<Vec<_>>>() {
                alts.push((
                    2,
                    parts
                        .prop_map(|es| Pat::Tuple(Vec2::from_vec(es).expect("two")))
                        .boxed(),
                ));
            }
        }
        Ty::List(t) | Ty::Array(t) => {
            let is_list = matches!(ty, Ty::List(_));
            let items = match part(t) {
                Some(item) => prop::collection::vec(item, 0..=2).boxed(),
                None => Just(Vec::new()).boxed(),
            };
            alts.push((
                2,
                items
                    .prop_map(move |es| {
                        if is_list {
                            Pat::List(es)
                        } else {
                            Pat::Array(es)
                        }
                    })
                    .boxed(),
            ));
        }
        _ => {}
    }
    if depth > 0 {
        let d = depth - 1;
        if let Some(e) = arg::<V>(ty, sc, d, singles) {
            let t = type_of(ty);
            alts.push((
                1,
                e.prop_map(move |e| Pat::Typed {
                    pat: Box::new(e),
                    ty: t.clone(),
                })
                .boxed(),
            ));
        }
        // `f e` and `f e1 e2`: each function in scope that gives a `ty`.
        let mut applications: Vec<BoxedStrategy<Pat<V>>> = Vec::new();
        for v in &sc.vars {
            let Ty::Fun(a, r) = &v.ty else { continue };
            let f = v.path.clone();
            if **r == *ty {
                if let Some(x) = arg::<V>(a, sc, d, singles) {
                    applications.push(
                        x.prop_map(move |x| Pat::Ctor {
                            name: f.clone(),
                            exprs: Vec::new(),
                            last: Box::new(x),
                        })
                        .boxed(),
                    );
                }
            } else if let Ty::Fun(b, r) = &**r
                && **r == *ty
                && let (Some(x), Some(y)) =
                    (arg::<V>(a, sc, d, singles), arg::<V>(b, sc, d, singles))
            {
                applications.push(
                    (x, y)
                        .prop_map(move |(x, y)| Pat::Ctor {
                            name: f.clone(),
                            exprs: vec![expr_arg(x)],
                            last: Box::new(y),
                        })
                        .boxed(),
                );
            }
        }
        if !applications.is_empty() {
            alts.push((2, Union::new(applications).boxed()));
        }
    }
    (!alts.is_empty()).then(|| weighted(alts))
}

/// An argument for each of `params`, in order. Each of the prelude's active
/// patterns' parameters is of a type with an argument in any scope: a
/// constant, an empty list or array, or `None`.
fn arguments<V: Version>(params: &[Ty], sc: &Sc, singles: bool) -> BoxedStrategy<Vec<Pat<V>>> {
    params
        .iter()
        .map(|t| arg::<V>(t, sc, ARG_DEPTH, singles).expect("an argument in any scope"))
        .collect::<Vec<_>>()
        .boxed()
}

/// A pattern matching values of `ty` in scope `sc`, binding names only if
/// `binds`, with what it binds; each name bound once. The scope is the one
/// around the whole pattern, which an active pattern's arguments are
/// expressions over: F# checks them before the pattern binds anything.
pub fn pat<V: Version>(
    ty: &Ty,
    sc: &Sc,
    depth: u32,
    binds: bool,
) -> BoxedStrategy<(Pat<V>, Bound)> {
    let (ty, sc) = (ty.clone(), sc.clone());
    defer(move || pat_raw::<V>(&ty, &sc, depth, binds))
        .prop_filter("a name bound twice", |(p, _)| binds_apart([p]))
        .boxed()
}

fn pat_raw<V: Version>(
    ty: &Ty,
    sc: &Sc,
    depth: u32,
    binds: bool,
) -> BoxedStrategy<(Pat<V>, Bound)> {
    let mut alts: Alts<(Pat<V>, Bound)> = vec![(2, Just((Pat::Wildcard, Vec::new())).boxed())];
    if binds {
        let t = ty.clone();
        alts.push((
            4,
            binder()
                .prop_map(move |n| {
                    (
                        Pat::Name(LongIdent::single(n.clone())),
                        vec![(n, t.clone())],
                    )
                })
                .boxed(),
        ));
    }
    let leaf = |p: Pat<V>| (2, Just((p, Vec::new())).boxed());
    match ty {
        Ty::Int => alts.push((
            2,
            prop_oneof![Just(0), Just(-1), any::<i32>()]
                .prop_map(|n| (Pat::Const(Const::Int32(n)), Vec::new()))
                .boxed(),
        )),
        Ty::Bool => alts.push((
            2,
            any::<bool>()
                .prop_map(|b| (Pat::Const(Const::Bool(b)), Vec::new()))
                .boxed(),
        )),
        Ty::Unit => alts.push(leaf(Pat::Const(Const::Unit))),
        Ty::Str => {
            alts.push(leaf(Pat::Const(Const::String("s".into()))));
            alts.push(leaf(Pat::Null));
        }
        Ty::Obj => {
            alts.push(leaf(Pat::Null));
            for t in ["int", "string", "R"] {
                alts.push(leaf(Pat::IsInst(named(t))));
            }
        }
        Ty::Exn => {
            alts.push(leaf(Pat::IsInst(named("System.ArgumentException"))));
            if depth > 0 {
                alts.push((
                    2,
                    pat::<V>(&Ty::Str, sc, depth - 1, binds)
                        .prop_map(|(p, b)| {
                            (
                                Pat::Ctor {
                                    name: path("Failure"),
                                    exprs: Vec::new(),
                                    last: Box::new(p),
                                },
                                b,
                            )
                        })
                        .boxed(),
                ));
            }
        }
        _ => {}
    }
    if depth == 0 {
        return weighted(alts);
    }
    let d = depth - 1;
    match ty {
        Ty::Tuple(ts) => {
            let parts: Vec<_> = ts.iter().map(|t| pat::<V>(t, sc, d, binds)).collect();
            alts.push((
                3,
                parts
                    .prop_map(|ps| {
                        let (pats, bound): (Vec<Pat<V>>, Vec<Bound>) = ps.into_iter().unzip();
                        (
                            Pat::Tuple(Vec2::from_vec(pats).expect("two")),
                            bound.concat(),
                        )
                    })
                    .boxed(),
            ));
        }
        Ty::List(t) | Ty::Array(t) => {
            let is_list = matches!(ty, Ty::List(_));
            alts.push((
                2,
                prop::collection::vec(pat::<V>(t, sc, d, binds), 0..=2)
                    .prop_map(move |ps| {
                        let (pats, bound): (Vec<Pat<V>>, Vec<Bound>) = ps.into_iter().unzip();
                        let p = if is_list {
                            Pat::List(pats)
                        } else {
                            Pat::Array(pats)
                        };
                        (p, bound.concat())
                    })
                    .boxed(),
            ));
            if is_list {
                alts.push((
                    2,
                    (pat::<V>(t, sc, d, binds), pat::<V>(ty, sc, d, binds))
                        .prop_map(|((h, hb), (tl, tb))| {
                            (
                                Pat::Cons {
                                    head: Box::new(h),
                                    tail: Box::new(tl),
                                },
                                [hb, tb].concat(),
                            )
                        })
                        .boxed(),
                ));
            }
        }
        Ty::Option(t) => {
            alts.push(leaf(Pat::Name(path("None"))));
            alts.push((
                2,
                pat::<V>(t, sc, d, binds)
                    .prop_map(|(p, b)| {
                        (
                            Pat::Ctor {
                                name: path("Some"),
                                exprs: Vec::new(),
                                last: Box::new(p),
                            },
                            b,
                        )
                    })
                    .boxed(),
            ));
        }
        Ty::Record => {
            alts.push((
                2,
                (
                    prop::sample::subsequence(vec!["A", "R.A", "C"], 1..=2),
                    pat::<V>(&Ty::Int, sc, d, binds),
                    pat::<V>(&Ty::Int, sc, d, binds),
                )
                    .prop_filter("a field twice", |(fs, _, _)| {
                        !(fs.contains(&"A") && fs.contains(&"R.A"))
                    })
                    .prop_map(|(fs, p1, p2)| {
                        let mut bound = Vec::new();
                        let mut fields = Vec::new();
                        for (f, (p, b)) in fs.into_iter().zip([p1, p2]) {
                            fields.push((path(f), p));
                            bound.extend(b);
                        }
                        (
                            Pat::Record(Vec1::from_vec(fields).expect("non-empty")),
                            bound,
                        )
                    })
                    .boxed(),
            ));
        }
        _ => {}
    }
    let t = ty.clone();
    alts.push((
        2,
        pat::<V>(&t, sc, d, binds)
            .prop_map(move |(p, b)| {
                (
                    Pat::Typed {
                        pat: Box::new(p),
                        ty: type_of(&t),
                    },
                    b,
                )
            })
            .boxed(),
    ));
    // Each side of `|` binds nothing, so both bind the same names.
    alts.push((
        1,
        (pat::<V>(ty, sc, d, false), pat::<V>(ty, sc, d, false))
            .prop_map(|((l, _), (r, _))| (Pat::Or(Box::new(l), Box::new(r)), Vec::new()))
            .boxed(),
    ));
    // Both sides of `|` bind the same names at the same types, in shapes and
    // orders of their own ([`reshaped`]); the generator's rules keep out one
    // of them bound beside the or-pattern too, which F# refuses (FS0038).
    if binds {
        let (t, s) = (ty.clone(), sc.clone());
        alts.push((
            1,
            pat::<V>(ty, sc, d, true)
                .prop_flat_map(move |(p, b)| {
                    let bound = b.clone();
                    (Just(p.clone()), reshaped(&p, &b, &t, &s), any::<bool>()).prop_map(
                        move |(p, q, swap)| {
                            let (l, r) = if swap { (q, p) } else { (p, q) };
                            (Pat::Or(Box::new(l), Box::new(r)), bound.clone())
                        },
                    )
                })
                .boxed(),
        ));
    }
    alts.push((
        1,
        (pat::<V>(ty, sc, d, binds), pat::<V>(ty, sc, d, binds))
            .prop_map(|((l, lb), (r, rb))| {
                (Pat::Ands(Vec2::new(l, r, Vec::new())), [lb, rb].concat())
            })
            .boxed(),
    ));
    if binds {
        let t = ty.clone();
        alts.push((
            1,
            (pat::<V>(ty, sc, d, binds), binder())
                // A name F# could read as a constructor's is a variable
                // alias only from F# 6, as a pattern.
                .prop_filter_map("an alias F# refuses", move |((p, b), n)| {
                    let at = narrowed(&p, &t)?;
                    let alias = match VarName::new(n.clone()) {
                        Ok(v) => AsAlias::Var(v),
                        Err(n) => AsAlias::Pat(
                            AliasPat::new(
                                V::NonVariablePatternsToRightOfAsPatterns::WITNESS?,
                                Pat::Name(LongIdent::single(n)),
                            )
                            .ok()?,
                        ),
                    };
                    let mut bound = b;
                    bound.push((n, at));
                    Some((
                        Pat::As {
                            pat: Box::new(p),
                            alias,
                        },
                        bound,
                    ))
                })
                .boxed(),
        ));
        // `p as q` with `q` any pattern but a variable, at the type `p`
        // narrows to (F# 6).
        if let Some(gate) = V::NonVariablePatternsToRightOfAsPatterns::WITNESS {
            let (t, s) = (ty.clone(), sc.clone());
            let lhs =
                pat::<V>(ty, sc, d, binds).prop_filter("a type test at no type of the scope", {
                    let t = t.clone();
                    move |(p, _)| narrowed(p, &t).is_some()
                });
            alts.push((
                1,
                lhs.prop_flat_map(move |(p, b)| {
                    let at = narrowed(&p, &t).expect("filtered above");
                    pat::<V>(&at, &s, d, binds).prop_filter_map(
                        "a variable, or an alias that reads otherwise",
                        move |(q, qb)| {
                            let bound: Bound = b.iter().chain(&qb).cloned().collect();
                            let alias = if matches!(&q, Pat::Name(n) if n.segments().len() == 1) {
                                // A single name, which F# reads as a variable:
                                // the refusal the generator still asks the
                                // tree for.
                                AliasPat::new(gate, q).ok()?
                            } else {
                                alias_reads_one_way(&q).then_some(())?;
                                AliasPat::new(gate, q).expect(OWN_RULE)
                            };
                            Some((
                                Pat::As {
                                    pat: Box::new(p.clone()),
                                    alias: AsAlias::Pat(alias),
                                },
                                bound,
                            ))
                        },
                    )
                })
                .boxed(),
            ));
        }
    }
    // An active pattern of the prelude's, applied to its expressions and to
    // a pattern of what it gives.
    for active in Active::ALL {
        let Some(given) = active.gives(ty) else {
            continue;
        };
        let s = sc.clone();
        let at = given.clone();
        alts.push((
            active.weight(),
            (
                defer(move || arguments::<V>(&active.params(), &s, true)),
                pat::<V>(&given, sc, d, binds),
                any::<prop::sample::Index>(),
                any::<bool>(),
            )
                .prop_map(move |(args, drawn, pick, own_name)| {
                    // Where the pattern may bind, every other time its last
                    // argument binds a name the arguments before it use, if
                    // they use one a pattern binds: theirs is the value
                    // around the pattern, which the binder does not reach.
                    let mut used = Vec::new();
                    args.iter().for_each(|e| arg_uses(e, &mut used));
                    let own: Vec<&str> = BINDERS
                        .iter()
                        .copied()
                        .filter(|b| used.iter().any(|u| u == b))
                        .collect();
                    let (last, bound) = if binds && own_name && !own.is_empty() {
                        let n = ident(own[pick.index(own.len())]);
                        (
                            Pat::Name(LongIdent::single(n.clone())),
                            vec![(n, at.clone())],
                        )
                    } else {
                        drawn
                    };
                    (
                        Pat::Ctor {
                            name: path(active.name()),
                            exprs: args.into_iter().map(expr_arg).collect(),
                            last: Box::new(last),
                        },
                        bound,
                    )
                })
                .boxed(),
        ));
        if active.omits_last() {
            // Applied to its expressions alone. The tree holds the last as
            // a pattern, and would read a single name in it as a binder.
            let s = sc.clone();
            alts.push((
                active.weight(),
                defer(move || {
                    let params = active.params();
                    let (last, before) = params.split_last().expect("a parameter");
                    (
                        arguments::<V>(before, &s, true),
                        arguments::<V>(std::slice::from_ref(last), &s, false),
                    )
                        .boxed()
                })
                .prop_map(move |(before, mut last)| {
                    (
                        Pat::Ctor {
                            name: path(active.name()),
                            exprs: before.into_iter().map(expr_arg).collect(),
                            last: Box::new(last.remove(0)),
                        },
                        Vec::new(),
                    )
                })
                .boxed(),
            ));
        }
    }
    weighted(alts)
}

/// The type `p as q` matches `q` at: `T` after `:? T`, else `ty`, the type
/// `p` matches. `None` for a type test at a type the scope has no values of
/// (`System.ArgumentException`).
fn narrowed<V: Version>(p: &Pat<V>, ty: &Ty) -> Option<Ty> {
    let Pat::IsInst(tested) = p else {
        return Some(ty.clone());
    };
    let Type::Name(path) = tested else {
        return None;
    };
    match path.segments() {
        [only] => match only.as_str() {
            "int" => Some(Ty::Int),
            "string" => Some(Ty::Str),
            "R" => Some(Ty::Record),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `p` binds no name.
fn binds_nothing<V: Version>(p: &Pat<V>) -> bool {
    let mut names = Vec::new();
    pat_names(p, &mut names);
    names.is_empty()
}

/// A pattern matching values of `ty` that binds the names `p` binds, each at
/// the type `p` binds it at (`bound`), in another shape and order: `p` with
/// each part binding nothing redrawn, a binder annotated or joined by `&` to
/// a pattern binding nothing, the parts of `&`, `|` and a record taken in
/// either order, and the names bound at one type permuted among their
/// places. So `p | q` is an or-pattern whose sides bind the same names.
fn reshaped<V: Version>(p: &Pat<V>, bound: &Bound, ty: &Ty, sc: &Sc) -> BoxedStrategy<Pat<V>> {
    // Names are permuted only among those of one type and one kind: a
    // variable's name stays one, where `as` takes it.
    let mut groups: BTreeMap<(String, bool), Vec<Ident>> = BTreeMap::new();
    for (n, t) in bound {
        groups
            .entry((format!("{t:?}"), VarName::new(n.clone()).is_ok()))
            .or_default()
            .push(n.clone());
    }
    let permutations: Vec<BoxedStrategy<(Vec<Ident>, Vec<Ident>)>> = groups
        .into_values()
        .map(|names| {
            Just(names.clone())
                .prop_shuffle()
                .prop_map(move |to| (names.clone(), to))
                .boxed()
        })
        .collect();
    (rearranged(p, ty, sc), permutations)
        .prop_map(|(q, permutations)| {
            let renaming: HashMap<Ident, Ident> = permutations
                .into_iter()
                .flat_map(|(from, to)| from.into_iter().zip(to))
                .collect();
            renamed(&q, &renaming)
        })
        .boxed()
}

/// A pattern binding nothing, matching values of `ty`.
fn nothing<V: Version>(ty: &Ty, sc: &Sc) -> BoxedStrategy<Pat<V>> {
    pat::<V>(ty, sc, 1, false).prop_map(|(p, _)| p).boxed()
}

/// `p`, matching values of `ty`, rearranged as [`reshaped`] says, binding
/// each name where `p` does.
fn rearranged<V: Version>(p: &Pat<V>, ty: &Ty, sc: &Sc) -> BoxedStrategy<Pat<V>> {
    if binds_nothing(p) {
        return prop_oneof![Just(p.clone()), nothing::<V>(ty, sc)].boxed();
    }
    let t = ty.clone();
    let inner: BoxedStrategy<Pat<V>> = match (p, ty) {
        (Pat::Tuple(ps), Ty::Tuple(ts)) => ps
            .as_slice()
            .iter()
            .zip(ts)
            .map(|(p, t)| rearranged(p, t, sc))
            .collect::<Vec<_>>()
            .prop_map(|ps| Pat::Tuple(Vec2::from_vec(ps).expect("two")))
            .boxed(),
        (Pat::List(ps), Ty::List(t)) | (Pat::Array(ps), Ty::Array(t)) => {
            let is_list = matches!(p, Pat::List(_));
            ps.iter()
                .map(|p| rearranged(p, t, sc))
                .collect::<Vec<_>>()
                .prop_map(move |ps| {
                    if is_list {
                        Pat::List(ps)
                    } else {
                        Pat::Array(ps)
                    }
                })
                .boxed()
        }
        (Pat::Cons { head, tail }, Ty::List(t)) => {
            (rearranged(head, t, sc), rearranged(tail, ty, sc))
                .prop_map(|(h, tl)| Pat::Cons {
                    head: Box::new(h),
                    tail: Box::new(tl),
                })
                .boxed()
        }
        (Pat::Ctor { name, exprs, last }, _) => {
            let at = match (Active::named(name), ty) {
                // One whose last argument is an expression binds nothing.
                (Some(active), _) => match (active.last(exprs.len()), active.gives(ty)) {
                    (Some(Last::Pattern), Some(given)) => given,
                    _ => unreachable!("{active:?} of {} arguments at {ty:?}", exprs.len() + 1),
                },
                (None, Ty::Option(t)) => (**t).clone(),
                (None, Ty::Exn) => Ty::Str,
                (None, _) => unreachable!("a constructor at {ty:?}"),
            };
            // The arguments before the last are expressions over the scope
            // around the whole pattern, which both sides of `|` sit in.
            let (name, exprs) = (name.clone(), exprs.clone());
            rearranged(last, &at, sc)
                .prop_map(move |a| Pat::Ctor {
                    name: name.clone(),
                    exprs: exprs.clone(),
                    last: Box::new(a),
                })
                .boxed()
        }
        (Pat::Record(fields), Ty::Record) => {
            let names: Vec<LongIdent> = fields.as_slice().iter().map(|(f, _)| f.clone()).collect();
            (
                fields
                    .as_slice()
                    .iter()
                    .map(|(_, p)| rearranged(p, &Ty::Int, sc))
                    .collect::<Vec<_>>(),
                any::<bool>(),
            )
                .prop_map(move |(ps, reverse)| {
                    let mut fields: Vec<_> = names.iter().cloned().zip(ps).collect();
                    if reverse {
                        fields.reverse();
                    }
                    Pat::Record(Vec1::from_vec(fields).expect("non-empty"))
                })
                .boxed()
        }
        (
            Pat::Typed {
                pat,
                ty: annotation,
            },
            _,
        ) => {
            let annotation = annotation.clone();
            rearranged(pat, ty, sc)
                .prop_map(move |p| Pat::Typed {
                    pat: Box::new(p),
                    ty: annotation.clone(),
                })
                .boxed()
        }
        (Pat::As { pat, alias }, _) => {
            // A type test before `as` fixes the type the alias is bound at
            // ([`narrowed`]), so one stays, and a pattern that is none does
            // not become one.
            let lhs = if matches!(**pat, Pat::IsInst(_)) {
                Just((**pat).clone()).boxed()
            } else {
                let original = (**pat).clone();
                rearranged(pat, ty, sc)
                    .prop_map(move |q| {
                        if matches!(q, Pat::IsInst(_)) {
                            original.clone()
                        } else {
                            q
                        }
                    })
                    .boxed()
            };
            let alias = match alias {
                AsAlias::Var(_) => Just(alias.clone()).boxed(),
                AsAlias::Pat(a) => {
                    let at = narrowed(pat, ty).expect("an alias at a type of the scope");
                    let (gate, original) = (a.gate(), alias.clone());
                    rearranged(a.pat(), &at, sc)
                        .prop_map(move |q| {
                            AliasPat::new(gate, q).map_or(original.clone(), AsAlias::Pat)
                        })
                        .boxed()
                }
            };
            (lhs, alias)
                .prop_map(|(p, alias)| Pat::As {
                    pat: Box::new(p),
                    alias,
                })
                .boxed()
        }
        (Pat::Or(l, r), _) => (rearranged(l, ty, sc), rearranged(r, ty, sc), any::<bool>())
            .prop_map(|(l, r, swap)| {
                let (l, r) = if swap { (r, l) } else { (l, r) };
                Pat::Or(Box::new(l), Box::new(r))
            })
            .boxed(),
        (Pat::Ands(ps), _) => (
            ps.as_slice()
                .iter()
                .map(|p| rearranged(p, ty, sc))
                .collect::<Vec<_>>(),
            any::<bool>(),
        )
            .prop_map(|(mut ps, reverse)| {
                if reverse {
                    ps.reverse();
                }
                Pat::Ands(Vec2::from_vec(ps).expect("two"))
            })
            .boxed(),
        _ => Just(p.clone()).boxed(),
    };
    let annotate = {
        let t = t.clone();
        inner
            .clone()
            .prop_map(move |p| Pat::Typed {
                pat: Box::new(p),
                ty: type_of(&t),
            })
            .boxed()
    };
    let joined = (inner.clone(), nothing::<V>(&t, sc), any::<bool>())
        .prop_map(|(p, q, first)| {
            let ps = if first { vec![p, q] } else { vec![q, p] };
            Pat::Ands(Vec2::from_vec(ps).expect("two"))
        })
        .boxed();
    weighted(vec![(4, inner), (1, annotate), (1, joined)])
}

/// `p` with each name it binds that `renaming` holds renamed. A name in a
/// constructor's argument before its last is a use of a value in the scope
/// around the pattern, which no renaming of the pattern's binders reaches, so
/// it stays.
fn renamed<V: Version>(p: &Pat<V>, renaming: &HashMap<Ident, Ident>) -> Pat<V> {
    let one = |p: &Pat<V>| renamed(p, renaming);
    let new = |n: &Ident| renaming.get(n).unwrap_or(n).clone();
    match p {
        Pat::Name(path) => match path.segments() {
            [only] => Pat::Name(LongIdent::single(new(only))),
            _ => p.clone(),
        },
        Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => p.clone(),
        Pat::Ctor { name, exprs, last } => Pat::Ctor {
            name: name.clone(),
            exprs: exprs.clone(),
            last: Box::new(one(last)),
        },
        Pat::Tuple(ps) => {
            Pat::Tuple(Vec2::from_vec(ps.as_slice().iter().map(one).collect()).expect("two"))
        }
        Pat::Ands(ps) => {
            Pat::Ands(Vec2::from_vec(ps.as_slice().iter().map(one).collect()).expect("two"))
        }
        Pat::List(ps) => Pat::List(ps.iter().map(one).collect()),
        Pat::Array(ps) => Pat::Array(ps.iter().map(one).collect()),
        Pat::Cons { head, tail } => Pat::Cons {
            head: Box::new(one(head)),
            tail: Box::new(one(tail)),
        },
        Pat::Typed { pat, ty } => Pat::Typed {
            pat: Box::new(one(pat)),
            ty: ty.clone(),
        },
        Pat::As { pat, alias } => Pat::As {
            pat: Box::new(one(pat)),
            alias: match alias {
                AsAlias::Var(v) => AsAlias::Var(
                    VarName::new(new(v.ident()))
                        .expect("a variable's name permuted with variables'"),
                ),
                AsAlias::Pat(a) => AsAlias::Pat(
                    AliasPat::new(a.gate(), one(a.pat())).expect("an alias renamed in its kind"),
                ),
            },
        },
        Pat::Or(l, r) => Pat::Or(Box::new(one(l)), Box::new(one(r))),
        Pat::Record(fields) => Pat::Record(
            Vec1::from_vec(
                fields
                    .as_slice()
                    .iter()
                    .map(|(f, p)| (f.clone(), one(p)))
                    .collect(),
            )
            .expect("non-empty"),
        ),
    }
}

/// A pattern for a binder, annotated whole: its type must be fixed before its
/// uses, which may test its runtime type, look a member up, or stand as an
/// implicit yield, whose reading F# decides by the type known at that point.
fn param<V: Version>(ty: &Ty, sc: &Sc, depth: u32) -> BoxedStrategy<(Pat<V>, Bound)> {
    let t = ty.clone();
    pat::<V>(ty, sc, depth, true)
        .prop_map(move |(p, b)| {
            let p = if !matches!(p, Pat::Typed { .. }) {
                Pat::Typed {
                    pat: Box::new(p),
                    ty: type_of(&t),
                }
            } else {
                p
            };
            (p, b)
        })
        .boxed()
}

fn bx<V: Version>(e: Expr<V>) -> Box<Expr<V>> {
    Box::new(e)
}

/// An expression of type `ty` in scope `sc`, `depth` levels deep at most
/// (beyond the few levels a type's simplest value needs).
pub fn expr<V: Version>(ty: &Ty, sc: &Sc, depth: u32) -> BoxedStrategy<Expr<V>> {
    let (t, s) = (ty.clone(), sc.clone());
    defer(move || expr_now::<V>(&t, &s, depth))
}

/// The simplest values of `ty`: a name in scope, a constant, or the type's
/// constructor over simplest values.
fn simplest<V: Version>(ty: &Ty, sc: &Sc) -> BoxedStrategy<Expr<V>> {
    let mut alts: Vec<(u32, BoxedStrategy<Expr<V>>)> = Vec::new();
    let names = sc.of_type(ty);
    if !names.is_empty() {
        alts.push((3, prop::sample::select(names).prop_map(Expr::Name).boxed()));
    }
    if let Some(c) = constants(ty) {
        alts.push((3, c));
    }
    let s = sc.clone();
    let simple = move |t: &Ty| {
        let (t, s) = (t.clone(), s.clone());
        defer(move || simplest::<V>(&t, &s))
    };
    let made: BoxedStrategy<Expr<V>> = match ty {
        Ty::Int | Ty::Bool | Ty::Unit => {
            return weighted(alts);
        }
        Ty::Str => Just(Expr::Null).boxed(),
        Ty::Obj => prop_oneof![
            Just(Expr::Null),
            simple(&Ty::Int).prop_map(|e| Expr::Upcast {
                expr: bx(e),
                ty: named("obj"),
            }),
        ]
        .boxed(),
        Ty::Exn => simple(&Ty::Str)
            .prop_map(|m| Expr::App {
                func: bx(name("Failure")),
                arg: bx(m),
            })
            .boxed(),
        Ty::Disposable => Just(name("v")).boxed(),
        Ty::Record => (simple(&Ty::Int), simple(&Ty::Int))
            .prop_map(|(a, c)| Expr::Record {
                copy: None,
                fields: Vec1::new((path("A"), a), vec![(path("C"), c)]),
            })
            .boxed(),
        Ty::Builder => Just(Expr::App {
            func: bx(name("B")),
            arg: bx(Expr::Const(Const::Unit)),
        })
        .boxed(),
        Ty::List(t) => prop_oneof![
            Just(Expr::List(None)),
            simple(t).prop_map(|e| Expr::List(Some(Box::new(ListBody::Elements(Vec1::new(
                e,
                Vec::new()
            )))))),
        ]
        .boxed(),
        Ty::Array(t) => prop_oneof![
            Just(Expr::Array(None)),
            simple(t).prop_map(|e| Expr::Array(Some(Box::new(ListBody::Elements(Vec1::new(
                e,
                Vec::new()
            )))))),
        ]
        .boxed(),
        Ty::Seq(_) => Just(name("Seq.empty")).boxed(),
        Ty::Option(t) => prop_oneof![
            Just(name("None")),
            simple(t).prop_map(|e| Expr::App {
                func: bx(name("Some")),
                arg: bx(e),
            }),
        ]
        .boxed(),
        Ty::Lazy(t) => simple(t).prop_map(|e| Expr::Lazy(bx(e))).boxed(),
        Ty::Tuple(ts) => ts
            .iter()
            .map(&simple)
            .collect::<Vec<_>>()
            .prop_map(|es| Expr::Tuple(Vec2::from_vec(es).expect("two")))
            .boxed(),
        Ty::Fun(a, b) => {
            let inner = sc.clone();
            let (a, b) = ((**a).clone(), (**b).clone());
            let outer = sc.clone();
            let at = a.clone();
            param::<V>(&a, sc, 1)
                .prop_filter("a name bound twice", |(p, _)| {
                    admits_params(vec![p.clone()])
                })
                .prop_filter(ARGUMENT_READ_OTHERWISE, move |(p, _)| {
                    params_read_as_drawn(&[(p, &at)], &outer).is_ok()
                })
                .prop_flat_map(move |(p, bound)| {
                    let s = Rc::new(inner.with(vars(&bound)));
                    simplest::<V>(&b, &s).prop_map(move |body| Expr::Lambda {
                        params: admitted_params(vec![p.clone()]),
                        body: bx(body),
                    })
                })
                .boxed()
        }
    };
    alts.push((2, made));
    weighted(alts)
}

/// `e : obj`, so a runtime test or coercion from it is from `obj`, not from
/// the type `null` has before inference fixes it (FS0008).
fn as_obj<V: Version>(e: Expr<V>) -> Expr<V> {
    Expr::Typed {
        expr: bx(e),
        ty: named("obj"),
    }
}

/// `rule`'s strategy for `ty` in `sc` at `depth`, built only when drawn.
fn rule<V: Version>(
    w: u32,
    ty: &Ty,
    sc: &Sc,
    depth: u32,
    rule: fn(&Ty, &Sc, u32) -> BoxedStrategy<Expr<V>>,
) -> (u32, BoxedStrategy<Expr<V>>) {
    let (t, s) = (ty.clone(), sc.clone());
    (w, defer(move || rule(&t, &s, depth)))
}

fn expr_now<V: Version>(ty: &Ty, sc: &Sc, depth: u32) -> BoxedStrategy<Expr<V>> {
    if depth == 0 {
        return simplest(ty, sc);
    }
    let d = depth - 1;
    let mut alts = vec![(6, simplest::<V>(ty, sc))];
    // Rules for any type.
    alts.push(rule(2, ty, sc, d, |ty, sc, d| {
        // `f x`, the function drawn at `arg -> ty`.
        arb_ty(1)
            .prop_flat_map({
                let (ty, sc) = (ty.clone(), sc.clone());
                move |a| {
                    (
                        expr::<V>(&Ty::fun(a.clone(), ty.clone()), &sc, d),
                        expr::<V>(&a, &sc, d),
                    )
                }
            })
            .prop_map(|(func, arg)| Expr::App {
                func: bx(func),
                arg: bx(arg),
            })
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        // `f (a, b)`: a function of a pair applied to an argument list.
        (arb_ty(0), arb_ty(0))
            .prop_flat_map({
                let (ty, sc) = (ty.clone(), sc.clone());
                move |(a, b)| {
                    let f = Ty::fun(Ty::Tuple(vec![a.clone(), b.clone()]), ty.clone());
                    (
                        expr::<V>(&f, &sc, d),
                        expr::<V>(&a, &sc, d),
                        expr::<V>(&b, &sc, d),
                    )
                }
            })
            .prop_map(|(func, x, y)| Expr::MethodApp {
                func: bx(func),
                args: Args::Positional(Vec2::new(x, y, Vec::new())),
            })
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        // `x |> f` and `f <| x`.
        (arb_ty(1), any::<bool>())
            .prop_flat_map({
                let (ty, sc) = (ty.clone(), sc.clone());
                move |(a, forward)| {
                    (
                        expr::<V>(&a, &sc, d),
                        expr::<V>(&Ty::fun(a, ty.clone()), &sc, d),
                        Just(forward),
                    )
                }
            })
            .prop_map(|(x, f, forward)| {
                let (op, lhs, rhs) = if forward { ("|>", x, f) } else { ("<|", f, x) };
                Expr::Infix {
                    op: infix(op),
                    lhs: bx(lhs),
                    rhs: bx(rhs),
                }
            })
            .boxed()
    }));
    alts.push(rule(2, ty, sc, d, |ty, sc, d| {
        let unit = *ty == Ty::Unit;
        (
            expr::<V>(&Ty::Bool, sc, d),
            expr::<V>(ty, sc, d),
            if unit {
                prop::option::of(expr::<V>(ty, sc, d)).boxed()
            } else {
                expr::<V>(ty, sc, d).prop_map(Some).boxed()
            },
        )
            .prop_map(|(cond, then_branch, else_branch)| Expr::IfThenElse {
                cond: bx(cond),
                then_branch: bx(then_branch),
                else_branch: else_branch.map(bx),
            })
            .boxed()
    }));
    alts.push(rule(2, ty, sc, d, |ty, sc, d| {
        arb_ty(1)
            .prop_flat_map({
                let (ty, sc) = (ty.clone(), sc.clone());
                move |s| (expr::<V>(&s, &sc, d), clauses::<V>(&s, &ty, &sc, d))
            })
            .prop_map(|(scrutinee, clauses)| Expr::Match {
                scrutinee: bx(scrutinee),
                clauses,
            })
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        // `match e with | :? t as x -> ignore (x : t); r | _ -> r`: a type
        // test's alias used at the type tested. `(:? t) as x` would bind it
        // at the type matched, so the checker reads the bare spelling here
        // ([`super::reach`]).
        let (ty, sc) = (ty.clone(), sc.clone());
        let tested = prop::sample::select(vec![
            ("int", Ty::Int),
            ("string", Ty::Str),
            ("R", Ty::Record),
        ]);
        (tested, binder())
            // A name F# could read as a constructor's is a variable alias
            // only from F# 6, as a pattern.
            .prop_filter_map("an alias F# refuses", |((tested, at), n)| {
                let alias = match VarName::new(n.clone()) {
                    Ok(v) => AsAlias::Var(v),
                    Err(n) => AsAlias::Pat(
                        AliasPat::new(
                            V::NonVariablePatternsToRightOfAsPatterns::WITNESS?,
                            Pat::Name(LongIdent::single(n)),
                        )
                        .ok()?,
                    ),
                };
                Some((tested, at, n, alias))
            })
            .prop_flat_map(move |(tested, at, n, alias)| {
                let inner = Rc::new(sc.with([local(&n, at)]));
                (
                    expr::<V>(&Ty::Obj, &sc, d),
                    expr::<V>(&ty, &inner, d),
                    expr::<V>(&ty, &sc, d),
                )
                    .prop_map(move |(scrutinee, hit, miss)| {
                        let used = Expr::App {
                            func: bx(name("ignore")),
                            arg: bx(Expr::Typed {
                                expr: bx(Expr::Name(LongIdent::single(n.clone()))),
                                ty: named(tested),
                            }),
                        };
                        let test = LinearPat::new(Pat::As {
                            pat: Box::new(Pat::IsInst(named(tested))),
                            alias: alias.clone(),
                        });
                        let wildcard = LinearPat::new(Pat::Wildcard);
                        Expr::Match {
                            scrutinee: bx(scrutinee),
                            clauses: Vec1::new(
                                MatchClause {
                                    pat: annotated(test, &Ty::Obj),
                                    guard: None,
                                    result: Expr::Sequential(bx(used), bx(hit)),
                                },
                                vec![MatchClause {
                                    pat: wildcard,
                                    guard: None,
                                    result: miss,
                                }],
                            ),
                        }
                    })
            })
            .boxed()
    }));
    alts.push(rule(2, ty, sc, d, |ty, sc, d| {
        let ty = ty.clone();
        let sc = sc.clone();
        bindings::<V>(&sc, d, false)
            .prop_filter_map("F# refuses the group locally", |(b, bound)| {
                group_admitted(&b, false, true).then(|| (LocalBindings::new(b), bound))
            })
            .prop_flat_map(move |(bindings, bound)| {
                let s = Rc::new(sc.with(bound));
                expr::<V>(&ty, &s, d).prop_map(move |body| Expr::LetIn {
                    bindings: bindings.clone(),
                    body: bx(body),
                })
            })
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        (expr::<V>(&Ty::Unit, sc, d), expr::<V>(ty, sc, d))
            .prop_map(|(x, y)| Expr::Sequential(bx(x), bx(y)))
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        let t = ty.clone();
        (expr::<V>(ty, sc, d), prop::bool::weighted(0.2))
            .prop_map(move |(e, anon)| Expr::Typed {
                expr: bx(e),
                ty: if anon { Type::Anon } else { type_of(&t) },
            })
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        (expr::<V>(ty, sc, d), exn_clauses::<V>(ty, sc, d))
            .prop_map(|(body, clauses)| Expr::TryWith {
                body: bx(body),
                clauses,
            })
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        (expr::<V>(ty, sc, d), expr::<V>(&Ty::Unit, sc, d))
            .prop_map(|(body, finally)| Expr::TryFinally {
                body: bx(body),
                finally: bx(finally),
            })
            .boxed()
    }));
    alts.push(rule(1, ty, sc, d, |ty, sc, d| {
        expr::<V>(&Ty::Lazy(Box::new(ty.clone())), sc, d)
            .prop_map(|e| Expr::FieldGet {
                expr: bx(e),
                field: ident("Value"),
            })
            .boxed()
    }));
    if !matches!(ty, Ty::Obj) {
        alts.push(rule(1, ty, sc, d, |ty, sc, d| {
            let t = type_of(ty);
            expr::<V>(&Ty::Obj, sc, d)
                .prop_map(move |e| Expr::Downcast {
                    expr: bx(as_obj(e)),
                    ty: t.clone(),
                })
                .boxed()
        }));
    }
    match ty {
        Ty::Int => {
            alts.push(rule(3, ty, sc, d, |_, sc, d| {
                (
                    prop::sample::select(vec![
                        "+", "-", "*", "/", "%", "&&&", "|||", "^^^", "<<<", ">>>",
                    ]),
                    expr::<V>(&Ty::Int, sc, d),
                    expr::<V>(&Ty::Int, sc, d),
                )
                    .prop_map(|(op, l, r)| Expr::Infix {
                        op: infix(op),
                        lhs: bx(l),
                        rhs: bx(r),
                    })
                    .boxed()
            }));
            // FSharp.Core's `~-`, `~+` and `~~~` at `int`, applied prefix.
            alts.push(rule(2, ty, sc, d, |_, sc, d| {
                (
                    prop::sample::select(vec!["-", "+", "~~~"]),
                    expr::<V>(&Ty::Int, sc, d),
                )
                    .prop_map(|(op, arg)| Expr::Prefix {
                        op: PrefixOperator::new(op).expect("a prefix operator"),
                        arg: bx(arg),
                    })
                    .boxed()
            }));
            alts.push(rule(2, ty, sc, d, |_, sc, d| method_call::<V>(sc, d)));
            alts.push(rule(5, ty, sc, d, |_, sc, d| {
                overloaded_by_arity::<V>(sc, d)
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                prop_oneof![
                    expr::<V>(&Ty::Record, sc, d).prop_map(|r| (r, Ty::Record, "A")),
                    expr::<V>(&Ty::Record, sc, d).prop_map(|r| (r, Ty::Record, "C")),
                    expr::<V>(&Ty::Str, sc, d).prop_map(|s| (s, Ty::Str, "Length")),
                ]
                // Annotated, as a member's lookup needs its object's type
                // fixed (FS0072).
                .prop_map(|(e, t, f)| Expr::FieldGet {
                    expr: bx(Expr::Typed {
                        expr: bx(e),
                        ty: type_of(&t),
                    }),
                    field: ident(f),
                })
                .boxed()
            }));
        }
        Ty::Bool => {
            alts.push(rule(2, ty, sc, d, |_, sc, d| {
                (
                    prop::sample::select(vec!["&&", "||"]),
                    expr::<V>(&Ty::Bool, sc, d),
                    expr::<V>(&Ty::Bool, sc, d),
                )
                    .prop_map(|(op, l, r)| Expr::Infix {
                        op: infix(op),
                        lhs: bx(l),
                        rhs: bx(r),
                    })
                    .boxed()
            }));
            alts.push(rule(2, ty, sc, d, |_, sc, d| {
                (
                    arb_ty(1),
                    prop::sample::select(vec!["=", "<>", "<", ">=", "<="]),
                )
                    .prop_filter("no ordering", |(t, op)| {
                        t.has_equality()
                            && (matches!(*op, "=" | "<>") || matches!(t, Ty::Int | Ty::Str))
                    })
                    .prop_flat_map({
                        let sc = sc.clone();
                        move |(t, op)| (Just(op), expr::<V>(&t, &sc, d), expr::<V>(&t, &sc, d))
                    })
                    .prop_map(|(op, l, r)| Expr::Infix {
                        op: infix(op),
                        lhs: bx(l),
                        rhs: bx(r),
                    })
                    .boxed()
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                (
                    expr::<V>(&Ty::Obj, sc, d),
                    prop::sample::select(vec!["int", "string", "R"]),
                )
                    .prop_map(|(e, t)| Expr::TypeTest {
                        expr: bx(as_obj(e)),
                        ty: named(t),
                    })
                    .boxed()
            }));
        }
        Ty::Unit => {
            alts.push(rule(2, ty, sc, d, |_, sc, d| {
                let targets: Vec<(LongIdent, Ty)> = sc
                    .vars
                    .iter()
                    .filter(|v| v.mutable)
                    .map(|v| (v.path.clone(), v.ty.clone()))
                    .chain([(path("rv.C"), Ty::Int)])
                    .collect();
                let sc = sc.clone();
                prop::sample::select(targets)
                    .prop_flat_map(move |(target, t)| {
                        expr::<V>(&t, &sc, d).prop_map(move |value| Expr::Set {
                            target: target.clone(),
                            value: bx(value),
                        })
                    })
                    .boxed()
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                (expr::<V>(&Ty::Bool, sc, d), expr::<V>(&Ty::Unit, sc, d))
                    .prop_map(|(cond, body)| Expr::While {
                        cond: bx(cond),
                        body: bx(body),
                    })
                    .boxed()
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                let sc = sc.clone();
                (
                    binder(),
                    expr::<V>(&Ty::Int, &sc, d),
                    expr::<V>(&Ty::Int, &sc, d),
                    prop_oneof![Just(ForDirection::To), Just(ForDirection::Downto)],
                )
                    .prop_flat_map(move |(var, from, to, direction)| {
                        let inner = Rc::new(sc.with([local(&var, Ty::Int)]));
                        expr::<V>(&Ty::Unit, &inner, d).prop_map(move |body| Expr::For {
                            var: var.clone(),
                            from: bx(from.clone()),
                            direction,
                            to: bx(to.clone()),
                            body: bx(body),
                        })
                    })
                    .boxed()
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                let sc = sc.clone();
                for_source::<V>(&sc, d)
                    .prop_flat_map(move |(source, elem)| {
                        let sc = sc.clone();
                        param::<V>(&elem, &sc, 1)
                            .prop_filter_map("a name bound twice", linear)
                            .prop_flat_map(move |(p, bound)| {
                                let inner = Rc::new(sc.with(vars(&bound)));
                                let source = source.clone();
                                expr::<V>(&Ty::Unit, &inner, d).prop_map(move |body| {
                                    Expr::ForEach {
                                        pat: p.clone(),
                                        source: Box::new(source.clone()),
                                        body: bx(body),
                                    }
                                })
                            })
                    })
                    .boxed()
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                expr::<V>(&Ty::Bool, sc, d)
                    .prop_map(|e| Expr::Assert(bx(e)))
                    .boxed()
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                expr::<V>(&Ty::Unit, sc, d)
                    .prop_map(|e| Expr::Do(bx(e)))
                    .boxed()
            }));
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                let sc = sc.clone();
                arb_ty(1)
                    .prop_flat_map(move |t| expr::<V>(&t, &sc, d))
                    .prop_map(|e| Expr::App {
                        func: bx(name("ignore")),
                        arg: bx(e),
                    })
                    .boxed()
            }));
        }
        Ty::Str => {
            // `e.ToString ()`: a method called with no arguments.
            alts.push(rule(1, ty, sc, d, |_, sc, d| {
                expr::<V>(&Ty::Int, sc, d)
                    .prop_map(|e| Expr::App {
                        func: bx(Expr::FieldGet {
                            expr: bx(e),
                            field: ident("ToString"),
                        }),
                        arg: bx(Expr::Const(Const::Unit)),
                    })
                    .boxed()
            }));
            alts.push(rule(2, ty, sc, d, |_, sc, d| {
                // `a + b`, both annotated: with `null` on a side, `+`
                // resolves only once inference reaches the end, so it would
                // default to `int` (FS0071), and its type is unknown where a
                // list decides whether to yield it. (`^` is deprecated for
                // strings, FS0101.)
                let string = |e| Expr::Typed {
                    expr: bx(e),
                    ty: named("string"),
                };
                (expr::<V>(&Ty::Str, sc, d), expr::<V>(&Ty::Str, sc, d))
                    .prop_map(move |(l, r)| Expr::Infix {
                        op: infix("+"),
                        lhs: bx(string(l)),
                        rhs: bx(string(r)),
                    })
                    .boxed()
            }));
        }
        Ty::Obj => {
            alts.push(rule(2, ty, sc, d, |_, sc, d| {
                let sc = sc.clone();
                arb_ty(1)
                    .prop_flat_map(move |t| expr::<V>(&t, &sc, d))
                    .prop_map(|e| Expr::Upcast {
                        expr: bx(e),
                        ty: named("obj"),
                    })
                    .boxed()
            }));
            alts.push(rule(3, ty, sc, d, |_, sc, d| computation::<V>(sc, d)));
            alts.push(rule(3, ty, sc, d, |_, sc, d| custom_operations::<V>(sc, d)));
        }
        Ty::Record => {
            alts.push(rule(2, ty, sc, d, |_, sc, d| {
                (
                    prop::option::of(expr::<V>(&Ty::Record, sc, d)),
                    prop::sample::select(vec!["A", "R.A"]),
                    expr::<V>(&Ty::Int, sc, d),
                    expr::<V>(&Ty::Int, sc, d),
                    0..3usize,
                )
                    .prop_map(|(copy, a_label, x, y, shape)| {
                        let a = (path(a_label), x);
                        let c = (path("C"), y);
                        let fields = match (copy.is_some(), shape) {
                            (true, 0) => Vec1::new(a, Vec::new()),
                            (true, 1) => Vec1::new(c, Vec::new()),
                            (_, 2) => Vec1::new(c, vec![a]),
                            _ => Vec1::new(a, vec![c]),
                        };
                        Expr::Record {
                            copy: copy.map(bx),
                            fields,
                        }
                    })
                    .boxed()
            }));
        }
        Ty::List(t) | Ty::Array(t) => {
            let is_list = matches!(ty, Ty::List(_));
            let elem = (**t).clone();
            let (s, el) = (sc.clone(), elem.clone());
            alts.push((
                4,
                defer(move || list_body::<V>(&el, &s, d))
                    .prop_map(move |body| {
                        let body = Some(Box::new(body));
                        if is_list {
                            Expr::List(body)
                        } else {
                            Expr::Array(body)
                        }
                    })
                    .boxed(),
            ));
            if is_list {
                alts.push(rule(2, ty, sc, d, |ty, sc, d| {
                    let Ty::List(t) = ty else { unreachable!() };
                    prop_oneof![
                        (expr::<V>(t, sc, d), expr::<V>(ty, sc, d)).prop_map(|(h, tl)| {
                            Expr::Cons {
                                head: bx(h),
                                tail: bx(tl),
                            }
                        }),
                        (expr::<V>(ty, sc, d), expr::<V>(ty, sc, d)).prop_map(|(l, r)| {
                            Expr::Infix {
                                op: infix("@"),
                                lhs: bx(l),
                                rhs: bx(r),
                            }
                        }),
                    ]
                    .boxed()
                }));
            }
        }
        Ty::Seq(_) => {
            alts.push(rule(2, ty, sc, d, |ty, sc, d| {
                let Ty::Seq(t) = ty else { unreachable!() };
                let target = type_of(ty);
                expr::<V>(&Ty::list((**t).clone()), sc, d)
                    .prop_map(move |e| Expr::Upcast {
                        expr: bx(e),
                        ty: target.clone(),
                    })
                    .boxed()
            }));
        }
        Ty::Option(t) => {
            let t = (**t).clone();
            let s = sc.clone();
            alts.push((
                2,
                defer(move || expr::<V>(&t, &s, d))
                    .prop_map(|e| Expr::App {
                        func: bx(name("Some")),
                        arg: bx(e),
                    })
                    .boxed(),
            ));
        }
        Ty::Lazy(t) => {
            let t = (**t).clone();
            let s = sc.clone();
            alts.push((
                2,
                defer(move || expr::<V>(&t, &s, d))
                    .prop_map(|e| Expr::Lazy(bx(e)))
                    .boxed(),
            ));
        }
        Ty::Tuple(ts) => {
            let parts: Vec<_> = ts.iter().map(|t| expr::<V>(t, sc, d)).collect();
            alts.push((
                4,
                parts
                    .prop_map(|es| Expr::Tuple(Vec2::from_vec(es).expect("two")))
                    .boxed(),
            ));
        }
        Ty::Fun(a, b) => {
            alts.push(rule(6, ty, sc, d, |ty, sc, d| lambda::<V>(ty, sc, d)));
            let (a, b) = ((**a).clone(), (**b).clone());
            let inner = sc.clone();
            alts.push((
                2,
                defer(move || clauses::<V>(&a, &b, &inner, d))
                    .prop_map(Expr::Function)
                    .boxed(),
            ));
            if let Some(op) = op_value(ty) {
                alts.push((2, op.prop_map(Expr::OpValue).boxed()));
            }
            if *ty == Ty::fun(Ty::Str, Ty::Int)
                && let Some(gate) = V::AccessorFunctionShorthand::WITNESS
            {
                // Annotated, as `_.Length` needs its argument's type fixed.
                alts.push((
                    1,
                    Just(Expr::Typed {
                        expr: bx(Expr::DotLambda {
                            gate,
                            path: path("Length"),
                        }),
                        ty: type_of(ty),
                    })
                    .boxed(),
                ));
            }
        }
        Ty::Exn | Ty::Disposable | Ty::Builder => {}
    }
    weighted(alts)
}

fn infix(op: &str) -> InfixOperator {
    InfixOperator::new(Operator::new(op).expect("an operator")).expect("infix")
}

/// An operator value of the function type, if one has it.
fn op_value(ty: &Ty) -> Option<BoxedStrategy<Operator>> {
    let int_op = Ty::fun(Ty::Int, Ty::fun(Ty::Int, Ty::Int));
    let int_rel = Ty::fun(Ty::Int, Ty::fun(Ty::Int, Ty::Bool));
    let ops: Vec<&str> = if *ty == int_op {
        vec!["+", "-", "*", "/", "|||"]
    } else if *ty == int_rel {
        vec!["=", "<", "<>"]
    } else {
        return None;
    };
    Some(
        prop::sample::select(ops)
            .prop_map(|o| Operator::new(o).expect("an operator"))
            .boxed(),
    )
}

/// `fun p … -> e` of the function type, taking as many curried parameters as
/// it has (one or two).
fn lambda<V: Version>(ty: &Ty, sc: &Sc, d: u32) -> BoxedStrategy<Expr<V>> {
    let Ty::Fun(a, b) = ty else {
        unreachable!("a lambda of a function type")
    };
    let outer = sc.clone();
    let (a, b) = ((**a).clone(), (**b).clone());
    let two = match &b {
        Ty::Fun(b1, b2) => Some(((**b1).clone(), (**b2).clone())),
        _ => None,
    };
    let curried = two.is_some();
    let (at, alone) = (a.clone(), sc.clone());
    (
        param::<V>(&a, sc, 1).prop_filter("a name bound twice", |(p, _)| {
            admits_params(vec![p.clone()])
        }),
        any::<bool>(),
    )
        // A second parameter is read with the first, as it may change the
        // first's scope.
        .prop_filter(ARGUMENT_READ_OTHERWISE, move |((p, _), split)| {
            (*split && curried) || params_read_as_drawn(&[(p, &at)], &alone).is_ok()
        })
        .prop_flat_map(move |((p, bound), split)| {
            let sc = Rc::new(outer.with(vars(&bound)));
            match (&two, split && curried) {
                (Some((b1, b2)), true) => {
                    let b2 = b2.clone();
                    let p = p.clone();
                    let first = (p.clone(), bound.clone());
                    let both = p.clone();
                    let (a, b1, around) = (a.clone(), b1.clone(), outer.clone());
                    param::<V>(&b1, &outer, 1)
                        .prop_filter("a name bound twice", move |(q, _)| {
                            admits_params(vec![first.0.clone(), q.clone()])
                        })
                        .prop_filter(ARGUMENT_READ_OTHERWISE, move |(q, _)| {
                            params_read_as_drawn(&[(&both, &a), (q, &b1)], &around).is_ok()
                        })
                        .prop_flat_map(move |(q, qb)| {
                            let s = Rc::new(sc.with(vars(&qb)));
                            let p = p.clone();
                            expr::<V>(&b2, &s, d).prop_map(move |body| Expr::Lambda {
                                params: admitted_params(vec![p.clone(), q.clone()]),
                                body: bx(body),
                            })
                        })
                        .boxed()
                }
                _ => {
                    let p = p.clone();
                    expr::<V>(&b, &sc, d)
                        .prop_map(move |body| Expr::Lambda {
                            params: admitted_params(vec![p.clone()]),
                            body: bx(body),
                        })
                        .boxed()
                }
            }
        })
        .boxed()
}

/// Match clauses over values of `scrutinee`, each giving `result`.
fn clauses<V: Version>(
    scrutinee: &Ty,
    result: &Ty,
    sc: &Sc,
    d: u32,
) -> BoxedStrategy<Vec1<MatchClause<V>>> {
    let (r, s) = (result.clone(), sc.clone());
    let clause = pat::<V>(scrutinee, sc, 2, true)
        .prop_filter_map("a name bound twice", linear)
        .prop_flat_map(move |(p, bound)| {
            let inner = Rc::new(s.with(vars(&bound)));
            (
                prop::option::weighted(0.25, expr::<V>(&Ty::Bool, &inner, d)),
                expr::<V>(&r, &inner, d),
            )
                .prop_map(move |(guard, result)| MatchClause {
                    pat: p.clone(),
                    guard,
                    result,
                })
        });
    // The first clause annotated, as a parameter is: its pattern fixes the
    // scrutinee's type before the clauses' bodies are read.
    let t = scrutinee.clone();
    prop::collection::vec(clause, 1..=2)
        .prop_map(move |mut cs| {
            let first = cs.remove(0);
            cs.insert(
                0,
                MatchClause {
                    pat: annotated(first.pat, &t),
                    ..first
                },
            );
            Vec1::from_vec(cs).expect("non-empty")
        })
        .boxed()
}

/// `with` clauses: over exceptions, each giving `result`.
fn exn_clauses<V: Version>(result: &Ty, sc: &Sc, d: u32) -> BoxedStrategy<Vec1<MatchClause<V>>> {
    clauses(&Ty::Exn, result, sc, d)
}

/// `Meth.F (…)`: a method with two parameters and an optional third, called
/// with an argument list, some of it by name, in any order.
fn method_call<V: Version>(sc: &Sc, d: u32) -> BoxedStrategy<Expr<V>> {
    let int = || expr::<V>(&Ty::Int, sc, d);
    prop_oneof![
        (int(), int(), prop::option::of(int())).prop_map(|(x, y, z)| Expr::MethodApp {
            func: bx(name("Meth.F")),
            args: Args::Positional(Vec2::new(x, y, z.into_iter().collect())),
        }),
        (0..=2usize, any::<bool>(), prop::collection::vec(int(), 3),)
            .prop_filter("no named argument", |(k, opt, _)| *k < 2 || *opt)
            .prop_flat_map(|(k, opt, values)| {
                let mut names: Vec<&str> = ["a", "b"][k..].to_vec();
                if opt {
                    names.push("c");
                }
                (Just(k), Just(values), Just(names).prop_shuffle())
            })
            .prop_map(|(k, values, names)| {
                let mut values = values.into_iter();
                let positional: Vec<Expr<V>> = values.by_ref().take(k).collect();
                let named: Vec<(Ident, Expr<V>)> =
                    names.into_iter().map(ident).zip(values).collect();
                Expr::MethodApp {
                    func: bx(name("Meth.F")),
                    args: Args::Named {
                        positional,
                        named: Vec1::from_vec(named).expect("non-empty"),
                    },
                }
            }),
        int().prop_map(|x| Expr::App {
            func: bx(name("Meth.G")),
            arg: bx(x),
        }),
        // `Meth.H ()`, the overload taking nothing; `Meth.H (())` would pass
        // `()` to the one taking `obj`, which returns a `string`.
        Just(Expr::App {
            func: bx(name("Meth.H")),
            arg: bx(Expr::Const(Const::Unit)),
        }),
    ]
    .boxed()
}

/// `Meth.L (fun x -> …)`, whose argument's body takes a second argument: a
/// lambda, a `function`, or `_.Length`. `Meth.L` is overloaded, and only the
/// overload taking a function of two arguments gives the second a type, which
/// F# reads off how many arguments the lambdas are written with. The second is
/// not annotated and its length is the first thing read, so F# must have found
/// its type by then.
fn overloaded_by_arity<V: Version>(sc: &Sc, d: u32) -> BoxedStrategy<Expr<V>> {
    // A variable's name in lower case, which no pattern reads as a constant's
    // or a union case's.
    let variable = || {
        binder().prop_filter("a name in upper case", |x| {
            x.as_str().starts_with(|c: char| c.is_lowercase())
        })
    };
    let outer = sc.clone();
    (prop::option::of(variable()), variable())
        .prop_flat_map(move |(x, y)| {
            let first = match &x {
                Some(x) => Pat::Name(LongIdent::single(x.clone())),
                None => Pat::Wildcard,
            };
            let outer = Rc::new(outer.with(x.map(|x| local(&x, Ty::Str))));
            let second = Pat::Name(LongIdent::single(y.clone()));
            let inner = Rc::new(outer.with([local(&y, Ty::Str)]));
            let length = Expr::Name(LongIdent(Vec1::new(y, vec![ident("Length")])));
            let body = expr::<V>(&Ty::Int, &inner, d).prop_map(move |e| Expr::Infix {
                op: infix("+"),
                lhs: bx(length.clone()),
                rhs: bx(e),
            });
            let clause = |pat: Pat<V>, result| MatchClause {
                pat: super::linear_pat(pat),
                guard: None,
                result,
            };
            let q = second.clone();
            let mut bodies = vec![
                (
                    2,
                    body.clone()
                        .prop_map(move |body| Expr::Lambda {
                            params: admitted_params(vec![second.clone()]),
                            body: bx(body),
                        })
                        .boxed(),
                ),
                (
                    3,
                    (prop::option::of(expr::<V>(&Ty::Int, &outer, d)), body)
                        .prop_map(move |(null, body)| {
                            let mut clauses: Vec<_> =
                                null.into_iter().map(|e| clause(Pat::Null, e)).collect();
                            clauses.push(clause(q.clone(), body));
                            Expr::Function(Vec1::from_vec(clauses).expect("non-empty"))
                        })
                        .boxed(),
                ),
            ];
            if let Some(gate) = V::AccessorFunctionShorthand::WITNESS {
                bodies.push((
                    2,
                    Just(Expr::DotLambda {
                        gate,
                        path: path("Length"),
                    })
                    .boxed(),
                ));
            }
            weighted(bodies).prop_map(move |body| Expr::App {
                func: bx(name("Meth.L")),
                arg: bx(Expr::Lambda {
                    params: admitted_params(vec![first.clone()]),
                    body: bx(body),
                }),
            })
        })
        .boxed()
}

/// A `for … in` source, and the type of what it yields.
fn for_source<V: Version>(sc: &Sc, d: u32) -> BoxedStrategy<(ForSource<V>, Ty)> {
    let s = sc.clone();
    prop_oneof![
        3 => (arb_ty(1), 0..3u8).prop_flat_map(move |(t, kind)| {
            let coll = match kind {
                0 => Ty::list(t.clone()),
                1 => Ty::Array(Box::new(t.clone())),
                _ => Ty::Seq(Box::new(t.clone())),
            };
            (expr::<V>(&coll, &s, d).prop_map(ForSource::Expr), Just(t))
        }),
        1 => range::<V>(sc, d).prop_map(|r| (ForSource::Range(r), Ty::Int)),
    ]
    .boxed()
}

fn range<V: Version>(sc: &Sc, d: u32) -> BoxedStrategy<Range<V>> {
    let int = || expr::<V>(&Ty::Int, sc, d);
    (int(), prop::option::of(int()), int())
        .prop_map(|(from, step, to)| Range { from, step, to })
        .boxed()
}

/// A list's body of elements of `elem`: a literal's elements, a range of
/// `int`s, or a comprehension.
fn list_body<V: Version>(elem: &Ty, sc: &Sc, d: u32) -> BoxedStrategy<ListBody<V>> {
    let mut alts: Vec<(u32, BoxedStrategy<ListBody<V>>)> = vec![(
        2,
        prop::collection::vec(expr::<V>(elem, sc, d), 1..=3)
            .prop_map(|es| ListBody::Elements(Vec1::from_vec(es).expect("non-empty")))
            .boxed(),
    )];
    if *elem == Ty::Int {
        alts.push((1, range::<V>(sc, d).prop_map(ListBody::Range).boxed()));
    }
    let inner = sc.clone();
    alts.push((
        3,
        comp::<V, InCollection>(Some(elem.clone()), &inner, d)
            .prop_filter("a body F# refuses before implicit yields (FS0035)", |c| {
                !super::statements::refused_before_implicit_yields(c)
            })
            .prop_filter_map("a literal's elements", |c| ListComp::new(c).ok())
            .prop_map(ListBody::Comp)
            .boxed(),
    ));
    weighted(alts)
}

/// `builder { … }`.
fn computation<V: Version>(sc: &Sc, d: u32) -> BoxedStrategy<Expr<V>> {
    let inner = sc.clone();
    (
        prop_oneof![
            3 => expr::<V>(&Ty::Builder, sc, 0),
            1 => Just(Expr::App { func: bx(name("B")), arg: bx(Expr::Const(Const::Unit)) }),
        ],
        comp::<V, InBuilder>(None, &inner, d),
    )
        .prop_map(|(builder, body)| Expr::Computation {
            builder: bx(builder),
            body: Box::new(body),
        })
        .boxed()
}

/// `picker { pick e w … }`: one or two uses of the prelude's custom operation
/// of two arguments, which F# reads off the statement's application. Nothing
/// else stands in the body, as a custom operation takes few statements beside
/// it.
fn custom_operations<V: Version>(sc: &Sc, d: u32) -> BoxedStrategy<Expr<V>> {
    let pick = || {
        (expr::<V>(&Ty::Int, sc, d), expr::<V>(&Ty::Str, sc, d)).prop_map(|(x, y)| {
            let e = Expr::App {
                func: bx(Expr::App {
                    func: bx(name("pick")),
                    arg: bx(x),
                }),
                arg: bx(y),
            };
            Stmt::Expr(StmtExpr::new(e).expect("an application needs no parentheses"))
        })
    };
    (prop::option::of(pick()), pick())
        .prop_map(|(first, last)| Expr::Computation {
            builder: bx(name("picker")),
            body: Box::new(Comp::<V, InBuilder> {
                init: first.into_iter().map(CompItem::Stmt).collect(),
                last,
            }),
        })
        .boxed()
}

/// A body's element type: a list's, or any type in a builder, whose `Yield`
/// takes `obj`.
type Elem = Option<Ty>;

fn elem_ty(elem: &Elem) -> BoxedStrategy<Ty> {
    match elem {
        Some(t) => Just(t.clone()).boxed(),
        None => arb_ty(1),
    }
}

/// A computation expression's body in context `K`, of elements of `elem`.
/// Whether it may yield is drawn first: a body with no `yield` anywhere
/// yields its expression statements from F# 4.7 (implicit yields), so they
/// may have the element's type; a body with a `yield` executes them, so they
/// are `unit`.
pub fn comp<V: Version, K: Context>(elem: Elem, sc: &Sc, d: u32) -> BoxedStrategy<Comp<V, K>> {
    let sc = sc.clone();
    let implicit = match V::ImplicitYield::WITNESS {
        Some(_) => any::<bool>().boxed(),
        None => Just(false).boxed(),
    };
    implicit
        .prop_flat_map(move |implicit| body::<V, K>(elem.clone(), implicit, &sc, d))
        .boxed()
}

/// A body: up to two items, each in the scope of the ones before, then a
/// statement.
fn body<V: Version, K: Context>(
    elem: Elem,
    implicit: bool,
    sc: &Sc,
    d: u32,
) -> BoxedStrategy<Comp<V, K>> {
    let sc = sc.clone();
    (0..=2u32)
        .prop_flat_map(move |n| items::<V, K>(n, elem.clone(), implicit, &sc, d))
        .boxed()
}

fn items<V: Version, K: Context>(
    n: u32,
    elem: Elem,
    implicit: bool,
    sc: &Sc,
    d: u32,
) -> BoxedStrategy<Comp<V, K>> {
    if n == 0 {
        return stmt::<V, K>(elem, implicit, sc, d)
            .prop_map(Comp::stmt)
            .boxed();
    }
    let e = elem.clone();
    item::<V, K>(elem, implicit, sc, d)
        .prop_flat_map(move |(item, scope)| {
            let s = Rc::new(scope);
            items::<V, K>(n - 1, e.clone(), implicit, &s, d).prop_map(move |rest| {
                let mut init = vec![item.clone()];
                init.extend(rest.init);
                Comp {
                    init,
                    last: rest.last,
                }
            })
        })
        .boxed()
}

/// One item of a body, and the scope after it.
fn item<V: Version, K: Context>(
    elem: Elem,
    implicit: bool,
    sc: &Sc,
    d: u32,
) -> BoxedStrategy<(CompItem<V, K>, Scope)> {
    let mut alts: Alts<(CompItem<V, K>, Scope)> = Vec::new();
    {
        let s = sc.clone();
        let e = elem.clone();
        alts.push((
            4,
            defer(move || {
                let s2 = s.clone();
                stmt::<V, K>(e.clone(), implicit, &s, d)
                    .prop_map(move |st| (CompItem::Stmt(st), (*s2).clone()))
                    .boxed()
            }),
        ));
    }
    {
        let s = sc.clone();
        alts.push((
            2,
            defer(move || {
                let s2 = s.clone();
                bindings::<V>(&s, d, false)
                    .prop_filter_map("F# refuses the group locally", |(b, bound)| {
                        group_admitted(&b, false, true).then(|| (LocalBindings::new(b), bound))
                    })
                    .prop_map(move |(b, bound)| (CompItem::Let(b), s2.with(bound)))
                    .boxed()
            }),
        ));
    }
    {
        let s = sc.clone();
        alts.push((
            1,
            defer(move || {
                let s2 = s.clone();
                (
                    use_name::<borzoi_print::version::Available>(),
                    expr::<V>(&Ty::Disposable, &s, d),
                )
                    .prop_map(move |(name, value)| {
                        let scope = bind_use(&s2, &name);
                        (CompItem::Use(UseBinding { name, value }), scope)
                    })
                    .boxed()
            }),
        ));
    }
    if let Some(gate) = K::Bang::WITNESS {
        let s = sc.clone();
        alts.push((
            2,
            defer(move || {
                let s = s.clone();
                (arb_ty(1), ands_types::<V>())
                    .prop_flat_map(move |(t, ats)| {
                        let mut parts = vec![(param::<V>(&t, &s, 1), expr::<V>(&t, &s, d))];
                        for at in &ats {
                            parts.push((param::<V>(at, &s, 1), expr::<V>(at, &s, d)));
                        }
                        let s = s.clone();
                        parts.prop_filter_map("a name bound twice", move |parts| {
                            let bound: Bound =
                                parts.iter().flat_map(|((_, b), _)| b.clone()).collect();
                            if !binds_apart(parts.iter().map(|((p, _), _)| p)) {
                                return None;
                            }
                            let mut it = parts.into_iter();
                            let ((pat, _), value) = it.next().expect("a binding");
                            let ands = it
                                .map(|((pat, _), value)| AndBang {
                                    gate: V::AndBang::WITNESS.expect("drawn only where gated"),
                                    pat,
                                    value,
                                })
                                .collect();
                            let bang = LetBang::new(gate, pat, value, ands);
                            Some((CompItem::LetBang(bang), s.with(vars(&bound))))
                        })
                    })
                    .boxed()
            }),
        ));
        let s = sc.clone();
        alts.push((
            1,
            defer(move || {
                let s2 = s.clone();
                (
                    use_name::<V::UseBangBindingValueDiscard>(),
                    expr::<V>(&Ty::Disposable, &s, d),
                )
                    .prop_map(move |(name, value)| {
                        let scope = bind_use(&s2, &name);
                        (CompItem::UseBang(UseBang { gate, name, value }), scope)
                    })
                    .boxed()
            }),
        ));
    }
    weighted(alts)
}

fn ands_types<V: Version>() -> BoxedStrategy<Vec<Ty>> {
    match V::AndBang::WITNESS {
        Some(_) => prop::collection::vec(arb_ty(1), 0..=2).boxed(),
        None => Just(Vec::new()).boxed(),
    }
}

fn bind_use<G: Gate>(sc: &Scope, name: &UseName<G>) -> Scope {
    match name {
        UseName::Named(ValueName::Ident(n)) => sc.with([local(n, Ty::Disposable)]),
        _ => sc.clone(),
    }
}

fn use_name<G: Gate>() -> BoxedStrategy<UseName<G>> {
    let named = binder().prop_map(|n| UseName::Named(ValueName::Ident(n)));
    match G::WITNESS {
        Some(gate) => prop_oneof![3 => named, 1 => Just(UseName::Discard(gate))].boxed(),
        None => named.boxed(),
    }
}

/// A statement of a body of `elem`s.
fn stmt<V: Version, K: Context>(
    elem: Elem,
    implicit: bool,
    sc: &Sc,
    d: u32,
) -> BoxedStrategy<Stmt<V, K>> {
    let s = sc.clone();
    let mut alts: Vec<(u32, BoxedStrategy<Stmt<V, K>>)> = Vec::new();
    {
        let (s, e) = (s.clone(), elem.clone());
        alts.push((
            4,
            defer(move || {
                let s = s.clone();
                let ty = if implicit {
                    prop_oneof![elem_ty(&e), Just(Ty::Unit)].boxed()
                } else {
                    Just(Ty::Unit).boxed()
                };
                ty.prop_flat_map(move |t| expr::<V>(&t, &s, d))
                    .prop_filter_map("F# reads it as another statement", |e| {
                        statement_fits::<V, K>(&e).then(|| StmtExpr::new(e).expect(OWN_RULE))
                    })
                    .prop_map(Stmt::Expr)
                    .boxed()
            }),
        ));
    }
    if !implicit {
        let (s1, e1) = (s.clone(), elem.clone());
        alts.push((
            3,
            defer(move || {
                let s = s1.clone();
                elem_ty(&e1)
                    .prop_flat_map(move |t| expr::<V>(&t, &s, d))
                    .prop_map(Stmt::Yield)
                    .boxed()
            }),
        ));
        let (s2, e2) = (s.clone(), elem.clone());
        alts.push((
            1,
            defer(move || {
                let s = s2.clone();
                let builder = e2.is_none();
                (elem_ty(&e2), 0..3u8)
                    .prop_flat_map(move |(t, kind)| {
                        let source = match (builder, kind) {
                            (true, _) => t,
                            (false, 0) => Ty::list(t),
                            (false, 1) => Ty::Array(Box::new(t)),
                            (false, _) => Ty::Seq(Box::new(t)),
                        };
                        expr::<V>(&source, &s, d)
                    })
                    .prop_map(Stmt::YieldFrom)
                    .boxed()
            }),
        ));
    }
    if let Some(gate) = K::Bang::WITNESS {
        let s1 = s.clone();
        alts.push((
            1,
            defer(move || {
                expr::<V>(&Ty::Unit, &s1, d)
                    .prop_map(move |expr| Stmt::DoBang { gate, expr })
                    .boxed()
            }),
        ));
        let s2 = s.clone();
        alts.push((
            2,
            defer(move || {
                let s = s2.clone();
                (arb_ty(1), any::<bool>())
                    .prop_flat_map(move |(t, from)| (expr::<V>(&t, &s, d), Just(from)))
                    .prop_map(move |(expr, from)| {
                        if from {
                            Stmt::ReturnFrom { gate, expr }
                        } else {
                            Stmt::Return { gate, expr }
                        }
                    })
                    .boxed()
            }),
        ));
    }
    if d > 0 {
        let d = d - 1;
        let sub = {
            let e = elem.clone();
            move |sc: &Scope| body::<V, K>(e.clone(), implicit, &Rc::new(sc.clone()), d)
        };
        {
            let (s, sub) = (s.clone(), sub.clone());
            alts.push((
                2,
                defer(move || {
                    (
                        expr::<V>(&Ty::Bool, &s, d),
                        sub(&s),
                        prop::option::of(sub(&s)),
                    )
                        .prop_map(|(cond, then_branch, else_branch)| Stmt::IfThenElse {
                            cond,
                            then_branch: Box::new(then_branch),
                            else_branch: else_branch.map(Box::new),
                        })
                        .boxed()
                }),
            ));
        }
        {
            let (s, sub) = (s.clone(), sub.clone());
            alts.push((
                1,
                defer(move || {
                    let (s, sub) = (s.clone(), sub.clone());
                    arb_ty(1)
                        .prop_flat_map(move |t| {
                            (
                                expr::<V>(&t, &s, d),
                                comp_clauses::<V, K>(&t, &s, sub.clone()),
                                Just(()),
                            )
                        })
                        .prop_map(|(scrutinee, clauses, ())| Stmt::Match { scrutinee, clauses })
                        .boxed()
                }),
            ));
        }
        if let Some(gate) = K::Bang::WITNESS {
            let (s1, sub1) = (s.clone(), sub.clone());
            alts.push((
                1,
                defer(move || {
                    let (s, sub) = (s1.clone(), sub1.clone());
                    arb_ty(1)
                        .prop_flat_map(move |t| {
                            (
                                expr::<V>(&t, &s, d),
                                comp_clauses::<V, K>(&t, &s, sub.clone()),
                            )
                        })
                        .prop_map(move |(scrutinee, clauses)| Stmt::MatchBang {
                            gate,
                            scrutinee,
                            clauses,
                        })
                        .boxed()
                }),
            ));
            if let Some(while_bang) = V::WhileBang::WITNESS {
                let (s, sub) = (s.clone(), sub.clone());
                alts.push((
                    1,
                    defer(move || {
                        (expr::<V>(&Ty::Bool, &s, d), sub(&s))
                            .prop_map(move |(cond, body)| Stmt::WhileBang {
                                gate: while_bang,
                                bang: gate,
                                cond,
                                body: Box::new(body),
                            })
                            .boxed()
                    }),
                ));
            }
        }
        {
            let (s, sub) = (s.clone(), sub.clone());
            alts.push((
                1,
                defer(move || {
                    (expr::<V>(&Ty::Bool, &s, d), sub(&s))
                        .prop_map(|(cond, body)| Stmt::While {
                            cond,
                            body: Box::new(body),
                        })
                        .boxed()
                }),
            ));
        }
        {
            let (s, sub) = (s.clone(), sub.clone());
            alts.push((
                1,
                defer(move || {
                    let (s, sub) = (s.clone(), sub.clone());
                    (
                        binder(),
                        expr::<V>(&Ty::Int, &s, d),
                        expr::<V>(&Ty::Int, &s, d),
                        prop_oneof![Just(ForDirection::To), Just(ForDirection::Downto)],
                    )
                        .prop_flat_map(move |(var, from, to, direction)| {
                            sub(&s.with([local(&var, Ty::Int)])).prop_map(move |body| Stmt::For {
                                var: var.clone(),
                                from: from.clone(),
                                direction,
                                to: to.clone(),
                                body: Box::new(body),
                            })
                        })
                        .boxed()
                }),
            ));
        }
        {
            let (s, sub) = (s.clone(), sub.clone());
            alts.push((
                2,
                defer(move || {
                    let (s, sub) = (s.clone(), sub.clone());
                    for_source::<V>(&s, d)
                        .prop_flat_map(move |(source, t)| {
                            let (s, sub) = (s.clone(), sub.clone());
                            param::<V>(&t, &s, 1)
                                .prop_filter_map("a name bound twice", linear)
                                .prop_flat_map(move |(pat, bound)| {
                                    let source = source.clone();
                                    sub(&s.with(vars(&bound))).prop_map(move |body| Stmt::ForEach {
                                        pat: pat.clone(),
                                        source: source.clone(),
                                        body: Box::new(body),
                                    })
                                })
                        })
                        .boxed()
                }),
            ));
        }
        if let Some(gate) = K::TryWith::<V>::WITNESS {
            let (s, sub) = (s.clone(), sub.clone());
            alts.push((
                1,
                defer(move || {
                    (sub(&s), comp_clauses::<V, K>(&Ty::Exn, &s, sub.clone()))
                        .prop_map(move |(body, clauses)| Stmt::TryWith {
                            gate,
                            body: Box::new(body),
                            clauses,
                        })
                        .boxed()
                }),
            ));
        }
        {
            let (s, sub) = (s.clone(), sub.clone());
            alts.push((
                1,
                defer(move || {
                    (sub(&s), expr::<V>(&Ty::Unit, &s, d))
                        .prop_map(|(body, finally)| Stmt::TryFinally {
                            body: Box::new(body),
                            finally,
                        })
                        .boxed()
                }),
            ));
        }
    }
    weighted(alts)
}

fn comp_clauses<V: Version, K: Context>(
    scrutinee: &Ty,
    sc: &Sc,
    sub: impl Fn(&Scope) -> BoxedStrategy<Comp<V, K>> + Clone + 'static,
) -> BoxedStrategy<Vec1<CompClause<V, K>>> {
    let s = sc.clone();
    let t = scrutinee.clone();
    let clause = pat::<V>(scrutinee, sc, 2, true)
        .prop_filter_map("a name bound twice", linear)
        .prop_flat_map(move |(p, bound)| {
            let inner = s.with(vars(&bound));
            let guard_scope = Rc::new(inner.clone());
            (
                prop::option::weighted(0.25, expr::<V>(&Ty::Bool, &guard_scope, 0)),
                sub(&inner),
            )
                .prop_map(move |(guard, body)| CompClause {
                    pat: p.clone(),
                    guard,
                    body,
                })
        });
    prop::collection::vec(clause, 1..=2)
        .prop_map(move |mut cs| {
            // The first clause annotated, as in `clauses`.
            let first = cs.remove(0);
            cs.insert(
                0,
                CompClause {
                    pat: annotated(first.pat, &t),
                    ..first
                },
            );
            Vec1::from_vec(cs).expect("non-empty")
        })
        .boxed()
}

/// Attributes: the prelude's `A`, and `B` with an `int` argument.
fn attributes<V: Version>() -> BoxedStrategy<Vec<Attribute<V>>> {
    let attribute = prop_oneof![
        Just(Attribute {
            name: path("A"),
            args: AttributeArgs::Value(Expr::Const(Const::Unit)),
        }),
        Just(Attribute {
            name: path("AAttribute"),
            args: AttributeArgs::Value(Expr::Const(Const::Unit)),
        }),
        int_const::<V>().prop_map(|n| Attribute {
            name: path("B"),
            args: AttributeArgs::Value(n),
        }),
    ];
    prop_oneof![
        3 => Just(Vec::new()),
        1 => prop::collection::vec(attribute, 1..=2),
    ]
    .boxed()
}

/// The names [`binding_attributes`]' `CompiledName` gives: one no binder
/// has, which [`declares_apart`] counts as a value's name.
const COMPILED_NAMES: &[&str] = &["Cn"];

/// A binding's attributes: [`attributes`]', with `CompiledName` among them,
/// spelled as its attribute type's own name or qualified, and passed its
/// name by position or by name.
fn binding_attributes<V: Version>() -> BoxedStrategy<Vec<Attribute<V>>> {
    let spelling = prop::sample::select(vec![
        "CompiledName",
        "CompiledNameAttribute",
        "Microsoft.FSharp.Core.CompiledName",
    ]);
    let compiled_name = (
        spelling,
        prop::sample::select(COMPILED_NAMES),
        any::<bool>(),
    )
        .prop_map(|(spelling, name, by_name)| {
            let arg = Expr::Const(Const::String(name.to_owned()));
            Attribute {
                name: path(spelling),
                args: if by_name {
                    AttributeArgs::List(Args::Named {
                        positional: Vec::new(),
                        named: Vec1::new((ident("compiledName"), arg), Vec::new()),
                    })
                } else {
                    AttributeArgs::Value(arg)
                },
            }
        });
    prop_oneof![
        3 => attributes::<V>(),
        1 => (compiled_name, attributes::<V>(), any::<bool>()).prop_map(
            |(compiled_name, mut others, first)| {
                let at = if first { 0 } else { others.len() };
                others.insert(at, compiled_name);
                others
            }
        ),
    ]
    .boxed()
}

/// A `let` group, and what it binds. At module level (`module_level`) a
/// binding that is not a function has its value annotated, as F# does not
/// generalise a value whose type it leaves open there.
pub fn bindings<V: Version>(
    sc: &Sc,
    d: u32,
    module_level: bool,
) -> BoxedStrategy<(LetBindings<V>, Vec<Var>)> {
    let s = sc.clone();
    // Two bindings of a recursive group may share a name, and one pattern may
    // bind a name twice, which F# refuses and the generator's rules keep out.
    let one = move || binding::<V>(&s, d, module_level);
    let outer = sc.clone();
    prop_oneof![
        3 => one().prop_map(|(b, vs)| (LetBindings::NonRec(Box::new(b)), vs)),
        // A recursive group's names are in scope in each of its bodies, which
        // were drawn without them, so none may name a value those bodies see.
        1 => prop::collection::vec(one(), 1..=2)
            .prop_map(|bs| {
                let (bs, vs): (Vec<_>, Vec<_>) = bs.into_iter().unzip();
                (LetBindings::Rec(Vec1::from_vec(bs).expect("non-empty")), vs.concat())
            })
            .prop_filter("a recursive name the bodies see", move |(_, vs)| {
                !vs.iter().any(|v| outer.vars.iter().any(|w| w.path == v.path))
            }),
    ]
    .boxed()
}

/// A binding's head, its return type, its body, and what it binds.
type HeadAndBody<V> = (BindingHead<V>, Option<Type>, Expr<V>, Vec<Var>);

/// One binding, and what it binds.
fn binding<V: Version>(
    sc: &Sc,
    d: u32,
    module_level: bool,
) -> BoxedStrategy<(Binding<V>, Vec<Var>)> {
    let head_and_body = move |s: Sc| -> BoxedStrategy<HeadAndBody<V>> {
        prop_oneof![
        // `let [mutable] [access] x = e`
        2 => (arb_ty(1), any::<bool>(), access(), binder()).prop_flat_map({
            let s = s.clone();
            move |(t, is_mutable, access, name)| {
                let var = Var {
                    path: LongIdent::single(name.clone()),
                    ty: t.clone(),
                    mutable: is_mutable,
                    private: access == Some(Access::Private),
                    restricted: restricted(access),
                };
                value::<V>(&t, &s, d, module_level).prop_map(move |body| {
                    (
                        BindingHead::Name {
                            is_mutable,
                            access,
                            name: ValueName::Ident(name.clone()),
                        },
                        None,
                        body,
                        vec![var.clone()],
                    )
                })
            }
        }),
        // `let [access] f p q = e`
        // with the return type written on the head or not
        2 => (prop::collection::vec(arb_ty(1), 1..=2), arb_ty(1), access(), binder(), any::<bool>())
            .prop_flat_map({
                let s = s.clone();
                move |(params, ret, access, name, typed)| {
                    let parts: Vec<_> = params.iter().map(|t| param::<V>(t, &s, 1)).collect();
                    let parts = parts
                        .prop_filter("a name bound twice", |ps| {
                            admits_params(ps.iter().map(|(p, _)| p.clone()).collect())
                        })
                        .prop_filter(ARGUMENT_READ_OTHERWISE, {
                            let (params, s) = (params.clone(), s.clone());
                            move |ps| {
                                let typed: Vec<(&Pat<V>, &Ty)> =
                                    ps.iter().map(|(p, _)| p).zip(&params).collect();
                                params_read_as_drawn(&typed, &s).is_ok()
                            }
                        });
                    let s = s.clone();
                    let fty = params
                        .iter()
                        .rev()
                        .fold(ret.clone(), |acc, p| Ty::fun(p.clone(), acc));
                    let ret = ret.clone();
                    parts.prop_flat_map(move |ps| {
                        let bound: Bound = ps.iter().flat_map(|(_, b)| b.clone()).collect();
                        let inner = Rc::new(s.with(vars(&bound)));
                        let pats: Vec<Pat<V>> = ps.iter().map(|(p, _)| p.clone()).collect();
                        let var = Var {
                            private: access == Some(Access::Private),
                            restricted: restricted(access),
                            ..local(&name, fty.clone())
                        };
                        let name = name.clone();
                        let return_type = typed.then(|| type_of(&ret));
                        expr::<V>(&ret, &inner, d)
                            .prop_map(move |body| {
                                (
                                    BindingHead::Function {
                                        access,
                                        name: ValueName::Ident(name.clone()),
                                        params: admitted_params(pats.clone()),
                                    },
                                    return_type.clone(),
                                    body,
                                    vec![var.clone()],
                                )
                            })
                    })
                }
            }),
        // `let _ = e`
        1 => arb_ty(1).prop_flat_map({
            let s = s.clone();
            move |t| {
                value::<V>(&t, &s, d, module_level)
                    .prop_map(|body| {
                        let wildcard = LinearPat::new(Pat::Wildcard);
                        (BindingHead::Pattern(wildcard), None, body, Vec::new())
                    })
            }
        }),
        // `let (p) = e`
        1 => arb_ty(1).prop_flat_map({
            let s = s.clone();
            move |t| {
                let s = s.clone();
                // Annotated like a parameter: older checkers read the
                // pattern before the value (FS0008).
                (
                    param::<V>(&t, &s, 2).prop_filter_map("a name bound twice", linear),
                    Just(t),
                )
                    .prop_flat_map(move |((p, bound), t)| {
                    let vs = vars(&bound);
                    value::<V>(&t, &s, d, module_level)
                        .prop_map(move |body| (BindingHead::Pattern(p.clone()), None, body, vs.clone()))
                })
            }
        }),
    ]
        .boxed()
    };
    let s = sc.clone();
    (binding_attributes::<V>(), any::<bool>())
        .prop_flat_map(move |(attributes, is_inline)| {
            // An inline body may use only what is as accessible as it.
            let scope = if is_inline {
                Rc::new(Scope {
                    vars: s.vars.iter().filter(|v| !v.restricted).cloned().collect(),
                    modules: s.modules.clone(),
                })
            } else {
                s.clone()
            };
            let attributes = attributes.clone();
            head_and_body(scope).prop_filter_map(
                "CompiledName on a binding of several values",
                move |(head, return_type, body, vs)| {
                    compiled_name_fits(&attributes, &head).then(|| {
                        (
                            Binding::new(attributes.clone(), is_inline, head, return_type, body),
                            vs,
                        )
                    })
                },
            )
        })
        .boxed()
}

/// Whether `access` makes a value less accessible than public.
fn restricted(access: Option<Access>) -> bool {
    matches!(access, Some(Access::Private | Access::Internal))
}

/// A binding's value of `ty`, annotated at module level.
fn value<V: Version>(ty: &Ty, sc: &Sc, d: u32, module_level: bool) -> BoxedStrategy<Expr<V>> {
    let t = type_of(ty);
    expr::<V>(ty, sc, d)
        .prop_map(move |e| {
            if module_level {
                Expr::Typed {
                    expr: bx(e),
                    ty: t.clone(),
                }
            } else {
                e
            }
        })
        .boxed()
}

/// The declarations drawn before, in the list being drawn.
type Before<V> = Rc<Vec<ModuleDecl<V>>>;

/// Up to `n` declarations after `before`, each in the scope of the ones
/// before it, and each one [`declares_apart`] takes after them: the names
/// they declare are drawn freely, and F# refuses two of one (FS0037).
fn decls<V: Version>(
    n: u32,
    sc: &Sc,
    before: &Before<V>,
    depth: u32,
) -> BoxedStrategy<(Vec<ModuleDecl<V>>, Scope, Vec<Var>)> {
    if n == 0 {
        return Just((Vec::new(), (**sc).clone(), Vec::new())).boxed();
    }
    let admitted = before.clone();
    let before = before.clone();
    decl::<V>(sc, depth)
        .prop_filter(
            "F# refuses it after the ones before",
            move |(decl, _, _)| {
                let mut list = (*admitted).clone();
                list.push(decl.clone());
                declares_apart(&list)
            },
        )
        .prop_flat_map(move |(decl, scope, values)| {
            let mut all = (*before).clone();
            all.push(decl.clone());
            decls::<V>(n - 1, &Rc::new(scope), &Rc::new(all), depth).prop_map(
                move |(mut rest, scope, mut later)| {
                    rest.insert(0, decl.clone());
                    let mut values = values.clone();
                    values.append(&mut later);
                    (rest, scope, values)
                },
            )
        })
        .boxed()
}

/// What one declaration draws: it, the scope after it, and the values it
/// declares, by their paths from the module it sits in.
type DeclDraw<V> = (ModuleDecl<V>, Scope, Vec<Var>);

/// A declaration, the scope after it, and the values it declares.
fn decl<V: Version>(sc: &Sc, depth: u32) -> BoxedStrategy<DeclDraw<V>> {
    let s = sc.clone();
    let mut alts: Alts<DeclDraw<V>> = Vec::new();
    {
        let s = s.clone();
        alts.push((
            4,
            defer(move || {
                let s2 = s.clone();
                bindings::<V>(&s, 3, true)
                    .prop_filter_map("F# refuses the group in a module", move |(b, bound)| {
                        group_admitted(&b, false, false).then_some(())?;
                        let group = ModuleBindings::new(b);
                        Some((ModuleDecl::Let(group), s2.with(bound.clone()), bound))
                    })
                    .boxed()
            }),
        ));
    }
    {
        let s = s.clone();
        alts.push((
            2,
            defer(move || {
                let s2 = s.clone();
                expr::<V>(&Ty::Unit, &s, 3)
                    .prop_map(move |e| (ModuleDecl::Expr(e), (*s2).clone(), Vec::new()))
                    .boxed()
            }),
        ));
    }
    {
        let s = s.clone();
        let mut targets = vec![path("System")];
        targets.extend(s.modules.iter().map(|m| LongIdent::single(m.clone())));
        alts.push((
            1,
            prop::sample::select(targets)
                .prop_map(move |m| {
                    // A module's values, by their bare names, which shadow
                    // what had them; not the module's own to export.
                    let opened: Vec<Var> = s
                        .vars
                        .iter()
                        .filter_map(|v| match v.path.segments() {
                            [head, rest @ ..]
                                if !rest.is_empty() && m.segments() == [head.clone()] =>
                            {
                                Some(Var {
                                    path: LongIdent(
                                        Vec1::from_vec(rest.to_vec()).expect("non-empty"),
                                    ),
                                    private: true,
                                    ..v.clone()
                                })
                            }
                            _ => None,
                        })
                        .collect();
                    (ModuleDecl::Open(m), s.with(opened), Vec::new())
                })
                .boxed(),
        ));
    }
    if !sc.modules.is_empty() {
        let s = sc.clone();
        alts.push((
            1,
            defer(move || {
                let s = s.clone();
                // Not a name in scope: an abbreviation would shadow its
                // paths, which the scope does not follow.
                let taken = s.clone();
                let name = type_name().prop_filter("a name in scope", move |n| !taken.names(n));
                (name, prop::sample::select(s.modules.clone()))
                    .prop_map(move |(name, target)| {
                        (
                            ModuleDecl::ModuleAbbrev {
                                name: name.clone(),
                                target: LongIdent::single(target),
                            },
                            (*s).clone(),
                            Vec::new(),
                        )
                    })
                    .boxed()
            }),
        ));
    }
    if depth > 0 {
        let s = sc.clone();
        alts.push((
            2,
            defer(move || {
                let s = s.clone();
                (
                    attributes::<V>(),
                    access(),
                    any::<bool>(),
                    type_name()
                        .prop_filter_map("not an entity's name", |n| EntityName::new(n).ok()),
                    0..=3u32,
                )
                    .prop_flat_map(move |(attributes, access, is_rec, entity, n)| {
                        let name = entity.ident().clone();
                        let s = s.clone();
                        let inner = Rc::new(Scope {
                            vars: s.vars.clone(),
                            modules: s.modules.clone(),
                        });
                        decls::<V>(n, &inner, &Rc::new(Vec::new()), depth - 1).prop_filter_map(
                            "F# refuses the module",
                            move |(decls, _, values)| {
                                // The module's own values, by their path from
                                // outside it; a private one is not visible.
                                let exported: Vec<Var> = values
                                    .iter()
                                    .filter(|v| !v.private)
                                    .map(|v| Var {
                                        path: LongIdent(Vec1::new(
                                            name.clone(),
                                            v.path.segments().to_vec(),
                                        )),
                                        restricted: v.restricted || restricted(access),
                                        ..v.clone()
                                    })
                                    .collect();
                                // Behind a value of the module's name, F# reads
                                // `N.x` as a member of the value.
                                let exported =
                                    if s.vars.iter().any(|v| v.path.segments() == [name.clone()]) {
                                        Vec::new()
                                    } else {
                                        exported
                                    };
                                let exported_values = exported.clone();
                                let mut scope = s.with(exported);
                                scope.modules.push(name.clone());
                                let list = ModuleDecls::new(decls).expect(OWN_RULE);
                                let body = if is_rec {
                                    if !fresh_group(list.decls(), &s)
                                        || !rec_body_admitted(list.decls())
                                    {
                                        return None;
                                    }
                                    ModuleBody::Rec(RecDecls::new(list))
                                } else {
                                    ModuleBody::NonRec(list)
                                };
                                Some((
                                    ModuleDecl::NestedModule(NestedModule {
                                        attributes: attributes.clone(),
                                        access,
                                        name: entity.clone(),
                                        body,
                                    }),
                                    scope,
                                    exported_values.clone(),
                                ))
                            },
                        )
                    })
                    .boxed()
            }),
        ));
    }
    {
        let s = sc.clone();
        alts.push((
            2,
            defer(move || {
                let s = s.clone();
                prop::collection::vec((type_name(), type_defn::<V>()), 1..=2)
                    .prop_filter_map("F# refuses a definition", move |ds| {
                        let defs = ds
                            .into_iter()
                            .map(|(name, (attributes, access, typars, repr))| {
                                let name = EntityName::new(name).ok()?;
                                defn_admitted(&typars, &repr).then_some(())?;
                                Some(TypeDefn::new(attributes, access, name, typars, repr))
                            })
                            .collect::<Option<Vec<_>>>()?;
                        Some((
                            ModuleDecl::Types(Vec1::from_vec(defs).expect("non-empty")),
                            (*s).clone(),
                            Vec::new(),
                        ))
                    })
                    .boxed()
            }),
        ));
    }
    {
        let s = sc.clone();
        alts.push((
            1,
            defer(move || {
                let s = s.clone();
                (
                    type_name(),
                    prop::collection::vec(union_field(Vec::new()), 0..=2),
                )
                    .prop_filter_map("F# refuses the exception", move |(name, fields)| {
                        let name = ExceptionName::new(name).ok()?;
                        exception_fields_apart(&fields).then_some(())?;
                        let exn = ExceptionDefn::new(name, fields);
                        Some((ModuleDecl::Exception(exn), (*s).clone(), Vec::new()))
                    })
                    .boxed()
            }),
        ));
    }
    weighted(alts)
}

/// Whether `decls`, as a recursive group in scope `sc`, keep the meaning the
/// generator drew them with. Its scope runs in order, but a recursive group's
/// every value and module is in scope throughout it, its own definition
/// included; so none may name a value or module of `sc`, nor share a name
/// with another, at any of the group's levels.
fn fresh_group<V: Version>(decls: &[ModuleDecl<V>], sc: &Scope) -> bool {
    fn names<V: Version>(
        decls: &[ModuleDecl<V>],
        values: &mut Vec<String>,
        modules: &mut Vec<String>,
    ) {
        for d in decls {
            match d {
                ModuleDecl::Let(group) => {
                    for b in group.bindings().as_slice() {
                        match b.head() {
                            BindingHead::Name { name, .. } | BindingHead::Function { name, .. } => {
                                if let ValueName::Ident(i) = name {
                                    values.push(i.as_str().to_owned());
                                }
                            }
                            BindingHead::Pattern(p) => pat_names(p.pat(), values),
                        }
                    }
                }
                ModuleDecl::NestedModule(m) => {
                    modules.push(m.name.as_str().to_owned());
                    names(m.body.decls(), values, modules);
                }
                ModuleDecl::ModuleAbbrev { name, .. } => modules.push(name.as_str().to_owned()),
                _ => {}
            }
        }
    }
    let (mut values, mut modules) = (Vec::new(), Vec::new());
    names(decls, &mut values, &mut modules);
    let distinct = |xs: &[String]| xs.iter().collect::<BTreeSet<_>>().len() == xs.len();
    distinct(&values)
        && distinct(&modules)
        // Any path's last name, which an `open` in the group may bring in bare.
        && !values.iter().any(|v| {
            sc.vars
                .iter()
                .any(|w| w.path.segments().last().is_some_and(|l| l.as_str() == v))
        })
        && !modules
            .iter()
            .any(|m| sc.modules.iter().any(|n| n.as_str() == m))
}

// The generator's own rules: what it draws so that F#'s checker accepts the
// file, written here rather than read off the tree's constructors, each
// held to FCS by `every_typed_file_checks`.

/// The names a pattern spells where it may bind: every single name but in a
/// constructor's arguments before its last, which F# reads as expressions,
/// and an alias's variable; whatever name resolution would make of a
/// capitalised one.
fn spelled_binders<V: Version>(p: &Pat<V>, out: &mut Vec<String>) {
    match p {
        Pat::Name(n) => {
            if let [only] = n.segments() {
                out.push(only.as_str().to_owned());
            }
        }
        Pat::Ctor { last, .. } => spelled_binders(last, out),
        Pat::Tuple(ps) | Pat::Ands(ps) => {
            ps.as_slice().iter().for_each(|a| spelled_binders(a, out));
        }
        Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|a| spelled_binders(a, out)),
        Pat::Cons { head, tail } => {
            spelled_binders(head, out);
            spelled_binders(tail, out);
        }
        Pat::Typed { pat, .. } => spelled_binders(pat, out),
        Pat::As { pat, alias } => {
            spelled_binders(pat, out);
            match alias {
                AsAlias::Var(v) => out.push(v.as_str().to_owned()),
                AsAlias::Pat(a) => spelled_binders(a.pat(), out),
            }
        }
        Pat::Record(fs) => fs
            .as_slice()
            .iter()
            .for_each(|(_, p)| spelled_binders(p, out)),
        Pat::Or(l, r) => {
            spelled_binders(l, out);
            spelled_binders(r, out);
        }
        Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
    }
}

/// Whether every or-pattern in `p` has sides that spell the same names
/// (FS0018), each once (FS0038), a nested or-pattern's sides counted once.
fn sides_alike<V: Version>(p: &Pat<V>) -> bool {
    match p {
        Pat::Or(l, r) => {
            let (mut ln, mut rn) = (Vec::new(), Vec::new());
            once_per_or(l, &mut ln);
            once_per_or(r, &mut rn);
            let (ls, rs): (BTreeSet<_>, BTreeSet<_>) = (ln.iter().collect(), rn.iter().collect());
            ls.len() == ln.len()
                && rs.len() == rn.len()
                && ls == rs
                && sides_alike(l)
                && sides_alike(r)
        }
        Pat::Ctor { last, .. } => sides_alike(last),
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().all(sides_alike),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().all(sides_alike),
        Pat::Cons { head, tail } => sides_alike(head) && sides_alike(tail),
        Pat::Typed { pat, .. } => sides_alike(pat),
        Pat::As { pat, alias } => {
            sides_alike(pat)
                && match alias {
                    AsAlias::Var(_) => true,
                    AsAlias::Pat(a) => sides_alike(a.pat()),
                }
        }
        Pat::Record(fs) => fs.as_slice().iter().all(|(_, p)| sides_alike(p)),
        Pat::Name(_) | Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => true,
    }
}

/// Whether `pats`, the patterns of one site (a pattern, a function's or a
/// lambda's parameters, a `let!` with its `and!`s), spell each name once
/// across them, an or-pattern's sides counted once (FS0038), and every
/// or-pattern's sides spell the same names (FS0018).
fn binds_apart<'a, V: Version + 'a>(pats: impl IntoIterator<Item = &'a Pat<V>>) -> bool {
    let mut names = Vec::new();
    for p in pats {
        if !sides_alike(p) {
            return false;
        }
        once_per_or(p, &mut names);
    }
    names.iter().collect::<BTreeSet<_>>().len() == names.len()
}

/// [`spelled_binders`], with an or-pattern's left side for both.
fn once_per_or<V: Version>(p: &Pat<V>, out: &mut Vec<String>) {
    match p {
        Pat::Or(l, _) => once_per_or(l, out),
        Pat::Ctor { last, .. } => once_per_or(last, out),
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().for_each(|a| once_per_or(a, out)),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|a| once_per_or(a, out)),
        Pat::Cons { head, tail } => {
            once_per_or(head, out);
            once_per_or(tail, out);
        }
        Pat::Typed { pat, .. } => once_per_or(pat, out),
        Pat::As { pat, alias } => {
            once_per_or(pat, out);
            match alias {
                AsAlias::Var(v) => out.push(v.as_str().to_owned()),
                AsAlias::Pat(a) => once_per_or(a.pat(), out),
            }
        }
        Pat::Record(fs) => fs.as_slice().iter().for_each(|(_, p)| once_per_or(p, out)),
        other => spelled_binders(other, out),
    }
}

/// Whether `attributes` hold `CompiledName`, however it is spelled.
fn holds_compiled_name<V: Version>(attributes: &[Attribute<V>]) -> bool {
    attributes.iter().any(|a| {
        let last = a.name.segments().last().map(Ident::as_str);
        matches!(last, Some("CompiledName" | "CompiledNameAttribute"))
    })
}

/// Whether a binding of `head` may carry `attributes`: `CompiledName` names
/// one value, so it marks no pattern that spells two names, an or-pattern's
/// counted once (FS0755).
fn compiled_name_fits<V: Version>(attributes: &[Attribute<V>], head: &BindingHead<V>) -> bool {
    match head {
        BindingHead::Pattern(p) if holds_compiled_name(attributes) => {
            let mut names = Vec::new();
            once_per_or(p.pat(), &mut names);
            names.len() < 2
        }
        _ => true,
    }
}

/// Whether F# takes `group` as a `let` group, in a module (`local` false) or
/// in an expression, where every binding of a recursive module is recursive
/// (`in_rec`): an inline binding is a function (FS0832, FS0829 for a mutable
/// one); a recursive one binds no mutable (FS0874) and no pattern but `_`
/// (FS3521); a recursive group names no value twice (FS0037); and a local
/// one has no access modifier (FS0646) and no attribute (FS0824).
fn group_admitted<V: Version>(group: &LetBindings<V>, in_rec: bool, local: bool) -> bool {
    let is_rec = in_rec || matches!(group, LetBindings::Rec(_));
    let names: Vec<String> = group
        .as_slice()
        .iter()
        .filter_map(|b| match b.head() {
            BindingHead::Name { name, .. } | BindingHead::Function { name, .. } => {
                Some(format!("{name:?}"))
            }
            BindingHead::Pattern(_) => None,
        })
        .collect();
    let apart = names.iter().collect::<BTreeSet<_>>().len() == names.len();
    apart
        && group.as_slice().iter().all(|b| {
            let (access, fits) = match b.head() {
                BindingHead::Name {
                    is_mutable, access, ..
                } => (*access, !b.is_inline() && !(*is_mutable && is_rec)),
                BindingHead::Function { access, .. } => (*access, true),
                BindingHead::Pattern(p) => (
                    None,
                    !b.is_inline() && !(is_rec && !matches!(p.pat(), Pat::Wildcard)),
                ),
            };
            fits && !(local && (access.is_some() || !b.attributes().is_empty()))
        })
}

/// Whether `decls` keep a recursive module's rules, its nested modules'
/// included: `open`s first (FS3200), then module abbreviations (FS3201), and
/// each `let` group one [`group_admitted`] takes as recursive.
fn rec_body_admitted<V: Version>(decls: &[ModuleDecl<V>]) -> bool {
    let rank = |d: &ModuleDecl<V>| match d {
        ModuleDecl::Open(_) => 0,
        ModuleDecl::ModuleAbbrev { .. } => 1,
        _ => 2,
    };
    decls.windows(2).all(|w| rank(&w[0]) <= rank(&w[1]))
        && decls.iter().all(|d| match d {
            ModuleDecl::Let(group) => group_admitted(group.bindings(), true, false),
            ModuleDecl::NestedModule(m) => rec_body_admitted(m.body.decls()),
            _ => true,
        })
}

/// The values a declaration names, each spelled as F# keys it: a binding's
/// name, the names its pattern spells, an or-pattern's once, and the name its `CompiledName`
/// gives, which F# compares with the others (FS0037).
fn values_named<V: Version>(d: &ModuleDecl<V>, out: &mut Vec<String>) {
    let ModuleDecl::Let(group) = d else {
        return;
    };
    for b in group.bindings().as_slice() {
        match b.head() {
            BindingHead::Name { name, .. } | BindingHead::Function { name, .. } => {
                out.push(match name {
                    ValueName::Ident(i) => i.as_str().to_owned(),
                    ValueName::Operator(o) => format!("({})", o.as_str()),
                });
            }
            BindingHead::Pattern(p) => once_per_or(p.pat(), out),
        }
        if holds_compiled_name(b.attributes()) {
            out.extend(COMPILED_NAMES.iter().map(|n| (*n).to_owned()));
        }
    }
}

/// The entities a declaration names: types, an exception, a module, a
/// module's abbreviation.
fn entities_named<V: Version>(d: &ModuleDecl<V>, out: &mut Vec<String>) {
    match d {
        ModuleDecl::Types(defns) => out.extend(
            defns
                .as_slice()
                .iter()
                .map(|t| t.name().as_str().to_owned()),
        ),
        ModuleDecl::Exception(e) => out.push(e.name().as_str().to_owned()),
        ModuleDecl::NestedModule(m) => out.push(m.name.as_str().to_owned()),
        ModuleDecl::ModuleAbbrev { name, .. } => out.push(name.as_str().to_owned()),
        ModuleDecl::Let(_) | ModuleDecl::Expr(_) | ModuleDecl::Open(_) => {}
    }
}

/// Whether one list's `decls` declare apart: no value named twice, and no
/// entity, whatever its kind or type parameters (FS0037). F# would take a
/// type beside a module of its name, or `T` beside `T<'a>`; the rule keeps
/// them out as well.
fn declares_apart<V: Version>(decls: &[ModuleDecl<V>]) -> bool {
    let (mut values, mut entities) = (Vec::new(), Vec::new());
    for d in decls {
        values_named(d, &mut values);
        entities_named(d, &mut entities);
    }
    let distinct = |xs: &[String]| xs.iter().collect::<BTreeSet<_>>().len() == xs.len();
    distinct(&values) && distinct(&entities)
}

/// The type variables `t` uses.
fn typars_used(t: &Type, out: &mut Vec<String>) {
    match t {
        Type::Var(v) => out.push(v.as_str().to_owned()),
        Type::App { args, .. } => args.as_slice().iter().for_each(|a| typars_used(a, out)),
        Type::Fun { arg, ret } => {
            typars_used(arg, out);
            typars_used(ret, out);
        }
        Type::Tuple(ts) => ts.as_slice().iter().for_each(|a| typars_used(a, out)),
        Type::Array { elem, .. } => typars_used(elem, out),
        Type::Name(_) | Type::Anon => {}
    }
}

/// Whether F# takes `fields`, where `generated(i)` names the `i`th field if
/// it is unnamed: no name twice (FS3176), and none an unnamed field's
/// (FS3176).
fn fields_apart(fields: &[UnionField], generated: impl Fn(usize) -> String) -> bool {
    let named: Vec<&str> = fields
        .iter()
        .filter_map(|f| f.name.as_ref().map(Ident::as_str))
        .collect();
    named.iter().collect::<BTreeSet<_>>().len() == named.len()
        && fields
            .iter()
            .enumerate()
            .filter(|(_, f)| f.name.is_none())
            .all(|(i, _)| !named.contains(&generated(i).as_str()))
}

/// Whether F# takes a union case's `fields`: `Item` names a case's one
/// unnamed field, and `Item1`, … each of several.
fn case_fields_apart(fields: &[UnionField]) -> bool {
    let n = fields.len();
    fields_apart(fields, |i| {
        if n == 1 {
            "Item".to_owned()
        } else {
            format!("Item{}", i + 1)
        }
    })
}

/// Whether F# takes an exception's `fields`: `Data0`, … name its unnamed
/// ones.
fn exception_fields_apart(fields: &[UnionField]) -> bool {
    fields_apart(fields, |i| format!("Data{i}"))
}

/// Whether F# takes a definition of `typars` and `repr`: no type parameter
/// twice (FS0037), none undeclared (FS0039), an abbreviation using each
/// (FS0035), no field or case named twice (FS0037).
fn defn_admitted(typars: &[borzoi_print::names::TyparName], repr: &TypeRepr) -> bool {
    let declared: Vec<&str> = typars.iter().map(|t| t.as_str()).collect();
    let mut used = Vec::new();
    let distinct = |xs: &[&str]| xs.iter().collect::<BTreeSet<_>>().len() == xs.len();
    let shape = match repr {
        TypeRepr::Abbrev(t) => {
            typars_used(t, &mut used);
            declared.iter().all(|d| used.iter().any(|u| u == d))
        }
        TypeRepr::Record(fields) => {
            fields
                .as_slice()
                .iter()
                .for_each(|f| typars_used(&f.ty, &mut used));
            distinct(
                &fields
                    .as_slice()
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>(),
            )
        }
        TypeRepr::Union(cases) => {
            cases
                .as_slice()
                .iter()
                .flat_map(UnionCase::fields)
                .for_each(|f| typars_used(&f.ty, &mut used));
            distinct(
                &cases
                    .as_slice()
                    .iter()
                    .map(|c| c.name().as_str())
                    .collect::<Vec<_>>(),
            )
        }
    };
    shape && distinct(&declared) && used.iter().all(|u| declared.contains(&u.as_str()))
}

/// Whether F# reads `e` as an expression statement in a body of context `K`
/// at `V` as the printer writes it: one that needs parentheses there
/// ([`borzoi_print::tree::needs_parentheses`]) only where the context takes
/// them (FS0792 in a builder, FS0793 in a list before F# 4.7). A builder
/// takes them between a `let!` and a last `return` from F# 5.0, which the
/// rule leaves out too.
fn statement_fits<V: Version, K: Context>(e: &Expr<V>) -> bool {
    !borzoi_print::tree::needs_parentheses::<V, K>(e) || K::ParenExpr::<V>::WITNESS.is_some()
}

/// Whether `q` after `as` reads one way: not a single name, which F# reads
/// as a variable and the tree as [`AsAlias::Var`], and no name in it spelled
/// as an active pattern's (FS1209) or leading with a letter whose case
/// Unicode versions disagree on (#1053).
fn alias_reads_one_way<V: Version>(q: &Pat<V>) -> bool {
    let mut names = Vec::new();
    spelled_binders(q, &mut names);
    let single = matches!(q, Pat::Name(n) if n.segments().len() == 1);
    !single
        && names.iter().all(|n| {
            !borzoi_print::names::is_active_pattern_spelling(n)
                && (n.starts_with(|c: char| c.is_ascii())
                    || borzoi_print::names::leads_stably_uppercase(n)
                    || VarName::new(ident(n)).is_ok())
        })
}

#[test]
fn declares_apart_rejects_one_value_twice() {
    use borzoi_print::version::V11_0;
    let x = || BindingHead::Name {
        is_mutable: false,
        access: None,
        name: ValueName::Ident(ident("x")),
    };
    let declare = |head: BindingHead<V11_0>, n: i32| {
        let b = super::binding::<V11_0>(Vec::new(), false, head, Expr::Const(Const::Int32(n)));
        ModuleDecl::Let(ModuleBindings::new(LetBindings::NonRec(Box::new(b))))
    };
    assert!(declares_apart(&[declare(x(), 1)]));
    assert!(!declares_apart(&[declare(x(), 1), declare(x(), 2)]));
    // `let ((x | x) : int) = 1` names one value, and `let x = 2` beside it
    // a second.
    let or = || {
        let x = || Pat::Name(path("x"));
        BindingHead::Pattern(super::linear_pat(Pat::Typed {
            pat: Box::new(Pat::Or(Box::new(x()), Box::new(x()))),
            ty: named("int"),
        }))
    };
    let mut values = Vec::new();
    values_named(&declare(or(), 1), &mut values);
    assert_eq!(values, ["x"]);
    assert!(declares_apart(&[declare(or(), 1)]));
    assert!(!declares_apart(&[declare(or(), 1), declare(x(), 2)]));
}

/// The generator's rules count an or-pattern's names once, as F# binds them:
/// `((x | x) | x)` binds `x` once, and `CompiledName` fits a `let` of
/// `(x | x)`, which names one value
/// ([`declares_apart_rejects_one_value_twice`] has the module's `let`).
#[test]
fn an_or_pattern_binds_its_names_once() {
    use borzoi_print::version::DefaultVersion;
    type P = Pat<DefaultVersion>;

    let x = || P::Name(path("x"));
    let or = |l: P, r: P| P::Or(Box::new(l), Box::new(r));
    let nested = or(or(x(), x()), x());
    assert!(sides_alike(&nested));
    assert!(binds_apart([&nested]));
    assert!(!sides_alike(&or(
        x(),
        P::Tuple(Vec2::new(x(), x(), Vec::new()))
    )));
    let compiled_name = Attribute {
        name: path("CompiledName"),
        args: AttributeArgs::Value(Expr::Const(Const::String("Cn".to_owned()))),
    };
    let head = BindingHead::Pattern(super::linear_pat(or(x(), x())));
    assert!(compiled_name_fits(
        std::slice::from_ref(&compiled_name),
        &head
    ));
}

/// Push the head of each name the pattern `p` uses as a value onto `out`:
/// those of its constructors' arguments that F# reads as expressions.
pub fn pat_uses<V: Version>(p: &Pat<V>, out: &mut Vec<String>) {
    match p {
        Pat::Ctor { name, exprs, last } => {
            exprs.iter().for_each(|e| arg_uses(e.pat(), out));
            if last_is_expression(name, exprs) {
                arg_uses(last, out);
            } else {
                pat_uses(last, out);
            }
        }
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().for_each(|a| pat_uses(a, out)),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|a| pat_uses(a, out)),
        Pat::Cons { head, tail } => {
            pat_uses(head, out);
            pat_uses(tail, out);
        }
        Pat::Typed { pat, .. } => pat_uses(pat, out),
        Pat::As { pat, alias } => {
            pat_uses(pat, out);
            if let AsAlias::Pat(a) = alias {
                pat_uses(a.pat(), out);
            }
        }
        Pat::Record(fs) => fs.as_slice().iter().for_each(|(_, p)| pat_uses(p, out)),
        Pat::Or(l, r) => {
            pat_uses(l, out);
            pat_uses(r, out);
        }
        Pat::Name(_) | Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
    }
}

/// Push the head of each name of a value in `e`, a pattern F# reads as an
/// expression, onto `out`: every name there is a use, an applied function's
/// too. `None`, `Some` and `Failure` are F#'s own, and no value's.
pub fn arg_uses<V: Version>(e: &Pat<V>, out: &mut Vec<String>) {
    let mut value = |n: &LongIdent| {
        let own = ["None", "Some", "Failure"].iter().any(|o| *n == path(o));
        if !own {
            out.push(n.segments()[0].as_str().to_owned());
        }
    };
    match e {
        Pat::Name(n) => value(n),
        Pat::Ctor { name, exprs, last } => {
            value(name);
            super::ctor_args(exprs, last).for_each(|a| arg_uses(a, out));
        }
        Pat::Tuple(es) => es.as_slice().iter().for_each(|a| arg_uses(a, out)),
        Pat::List(es) | Pat::Array(es) => es.iter().for_each(|a| arg_uses(a, out)),
        Pat::Typed { pat, .. } => arg_uses(pat, out),
        Pat::Const(_) | Pat::Null => {}
        Pat::Wildcard
        | Pat::Cons { .. }
        | Pat::As { .. }
        | Pat::Or(..)
        | Pat::Ands(_)
        | Pat::Record(_)
        | Pat::IsInst(_) => unreachable!("{e:?} is no expression"),
    }
}

/// Whether F# reads every active pattern's argument among `params`, a
/// function's or a lambda's parameters each with its type, as of the type
/// the pattern takes there, in the scope F# gives it, `sc` around the
/// parameters: `Err` saying why not. The scope is FCS's
/// (`SimplePatsOfPat` and `PushCurriedPatternsToExpr`, SyntaxTreeOps.fs).
/// F# makes each parameter a lambda's argument, and a parameter that is a
/// bare tuple one per element; it then matches the parameters that are not
/// a lone name inside all the lambdas, in order. So an argument sees `sc`,
/// every parameter that is a lone name or ends in `as` a name (through its
/// annotation), before it or after, at the parameter's type, and what the
/// matches before its own bind, an `as` name at the type its match gives it. A tuple annotated whole is one parameter, whose elements do not
/// see each other. A lone name that starts upper case may name a
/// constructor, and is bound only if it does not, which this does not
/// model: `Err` for an argument naming one (`an_argument_is_read_in_the_scope_around_its_pattern`
/// holds the scope to FCS).
fn params_read_as_drawn<V: Version>(params: &[(&Pat<V>, &Ty)], sc: &Scope) -> Result<(), String> {
    /// `p` with its annotations taken off, as `SimplePatOfPat` reads it.
    fn bare<V: Version>(p: &Pat<V>) -> &Pat<V> {
        match p {
            Pat::Typed { pat, .. } => bare(pat),
            _ => p,
        }
    }
    let mut pieces: Vec<(&Pat<V>, Ty)> = Vec::new();
    for (p, ty) in params {
        match (p, ty) {
            (Pat::Tuple(ps), Ty::Tuple(ts)) if ps.as_slice().len() == ts.len() => {
                pieces.extend(ps.as_slice().iter().zip(ts.iter().cloned()));
            }
            _ => pieces.push((p, (*ty).clone())),
        }
    }
    // The lambdas' arguments, and the names whose binding is undecided.
    let (mut lambdas, mut undecided): (Bound, BTreeSet<String>) = (Vec::new(), BTreeSet::new());
    // The pieces matched inside the lambdas, in order.
    let mut matched = Vec::new();
    for (p, ty) in &pieces {
        match bare(p) {
            Pat::Name(n) => match n.segments() {
                [only] if only.as_str().starts_with(|c: char| c.is_uppercase()) => {
                    undecided.insert(only.as_str().to_owned());
                    matched.push((*p, ty));
                }
                [only] => lambdas.push((only.clone(), ty.clone())),
                _ => matched.push((*p, ty)),
            },
            // The lambda's argument is of the parameter's type, which the
            // match then narrows after a type test, inside the matches
            // before it.
            Pat::As {
                alias: AsAlias::Var(v),
                ..
            } => {
                lambdas.push((v.ident().clone(), ty.clone()));
                matched.push((*p, ty));
            }
            Pat::Wildcard => {}
            _ => matched.push((*p, ty)),
        }
    }
    let mut scope = sc.with(vars(&lambdas));
    for (p, ty) in matched {
        let mut used = BTreeSet::new();
        let binds = binds_at(p, ty, &scope, &mut used)?;
        if let Some(n) = used.intersection(&undecided).next() {
            return Err(format!(
                "an argument names {n}, which may name a constructor"
            ));
        }
        let binds: Bound = binds.into_iter().map(|(n, t)| (ident(&n), t)).collect();
        scope = scope.with(vars(&binds));
    }
    Ok(())
}

/// Push the names `p` binds onto `out`. A constructor's arguments before its
/// last are expressions, which bind none, and so is the last of an active
/// pattern that gives nothing ([`last_is_expression`]).
pub fn pat_names<V: Version>(p: &Pat<V>, out: &mut Vec<String>) {
    match p {
        Pat::Name(n) => {
            if let [only] = n.segments()
                && only.as_str() != "None"
            {
                out.push(only.as_str().to_owned());
            }
        }
        Pat::Ctor { name, exprs, last } => {
            if !last_is_expression(name, exprs) {
                pat_names(last, out);
            }
        }
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().for_each(|a| pat_names(a, out)),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|a| pat_names(a, out)),
        Pat::Cons { head, tail } => {
            pat_names(head, out);
            pat_names(tail, out);
        }
        Pat::Typed { pat, .. } => pat_names(pat, out),
        Pat::As { pat, alias } => {
            pat_names(pat, out);
            match alias {
                AsAlias::Var(v) => out.push(v.as_str().to_owned()),
                AsAlias::Pat(a) => pat_names(a.pat(), out),
            }
        }
        Pat::Record(fs) => fs.as_slice().iter().for_each(|(_, p)| pat_names(p, out)),
        Pat::Or(l, _) => pat_names(l, out),
        Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
    }
}

/// A field type: a drawn type, or one of `typars`.
fn field_type(typars: Vec<borzoi_print::names::TyparName>) -> BoxedStrategy<Type> {
    let drawn = arb_ty(1).prop_map(|t| type_of(&t));
    if typars.is_empty() {
        drawn.boxed()
    } else {
        prop_oneof![
            8 => drawn,
            4 => prop::sample::select(typars).prop_map(Type::Var),
        ]
        .boxed()
    }
}

fn union_field(typars: Vec<borzoi_print::names::TyparName>) -> BoxedStrategy<UnionField> {
    (prop::option::of(binder()), field_type(typars))
        .prop_map(|(name, ty)| UnionField { name, ty })
        .boxed()
}

/// A type definition's attributes, access, type parameters and
/// representation, for [`TypeDefn::new`] with a name.
type DefnParts<V> = (
    Vec<Attribute<V>>,
    Option<Access>,
    Vec<borzoi_print::names::TyparName>,
    TypeRepr,
);

/// A type definition but its name.
fn type_defn<V: Version>() -> BoxedStrategy<DefnParts<V>> {
    let typars =
        prop::collection::vec(prop::sample::select(vec!["a", "b"]), 0..=2).prop_map(|ts| {
            ts.into_iter()
                .map(|t| borzoi_print::names::TyparName::new(t).expect("a type variable"))
                .collect::<Vec<_>>()
        });
    (attributes::<V>(), access(), typars)
        .prop_flat_map(|(attributes, access, typars)| {
            let tp = typars.clone();
            let repr = prop_oneof![
                field_type(tp.clone()).prop_map(TypeRepr::Abbrev),
                prop::collection::vec(
                    (any::<bool>(), binder(), field_type(tp.clone())).prop_map(
                        |(is_mutable, name, ty)| RecordField {
                            is_mutable,
                            name,
                            ty
                        }
                    ),
                    1..=3,
                )
                .prop_map(|fs| TypeRepr::Record(Vec1::from_vec(fs).expect("non-empty"))),
                prop::collection::vec(
                    (
                        type_name(),
                        prop::collection::vec(union_field(tp.clone()), 0..=2)
                    )
                        .prop_filter_map(
                            "F# refuses the case",
                            |(name, fields)| {
                                let name = UnionCaseName::new(name).ok()?;
                                case_fields_apart(&fields).then_some(())?;
                                Some(UnionCase::new(name, fields))
                            }
                        ),
                    1..=3,
                )
                .prop_map(|cs| TypeRepr::Union(Vec1::from_vec(cs).expect("non-empty"))),
            ];
            (Just(attributes), Just(access), Just(typars), repr)
        })
        .boxed()
}

/// A file of well-typed declarations over the prelude's names.
pub fn impl_file<V: Version>() -> BoxedStrategy<ImplFile<V>> {
    let sc = Rc::new(prelude_scope());
    (1..=4u32)
        .prop_flat_map(move |n| decls::<V>(n, &sc, &Rc::new(Vec::new()), 1))
        .prop_map(|(decls, _, _)| {
            let shown = format!("{decls:?}");
            ImplFile::AnonModule(
                ModuleDecls::new(decls)
                    .unwrap_or_else(|why| panic!("{OWN_RULE}: {why:?}: {shown}")),
            )
        })
        .boxed()
}

/// Every first character [`UnionCaseName::new`] and [`ExceptionName::new`]
/// admit must be one FCS reads as upper case, though Rust's Unicode tables
/// may be newer than the runtime's: each admitted character up to U+04FF,
/// and a few past it, starts a case's and an exception's name in one file,
/// which FCS's checker must accept.
#[test]
fn every_admitted_case_initial_checks() {
    use borzoi_print::names::ExceptionName;
    use borzoi_print::version::DefaultVersion;

    let candidates = (0x41..=0x4FFu32).chain([0x1C90, 0xA7CE, 0x10400]);
    let mut source = String::new();
    let mut admitted = 0;
    for (i, c) in candidates.filter_map(char::from_u32).enumerate() {
        let Ok(name) = Ident::new(&format!("{c}C")) else {
            continue;
        };
        if UnionCaseName::new(name.clone()).is_ok() {
            source.push_str(&format!("type Y{i} = | ``{c}C``\n"));
            admitted += 1;
        }
        if ExceptionName::new(name).is_ok() {
            source.push_str(&format!("exception ``{c}C{i}``\n"));
        }
    }
    assert!(admitted > 100, "too few initials admitted: {admitted}");
    let errors = super::check::check_standalone_errors(&source, DefaultVersion::LANGUAGE);
    let lines: Vec<&str> = source.lines().collect();
    let refused: Vec<String> = errors
        .iter()
        .map(|(line, code, _)| format!("FS{code:04} {}", lines[*line as usize - 1]))
        .collect();
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

/// Every alias the tree admits must be one FCS accepts after `as`: each name
/// [`VarName::new`] admits, as `match x with _ as v -> ()` at F# 5 (where
/// only a variable may stand there) and at preview, and each name
/// [`AliasPat::new`] admits as a pattern, at preview, but one spelled as an
/// active pattern's, which FCS refuses there (FS1209); and each must
/// round-trip, our parser reading it as FCS does. A name whose initial our
/// parser and FCS read differently (#1053) is left out, bare and annotated
/// alike, such as `ʕ` and U+A7CF.
#[test]
fn every_admitted_alias_checks() {
    use borzoi_print::version::{Available, Preview, V5_0};

    const CANDIDATES: &[&str] = &[
        "|A|B|",
        "|A|_|",
        "|A|",
        "a|b",
        "_x",
        "1a",
        "a b",
        "type",
        "val",
        "op_Addition",
        "ß",
        "α",
        "а",
        "ʕ",
        "\u{A7CF}",
        "Item",
        "Ä",
    ];
    fn file<V: Version>(alias: AsAlias<V>) -> ImplFile<V> {
        let body = Expr::Match {
            scrutinee: bx(name("x")),
            clauses: Vec1::new(
                MatchClause {
                    pat: LinearPat::new(Pat::As {
                        pat: Box::new(Pat::Wildcard),
                        alias,
                    }),
                    guard: None,
                    result: Expr::Const(Const::Unit),
                },
                Vec::new(),
            ),
        };
        let binding = super::binding(
            Vec::new(),
            false,
            BindingHead::Function {
                access: None,
                name: ValueName::Ident(ident("f")),
                params: admitted_params(vec![Pat::Typed {
                    pat: Box::new(Pat::Name(path("x"))),
                    ty: named("int"),
                }]),
            },
            body,
        );
        let group = ModuleBindings::new(LetBindings::NonRec(Box::new(binding)));
        ImplFile::AnonModule(super::one_list(vec![ModuleDecl::Let(group)]))
    }
    let names: Vec<Ident> = CANDIDATES
        .iter()
        .chain(BINDERS)
        .filter_map(|s| Ident::new(s).ok())
        .collect();
    let vars: Vec<VarName> = names
        .iter()
        .filter_map(|n| VarName::new(n.clone()).ok())
        .collect();
    assert!(vars.len() > 10, "too few variables admitted: {vars:?}");
    assert!(
        vars.iter().any(|v| v.as_str() == "a|b"),
        "`a|b`, which FCS reads as a variable, refused"
    );
    // Each name alone, and typed, `(n : int)`, a name inside a pattern, but
    // an active pattern's spelling, FCS's to refuse from F# 8.0 (FS1209), and
    // an uncertain initial, on which our parser and FCS disagree (#1053).
    // `left_to_fcs` holds rows of the first and of the initial `Ā` only.
    let reads_alike = |n: &Ident| {
        let s = n.as_str();
        !borzoi_print::names::is_active_pattern_spelling(s)
            && (s.starts_with(|c: char| c.is_ascii())
                || VarName::new(n.clone()).is_ok()
                || borzoi_print::names::leads_stably_uppercase(s))
    };
    let pats: Vec<AliasPat<Preview>> = names
        .iter()
        .flat_map(|n| {
            let bare = Pat::Name(LongIdent::single(n.clone()));
            let typed = Pat::Typed {
                pat: Box::new(bare.clone()),
                ty: named("int"),
            };
            if reads_alike(n) {
                vec![bare, typed]
            } else {
                vec![]
            }
        })
        .filter_map(|p| AliasPat::new(Available, p).ok())
        .collect();
    assert!(!pats.is_empty(), "no name admitted as a pattern");
    let old: Vec<ImplFile<V5_0>> = vars.iter().map(|v| file(AsAlias::Var(v.clone()))).collect();
    let new: Vec<ImplFile<Preview>> = vars
        .iter()
        .map(|v| file(AsAlias::Var(v.clone())))
        .chain(pats.iter().map(|p| file(AsAlias::Pat(p.clone()))))
        .collect();
    let labels: Vec<String> = vars
        .iter()
        .map(|v| format!("{v:?} at 5.0"))
        .chain(vars.iter().map(|v| format!("{v:?} at preview")))
        .chain(pats.iter().map(|p| format!("{:?} at preview", p.pat())))
        .collect();
    let mut failures: Vec<String> = super::check::check_errors(&old, V5_0::LANGUAGE)
        .into_iter()
        .chain(super::check::check_errors(&new, Preview::LANGUAGE))
        .zip(&labels)
        .filter(|(errors, _)| !errors.is_empty())
        .map(|(errors, label)| format!("{label}: {errors:?}"))
        .collect();
    // Our parser must read each alias as FCS does, too.
    let round: Vec<Result<(), String>> = old
        .iter()
        .map(super::round_trips)
        .chain(new.iter().map(super::round_trips))
        .collect();
    failures.extend(
        round
            .into_iter()
            .zip(&labels)
            .filter_map(|(r, label)| r.err().map(|e| format!("{label}: {e}"))),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A file's `module` or `namespace` header names entities, so F#'s checker
/// refuses there what it refuses in a type's or nested module's name
/// (FS0883). The typed generator draws anonymous files only, as its trees
/// are checked inside modules of their own, so each header is checked here,
/// on its own, with every candidate name the tree admits.
#[test]
fn every_header_name_checks() {
    use borzoi_print::names::EntityPath;
    use borzoi_print::print_impl_file;
    use borzoi_print::tree::{NamedModule, Namespace, NamespaceName, Sections};
    use borzoi_print::version::DefaultVersion;

    let candidates = TYPE_NAMES
        .iter()
        .chain(BINDERS)
        .chain(&["A+B", "A$B", "A&B", "A[B]", "A/B", "A\\B", "A*B", "A\"B"]);
    let admitted: Vec<EntityName> = candidates
        .filter_map(|s| EntityName::new(Ident::new(s).ok()?).ok())
        .collect();
    assert!(admitted.len() > 10, "too few header names: {admitted:?}");
    let failures: Vec<String> = admitted
        .iter()
        .flat_map(|n| {
            let path = EntityPath(Vec1::new(n.clone(), vec![n.clone()]));
            [
                ImplFile::<DefaultVersion>::NamedModule(NamedModule {
                    attributes: Vec::new(),
                    access: None,
                    name: path.clone(),
                    body: ModuleBody::NonRec(ModuleDecls::default()),
                }),
                ImplFile::Namespaces(Sections::one(Namespace::new(
                    NamespaceName::Named(path),
                    ModuleBody::NonRec(ModuleDecls::default()),
                ))),
            ]
        })
        .filter_map(|file| {
            let printed = print_impl_file(&file);
            let errors = super::check::check_standalone_errors(&printed, DefaultVersion::LANGUAGE);
            (!errors.is_empty()).then(|| format!("{printed}{errors:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Push each or-pattern in `p` onto `out`. A constructor's arguments before
/// its last are expressions, which hold none.
fn ors<'a, V: Version>(p: &'a Pat<V>, out: &mut Vec<&'a Pat<V>>) {
    let mut each = |ps: &mut dyn Iterator<Item = &'a Pat<V>>| ps.for_each(|p| ors(p, out));
    match p {
        Pat::Name(_) | Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
        Pat::Ctor { last, .. } => ors(last, out),
        Pat::Tuple(ps) | Pat::Ands(ps) => each(&mut ps.as_slice().iter()),
        Pat::List(ps) | Pat::Array(ps) => each(&mut ps.iter()),
        Pat::Cons { head, tail } => each(&mut [&**head, &**tail].into_iter()),
        Pat::Typed { pat, .. } => ors(pat, out),
        Pat::As { pat, alias } => {
            ors(pat, out);
            if let AsAlias::Pat(a) = alias {
                ors(a.pat(), out);
            }
        }
        Pat::Or(l, r) => {
            out.push(p);
            ors(l, out);
            ors(r, out);
        }
        Pat::Record(fs) => each(&mut fs.as_slice().iter().map(|(_, p)| p)),
    }
}

/// The or-patterns the generator draws bind names, where its own rule
/// admits them ([`binds_apart`]), in shapes and orders that differ between
/// the sides, so that the checker grades FS0018's rule on more than `p | p`
/// alone.
#[test]
fn or_patterns_bind_names_in_shapes_and_orders_of_their_own() {
    use borzoi_print::version::DefaultVersion;
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    let types = [
        Ty::Tuple(vec![Ty::Int, Ty::Int]),
        Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Int]),
        Ty::list(Ty::Int),
        Ty::Option(Box::new(Ty::Tuple(vec![Ty::Int, Ty::Int]))),
        Ty::Record,
        Ty::Obj,
    ];
    let mut runner = TestRunner::deterministic();
    let scope = Rc::new(prelude_scope());
    // (sides bind names, the sides differ, they spell their names in another
    // order) -> or-patterns.
    let mut census: BTreeMap<(bool, bool, bool), usize> = BTreeMap::new();
    for ty in &types {
        let strategy = pat::<DefaultVersion>(ty, &scope, 3, true);
        for _ in 0..500 {
            let (p, _) = strategy.new_tree(&mut runner).expect("a pattern").current();
            if !binds_apart([&p]) {
                continue;
            }
            let mut found = Vec::new();
            ors(&p, &mut found);
            for or in found {
                let Pat::Or(l, r) = or else { unreachable!() };
                let (mut ln, mut rn) = (Vec::new(), Vec::new());
                pat_names(l, &mut ln);
                pat_names(r, &mut rn);
                *census
                    .entry((!ln.is_empty(), l != r, ln != rn))
                    .or_default() += 1;
            }
        }
    }
    eprintln!("(binds, the sides differ, in another order) -> or-patterns: {census:?}");
    for key in [(true, true, false), (true, true, true)] {
        assert!(
            census.get(&key).copied().unwrap_or(0) > 0,
            "no or-pattern drawn {key:?}: {census:?}"
        );
    }
}

/// A renaming of a pattern's binders renames each name where it is bound,
/// and no use of it in an active pattern's argument, which is of the value
/// around the pattern.
#[test]
fn a_renaming_leaves_an_argument_alone() {
    type P = Pat<borzoi_print::version::DefaultVersion>;
    let name = |s: &str| P::Name(path(s));
    let keep = |arg: &str, last: P| P::Ctor {
        name: path("Keep"),
        exprs: vec![expr_arg(name(arg))],
        last: Box::new(last),
    };
    let pair = |a: P, b: P| P::Tuple(Vec2::new(a, b, Vec::new()));
    let renaming = HashMap::from([(ident("c"), ident("y")), (ident("y"), ident("c"))]);
    assert_eq!(
        renamed(&pair(name("c"), keep("c", name("y"))), &renaming),
        pair(name("y"), keep("c", name("c")))
    );
}

/// Whether `e`, a pattern read as an expression over `sc`, is one of `ty`:
/// the reference [`arg`]'s draws are held to, written apart from it. A name
/// is a value of `sc` at its type, and an application is of `Some`, of
/// `Failure` or of a function of `sc` to arguments of its parameters' types.
/// An annotation is the type's as the generator writes types ([`type_of`]),
/// which the checker grades in every typed file. The head of each name it
/// reads as a value goes into `used`: what a binder of that name would hide.
fn is_arg<V: Version>(
    e: &Pat<V>,
    ty: &Ty,
    sc: &Scope,
    used: &mut BTreeSet<String>,
) -> Result<(), String> {
    fn value(n: &LongIdent, sc: &Scope, used: &mut BTreeSet<String>) -> Result<Ty, String> {
        used.insert(n.segments()[0].as_str().to_owned());
        sc.vars
            .iter()
            .find(|v| v.path == *n)
            .map(|v| v.ty.clone())
            .ok_or(format!("{n:?} is no value in scope"))
    }
    let no = || Err(format!("{e:?} is no expression of {ty:?}"));
    match (e, ty) {
        (Pat::Name(n), Ty::Option(_)) if *n == path("None") => Ok(()),
        (Pat::Name(n), _) => {
            let at = value(n, sc, used)?;
            if at == *ty {
                Ok(())
            } else {
                Err(format!("{n:?} is of {at:?}, not {ty:?}"))
            }
        }
        (Pat::Const(Const::Int32(_)), Ty::Int)
        | (Pat::Const(Const::Bool(_)), Ty::Bool)
        | (Pat::Const(Const::Unit), Ty::Unit)
        | (Pat::Const(Const::String(_)), Ty::Str)
        | (Pat::Null, Ty::Str | Ty::Obj) => Ok(()),
        (Pat::Tuple(es), Ty::Tuple(ts)) if es.as_slice().len() == ts.len() => es
            .as_slice()
            .iter()
            .zip(ts)
            .try_for_each(|(e, t)| is_arg(e, t, sc, used)),
        (Pat::List(es), Ty::List(t)) | (Pat::Array(es), Ty::Array(t)) => {
            es.iter().try_for_each(|e| is_arg(e, t, sc, used))
        }
        (
            Pat::Typed {
                pat,
                ty: annotation,
            },
            _,
        ) if *annotation == type_of(ty) => is_arg(pat, ty, sc, used),
        (Pat::Ctor { name, exprs, last }, _) => {
            let function = if *name == path("Some") {
                let Ty::Option(t) = ty else { return no() };
                Ty::fun((**t).clone(), ty.clone())
            } else if *name == path("Failure") {
                Ty::fun(Ty::Str, Ty::Exn)
            } else {
                value(name, sc, used)?
            };
            let mut rest = &function;
            for a in super::ctor_args(exprs, last) {
                let Ty::Fun(param, result) = rest else {
                    return no();
                };
                is_arg(a, param, sc, used)?;
                rest = result;
            }
            if rest == ty { Ok(()) } else { no() }
        }
        _ => no(),
    }
}

/// Whether the tree reads a name in `e`, a constructor's last argument, as
/// a binder: a single name that is not an applied function's.
fn holds_single_name<V: Version>(e: &Pat<V>) -> bool {
    match e {
        Pat::Name(n) => n.segments().len() == 1,
        Pat::Ctor { exprs, last, .. } => super::ctor_args(exprs, last).any(holds_single_name),
        Pat::Tuple(es) => es.as_slice().iter().any(holds_single_name),
        Pat::List(es) | Pat::Array(es) => es.iter().any(holds_single_name),
        Pat::Typed { pat, .. } => holds_single_name(pat),
        _ => false,
    }
}

/// One of the prelude's active patterns applied to a value of some type, as
/// the reference reads it ([`signature`]).
struct Signature {
    /// The types of the expressions it takes, in order.
    params: Vec<Ty>,
    /// The type of what it gives.
    given: Ty,
    /// Whether it may fail to match: `(|A|_|)`, not `(|A|)`.
    partial: bool,
}

/// How the reference ([`binds_at`]) reads `name` applied to a value of `ty`:
/// `None` if `name` is none of the prelude's active patterns, and
/// `Some(None)` if it is one that matches no value of `ty`. This is
/// [`super::check::PRELUDE`]'s text transcribed apart from the table the
/// generator draws by ([`Active`]), so that the two are held to each other
/// by every drawn pattern, and this one to the prelude by FCS
/// (`the_reference_reads_each_active_pattern_as_fcs_does`).
fn signature(name: &LongIdent, ty: &Ty) -> Option<Option<Signature>> {
    let [only] = name.segments() else {
        return None;
    };
    let at = |subject: Ty, signature: Signature| (*ty == subject).then_some(signature);
    Some(match only.as_str() {
        // `(|DivBy|_|) (n: int) (x: int) : unit option`
        "DivBy" => at(
            Ty::Int,
            Signature {
                params: vec![Ty::Int],
                given: Ty::Unit,
                partial: true,
            },
        ),
        // `(|Keep|_|) (k: bool) (x: 'x) : 'x option`
        "Keep" => Some(Signature {
            params: vec![Ty::Bool],
            given: ty.clone(),
            partial: true,
        }),
        // `(|Given|) (ns: int list * string array) (o: exn option) (x: string)
        // : string`
        "Given" => at(
            Ty::Str,
            Signature {
                params: vec![
                    Ty::Tuple(vec![
                        Ty::List(Box::new(Ty::Int)),
                        Ty::Array(Box::new(Ty::Str)),
                    ]),
                    Ty::Option(Box::new(Ty::Exn)),
                ],
                given: Ty::Str,
                partial: false,
            },
        ),
        _ => return None,
    })
}

/// Whether F# takes `leaf`, a constant, `null` or a type test, as a pattern
/// of `ty`. A constant is one of the four kinds the generator draws, of its
/// own type. `null` is of a type .NET defines as a class, an interface or an
/// array: `string`, `obj`, `exn`, `IDisposable`, an array, a `seq` and a
/// `Lazy`, and of none F# defines. A type test is of one of the four types
/// the generator tests (`int`, `string`, `R`, `System.ArgumentException`)
/// and of a type with a value of it: `obj` for each, and an exception or an
/// interface for the class `System.ArgumentException`, which the other three,
/// each sealed, are not. Every other constant and tested type is of no type.
fn leaf_is_of<V: Version>(leaf: &Pat<V>, ty: &Ty) -> bool {
    match leaf {
        Pat::Const(c) => matches!(
            (c, ty),
            (Const::Int32(_), Ty::Int)
                | (Const::Bool(_), Ty::Bool)
                | (Const::Unit, Ty::Unit)
                | (Const::String(_), Ty::Str)
        ),
        Pat::Null => matches!(
            ty,
            Ty::Str | Ty::Obj | Ty::Exn | Ty::Disposable | Ty::Array(_) | Ty::Seq(_) | Ty::Lazy(_)
        ),
        Pat::IsInst(tested) => {
            let Type::Name(tested) = tested else {
                return false;
            };
            let names: Vec<&str> = tested.segments().iter().map(|s| s.as_str()).collect();
            match names.as_slice() {
                ["int"] | ["string"] | ["R"] => *ty == Ty::Obj,
                ["System", "ArgumentException"] => {
                    matches!(ty, Ty::Obj | Ty::Exn | Ty::Disposable | Ty::Seq(_))
                }
                _ => false,
            }
        }
        _ => unreachable!("{leaf:?} is no constant, `null` or type test"),
    }
}

/// The names `p` binds matching values of `ty` in scope `sc`, each with the
/// type F# binds it at, read off the pattern alone: a name at the type of
/// its place, and an alias after a type test at the type tested
/// ([`narrowed`]). Into `used` goes the head of each name an active
/// pattern's expressions read as a value ([`is_arg`]). `Err` for a pattern
/// F# refuses whatever its binders resolve to: an or-pattern whose sides
/// bind different names (FS0018) or one name at two types (FS0001), a name
/// bound twice, a pattern whose shape is not one of `ty`'s, or an active
/// pattern ([`signature`]) applied to other than an expression of each
/// parameter's type over `sc` and a pattern read at the type it gives, which
/// a partial one giving `unit` may leave out. `Err` too where F# reads a
/// last argument as an expression and the tree reads a binder in it (#1449).
///
/// A leaf is read off its type as F# reads it ([`leaf_is_of`]), and an
/// annotation must be the type's as the generator writes types
/// ([`type_of`]), on the closed set `the_reference_reads_each_leaf_as_fcs_does`
/// holds to FCS.
fn binds_at<V: Version>(
    p: &Pat<V>,
    ty: &Ty,
    sc: &Scope,
    used: &mut BTreeSet<String>,
) -> Result<BTreeMap<String, Ty>, String> {
    fn all<'a, V: Version>(
        parts: impl IntoIterator<Item = (&'a Pat<V>, &'a Ty)>,
        sc: &Scope,
        used: &mut BTreeSet<String>,
    ) -> Result<BTreeMap<String, Ty>, String> {
        let mut out = BTreeMap::new();
        for (p, t) in parts {
            for (n, t) in binds_at(p, t, sc, used)? {
                if out.insert(n.clone(), t).is_some() {
                    return Err(format!("{n} is bound twice"));
                }
            }
        }
        Ok(out)
    }
    match (p, ty) {
        (Pat::Name(path), _) => Ok(match path.segments() {
            [only] if only.as_str() != "None" => {
                BTreeMap::from([(only.as_str().to_owned(), ty.clone())])
            }
            _ => BTreeMap::new(),
        }),
        (Pat::Wildcard, _) => Ok(BTreeMap::new()),
        (Pat::Const(_) | Pat::Null | Pat::IsInst(_), _) => {
            if leaf_is_of(p, ty) {
                Ok(BTreeMap::new())
            } else {
                Err(format!("{p:?} is no pattern of {ty:?}"))
            }
        }
        (Pat::Ctor { name, exprs, last }, _) => match signature(name, ty) {
            Some(None) => Err(format!("{p:?} is no pattern of {ty:?}")),
            Some(Some(Signature {
                params,
                given,
                partial,
            })) => {
                // F# reads an argument for each parameter as an expression,
                // and one more as a pattern of what is given.
                if exprs.len() == params.len() {
                    for (e, t) in exprs.iter().zip(&params) {
                        is_arg(e.pat(), t, sc, used)?;
                    }
                    binds_at(last, &given, sc, used)
                } else if exprs.len() + 1 == params.len() && partial && given == Ty::Unit {
                    for (e, t) in super::ctor_args(exprs, last).zip(&params) {
                        is_arg(e, t, sc, used)?;
                    }
                    if holds_single_name(last) {
                        return Err(format!("the tree reads a binder in {last:?}"));
                    }
                    Ok(BTreeMap::new())
                } else {
                    Err(format!("{p:?} takes {} expressions", params.len()))
                }
            }
            None => match (name.segments(), ty, exprs.as_slice()) {
                ([only], Ty::Option(t), []) if only.as_str() == "Some" => {
                    binds_at(last, t, sc, used)
                }
                ([only], Ty::Exn, []) if only.as_str() == "Failure" => {
                    binds_at(last, &Ty::Str, sc, used)
                }
                _ => Err(format!("{p:?} is no pattern of {ty:?}")),
            },
        },
        (Pat::Tuple(ps), Ty::Tuple(ts)) if ps.as_slice().len() == ts.len() => {
            all(ps.as_slice().iter().zip(ts), sc, used)
        }
        (Pat::List(ps), Ty::List(t)) | (Pat::Array(ps), Ty::Array(t)) => {
            all(ps.iter().map(|p| (p, &**t)), sc, used)
        }
        (Pat::Cons { head, tail }, Ty::List(t)) => all([(&**head, &**t), (&**tail, ty)], sc, used),
        (
            Pat::Typed {
                pat,
                ty: annotation,
            },
            _,
        ) => {
            if *annotation == type_of(ty) {
                binds_at(pat, ty, sc, used)
            } else {
                Err(format!("{p:?} is annotated otherwise than {ty:?}"))
            }
        }
        (Pat::As { pat, alias }, _) => {
            let at =
                narrowed(pat, ty).ok_or("an alias after a type test at no type of the scope")?;
            let mut out = binds_at(pat, ty, sc, used)?;
            let alias = match alias {
                AsAlias::Var(v) => BTreeMap::from([(v.as_str().to_owned(), at)]),
                AsAlias::Pat(a) => binds_at(a.pat(), &at, sc, used)?,
            };
            for (n, t) in alias {
                if out.insert(n.clone(), t).is_some() {
                    return Err(format!("{n} is bound twice"));
                }
            }
            Ok(out)
        }
        (Pat::Or(l, r), _) => {
            let (left, right) = (binds_at(l, ty, sc, used)?, binds_at(r, ty, sc, used)?);
            if left == right {
                Ok(left)
            } else {
                Err(format!("the sides of {p:?} bind {left:?} and {right:?}"))
            }
        }
        (Pat::Ands(ps), _) => all(ps.as_slice().iter().map(|p| (p, ty)), sc, used),
        (Pat::Record(fs), Ty::Record) => {
            all(fs.as_slice().iter().map(|(_, p)| (p, &Ty::Int)), sc, used)
        }
        _ => Err(format!("{p:?} is no pattern of {ty:?}")),
    }
}

/// A scope for the patterns the tests draw: the prelude's, and values under
/// the names patterns bind ([`BINDERS`]), so that an argument often names
/// what the pattern around it binds; among them functions for an argument
/// to apply, and values in a module.
fn argument_scope() -> Sc {
    let v = |p: &str, ty: Ty| Var {
        path: path(p),
        ty,
        mutable: false,
        private: false,
        restricted: false,
    };
    Rc::new(prelude_scope().with([
        v("x", Ty::Bool),
        v("y", Ty::Int),
        v("p", Ty::Int),
        v("q", Ty::Bool),
        v("x'", Ty::Str),
        v("a b", Ty::Int),
        v("val", Ty::Exn),
        v("rec'", Ty::Str),
        v("Item", Ty::fun(Ty::Int, Ty::Bool)),
        v("Item2", Ty::fun(Ty::Str, Ty::fun(Ty::Int, Ty::Int))),
        v("Data0", Ty::list(Ty::Int)),
        v("N.x", Ty::Int),
        v("N.f", Ty::fun(Ty::Bool, Ty::Str)),
    ]))
}

/// `p` and each pattern in it, an active pattern's expressions apart.
fn pats_in<'a, V: Version>(p: &'a Pat<V>, out: &mut Vec<&'a Pat<V>>) {
    out.push(p);
    match p {
        Pat::Name(_) | Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
        Pat::Ctor { name, exprs, last } => {
            if !last_is_expression(name, exprs) {
                pats_in(last, out);
            }
        }
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().for_each(|p| pats_in(p, out)),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|p| pats_in(p, out)),
        Pat::Cons { head, tail } => {
            pats_in(head, out);
            pats_in(tail, out);
        }
        Pat::Typed { pat, .. } => pats_in(pat, out),
        Pat::As { pat, alias } => {
            pats_in(pat, out);
            if let AsAlias::Pat(a) = alias {
                pats_in(a.pat(), out);
            }
        }
        Pat::Or(l, r) => {
            pats_in(l, out);
            pats_in(r, out);
        }
        Pat::Record(fs) => fs.as_slice().iter().for_each(|(_, p)| pats_in(p, out)),
    }
}

/// What `p` holds of an active pattern's arguments, by [`ARGUMENT_CLASSES`]'
/// names.
fn argument_classes<V: Version>(p: &Pat<V>) -> BTreeSet<&'static str> {
    fn forms<V: Version>(e: &Pat<V>, out: &mut BTreeSet<&'static str>) {
        match e {
            Pat::Name(n) if *n == path("None") => {
                out.insert("`None`");
            }
            Pat::Name(n) => {
                out.insert(if n.segments().len() == 1 {
                    "a name"
                } else {
                    "a name in a module"
                });
            }
            Pat::Const(_) => {
                out.insert("a constant");
            }
            Pat::Null => {
                out.insert("`null`");
            }
            Pat::Tuple(es) => {
                out.insert("a tuple");
                es.as_slice().iter().for_each(|e| forms(e, out));
            }
            Pat::List(es) | Pat::Array(es) => {
                out.insert(if matches!(e, Pat::List(_)) {
                    "a list"
                } else {
                    "an array"
                });
                es.iter().for_each(|e| forms(e, out));
            }
            Pat::Typed { pat, .. } => {
                out.insert("an annotation");
                forms(pat, out);
            }
            Pat::Ctor { name, exprs, last } => {
                out.insert(if *name == path("Some") || *name == path("Failure") {
                    "`Some` or `Failure` applied"
                } else if exprs.is_empty() {
                    "a function applied to one"
                } else {
                    "a function applied to two"
                });
                super::ctor_args(exprs, last).for_each(|e| forms(e, out));
            }
            _ => unreachable!("{e:?} is no expression"),
        }
    }
    let binds = |p: &Pat<V>| !binds_nothing(p);
    let names_its_binder = |p: &Pat<V>| {
        let (mut bound, mut used) = (Vec::new(), Vec::new());
        pat_names(p, &mut bound);
        pat_uses(p, &mut used);
        used.iter().any(|u| bound.contains(u))
    };
    let mut out = BTreeSet::new();
    if names_its_binder(p) {
        out.insert("an argument naming what the pattern binds");
    }
    let mut all = Vec::new();
    pats_in(p, &mut all);
    for q in all {
        match q {
            Pat::Ctor { name, exprs, last } => {
                exprs.iter().for_each(|e| forms(e.pat(), &mut out));
                if last_is_expression(name, exprs) {
                    out.insert("every argument an expression");
                    forms(last, &mut out);
                }
            }
            Pat::Or(..) if binds(q) => {
                if names_its_binder(q) {
                    out.insert("under `|`, an argument naming what its sides bind");
                }
                let mut under = Vec::new();
                pats_in(q, &mut under);
                for r in under {
                    if let Pat::Ctor { exprs, last, .. } = r
                        && binds(last)
                    {
                        match exprs.len() {
                            0 => {}
                            1 => {
                                out.insert("under `|`, an argument before a last that binds");
                            }
                            _ => {
                                out.insert("under `|`, two arguments before a last that binds");
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// What [`argument_classes`] finds: each form [`arg`] draws; an active
/// pattern applied to its expressions alone; an argument naming a binder of
/// its own pattern; and, in an or-pattern that binds, what [`reshaped`]
/// must carry to its other side: arguments before a last that binds, one and
/// two, and an argument naming what the sides bind, which a renaming of the
/// binders must leave alone.
const ARGUMENT_CLASSES: [&str; 17] = [
    "`None`",
    "`Some` or `Failure` applied",
    "`null`",
    "a constant",
    "a function applied to one",
    "a function applied to two",
    "a list",
    "a name",
    "a name in a module",
    "a tuple",
    "an annotation",
    "an argument naming what the pattern binds",
    "an array",
    "every argument an expression",
    "under `|`, an argument before a last that binds",
    "under `|`, an argument naming what its sides bind",
    "under `|`, two arguments before a last that binds",
];

/// Before F# 4.7 the comprehensions the generator draws for a list include
/// bodies F# refuses as a literal's elements with an `if` (FS0035), which
/// [`ListComp::new`] takes, and [`list_body`] draws none of them.
#[test]
fn no_list_body_drawn_before_implicit_yields_is_one_f_sharp_refuses() {
    use borzoi_print::version::V4_6;
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    use super::statements::refused_before_implicit_yields;

    let mut runner = TestRunner::deterministic();
    let scope: Sc = Rc::new(prelude_scope());
    let comps = comp::<V4_6, InCollection>(Some(Ty::Int), &scope, 2);
    let refused = (0..2000)
        .map(|_| comps.new_tree(&mut runner).expect("a body").current())
        .filter(|c| refused_before_implicit_yields(c) && ListComp::new(c.clone()).is_ok())
        .count();
    assert!(refused > 0, "no comprehension drawn that F# 4.6 refuses");
    let bodies = list_body::<V4_6>(&Ty::Int, &scope, 2);
    for _ in 0..2000 {
        if let ListBody::Comp(c) = bodies.new_tree(&mut runner).expect("a body").current() {
            assert!(
                !refused_before_implicit_yields(c.comp()),
                "drawn, and refused by F# 4.6: {c:?}"
            );
        }
    }
}

/// Every pattern the generator draws that binds apart ([`binds_apart`])
/// binds what the generator says it binds, and each or-pattern in it has sides binding the
/// same names at the same types, so that F# refuses none of them for its
/// sides (FS0018, FS0001): the generator draws none whose sides bind
/// different names. And each active
/// pattern in it is applied to an expression of each parameter's type over
/// the scope it was drawn in ([`binds_at`], [`is_arg`]), a name there being
/// a use and no binder, on patterns that hold every class of argument
/// ([`ARGUMENT_CLASSES`]). The generator's two walks agree with the
/// reference on each: [`pat_names`] finds the names it binds, and
/// [`pat_uses`] the names its arguments read, so that what reads a pattern
/// through either (the parameters' filter, `print_roundtrip::reach`'s
/// census, [`argument_classes`]) reads what the reference does.
#[test]
fn every_drawn_or_pattern_has_sides_binding_alike() {
    use borzoi_print::version::DefaultVersion;
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    let types = [
        Ty::Int,
        Ty::Str,
        Ty::Obj,
        Ty::Exn,
        Ty::Record,
        Ty::list(Ty::Obj),
        Ty::Array(Box::new(Ty::Int)),
        Ty::Option(Box::new(Ty::Exn)),
        Ty::Option(Box::new(Ty::Tuple(vec![Ty::Int, Ty::Int]))),
        Ty::Tuple(vec![Ty::Int, Ty::Int]),
        Ty::Tuple(vec![Ty::Obj, Ty::Exn, Ty::Obj]),
        Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Int]),
    ];
    let mut runner = TestRunner::deterministic();
    let scope = argument_scope();
    let mut failures = Vec::new();
    // How many admitted patterns of each type hold an or-pattern that binds.
    let mut graded: BTreeMap<String, usize> = BTreeMap::new();
    // How many admitted patterns hold each class of argument.
    let mut arguments: BTreeMap<&str, usize> = BTreeMap::new();
    // How many admitted patterns' arguments read each name.
    let mut read: BTreeMap<String, usize> = BTreeMap::new();
    for ty in &types {
        let strategy = pat::<DefaultVersion>(ty, &scope, 3, true);
        for _ in 0..2000 {
            let (p, bound) = strategy.new_tree(&mut runner).expect("a pattern").current();
            if !sides_alike(&p) {
                failures.push(format!("at {ty:?}, refused for its sides: {p:?}"));
                continue;
            }
            if !binds_apart([&p]) {
                continue;
            }
            let said: BTreeMap<String, Ty> = bound
                .iter()
                .map(|(n, t)| (n.as_str().to_owned(), t.clone()))
                .collect();
            let mut reads = BTreeSet::new();
            match binds_at(&p, ty, &scope, &mut reads) {
                Ok(binds) if binds == said => {
                    let mut names = Vec::new();
                    pat_names(&p, &mut names);
                    names.sort();
                    if !names.iter().eq(binds.keys()) {
                        failures.push(format!(
                            "at {ty:?}, binds {binds:?}, `pat_names` says {names:?}: {p:?}"
                        ));
                    }
                    let mut used = Vec::new();
                    pat_uses(&p, &mut used);
                    let used: BTreeSet<String> = used.into_iter().collect();
                    if used != reads {
                        failures.push(format!(
                            "at {ty:?}, its arguments read {reads:?}, `pat_uses` says {used:?}: {p:?}"
                        ));
                    }
                    for name in &reads {
                        *read.entry(name.clone()).or_default() += 1;
                    }
                    let mut found = Vec::new();
                    ors(&p, &mut found);
                    if found.into_iter().any(|or| !binds_nothing(or)) {
                        *graded.entry(format!("{ty:?}")).or_default() += 1;
                    }
                    for class in argument_classes(&p) {
                        *arguments.entry(class).or_default() += 1;
                    }
                }
                Ok(binds) => failures.push(format!(
                    "at {ty:?}, binds {binds:?}, the generator says {said:?}: {p:?}"
                )),
                Err(why) => failures.push(format!("at {ty:?}, {why}: {p:?}")),
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} patterns:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    eprintln!("type -> admitted patterns holding an or-pattern that binds: {graded:?}");
    for ty in &types {
        assert!(
            graded.get(&format!("{ty:?}")).copied().unwrap_or(0) > 0,
            "no pattern of {ty:?} holding an or-pattern that binds: {graded:?}"
        );
    }
    eprintln!("class of argument -> admitted patterns holding it: {arguments:?}");
    assert!(
        arguments.keys().eq(ARGUMENT_CLASSES.iter()),
        "the classes of argument drawn are not {ARGUMENT_CLASSES:?}: {arguments:?}"
    );
    // A value, a function applied and a module's head are each read.
    eprintln!("name -> admitted patterns whose arguments read it: {read:?}");
    for name in ["c", "y", "Item", "Item2", "N"] {
        assert!(
            read.get(name).copied().unwrap_or(0) > 0,
            "no argument reads {name}: {read:?}"
        );
    }
}

/// `match (failwith "" : subject) with | pat -> () | _ -> ()`, alone in a
/// file.
fn match_of<V: Version>(subject: &Ty, pat: Pat<V>) -> ImplFile<V> {
    let clause = |pat| MatchClause {
        pat: super::linear_pat(pat),
        guard: None,
        result: Expr::Const(Const::Unit),
    };
    ImplFile::AnonModule(super::one_list(vec![ModuleDecl::Expr(Expr::Match {
        scrutinee: bx(Expr::Typed {
            expr: bx(Expr::App {
                func: bx(name("failwith")),
                arg: bx(Expr::Const(Const::String(String::new()))),
            }),
            ty: type_of(subject),
        }),
        clauses: Vec1::new(clause(pat), vec![clause(Pat::Wildcard)]),
    })]))
}

/// The types of a value matched that the reference's tables hold it to FCS
/// at: each type the generator draws that is no other's part, and one of
/// each way it makes a type of others.
fn subjects() -> [Ty; 15] {
    let int = || Box::new(Ty::Int);
    [
        Ty::Int,
        Ty::Bool,
        Ty::Str,
        Ty::Unit,
        Ty::Obj,
        Ty::Record,
        Ty::Exn,
        Ty::Disposable,
        Ty::List(int()),
        Ty::Array(int()),
        Ty::Seq(int()),
        Ty::Option(int()),
        Ty::Lazy(int()),
        Ty::Tuple(vec![Ty::Int, Ty::Str]),
        Ty::Fun(int(), int()),
    ]
}

/// The reference ([`binds_at`]) reads a type off each leaf the generator
/// draws as FCS does, at every version: each kind of constant it draws
/// (`int`, `bool`, `unit`, `string`), `null`, each type test it draws
/// (`int`, `string`, `R`, `System.ArgumentException`) and `(_ : T)` for each
/// of [`subjects`], matched against a value of each of [`subjects`]. The
/// reference takes a row exactly where FCS checks it with no error. Two rows
/// that nest a leaf under an active pattern are held too, both refused.
#[test]
fn the_reference_reads_each_leaf_as_fcs_does() {
    use borzoi_print::version::{Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0};

    use super::check::check_errors;

    /// Each pattern, and the type of the value it is matched against.
    fn rows<V: Version>() -> Vec<(Pat<V>, Ty)> {
        let annotated = |ty: &Ty| Pat::Typed {
            pat: Box::new(Pat::Wildcard),
            ty: type_of(ty),
        };
        let mut leaves = vec![
            Pat::Const(Const::Int32(3)),
            Pat::Const(Const::Bool(true)),
            Pat::Const(Const::Unit),
            Pat::Const(Const::String("s".into())),
            Pat::Null,
        ];
        for tested in ["int", "string", "R", "System.ArgumentException"] {
            leaves.push(Pat::IsInst(named(tested)));
        }
        leaves.extend(subjects().iter().map(annotated));
        let mut rows: Vec<(Pat<V>, Ty)> = subjects()
            .into_iter()
            .flat_map(|subject| {
                leaves
                    .iter()
                    .map(move |leaf| (leaf.clone(), subject.clone()))
            })
            .collect();
        rows.push((
            // `DivBy 3 (_ : int)`: what `DivBy` gives is a `unit`.
            Pat::Ctor {
                name: path("DivBy"),
                exprs: vec![expr_arg(Pat::Const(Const::Int32(3)))],
                last: Box::new(annotated(&Ty::Int)),
            },
            Ty::Int,
        ));
        rows.push((
            // `Keep true 3` of a `string`, which is what `Keep` gives.
            Pat::Ctor {
                name: path("Keep"),
                exprs: vec![expr_arg(Pat::Const(Const::Bool(true)))],
                last: Box::new(Pat::Const(Const::Int32(3))),
            },
            Ty::Str,
        ));
        rows
    }

    fn failures<V: Version>() -> Vec<String> {
        let scope = argument_scope();
        let rows = rows::<V>();
        // 15 subjects by 4 constants, `null`, 4 type tests and 15
        // annotations, and the two nested rows.
        assert_eq!(rows.len(), 15 * 24 + 2);
        let files: Vec<ImplFile<V>> = rows.iter().map(|(p, ty)| match_of(ty, p.clone())).collect();
        let checked = check_errors(&files, V::LANGUAGE);
        let mut failures: Vec<String> = rows
            .iter()
            .zip(&checked)
            .filter_map(|((p, ty), errors)| {
                let read = binds_at(p, ty, &scope, &mut BTreeSet::new());
                (read.is_ok() != errors.is_empty()).then(|| {
                    format!(
                        "at {}, {p:?} of a {ty:?}: the reference reads {read:?}, FCS {errors:?}",
                        V::LANGUAGE
                    )
                })
            })
            .collect();
        for ((p, ty), errors) in rows.iter().zip(&checked).rev().take(2) {
            if errors.is_empty() {
                failures.push(format!(
                    "at {}, {p:?} of a {ty:?} is pinned as refused, and FCS accepts it",
                    V::LANGUAGE
                ));
            }
        }
        failures
    }

    let checks: [fn() -> Vec<String>; 10] = [
        failures::<V4_6>,
        failures::<V4_7>,
        failures::<V5_0>,
        failures::<V6_0>,
        failures::<V7_0>,
        failures::<V8_0>,
        failures::<V9_0>,
        failures::<V10_0>,
        failures::<V11_0>,
        failures::<Preview>,
    ];
    let failures: Vec<String> = crate::common::par_map(checks.len(), |i| checks[i]())
        .into_iter()
        .flatten()
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The reference's reading of the prelude's active patterns ([`signature`])
/// is FCS's, at every version. Over a list of types of the value matched
/// (each type the generator draws that has no part, and one of each it makes
/// of others),
/// each pattern the reference reads at the type is accepted when applied to
/// an expression of each parameter's type and a pattern of what it gives, and
/// refused for a type (FS0001) with any one of those types changed for
/// another; each it says matches no value of the type is refused for a type
/// there; and one whose last argument it lets be left out is accepted without
/// it. An expression of a type is `(failwith "" : T)`, and a pattern of one
/// `(_ : T)`, so that FCS reads each type as written.
#[test]
fn the_reference_reads_each_active_pattern_as_fcs_does() {
    use borzoi_print::version::{Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0};

    use super::check::check_errors;

    /// `(failwith "" : ty)`, as a pattern F# reads as an expression.
    fn any<V: Version>(ty: &Ty) -> Pat<V> {
        Pat::Typed {
            pat: Box::new(Pat::Ctor {
                name: path("failwith"),
                exprs: Vec::new(),
                last: Box::new(Pat::Const(Const::String(String::new()))),
            }),
            ty: type_of(ty),
        }
    }

    /// `(_ : ty)`
    fn of<V: Version>(ty: &Ty) -> Pat<V> {
        Pat::Typed {
            pat: Box::new(Pat::Wildcard),
            ty: type_of(ty),
        }
    }

    /// A value of `subject` matched against `active` applied to an
    /// expression of each of `params` and to `last` ([`match_of`]).
    fn file<V: Version>(subject: &Ty, active: &str, params: &[Ty], last: Pat<V>) -> ImplFile<V> {
        let pat = Pat::Ctor {
            name: path(active),
            exprs: params.iter().map(|t| expr_arg(any(t))).collect(),
            last: Box::new(last),
        };
        match_of(subject, pat)
    }

    /// Each file, what it is, and whether FCS accepts it.
    fn rows<V: Version>() -> Vec<(String, ImplFile<V>, bool)> {
        let subjects = subjects();
        // The prelude's active patterns, each with a type it matches values of.
        let patterns = [("DivBy", Ty::Int), ("Keep", Ty::Obj), ("Given", Ty::Str)];
        let mut rows = Vec::new();
        for (name, home) in &patterns {
            let read = |ty: &Ty| signature(&path(name), ty).expect("an active pattern");
            for subject in &subjects {
                // A type the pattern neither takes, gives nor matches here.
                let other = if *subject == Ty::Record {
                    Ty::Disposable
                } else {
                    Ty::Record
                };
                let at = format!("{name} of a {subject:?}");
                let Some(Signature {
                    params,
                    given,
                    partial,
                }) = read(subject)
                else {
                    // Applied as where it does match.
                    let home = read(home).expect("a type it matches");
                    let pat = of(&home.given);
                    rows.push((
                        format!("{at}, which it matches none of"),
                        file(subject, name, &home.params, pat),
                        false,
                    ));
                    continue;
                };
                assert!(!params.contains(&other) && given != other && *subject != other);
                rows.push((
                    format!("{at}, as read"),
                    file(subject, name, &params, of(&given)),
                    true,
                ));
                for i in 0..params.len() {
                    let mut changed = params.clone();
                    changed[i] = other.clone();
                    rows.push((
                        format!("{at}, its parameter {i} another type's"),
                        file(subject, name, &changed, of(&given)),
                        false,
                    ));
                }
                rows.push((
                    format!("{at}, giving another type"),
                    file(subject, name, &params, of(&other)),
                    false,
                ));
                if partial && given == Ty::Unit {
                    let (last, before) = params.split_last().expect("a parameter");
                    rows.push((
                        format!("{at}, its last argument left out"),
                        file(subject, name, before, any(last)),
                        true,
                    ));
                    rows.push((
                        format!("{at}, its last argument left out, another type's"),
                        file(subject, name, before, any(&other)),
                        false,
                    ));
                }
            }
        }
        rows
    }

    fn failures<V: Version>() -> Vec<String> {
        let lang = V::LANGUAGE;
        let rows = rows::<V>();
        // 19 of `DivBy`, 47 of `Keep`, which gives a `unit` of a `unit`, and
        // 18 of `Given`; 19 accepted.
        assert_eq!(rows.len(), 84);
        assert_eq!(rows.iter().filter(|(_, _, accepted)| *accepted).count(), 19);
        let files: Vec<ImplFile<V>> = rows.iter().map(|(_, file, _)| file.clone()).collect();
        rows.iter()
            .zip(check_errors(&files, lang))
            .filter(|((_, _, accepted), errors)| {
                if *accepted {
                    !errors.is_empty()
                } else {
                    errors.is_empty() || errors.iter().any(|(code, _)| *code != 1)
                }
            })
            .map(|((what, file, accepted), errors)| {
                format!(
                    "at {lang}, {what}, pinned as accepted: {accepted}: {errors:?}\n{}",
                    borzoi_print::print_impl_file(file)
                )
            })
            .collect()
    }

    let checks: [fn() -> Vec<String>; 10] = [
        failures::<V4_6>,
        failures::<V4_7>,
        failures::<V5_0>,
        failures::<V6_0>,
        failures::<V7_0>,
        failures::<V8_0>,
        failures::<V9_0>,
        failures::<V10_0>,
        failures::<V11_0>,
        failures::<Preview>,
    ];
    let failures: Vec<String> = crate::common::par_map(checks.len(), |i| checks[i]())
        .into_iter()
        .flatten()
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What [`params_read_as_drawn`] refuses of the parameters the generator
/// draws alone in [`argument_scope`]: only ones with an argument that the
/// reference ([`binds_at`]) says reads a name the generator says the
/// parameter binds, which F# may read otherwise than a `match`'s clause
/// would, and it keeps some of those (#1680).
#[test]
fn a_parameter_whose_argument_names_its_binder_is_read_in_its_scope() {
    use borzoi_print::version::DefaultVersion;
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    let types = [
        Ty::Int,
        Ty::Str,
        Ty::Tuple(vec![Ty::Int, Ty::Int]),
        Ty::Tuple(vec![Ty::Bool, Ty::Str, Ty::Int]),
        Ty::list(Ty::Int),
    ];
    let mut runner = TestRunner::deterministic();
    let scope = argument_scope();
    // (holds an argument, refused) -> parameters.
    let mut census: BTreeMap<(bool, bool), usize> = BTreeMap::new();
    for ty in &types {
        let strategy = param::<DefaultVersion>(ty, &scope, 2);
        for _ in 0..1000 {
            let (p, bound) = strategy.new_tree(&mut runner).expect("a pattern").current();
            if !binds_apart([&p]) {
                continue;
            }
            let mut used = BTreeSet::new();
            if let Err(why) = binds_at(&p, ty, &scope, &mut used) {
                panic!("at {ty:?}, {why}: {p:?}");
            }
            let names_a_binder = used
                .iter()
                .any(|u| bound.iter().any(|(n, _)| n.as_str() == u));
            let refused = params_read_as_drawn(&[(&p, ty)], &scope).is_err();
            assert!(
                !refused || names_a_binder,
                "refused, naming none of what the generator says it binds, {bound:?}: {p:?}"
            );
            *census.entry((names_a_binder, refused)).or_default() += 1;
        }
    }
    eprintln!("(holds an argument that names a binder, refused) -> parameters: {census:?}");
    // A parameter drawn alone is annotated whole, so only an `as` name at
    // its top would be read in its own arguments' scope: refusing one is
    // allowed, not required.
    for key in [(false, false), (true, false)] {
        assert!(
            census.get(&key).copied().unwrap_or(0) > 0,
            "no parameter drawn {key:?}: {census:?}"
        );
    }
}

/// The scope F# reads an active pattern's argument in, which the generator
/// draws it from, held to FCS at every version.
///
/// At each site of one pattern, it is the scope around the whole pattern:
/// `(c, Keep c y)` over a pair of `int`s tests the prelude's `c`, a `bool`,
/// and binds a `c` of its own, an `int`, which the clause then reads as one.
/// FCS must accept each site's text, which it would refuse for a type if the
/// argument's `c` were the pattern's. The sites are each place the tree holds
/// one pattern, in each context it holds it in: a clause's (of `match`,
/// `function`, `try … with` and, in a computation expression, `match!` too),
/// a `let`'s, a `for … in`'s, and a `let!`'s and each `and!`'s; in a module,
/// in an expression, and in a computation expression that is a builder's or
/// a list's, where the version has the site.
///
/// A function's or a lambda's parameters are not one pattern to F#: it makes
/// each simple one a lambda's argument and matches the others inside, so an
/// argument sees what the other parameters bind. Each row of parameters is
/// pinned as FCS reads the tree's printing of it, as a lambda's and as a
/// function's, and the generator's model of that scope
/// ([`params_read_as_drawn`]) must admit exactly the rows FCS accepts
/// (#1680). A row the tree refuses ([`Params::new`], an argument naming a
/// parameter's alias) is held to that refusal instead.
#[test]
fn an_argument_is_read_in_the_scope_around_its_pattern() {
    use borzoi_print::version::{Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0};

    use super::check::{check_errors, check_text_errors};

    /// Each site of one pattern the tree has, as text over the prelude.
    fn sites<V: Version>() -> Vec<(&'static str, &'static str)> {
        let mut sites = vec![
            (
                "a `match` clause",
                "match t with | (c, Keep c y) -> ignore (c + y) | _ -> ()",
            ),
            (
                "a `function` clause",
                "(function | (c, Keep c y) -> ignore (c + y) | _ -> ()) t",
            ),
            (
                "a `try … with` clause",
                "try () with | Failure (Keep c m) & c -> ignore ((c : exn), (m : string)) | _ -> ()",
            ),
            ("a module's `let`", "let (c, Keep c y) = t\nignore (c + y)"),
            (
                "an expression's `let`",
                "let (c, Keep c y) = t in ignore (c + y)",
            ),
            (
                "a `for … in` loop",
                "for (c, Keep c y) in [t] do ignore (c + y)",
            ),
            (
                "a list's `for … in`",
                "ignore [ for (c, Keep c y) in [t] do yield c + y ]",
            ),
            (
                "a list's `let`",
                "ignore [\n    let (c, Keep c y) = t\n    yield c + y ]",
            ),
            (
                "a list's `match` clause",
                "ignore [\n    match t with\n    | (c, Keep c y) -> yield c + y\n    | _ -> yield 0 ]",
            ),
            (
                "a builder's `for … in`",
                "ignore (builder { for (c, Keep c y) in [t] do yield box (c + y) })",
            ),
            (
                "a builder's `let`",
                "ignore (builder { let (c, Keep c y) = t in return box (c + y) })",
            ),
            (
                "a builder's `let!`",
                "ignore (builder { let! (c, Keep c y) = t in return box (c + y) })",
            ),
            (
                "a builder's `match` clause",
                "ignore (builder { match t with | (c, Keep c y) -> return box (c + y) | _ -> return null })",
            ),
            (
                "a builder's `match!` clause",
                "ignore (builder { match! t with | (c, Keep c y) -> return box (c + y) | _ -> return null })",
            ),
            (
                "a builder's `try … with` clause",
                "ignore (builder { try return null with | Failure (Keep c m) & c -> return box (c, m) | _ -> return null })",
            ),
        ];
        if V::TryWithInSeqExpression::WITNESS.is_some() {
            sites.push((
                "a list's `try … with` clause",
                "ignore [\n    try\n        yield 0\n    with\n    | Failure (Keep c m) & c ->\n        ignore ((c : exn), (m : string))\n        yield 1\n    | _ -> yield 2 ]",
            ));
        }
        if V::AndBang::WITNESS.is_some() {
            sites.push((
                "a builder's `and!`",
                "ignore (builder {\n    let! (z : int) = 1\n    and! (c, Keep c y) = t\n    return box (c + y + z) })",
            ));
            // A `let!` and its `and!`s are patterns apart, each read in the
            // scope around the group.
            sites.push((
                "a builder's `and!` after a `let!` that binds the name",
                "ignore (builder {\n    let! (c : int) = 1\n    and! (Keep c y : int) = 2\n    return box (c + y) })",
            ));
            sites.push((
                "a builder's `let!` before an `and!` that binds the name",
                "ignore (builder {\n    let! (Keep c y : int) = 2\n    and! (c : int) = 1\n    return box (c + y) })",
            ));
        }
        sites
    }

    /// What becomes of parameters whose argument names what they bind.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Read {
        /// FCS's checker accepts them.
        Accepted,
        /// FCS's checker refuses them for a type (FS0001): the argument's
        /// `c` is the parameters' `int`.
        Refused,
        /// The tree refuses them ([`Params::new`]): F# names a parameter
        /// `p as c` after its alias, so an argument's `c` is that
        /// parameter, read as F# reads no other spelling of `c`. The
        /// generator draws none ([`admits_params`]), so the model's reading
        /// of them is not held.
        TreeRefuses,
    }

    /// Parameters whose argument names what they bind, each with its type,
    /// and how they are read.
    #[expect(clippy::type_complexity, reason = "a table's rows")]
    fn parameters<V: Version>() -> Vec<(&'static str, Vec<(Pat<V>, Ty)>, Read)> {
        let typed = |p: Pat<V>, t: Ty| {
            let ty = type_of(&t);
            (
                Pat::Typed {
                    pat: Box::new(p),
                    ty,
                },
                t,
            )
        };
        let int = |p: Pat<V>| typed(p, Ty::Int);
        let c = || Pat::Name(path("c"));
        let keep = || Pat::Ctor {
            name: path("Keep"),
            exprs: vec![expr_arg(c())],
            last: Box::new(Pat::Name(path("y"))),
        };
        let pair = |a: Pat<V>, b: Pat<V>| Pat::Tuple(Vec2::new(a, b, Vec::new()));
        let int_pair = || Ty::Tuple(vec![Ty::Int, Ty::Int]);
        vec![
            (
                "the parameter before",
                vec![int(c()), int(keep())],
                Read::Refused,
            ),
            (
                "the parameter after",
                vec![int(keep()), int(c())],
                Read::Refused,
            ),
            (
                "the parameter after the next",
                vec![int(keep()), int(Pat::Wildcard), int(c())],
                Read::Refused,
            ),
            (
                "the parameter after, past the first",
                vec![int(Pat::Wildcard), int(keep()), int(c())],
                Read::Refused,
            ),
            (
                "the parameter before the last",
                vec![int(Pat::Wildcard), int(c()), int(keep())],
                Read::Refused,
            ),
            (
                "a tuple's other element",
                vec![(pair(int(c()).0, int(keep()).0), int_pair())],
                Read::Refused,
            ),
            (
                "its own alias",
                vec![int(Pat::As {
                    pat: Box::new(keep()),
                    alias: AsAlias::Var(VarName::new(ident("c")).expect("a variable")),
                })],
                Read::TreeRefuses,
            ),
            (
                "the other element of a tuple annotated whole",
                vec![typed(pair(c(), keep()), int_pair())],
                Read::Accepted,
            ),
            (
                "the parameter before, of the argument's type",
                vec![typed(c(), Ty::Bool), int(keep())],
                Read::Accepted,
            ),
            (
                "the parameter after, of the argument's type",
                vec![int(keep()), typed(c(), Ty::Bool)],
                Read::Accepted,
            ),
            (
                "a tuple's other element, of the argument's type",
                vec![(
                    pair(typed(c(), Ty::Bool).0, int(keep()).0),
                    Ty::Tuple(vec![Ty::Bool, Ty::Int]),
                )],
                Read::Accepted,
            ),
            (
                "the parameter before, of the type of another pattern's argument",
                vec![
                    int(Pat::Name(path("y"))),
                    int(Pat::Ctor {
                        name: path("DivBy"),
                        exprs: vec![expr_arg(Pat::Name(path("y")))],
                        last: Box::new(Pat::Wildcard),
                    }),
                ],
                Read::Accepted,
            ),
            (
                "an `as` name after a type test, after it",
                vec![
                    int(Pat::Ctor {
                        name: path("DivBy"),
                        exprs: vec![expr_arg(Pat::Name(path("y")))],
                        last: Box::new(Pat::Wildcard),
                    }),
                    typed(
                        Pat::As {
                            pat: Box::new(Pat::IsInst(named("int"))),
                            alias: AsAlias::Var(VarName::new(ident("y")).expect("a variable")),
                        },
                        Ty::Obj,
                    ),
                ],
                Read::TreeRefuses,
            ),
            (
                "an `as` name after a type test, before it",
                vec![
                    typed(
                        Pat::As {
                            pat: Box::new(Pat::IsInst(named("int"))),
                            alias: AsAlias::Var(VarName::new(ident("y")).expect("a variable")),
                        },
                        Ty::Obj,
                    ),
                    int(Pat::Ctor {
                        name: path("DivBy"),
                        exprs: vec![expr_arg(Pat::Name(path("y")))],
                        last: Box::new(Pat::Wildcard),
                    }),
                ],
                Read::TreeRefuses,
            ),
            (
                "an earlier pattern's binder",
                vec![
                    typed(
                        Pat::Ctor {
                            name: path("Some"),
                            exprs: Vec::new(),
                            last: Box::new(c()),
                        },
                        Ty::Option(Box::new(Ty::Int)),
                    ),
                    int(keep()),
                ],
                Read::Refused,
            ),
            (
                "a later pattern's binder",
                vec![
                    int(keep()),
                    typed(
                        Pat::Ctor {
                            name: path("Some"),
                            exprs: Vec::new(),
                            last: Box::new(c()),
                        },
                        Ty::Option(Box::new(Ty::Int)),
                    ),
                ],
                Read::Accepted,
            ),
        ]
    }

    /// `ignore (fun pats -> y)` and `let h pats = y`, each alone in a file.
    fn files<V: Version>(pats: &[Pat<V>]) -> [ImplFile<V>; 2] {
        let params = || super::parameters(Vec1::from_vec(pats.to_vec()).expect("non-empty"));
        let lambda = Expr::Lambda {
            params: params(),
            body: bx(name("y")),
        };
        let function = super::binding(
            Vec::new(),
            false,
            BindingHead::Function {
                access: None,
                name: ValueName::Ident(ident("h")),
                params: params(),
            },
            name("y"),
        );
        [
            ImplFile::AnonModule(super::one_list(vec![ModuleDecl::Expr(Expr::App {
                func: bx(name("ignore")),
                arg: bx(lambda),
            })])),
            ImplFile::AnonModule(super::one_list(vec![ModuleDecl::Let(ModuleBindings::new(
                LetBindings::NonRec(Box::new(function)),
            ))])),
        ]
    }

    fn failures<V: Version>() -> Vec<String> {
        let lang = V::LANGUAGE;
        let mut out = Vec::new();
        let sites = sites::<V>();
        let texts: Vec<String> = sites.iter().map(|(_, text)| (*text).to_owned()).collect();
        for ((site, text), errors) in sites.iter().zip(check_text_errors(&texts, lang)) {
            if !errors.is_empty() {
                out.push(format!("at {lang}, in {site}: {errors:?}\n{text}"));
            }
        }
        let rows = parameters::<V>();
        let scope = prelude_scope();
        for (names, params, read) in &rows {
            if *read == Read::TreeRefuses {
                continue;
            }
            let typed: Vec<(&Pat<V>, &Ty)> = params.iter().map(|(p, t)| (p, t)).collect();
            let admitted = params_read_as_drawn(&typed, &scope);
            if admitted.is_ok() != (*read == Read::Accepted) {
                out.push(format!(
                    "the model reads an argument naming {names}, pinned as {read:?}, as {admitted:?}"
                ));
            }
        }
        for (names, params, read) in &rows {
            let pats: Vec<Pat<V>> = params.iter().map(|(p, _)| p.clone()).collect();
            let refused = Params::new(Vec1::from_vec(pats).expect("non-empty")).is_err();
            if refused != (*read == Read::TreeRefuses) {
                out.push(format!(
                    "an argument naming {names}, pinned as {read:?}, refused by the tree: {refused}"
                ));
            }
        }
        let (files, pinned): (Vec<ImplFile<V>>, Vec<_>) = rows
            .iter()
            .filter(|(_, _, read)| *read != Read::TreeRefuses)
            .flat_map(|(names, params, read)| {
                let pats: Vec<Pat<V>> = params.iter().map(|(p, _)| p.clone()).collect();
                files(&pats).map(|f| (f, (names, read)))
            })
            .unzip();
        let refused_for_a_type =
            |errors: &[(i64, String)]| !errors.is_empty() && errors.iter().all(|(c, _)| *c == 1);
        for ((names, read), errors) in pinned.into_iter().zip(check_errors(&files, lang)) {
            let as_pinned = match read {
                Read::Accepted => errors.is_empty(),
                Read::Refused => refused_for_a_type(&errors),
                Read::TreeRefuses => unreachable!("filtered out above"),
            };
            if !as_pinned {
                out.push(format!(
                    "at {lang}, an argument naming {names}, pinned as {read:?}: {errors:?}"
                ));
            }
        }
        out
    }

    let checks: [fn() -> Vec<String>; 10] = [
        failures::<V4_6>,
        failures::<V4_7>,
        failures::<V5_0>,
        failures::<V6_0>,
        failures::<V7_0>,
        failures::<V8_0>,
        failures::<V9_0>,
        failures::<V10_0>,
        failures::<V11_0>,
        failures::<Preview>,
    ];
    let failures: Vec<String> = crate::common::par_map(checks.len(), |i| checks[i]())
        .into_iter()
        .flatten()
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// No name the generator binds, as a value's or in the type namespace, is an
/// active pattern's or one of F#'s own that a pattern or an argument is read
/// by, so [`Active::named`] and the walks read a name as F# resolves it; and
/// the prelude defines each active pattern.
#[test]
fn no_drawn_name_hides_an_active_pattern() {
    let names = Active::ALL.map(Active::name);
    for name in names.into_iter().chain(["None", "Some", "Failure"]) {
        assert!(!BINDERS.contains(&name), "{name} is a binder");
        assert!(!TYPE_NAMES.contains(&name), "{name} is a type's name");
        assert!(
            !prelude_scope().names(&ident(name)),
            "{name} is a value of the prelude"
        );
    }
    for name in names {
        assert!(
            super::check::PRELUDE.contains(&format!("let (|{name}|")),
            "the prelude defines no {name}"
        );
    }
}

/// The typed checks: each version's trees, drawn from a fixed seed, and a deep
/// twin from a fresh one.
pub mod run {
    use std::collections::BTreeSet;

    use borzoi_print::print_impl_file;
    use borzoi_print::tree::ImplFile;
    use borzoi_print::version::{
        LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
    };
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    use super::super::check::check_errors;
    use super::super::round_trips_at;
    use super::impl_file;
    use crate::common::par_map;

    /// How many FCS calls one failure's shrinking may spend.
    const SHRINK_BUDGET: usize = 300;

    /// How many filter rejections one tree's draw may make.
    const MAX_REJECTS: u32 = 100_000;

    /// How many failures, each with distinct errors, are shrunk and shown.
    const SHOWN: usize = 16;

    type Tree<V> = Box<dyn ValueTree<Value = ImplFile<V>>>;

    /// Why `file` fails, if it does: the errors FCS's checker reports at the
    /// file's version, or the round trip's failure.
    fn failure<V: Version>(file: &ImplFile<V>) -> Option<Failure> {
        let errors = check_errors(std::slice::from_ref(file), V::LANGUAGE).remove(0);
        if !errors.is_empty() {
            return Some(Failure::Check(errors));
        }
        round_trips(file).err().map(Failure::RoundTrip)
    }

    /// Whether `file` round-trips at its version and at the newest: each gate
    /// is a threshold, so the two ends stand for every version that reads it.
    fn round_trips<V: Version>(file: &ImplFile<V>) -> Result<(), String> {
        round_trips_at(file, &[V::LANGUAGE, LanguageVersion::MAX])
    }

    #[derive(Debug, Clone)]
    enum Failure {
        Check(Vec<(i64, String)>),
        RoundTrip(String),
    }

    impl Failure {
        fn codes(&self) -> BTreeSet<i64> {
            match self {
                Failure::Check(errors) => errors.iter().map(|(c, _)| *c).collect(),
                Failure::RoundTrip(_) => BTreeSet::new(),
            }
        }

        /// Whether `other` is the same failure, as far as shrinking goes: a
        /// check failure sharing an error code, or a round trip's.
        fn same_kind(&self, other: &Failure) -> bool {
            match (self, other) {
                (Failure::Check(_), Failure::Check(_)) => !self.codes().is_disjoint(&other.codes()),
                (Failure::RoundTrip(_), Failure::RoundTrip(_)) => true,
                _ => false,
            }
        }
    }

    impl std::fmt::Display for Failure {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Failure::Check(errors) => {
                    for (code, message) in errors {
                        writeln!(f, "FS{code:04}: {message}")?;
                    }
                    Ok(())
                }
                Failure::RoundTrip(why) => writeln!(f, "round trip: {why}"),
            }
        }
    }

    /// `tree` shrunk as far as `budget` FCS calls take it while it still
    /// fails as `original` does, and its failure.
    fn shrink<V: Version>(tree: &mut Tree<V>, original: &Failure) -> (ImplFile<V>, Failure) {
        let mut best = (tree.current(), original.clone());
        if !tree.simplify() {
            return best;
        }
        for _ in 0..SHRINK_BUDGET {
            let current = tree.current();
            match failure(&current).filter(|f| original.same_kind(f)) {
                Some(f) => {
                    best = (current, f);
                    if !tree.simplify() {
                        break;
                    }
                }
                None => {
                    if !tree.complicate() {
                        break;
                    }
                }
            }
        }
        best
    }

    /// The seed: `BORZOI_PRINT_SEED` (a number) if set, else `default`.
    fn seed(default: u64) -> u64 {
        std::env::var("BORZOI_PRINT_SEED")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(default)
    }

    /// Case `i` of `seed`'s tree. Each draws on a runner of its own, seeded
    /// from both, so a failure can be drawn again to shrink it, and the cap on
    /// filter rejections bounds one draw: a filter that cannot pass fails
    /// loudly, naming itself, rather than spinning.
    fn tree<V: Version>(seed: u64, i: usize) -> Tree<V> {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&seed.to_le_bytes());
        bytes[8..16].copy_from_slice(&(i as u64).to_le_bytes());
        let config = Config {
            max_local_rejects: MAX_REJECTS,
            ..Config::default()
        };
        let mut runner =
            TestRunner::new_with_rng(config, TestRng::from_seed(RngAlgorithm::ChaCha, &bytes));
        match impl_file::<V>().new_tree(&mut runner) {
            Ok(tree) => Box::new(tree),
            Err(e) => panic!("tree {i} of seed {seed}: {e}\n{runner}"),
        }
    }

    /// The seed and the size of `every_typed_file_checks`, the run of each
    /// version that the ordinary suite grades.
    const DEFAULT_SEED: u64 = 1;
    const DEFAULT_CASES: usize = 128;

    /// The files `every_typed_file_checks` grades at `V` when no variable
    /// overrides its seed or its size, in order.
    pub fn default_files<V: Version>() -> Vec<ImplFile<V>> {
        (0..DEFAULT_CASES)
            .map(|i| tree::<V>(DEFAULT_SEED, i).current())
            .collect()
    }

    /// How many trees are drawn and checked at a time: only a batch's trees
    /// are alive at once, and a failure is drawn again to shrink.
    const BATCH: usize = 256;

    /// `cases` typed files at `V` drawn from `seed`, each type-checked and
    /// round-tripped at `V`; the shrunk failures, described.
    fn failures<V: Version>(cases: usize, seed: u64) -> Vec<String> {
        let mut failing: Vec<(usize, Failure)> = Vec::new();
        for start in (0..cases).step_by(BATCH) {
            let range = start..cases.min(start + BATCH);
            let files: Vec<ImplFile<V>> = range
                .clone()
                .map(|i| tree::<V>(seed, i).current())
                .collect();
            let checked = check_errors(&files, V::LANGUAGE);
            let round: Vec<Option<String>> = par_map(files.len(), |k| round_trips(&files[k]).err());
            failing.extend(checked.into_iter().zip(round).zip(range).filter_map(
                |((errors, round), i)| {
                    if !errors.is_empty() {
                        Some((i, Failure::Check(errors)))
                    } else {
                        round.map(|r| (i, Failure::RoundTrip(r)))
                    }
                },
            ));
        }
        let total = failing.len();
        let all: Vec<Failure> = failing.iter().map(|(_, f)| f.clone()).collect();
        let mut shown: Vec<Failure> = Vec::new();
        let mut out = Vec::new();
        for (i, f) in failing {
            if shown.len() == SHOWN || shown.iter().any(|s| s.same_kind(&f)) {
                continue;
            }
            shown.push(f.clone());
            let mut tree = tree::<V>(seed, i);
            let drawn = tree.current();
            let (file, why) = shrink(&mut tree, &f);
            out.push(format!(
                "{why}--- shrunk ---\n{}--- drawn ---\n{}",
                print_impl_file(&file),
                print_impl_file(&drawn)
            ));
        }
        if total > 0 {
            let mut census: std::collections::BTreeMap<String, usize> = Default::default();
            for f in &all {
                match f {
                    Failure::Check(_) => f
                        .codes()
                        .into_iter()
                        .for_each(|c| *census.entry(format!("FS{c:04}")).or_default() += 1),
                    Failure::RoundTrip(_) => {
                        *census.entry("round trip".to_owned()).or_default() += 1
                    }
                }
            }
            out.insert(
                0,
                format!(
                    "{total} of {cases} typed files at {} fail (seed {seed}): {census:?}; the first of each kind, shrunk:",
                    V::LANGUAGE
                ),
            );
        }
        out
    }

    fn cases(default: usize) -> usize {
        std::env::var("BORZOI_PRINT_CASES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(default)
    }

    macro_rules! per_version {
        ($($module:ident: $version:ty;)*) => {
            /// The versions the checks run at, in order.
            pub const LANGUAGES: &[LanguageVersion] = &[$(<$version as Version>::LANGUAGE),*];

            $(
            mod $module {
                use super::*;

                #[test]
                fn every_typed_file_checks() {
                    let out = failures::<$version>(cases(DEFAULT_CASES), seed(DEFAULT_SEED));
                    assert!(out.is_empty(), "{}", out.join("\n\n"));
                }

                #[test]
                #[ignore = "deep twin of every_typed_file_checks"]
                fn deep_every_typed_file_checks() {
                    let fresh = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .expect("after the epoch")
                        .as_nanos() as u64;
                    let out = failures::<$version>(cases(2048), seed(fresh));
                    assert!(out.is_empty(), "{}", out.join("\n\n"));
                }
            }
            )*
        };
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
}
