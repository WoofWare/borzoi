//! Generating arbitrary `borzoi_print` trees.
//!
//! Every value the tree's types allow is fair game: if some value prints as text
//! FCS rejects or reads as something else, either the printer is wrong or the
//! types let through a value F# cannot express, and both are bugs. So the leaves
//! lean on the edges: keywords and reserved words as names, names that need
//! quoting, every operator character, literal extremes, NaNs, lone surrogates.
//!
//! The strategies are generic over the tree's language version, and offer a
//! gated construct exactly where the version's gate has a witness.

use borzoi_print::names::{
    EntityName, EntityPath, EntityRef, ExceptionName, Ident, InfixOperator, LongIdent, Operator,
    PrefixOperator, TyparName, UnionCaseName, ValueName, ValueRef, VarName,
};
use borzoi_print::tree::{
    AbstractSlot, Access, Accessors, AliasPat, AndBang, Args, ArrayRank, AsAlias, Attribute,
    Binding, BindingHead, Comp, CompClause, CompItem, Const, ConstructorArgs, Context,
    ExceptionDefn, Expr, ExprArg, FileContents, Float32, Float64, ForDirection, ForSource, Getter,
    GetterIndex, ImplFile, InstanceMember, InterfaceImpl, LetBang, LetBindings, LinearPat,
    ListBody, ListComp, LocalBindings, MatchClause, Member, MemberBody, MemberDefn, MemberParams,
    ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, NamedArg, NamedArgs, NamedModule,
    NamedType, Namespace, NamespaceName, NestedModule, NoWarn, ParamGroup, ParamLabel, Params, Pat,
    Range, RecDecls, RecordField, Sections, SelfId, Setter, SetterParams, SlotAccessors, SlotIndex,
    SlotParam, SlotParams, SlotSignature, Stmt, StmtExpr, Type, TypeAppHead, TypeDefn,
    TypeExtension, TypeMember, TypeRepr, UnionCase, UnionField, UseBang, UseBinding, UseName,
    WarningNumber,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{Gate, Version};
use proptest::prelude::*;
use proptest::strategy::BoxedStrategy;

/// Names worth trying: plain, keyword, reserved, unreserved-but-once-reserved,
/// non-ASCII, and text only double backticks can hold.
const WORDS: &[&str] = &[
    "x",
    "y",
    "f",
    "foo",
    "Some",
    "None",
    "A",
    "B",
    "T",
    "x'",
    "_x",
    "__",
    "a1",
    "É",
    "über",
    "λ",
    "a b",
    "1a",
    " a",
    "a ",
    "a.b",
    "a:b",
    "a,b",
    "a;b",
    "x\u{0}",
    "\u{feff}a",
    "a\u{2028}b",
    "op_Addition",
    "a''",
    "type",
    "let",
    "params",
    "process",
    "virtual",
    "object",
    "method",
    "atomic",
    "constructor",
    "measure",
    "__LINE__",
    "__SOURCE_FILE__",
    "global",
    "base",
    "elif",
    "sig",
    "fixed",
    "const",
    "default",
    "land",
    "mod",
    "asr",
    "or",
    "fori",
    "yield",
    "_",
    "Item",
    "get_X",
    "``",
    "a`b",
    "a\tb",
    "+",
    "+a",
    "a+",
];

pub(super) const OPERATORS: &[&str] = &[
    "+", "-", "*", "/", "%", "**", "=", "<>", "<", ">", "<=", ">=", "|>", "<|", ">>", "<<", "&&",
    "||", "&", "@", "^", ":=", "!=", "==", ">>=", "<*>", "|||", "&&&", "^^^", "<<<", ">>>", "~~~",
    "~-", "~+", "~-.", "!", "!!", "$", "+.", "-.", "*.", "/.", "..", "?", "?<-", "|", "->", "<-",
    "::", ":>", "<@", "@>", "//", "/*", "*)", ".+",
];

fn ident() -> BoxedStrategy<Ident> {
    prop_oneof![
        4 => prop::sample::select(WORDS).prop_map(str::to_owned),
        3 => "[a-zA-Z_][a-zA-Z0-9_']{0,5}",
        1 => ".{1,4}",
    ]
    .prop_filter_map("not an identifier", |s| Ident::new(&s).ok())
    .boxed()
}

fn entity_name() -> BoxedStrategy<EntityName> {
    ident()
        .prop_filter_map("not an entity's name", |i| EntityName::new(i).ok())
        .boxed()
}

/// A candidate for a union case's or an exception's name; most identifiers
/// are lower-case, so upper-case ones are drawn too, and the names FCS gives
/// `[]` and `::`.
fn case_ident() -> BoxedStrategy<Ident> {
    prop_oneof![
        2 => ident(),
        2 => "[A-Z][a-zA-Z0-9_']{0,5}".prop_filter_map("not an identifier", |s| Ident::new(&s).ok()),
        1 => prop::sample::select(vec!["op_Nil", "op_ColonColon"])
            .prop_map(|s| Ident::new(s).expect("an identifier")),
    ]
    .boxed()
}

fn entity_path() -> BoxedStrategy<EntityPath> {
    prop::collection::vec(entity_name(), 1..=3)
        .prop_map(|names| EntityPath(Vec1::from_vec(names).expect("non-empty")))
        .boxed()
}

fn long_ident() -> BoxedStrategy<LongIdent> {
    prop::collection::vec(ident(), 1..=3)
        .prop_map(|ids| LongIdent(Vec1::from_vec(ids).expect("non-empty")))
        .boxed()
}

fn entity_ref() -> BoxedStrategy<EntityRef> {
    prop_oneof![
        3 => long_ident().prop_map(EntityRef::Plain),
        1 => long_ident().prop_map(EntityRef::Global),
    ]
    .boxed()
}

fn value_ref() -> BoxedStrategy<ValueRef> {
    prop_oneof![
        3 => long_ident().prop_map(ValueRef::Plain),
        1 => prop::collection::vec(ident(), 2..=3)
            .prop_map(|ids| ValueRef::Global(Vec2::from_vec(ids).expect("two"))),
    ]
    .boxed()
}

fn operator() -> BoxedStrategy<Operator> {
    prop_oneof![
        3 => prop::sample::select(OPERATORS).prop_map(str::to_owned),
        2 => "[!$%&*+\\-./<=>@^|~:?]{1,4}",
    ]
    .prop_filter_map("not an operator", |s| Operator::new(&s).ok())
    .boxed()
}

/// Spellings worth trying before an operand: each operator F# renames there,
/// ones led by `!` that hold another prefix operator (`!-`, `!~`) or a
/// character that ends another token (`!>`, `!.`, `!*`), and runs of `~`.
pub(super) const PREFIX_OPERATORS: &[&str] = &[
    "-", "+", "-.", "+.", "%", "%%", "!", "!!", "!-", "!+", "!~", "!%", "!>", "!<", "!.", "!*",
    "!@", "!|", "!==", "~~", "~~~",
];

fn prefix_operator() -> BoxedStrategy<PrefixOperator> {
    prop_oneof![
        3 => prop::sample::select(PREFIX_OPERATORS).prop_map(str::to_owned),
        2 => "![!$%&*+\\-./<=>@^|~:?]{0,3}",
        1 => "~{2,5}",
    ]
    .prop_filter_map("not a prefix operator", |s| PrefixOperator::new(&s).ok())
    .boxed()
}

fn infix_operator() -> BoxedStrategy<InfixOperator> {
    operator()
        .prop_filter_map("not infix", InfixOperator::new)
        .boxed()
}

fn value_name() -> BoxedStrategy<ValueName> {
    prop_oneof![
        4 => ident().prop_map(ValueName::Ident),
        1 => operator().prop_map(ValueName::Operator),
    ]
    .boxed()
}

fn typar() -> BoxedStrategy<TyparName> {
    prop_oneof![
        3 => "[a-zA-Z][a-zA-Z0-9_]{0,3}",
        1 => prop::sample::select(WORDS).prop_map(str::to_owned),
    ]
    .prop_filter_map("not a type variable", |s| TyparName::new(&s).ok())
    .boxed()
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

fn f32_bits() -> BoxedStrategy<u32> {
    prop_oneof![
        2 => any::<u32>(),
        1 => prop::sample::select(vec![
            0.0f32, -0.0, 1.0, -1.0, 0.1, 1e-7, 1e7, 16777217.0, f32::MIN_POSITIVE, f32::MAX,
            f32::MIN, f32::EPSILON, 1e-45, f32::INFINITY, f32::NEG_INFINITY, f32::NAN,
        ])
        .prop_map(f32::to_bits),
    ]
    .boxed()
}

fn f64_bits() -> BoxedStrategy<u64> {
    prop_oneof![
        2 => any::<u64>(),
        1 => prop::sample::select(vec![
            0.0f64, -0.0, 1.0, -1.0, 0.1, 1e-7, 1e16, 1e300, 5e-324, f64::MIN_POSITIVE, f64::MAX,
            f64::MIN, 9007199254740993.0, f64::INFINITY, f64::NEG_INFINITY, f64::NAN,
        ])
        .prop_map(f64::to_bits),
    ]
    .boxed()
}

fn constant() -> BoxedStrategy<Const> {
    prop_oneof![
        Just(Const::Unit),
        any::<bool>().prop_map(Const::Bool),
        prop_oneof![Just(i8::MIN), Just(i8::MAX), any::<i8>()].prop_map(Const::SByte),
        any::<u8>().prop_map(Const::Byte),
        prop_oneof![Just(i16::MIN), any::<i16>()].prop_map(Const::Int16),
        any::<u16>().prop_map(Const::UInt16),
        prop_oneof![
            Just(i32::MIN),
            Just(i32::MAX),
            Just(-1),
            Just(0),
            any::<i32>()
        ]
        .prop_map(Const::Int32),
        prop_oneof![Just(u32::MAX), any::<u32>()].prop_map(Const::UInt32),
        prop_oneof![Just(i64::MIN), any::<i64>()].prop_map(Const::Int64),
        prop_oneof![Just(u64::MAX), any::<u64>()].prop_map(Const::UInt64),
        prop_oneof![Just(i64::MIN), any::<i64>()].prop_map(Const::NativeInt),
        any::<u64>().prop_map(Const::UNativeInt),
        f32_bits().prop_map(|b| Const::Single(Float32(b))),
        f64_bits().prop_map(|b| Const::Double(Float64(b))),
        prop_oneof![
            Just(0xD800u16),
            Just(0xFFFF),
            Just(u16::from(b'\'')),
            any::<u16>()
        ]
        .prop_map(Const::Char),
        prop_oneof!["[ -~]{0,6}", ".{0,4}", any::<String>()].prop_map(Const::String),
    ]
    .boxed()
}

fn ty() -> BoxedStrategy<Type> {
    let leaf = prop_oneof![
        3 => entity_ref().prop_map(Type::Name),
        1 => typar().prop_map(Type::Var),
        1 => Just(Type::Anon),
    ];
    leaf.prop_recursive(3, 12, 3, |inner| {
        prop_oneof![
            (entity_ref(), prop::collection::vec(inner.clone(), 1..=3)).prop_map(|(head, args)| {
                Type::App {
                    head,
                    args: Vec1::from_vec(args).expect("non-empty"),
                }
            }),
            (inner.clone(), inner.clone()).prop_map(|(a, r)| Type::Fun {
                arg: Box::new(a),
                ret: Box::new(r),
            }),
            prop::collection::vec(inner.clone(), 2..=3)
                .prop_map(|ts| Type::Tuple(Vec2::from_vec(ts).expect("two"))),
            (prop_oneof![Just(1u8), Just(2), Just(32)], inner).prop_map(|(rank, elem)| {
                Type::Array {
                    rank: ArrayRank::new(rank).expect("in range"),
                    elem: Box::new(elem),
                }
            }),
        ]
    })
    .boxed()
}

/// What follows `as`: a variable, or from F# 6 another pattern.
fn as_alias<V: Version>(pat: BoxedStrategy<Pat<V>>) -> BoxedStrategy<AsAlias<V>> {
    let var = ident()
        .prop_filter_map("not a variable", |i| VarName::new(i).ok())
        .prop_map(AsAlias::Var);
    match V::NonVariablePatternsToRightOfAsPatterns::WITNESS {
        None => var.boxed(),
        Some(gate) => prop_oneof![
            var,
            pat.prop_filter_map("a variable", move |p| AliasPat::new(gate, p).ok())
                .prop_map(AsAlias::Pat),
        ]
        .boxed(),
    }
}

/// An argument before a constructor pattern's last: a pattern F# reads as an
/// expression, of each form it reads so. The tree must take every one.
fn expr_arg<V: Version>() -> BoxedStrategy<ExprArg<V>> {
    let expr = |p: Pat<V>| ExprArg::new(p).expect("a pattern F# reads as an expression");
    let leaf = prop_oneof![
        4 => value_ref().prop_map(Pat::Name),
        2 => constant().prop_map(Pat::Const),
        1 => Just(Pat::Null),
    ];
    leaf.prop_recursive(2, 8, 3, move |inner| {
        let b = inner.clone().prop_map(Box::new);
        prop_oneof![
            (
                value_ref(),
                prop::collection::vec(inner.clone().prop_map(expr), 0..=1),
                b.clone()
            )
                .prop_map(|(name, exprs, last)| Pat::Ctor { name, exprs, last }),
            prop::collection::vec(inner.clone(), 2..=3)
                .prop_map(|ps| Pat::Tuple(Vec2::from_vec(ps).expect("two"))),
            prop::collection::vec(inner.clone(), 0..=2).prop_map(Pat::List),
            prop::collection::vec(inner, 0..=2).prop_map(Pat::Array),
            (b, ty()).prop_map(|(pat, ty)| Pat::Typed { pat, ty }),
        ]
    })
    .prop_map(expr)
    .boxed()
}

/// A pattern the tree admits at a site of one pattern: one binding no name
/// twice, whose or-patterns' sides bind the same names.
fn linear_pat<V: Version>() -> BoxedStrategy<LinearPat<V>> {
    pat()
        .prop_filter_map("a pattern the tree refuses", |p| LinearPat::new(p).ok())
        .boxed()
}

/// One to `max` parameters the tree admits together.
fn params<V: Version>(max: usize) -> BoxedStrategy<Params<V>> {
    prop::collection::vec(pat(), 1..=max)
        .prop_filter_map("parameters the tree refuses", |ps| {
            Params::new(Vec1::from_vec(ps).expect("non-empty")).ok()
        })
        .boxed()
}

pub fn pat<V: Version>() -> BoxedStrategy<Pat<V>> {
    let leaf = prop_oneof![
        1 => Just(Pat::Wildcard),
        4 => value_ref().prop_map(Pat::Name),
        2 => constant().prop_map(Pat::Const),
        1 => Just(Pat::Null),
        1 => ty().prop_map(Pat::IsInst),
    ];
    leaf.prop_recursive(3, 16, 3, |inner| {
        let b = inner.clone().prop_map(Box::new);
        prop_oneof![
            (
                value_ref(),
                prop::collection::vec(expr_arg(), 0..=1),
                b.clone()
            )
                .prop_map(|(name, exprs, last)| Pat::Ctor { name, exprs, last }),
            prop::collection::vec(inner.clone(), 2..=3)
                .prop_map(|ps| Pat::Tuple(Vec2::from_vec(ps).expect("two"))),
            prop::collection::vec(inner.clone(), 0..=2).prop_map(Pat::List),
            prop::collection::vec(inner.clone(), 0..=2).prop_map(Pat::Array),
            (b.clone(), b.clone()).prop_map(|(head, tail)| Pat::Cons { head, tail }),
            (b.clone(), ty()).prop_map(|(pat, ty)| Pat::Typed { pat, ty }),
            (b.clone(), as_alias(inner.clone())).prop_map(|(pat, alias)| Pat::As { pat, alias }),
            (b.clone(), b.clone()).prop_map(|(l, r)| Pat::Or(l, r)),
            // Two sides drawn apart rarely bind the same names, which the
            // tree refuses (FS0018); one drawn twice does.
            b.prop_map(|p| Pat::Or(p.clone(), p)),
            prop::collection::vec(inner.clone(), 2..=3)
                .prop_map(|ps| Pat::Ands(Vec2::from_vec(ps).expect("two"))),
            prop::collection::vec((long_ident(), inner), 1..=2)
                .prop_map(|fs| Pat::Record(Vec1::from_vec(fs).expect("non-empty"))),
        ]
    })
    .boxed()
}

fn named_arg<V: Version>(expr: BoxedStrategy<Expr<V>>) -> impl Strategy<Value = NamedArg<V>> {
    (ident(), any::<bool>(), expr).prop_map(|(name, as_option, value)| NamedArg {
        name,
        as_option,
        value,
    })
}

fn args<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<Args<V>> {
    prop_oneof![
        Just(Args::Empty),
        prop::collection::vec(expr.clone(), 2..=3)
            .prop_map(|es| Args::Positional(Vec2::from_vec(es).expect("two"))),
        (
            prop::collection::vec(expr.clone(), 0..=2),
            prop::collection::vec(named_arg(expr), 1..=2),
        )
            .prop_map(|(positional, named)| Args::Named {
                positional,
                // Two drawn of one name, which the tree refuses, are the first.
                named: NamedArgs::new(Vec1::from_vec(named).expect("non-empty")).unwrap_or_else(
                    |twice| {
                        let first = twice.as_slice()[0].clone();
                        NamedArgs::new(Vec1::new(first, Vec::new())).expect("one name")
                    },
                ),
            }),
    ]
    .boxed()
}

fn constructor_args<V: Version>(arg: BoxedStrategy<Expr<V>>) -> BoxedStrategy<ConstructorArgs<V>> {
    prop_oneof![
        2 => Just(ConstructorArgs::List(Args::Empty)),
        1 => Just(ConstructorArgs::Value(Expr::Const(Const::Unit))),
        1 => arg.clone().prop_map(ConstructorArgs::Value),
        1 => args(arg).prop_map(ConstructorArgs::List),
    ]
    .boxed()
}

fn attributes<V: Version>(arg: BoxedStrategy<Expr<V>>) -> BoxedStrategy<Vec<Attribute<V>>> {
    let args = constructor_args(arg);
    prop_oneof![
        3 => Just(Vec::new()),
        1 => prop::collection::vec(
            (entity_ref(), args).prop_map(|(name, args)| Attribute { name, args }),
            1..=2,
        ),
    ]
    .boxed()
}

fn binding<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<Binding<V>> {
    let head = prop_oneof![
        (any::<bool>(), access(), value_name()).prop_map(|(is_mutable, access, name)| {
            BindingHead::Name {
                is_mutable,
                access,
                name,
            }
        }),
        (access(), value_name(), params(3)).prop_map(|(access, name, params)| {
            BindingHead::Function {
                access,
                name,
                params,
            }
        }),
        linear_pat().prop_map(BindingHead::Pattern),
    ];
    (attributes(expr.clone()), any::<bool>(), head, expr)
        .prop_filter_map(
            "CompiledName on a binding of several values",
            |(attributes, is_inline, head, body)| {
                Binding::new(attributes, is_inline, head, body).ok()
            },
        )
        .boxed()
}

/// A `let` group an expression or computation expression takes.
fn local_bindings<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<LocalBindings<V>> {
    let_bindings(expr)
        .prop_filter_map("access or attributes", |b| LocalBindings::new(b).ok())
        .boxed()
}

fn let_bindings<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<LetBindings<V>> {
    prop_oneof![
        binding(expr.clone()).prop_map(|b| LetBindings::NonRec(Box::new(b))),
        prop::collection::vec(binding(expr), 1..=2)
            .prop_map(|bs| LetBindings::Rec(Vec1::from_vec(bs).expect("non-empty"))),
    ]
    .boxed()
}

fn clauses<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<Vec1<MatchClause<V>>> {
    prop::collection::vec(
        (
            linear_pat(),
            prop::option::weighted(0.25, expr.clone()),
            expr,
        )
            .prop_map(|(pat, guard, result)| MatchClause { pat, guard, result }),
        1..=2,
    )
    .prop_map(|cs| Vec1::from_vec(cs).expect("non-empty"))
    .boxed()
}

fn comp_clauses<V: Version, K: Context>(
    expr: BoxedStrategy<Expr<V>>,
    comp: BoxedStrategy<Comp<V, K>>,
) -> BoxedStrategy<Vec1<CompClause<V, K>>> {
    prop::collection::vec(
        (linear_pat(), prop::option::weighted(0.25, expr), comp)
            .prop_map(|(pat, guard, body)| CompClause { pat, guard, body }),
        1..=2,
    )
    .prop_map(|cs| Vec1::from_vec(cs).expect("non-empty"))
    .boxed()
}

fn range<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<Range<V>> {
    (expr.clone(), prop::option::of(expr.clone()), expr)
        .prop_map(|(from, step, to)| Range { from, step, to })
        .boxed()
}

fn for_source<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<ForSource<V>> {
    prop_oneof![
        2 => expr.clone().prop_map(ForSource::Expr),
        1 => range(expr).prop_map(ForSource::Range),
    ]
    .boxed()
}

/// An expression statement, of an expression `K` takes there.
fn stmt_expr<V: Version, K: Context>(
    expr: BoxedStrategy<Expr<V>>,
) -> BoxedStrategy<StmtExpr<V, K>> {
    expr.prop_filter_map("a statement-shaped expression", |e| StmtExpr::new(e).ok())
        .boxed()
}

/// A list's body: as often a literal's elements as a comprehension, and
/// sometimes a range.
fn list_body<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<ListBody<V>> {
    prop_oneof![
        2 => prop::collection::vec(expr.clone(), 1..=3)
            .prop_map(|es| ListBody::Elements(Vec1::from_vec(es).expect("non-empty"))),
        2 => comp(expr.clone())
            .prop_filter_map("a literal's elements", |c| ListComp::new(c).ok())
            .prop_map(ListBody::Comp),
        1 => range(expr).prop_map(ListBody::Range),
    ]
    .boxed()
}

/// What a `use` or `use!` binds, a discard where `G` has one.
fn use_name<G: Gate>() -> BoxedStrategy<UseName<G>> {
    match G::WITNESS {
        Some(gate) => prop_oneof![
            3 => value_name().prop_map(UseName::Named),
            1 => Just(UseName::Discard(gate)),
        ]
        .boxed(),
        None => value_name().prop_map(UseName::Named).boxed(),
    }
}

/// `items`, each with its weight, where its gate (`None` if absent) allows.
fn gated<T: std::fmt::Debug + 'static>(
    items: Vec<(u32, Option<BoxedStrategy<T>>)>,
) -> BoxedStrategy<T> {
    proptest::strategy::Union::new_weighted(
        items
            .into_iter()
            .filter_map(|(w, s)| s.map(|s| (w, s)))
            .collect(),
    )
    .boxed()
}

/// A computation expression's body over the expressions `expr` draws, with
/// what context `K` takes.
fn comp<V: Version, K: Context>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<Comp<V, K>> {
    let e = expr.clone();
    let bang = K::Bang::WITNESS;
    let simple = gated(vec![
        (3, Some(stmt_expr(e.clone()).prop_map(Stmt::Expr).boxed())),
        (
            1,
            bang.map(|gate| {
                e.clone()
                    .prop_map(move |expr| Stmt::DoBang { gate, expr })
                    .boxed()
            }),
        ),
        (
            1,
            bang.map(|gate| {
                e.clone()
                    .prop_map(move |expr| Stmt::Return { gate, expr })
                    .boxed()
            }),
        ),
        (
            1,
            bang.map(|gate| {
                e.clone()
                    .prop_map(move |expr| Stmt::ReturnFrom { gate, expr })
                    .boxed()
            }),
        ),
        (1, Some(e.clone().prop_map(Stmt::Yield).boxed())),
        (1, Some(e.clone().prop_map(Stmt::YieldFrom).boxed())),
    ]);
    simple
        .clone()
        .prop_map(Comp::stmt)
        .prop_recursive(3, 12, 3, move |inner| {
            let e = expr.clone();
            let c = inner.clone().prop_map(Box::new);
            let stmt = gated(vec![
                (4, Some(simple.clone())),
                (
                    1,
                    Some(
                        (e.clone(), c.clone(), prop::option::of(c.clone()))
                            .prop_map(|(cond, then_branch, else_branch)| Stmt::IfThenElse {
                                cond,
                                then_branch,
                                else_branch,
                            })
                            .boxed(),
                    ),
                ),
                (
                    1,
                    Some(
                        (e.clone(), comp_clauses(e.clone(), inner.clone()))
                            .prop_map(|(scrutinee, clauses)| Stmt::Match { scrutinee, clauses })
                            .boxed(),
                    ),
                ),
                (
                    1,
                    bang.map(|gate| {
                        (e.clone(), comp_clauses(e.clone(), inner.clone()))
                            .prop_map(move |(scrutinee, clauses)| Stmt::MatchBang {
                                gate,
                                scrutinee,
                                clauses,
                            })
                            .boxed()
                    }),
                ),
                (
                    1,
                    Some(
                        (e.clone(), c.clone())
                            .prop_map(|(cond, body)| Stmt::While { cond, body })
                            .boxed(),
                    ),
                ),
                (
                    1,
                    V::WhileBang::WITNESS.zip(bang).map(|(gate, bang)| {
                        (e.clone(), c.clone())
                            .prop_map(move |(cond, body)| Stmt::WhileBang {
                                gate,
                                bang,
                                cond,
                                body,
                            })
                            .boxed()
                    }),
                ),
                (
                    1,
                    Some(
                        (
                            ident(),
                            e.clone(),
                            prop_oneof![Just(ForDirection::To), Just(ForDirection::Downto)],
                            e.clone(),
                            c.clone(),
                        )
                            .prop_map(|(var, from, direction, to, body)| Stmt::For {
                                var,
                                from,
                                direction,
                                to,
                                body,
                            })
                            .boxed(),
                    ),
                ),
                (
                    1,
                    Some(
                        (linear_pat(), for_source(e.clone()), c.clone())
                            .prop_map(|(pat, source, body)| Stmt::ForEach { pat, source, body })
                            .boxed(),
                    ),
                ),
                (
                    1,
                    K::TryWith::<V>::WITNESS.map(|gate| {
                        (c.clone(), comp_clauses(e.clone(), inner.clone()))
                            .prop_map(move |(body, clauses)| Stmt::TryWith {
                                gate,
                                body,
                                clauses,
                            })
                            .boxed()
                    }),
                ),
                (
                    1,
                    Some(
                        (c.clone(), e.clone())
                            .prop_map(|(body, finally)| Stmt::TryFinally { body, finally })
                            .boxed(),
                    ),
                ),
            ]);
            let ands = match V::AndBang::WITNESS {
                Some(gate) => prop::collection::vec(
                    (pat(), e.clone()).prop_map(move |(pat, value)| AndBang { gate, pat, value }),
                    0..=2,
                )
                .boxed(),
                None => Just(Vec::new()).boxed(),
            };
            let item = gated(vec![
                (4, Some(stmt.clone().prop_map(CompItem::Stmt).boxed())),
                (
                    1,
                    Some(local_bindings(e.clone()).prop_map(CompItem::Let).boxed()),
                ),
                (
                    1,
                    Some(
                        (use_name(), e.clone())
                            .prop_map(|(name, value)| {
                                CompItem::Use(UseBinding {
                                    doc: None,
                                    name,
                                    value,
                                })
                            })
                            .boxed(),
                    ),
                ),
                (
                    1,
                    bang.map(|gate| {
                        (pat(), e.clone(), ands)
                            .prop_filter_map(
                                "a let! the tree refuses",
                                move |(pat, value, ands)| {
                                    LetBang::new(gate, pat, value, ands)
                                        .ok()
                                        .map(CompItem::LetBang)
                                },
                            )
                            .boxed()
                    }),
                ),
                (
                    1,
                    bang.map(|gate| {
                        (use_name(), e.clone())
                            .prop_map(move |(name, value)| {
                                CompItem::UseBang(UseBang { gate, name, value })
                            })
                            .boxed()
                    }),
                ),
            ]);
            (prop::collection::vec(item, 0..=3), stmt).prop_map(|(init, last)| Comp { init, last })
        })
        .boxed()
}

pub fn expr<V: Version>() -> BoxedStrategy<Expr<V>> {
    let mut leaves: Vec<(u32, BoxedStrategy<Expr<V>>)> = vec![
        (3, constant().prop_map(Expr::Const).boxed()),
        (1, Just(Expr::Null).boxed()),
        (4, value_ref().prop_map(Expr::Name).boxed()),
        (1, operator().prop_map(Expr::OpValue).boxed()),
    ];
    if let Some(gate) = V::AccessorFunctionShorthand::WITNESS {
        leaves.push((
            1,
            long_ident()
                .prop_map(move |path| Expr::DotLambda { gate, path })
                .boxed(),
        ));
    }
    let leaf = proptest::strategy::Union::new_weighted(leaves);
    leaf.prop_recursive(4, 24, 3, |inner| {
        let b = inner.clone().prop_map(Box::new);
        prop_oneof![
            (b.clone(), b.clone()).prop_map(|(func, arg)| Expr::App { func, arg }),
            // `App` and `MethodApp` meet at an argument that is `()` or a
            // tuple, and a recursive draw rarely lands on one.
            b.clone().prop_map(|func| Expr::App {
                func,
                arg: Box::new(Expr::Const(Const::Unit)),
            }),
            (b.clone(), prop::collection::vec(inner.clone(), 2..=3)).prop_map(|(func, es)| {
                Expr::App {
                    func,
                    arg: Box::new(Expr::Tuple(Vec2::from_vec(es).expect("two"))),
                }
            }),
            (b.clone(), args(inner.clone()))
                .prop_map(|(func, args)| Expr::MethodApp { func, args }),
            (prefix_operator(), b.clone()).prop_map(|(op, arg)| Expr::Prefix { op, arg }),
            (infix_operator(), b.clone(), b.clone()).prop_map(|(op, lhs, rhs)| Expr::Infix {
                op,
                lhs,
                rhs
            }),
            prop::collection::vec(inner.clone(), 2..=3)
                .prop_map(|es| Expr::Tuple(Vec2::from_vec(es).expect("two"))),
            prop::option::weighted(0.8, list_body(inner.clone()).prop_map(Box::new))
                .prop_map(Expr::List),
            prop::option::weighted(0.8, list_body(inner.clone()).prop_map(Box::new))
                .prop_map(Expr::Array),
            (
                prop::option::weighted(0.3, b.clone()),
                prop::collection::vec((long_ident(), inner.clone()), 1..=2),
            )
                .prop_map(|(copy, fields)| Expr::Record {
                    copy,
                    fields: Vec1::from_vec(fields).expect("non-empty"),
                }),
            (b.clone(), ident()).prop_map(|(expr, field)| Expr::FieldGet { expr, field }),
            (b.clone(), b.clone()).prop_map(|(expr, index)| Expr::Index { expr, index }),
            (
                b.clone(),
                prop::option::of(b.clone()),
                prop::option::of(b.clone())
            )
                .prop_map(|(expr, from, to)| Expr::Slice { expr, from, to }),
            interface_impl(inner.clone()).prop_map(|object| Expr::Object(Box::new(object))),
            (
                entity_ref(),
                prop::collection::vec(ty(), 0..=2),
                constructor_args(inner.clone())
            )
                .prop_map(|(name, args_of, args)| Expr::New {
                    ty: NamedType {
                        name,
                        args: args_of
                    },
                    args: Box::new(args)
                }),
            (
                prop_oneof![
                    value_ref().prop_map(TypeAppHead::Name),
                    (b.clone(), ident())
                        .prop_map(|(expr, name)| TypeAppHead::Member { expr, name }),
                ],
                prop::collection::vec(ty(), 1..=2),
                // A member of one, whose receiver has no parentheses.
                prop::option::weighted(0.3, ident()),
            )
                .prop_map(|(head, args, member)| {
                    let applied = Expr::TypeApp {
                        head,
                        args: Vec1::from_vec(args).expect("non-empty"),
                    };
                    match member {
                        Some(field) => Expr::FieldGet {
                            expr: Box::new(applied),
                            field,
                        },
                        None => applied,
                    }
                }),
            (value_ref(), b.clone()).prop_map(|(target, value)| Expr::Set { target, value }),
            (params(2), b.clone()).prop_map(|(params, body)| Expr::Lambda { params, body }),
            clauses(inner.clone()).prop_map(Expr::Function),
            (b.clone(), clauses(inner.clone()))
                .prop_map(|(scrutinee, clauses)| Expr::Match { scrutinee, clauses }),
            (b.clone(), b.clone(), prop::option::of(b.clone())).prop_map(
                |(cond, then_branch, else_branch)| Expr::IfThenElse {
                    cond,
                    then_branch,
                    else_branch,
                }
            ),
            (local_bindings(inner.clone()), b.clone())
                .prop_map(|(bindings, body)| Expr::LetIn { bindings, body }),
            (b.clone(), b.clone()).prop_map(|(x, y)| Expr::Sequential(x, y)),
            (b.clone(), ty()).prop_map(|(expr, ty)| Expr::Typed { expr, ty }),
            (b.clone(), ty()).prop_map(|(expr, ty)| Expr::TypeTest { expr, ty }),
            (b.clone(), ty()).prop_map(|(expr, ty)| Expr::Upcast { expr, ty }),
            (b.clone(), ty()).prop_map(|(expr, ty)| Expr::Downcast { expr, ty }),
            (b.clone(), b.clone()).prop_map(|(head, tail)| Expr::Cons { head, tail }),
            (b.clone(), clauses(inner.clone()))
                .prop_map(|(body, clauses)| Expr::TryWith { body, clauses }),
            (b.clone(), b.clone()).prop_map(|(body, finally)| Expr::TryFinally { body, finally }),
            (b.clone(), b.clone()).prop_map(|(cond, body)| Expr::While { cond, body }),
            (
                ident(),
                b.clone(),
                prop_oneof![Just(ForDirection::To), Just(ForDirection::Downto)],
                b.clone(),
                b.clone(),
            )
                .prop_map(|(var, from, direction, to, body)| Expr::For {
                    var,
                    from,
                    direction,
                    to,
                    body,
                }),
            (
                linear_pat(),
                for_source(inner.clone()).prop_map(Box::new),
                b.clone()
            )
                .prop_map(|(pat, source, body)| Expr::ForEach { pat, source, body }),
            (
                prop_oneof![
                    3 => value_ref().prop_map(Expr::Name),
                    1 => inner.clone(),
                ]
                .prop_map(Box::new),
                comp(inner.clone()).prop_map(Box::new),
            )
                .prop_map(|(builder, body)| Expr::Computation { builder, body }),
            b.clone().prop_map(Expr::Lazy),
            b.clone().prop_map(Expr::Assert),
            b.prop_map(Expr::Do),
        ]
    })
    .boxed()
}

fn union_fields() -> BoxedStrategy<Vec<UnionField>> {
    prop::collection::vec(
        (prop::option::of(ident()), ty()).prop_map(|(name, ty)| UnionField {
            doc: None,
            name,
            ty,
        }),
        0..=2,
    )
    .boxed()
}

fn union_case() -> BoxedStrategy<UnionCase> {
    (case_ident(), union_fields())
        .prop_filter_map("F# refuses the case", |(name, fields)| {
            UnionCase::new(UnionCaseName::new(name).ok()?, fields).ok()
        })
        .boxed()
}

fn exception() -> BoxedStrategy<ExceptionDefn> {
    (case_ident(), union_fields())
        .prop_filter_map("F# refuses the exception", |(name, fields)| {
            ExceptionDefn::new(ExceptionName::new(name).ok()?, fields).ok()
        })
        .boxed()
}

/// `decls` as a module's body, recursive if `is_rec` and F# admits them as a
/// recursive group.
fn module_body<V: Version>() -> impl Fn((bool, ModuleDecls<V>)) -> Option<ModuleBody<V>> {
    |(is_rec, decls)| {
        if is_rec {
            RecDecls::new(decls).ok().map(ModuleBody::Rec)
        } else {
            Some(ModuleBody::NonRec(decls))
        }
    }
}

/// Up to three groups of parameters the tree admits together, a property's
/// none among them.
fn member_params<V: Version>() -> BoxedStrategy<MemberParams<V>> {
    let group = prop_oneof![
        1 => Just(ParamGroup::Unit),
        3 => prop::collection::vec(pat(), 1..=3)
            .prop_map(|args| ParamGroup::Args(Vec1::from_vec(args).expect("non-empty"))),
    ];
    prop::collection::vec(group, 0..=3)
        .prop_filter_map("parameters the tree refuses", |groups| {
            MemberParams::new(groups).ok()
        })
        .boxed()
}

/// What a definition holds after its fields or cases.
fn type_members<V: Version>() -> BoxedStrategy<Vec<TypeMember<V>>> {
    let one = prop_oneof![
        2 => member().prop_map(TypeMember::Member),
        1 => interface_impl(expr()).prop_map(TypeMember::Interface),
    ];
    prop_oneof![
        1 => Just(Vec::new()),
        1 => prop::collection::vec(one, 1..=3),
    ]
    .boxed()
}

fn interface_impl<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<InterfaceImpl<V>> {
    (
        entity_ref(),
        prop::collection::vec(ty(), 0..=2),
        prop::collection::vec(instance_member(expr), 0..=2),
    )
        .prop_map(|(name, args, members)| InterfaceImpl {
            interface: NamedType { name, args },
            members,
        })
        .boxed()
}

fn member<V: Version>() -> BoxedStrategy<Member<V>> {
    prop_oneof![
        member_defn(expr()).prop_map(Member::Static),
        instance_member(expr()).prop_map(Member::Instance),
    ]
    .boxed()
}

fn instance_member<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<InstanceMember<V>> {
    let mut self_ids = vec![ident().prop_map(SelfId::Name).boxed()];
    if let Some(gate) = V::SingleUnderscorePattern::WITNESS {
        self_ids.push(Just(SelfId::Underscore(gate)).boxed());
    }
    (proptest::strategy::Union::new(self_ids), member_defn(expr))
        .prop_map(|(self_id, member)| InstanceMember { self_id, member })
        .boxed()
}

fn member_defn<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<MemberDefn<V>> {
    (
        attributes(expr.clone()),
        ident(),
        prop_oneof![
            3 => (member_params(), prop::option::of(ty()), expr.clone()).prop_map(
                |(params, return_type, expr)| MemberBody::Expr {
                    params,
                    return_type,
                    expr,
                }
            ),
            1 => accessors(expr).prop_map(|a| MemberBody::Accessors(Box::new(a))),
        ],
    )
        .prop_map(|(attributes, name, body)| MemberDefn {
            doc: None,
            attributes,
            name,
            body,
        })
        .boxed()
}

fn accessors<V: Version>(expr: BoxedStrategy<Expr<V>>) -> BoxedStrategy<Accessors<V>> {
    let index = || prop::collection::vec(pat(), 0..=3);
    let get = (index(), prop::option::of(ty()), expr.clone()).prop_filter_map(
        "an index the tree refuses",
        |(index, return_type, body)| {
            Some(Getter {
                index: GetterIndex::new(index).ok()?,
                return_type,
                body,
            })
        },
    );
    let set = (index(), pat(), prop::option::of(ty()), expr).prop_filter_map(
        "parameters the tree refuses",
        |(index, value, return_type, body)| {
            Some(Setter {
                params: SetterParams::new(index, value).ok()?,
                return_type,
                body,
            })
        },
    );
    let (get, set) = (get.boxed(), set.boxed());
    prop_oneof![
        get.clone().prop_map(Accessors::Get),
        set.clone().prop_map(Accessors::Set),
        (get, set).prop_map(|(get, set)| Accessors::GetSet { get, set }),
    ]
    .boxed()
}

fn type_extension<V: Version>() -> BoxedStrategy<TypeExtension<V>> {
    (
        entity_ref(),
        prop::collection::vec(typar(), 0..=2),
        prop::collection::vec(member(), 1..=2),
    )
        .prop_filter_map("a type parameter twice", |(name, typars, members)| {
            let members = Vec1::from_vec(members).expect("non-empty");
            TypeExtension::new(name, typars, members).ok()
        })
        .boxed()
}

/// What a slot declares: a method of up to three groups of up to three parameters, or a
/// property whose index has up to three.
fn slot_signature<V: Version>() -> BoxedStrategy<SlotSignature<V>> {
    fn param<V: Version>(may_be_optional: bool) -> BoxedStrategy<SlotParam<V>> {
        let label = (attributes(expr()), any::<bool>(), ident());
        let label = label.prop_map(move |(attributes, is_optional, name)| ParamLabel {
            attributes,
            is_optional: is_optional && may_be_optional,
            name,
        });
        (prop::option::of(label), ty())
            .prop_map(|(label, ty)| SlotParam { label, ty })
            .boxed()
    }
    let params = (1..=3usize).prop_flat_map(|groups| {
        // F# refuses an optional one in a slot of several groups.
        let group = prop::collection::vec(param(groups == 1), 1..=3);
        prop::collection::vec(group, groups).prop_filter_map("a parameter's name twice", |groups| {
            let groups = groups
                .into_iter()
                .map(Vec1::from_vec)
                .collect::<Option<_>>();
            SlotParams::new(Vec1::from_vec(groups?)?).ok()
        })
    });
    let index = prop::collection::vec(param(true), 0..=3)
        .prop_filter_map("a parameter's name twice", |params| {
            SlotIndex::new(params).ok()
        });
    prop_oneof![
        (params, ty()).prop_map(|(params, return_type)| SlotSignature::Method {
            params,
            return_type,
        }),
        (index, slot_accessors(), ty()).prop_map(|(index, accessors, ty)| {
            SlotSignature::Property {
                index,
                accessors,
                ty,
            }
        }),
    ]
    .boxed()
}

pub fn slot_accessors() -> impl Strategy<Value = SlotAccessors> {
    prop_oneof![
        Just(SlotAccessors::Get),
        Just(SlotAccessors::Set),
        Just(SlotAccessors::GetSet),
    ]
}

fn abstract_slot<V: Version>() -> BoxedStrategy<AbstractSlot<V>> {
    (attributes(expr()), ident(), slot_signature())
        .prop_map(|(attributes, name, signature)| AbstractSlot {
            doc: None,
            attributes,
            name,
            signature,
        })
        .boxed()
}

fn type_defn<V: Version>() -> BoxedStrategy<TypeDefn<V>> {
    let repr = prop_oneof![
        ty().prop_map(TypeRepr::Abbrev),
        (
            prop::collection::vec(
                (attributes(expr()), any::<bool>(), ident(), ty()).prop_map(
                    |(attributes, is_mutable, name, ty)| RecordField {
                        doc: None,
                        attributes,
                        is_mutable,
                        name,
                        ty,
                    },
                ),
                1..=3,
            ),
            type_members(),
        )
            .prop_map(|(fields, members)| TypeRepr::Record {
                fields: Vec1::from_vec(fields).expect("non-empty"),
                members,
            }),
        (prop::collection::vec(union_case(), 1..=3), type_members()).prop_map(
            |(cases, members)| {
                TypeRepr::Union {
                    cases: Vec1::from_vec(cases).expect("non-empty"),
                    members,
                }
            }
        ),
        prop::collection::vec(abstract_slot(), 1..=3)
            .prop_map(|slots| TypeRepr::Slots(Vec1::from_vec(slots).expect("non-empty"))),
    ];
    (
        attributes(expr()),
        access(),
        entity_name(),
        prop::collection::vec(typar(), 0..=2),
        repr,
    )
        .prop_filter_map(
            "F# refuses the definition",
            |(attributes, access, name, typars, repr)| {
                TypeDefn::new(attributes, access, name, typars, repr).ok()
            },
        )
        .boxed()
}

fn decls<V: Version>() -> BoxedStrategy<ModuleDecls<V>> {
    let leaf = prop_oneof![
        4 => let_bindings(expr())
            .prop_filter_map("F# refuses the group in a module", |b| {
                ModuleBindings::new(b).ok().map(ModuleDecl::Let)
            }),
        2 => expr().prop_map(ModuleDecl::Expr),
        1 => entity_ref().prop_map(ModuleDecl::Open),
        1 => (ident(), entity_ref())
            .prop_map(|(name, target)| ModuleDecl::ModuleAbbrev { name, target }),
        2 => prop::collection::vec(type_defn(), 1..=2)
            .prop_map(|ds| ModuleDecl::Types(Vec1::from_vec(ds).expect("non-empty"))),
        1 => type_extension().prop_map(ModuleDecl::Extension),
        1 => exception().prop_map(ModuleDecl::Exception),
    ];
    let decl = leaf.prop_recursive(2, 8, 3, |inner| {
        (
            attributes(expr()),
            access(),
            entity_name(),
            (any::<bool>(), declaration_list(inner))
                .prop_filter_map("F# refuses the recursive group", module_body()),
        )
            .prop_map(|(attributes, access, name, body)| {
                ModuleDecl::NestedModule(NestedModule {
                    doc: None,
                    attributes,
                    access,
                    name,
                    body,
                })
            })
    });
    declaration_list(decl)
}

/// Up to three of `decl`, as one list F# admits.
fn declaration_list<V: Version>(
    decl: impl Strategy<Value = ModuleDecl<V>> + 'static,
) -> BoxedStrategy<ModuleDecls<V>> {
    prop::collection::vec(decl, 0..=3)
        .prop_filter_map("F# refuses the list", |ds| ModuleDecls::new(ds).ok())
        .boxed()
}

fn nowarn() -> impl Strategy<Value = NoWarn> {
    let number = prop_oneof![Just(44), Just(25), 0..=65_535u32, Just(i32::MAX as u32)];
    let number = number.prop_map(|n| WarningNumber::new(n).expect("an `int`"));
    prop_oneof![
        2 => Just(NoWarn::none()),
        1 => prop::collection::vec(number, 1..=3)
            .prop_filter_map("a warning twice", |numbers| NoWarn::new(numbers).ok()),
    ]
}

pub fn impl_file<V: Version>() -> BoxedStrategy<ImplFile<V>> {
    (nowarn(), file_contents())
        .prop_map(|(nowarn, contents)| ImplFile { nowarn, contents })
        .boxed()
}

fn file_contents<V: Version>() -> BoxedStrategy<FileContents<V>> {
    prop_oneof![
        decls().prop_map(FileContents::AnonModule),
        (
            attributes(expr()),
            access(),
            entity_path(),
            (any::<bool>(), decls())
                .prop_filter_map("F# refuses the recursive group", module_body()),
        )
            .prop_map(|(attributes, access, name, body)| {
                FileContents::NamedModule(NamedModule {
                    doc: None,
                    attributes,
                    access,
                    name,
                    body,
                })
            }),
        namespace_sections().prop_filter_map("F# refuses the sections", |sections| {
            Sections::new(sections).ok().map(FileContents::Namespaces)
        }),
    ]
    .boxed()
}

/// One or two `namespace` sections, each one F# admits alone. As one file's
/// they may clash ([`Sections::new`]).
pub fn namespace_sections<V: Version>() -> BoxedStrategy<Vec1<Namespace<V>>> {
    prop::collection::vec(
        (
            prop_oneof![
                1 => Just(NamespaceName::Global),
                3 => entity_path().prop_map(NamespaceName::Named),
            ],
            (any::<bool>(), decls())
                .prop_filter_map("F# refuses the recursive group", module_body()),
        )
            .prop_filter_map("a namespace holding a value", |(name, body)| {
                Namespace::new(name, body).ok()
            }),
        1..=2,
    )
    .prop_map(|sections| Vec1::from_vec(sections).expect("non-empty"))
    .boxed()
}
