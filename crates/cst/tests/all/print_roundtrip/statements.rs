//! Every computation-expression statement nested in every body of every
//! statement, beside the generator's random ones, round-tripped and
//! type-checked at every version.
//!
//! Whether a statement's later parts (`else`, a `|` clause, `with`,
//! `finally`, `done`) and the next statement end the right construct depends
//! on what the body before them ends with: an `if` without `else` takes a
//! following `else` as its own, a `match` takes a following `|`. A random tree
//! rarely nests the one in the other, so this checks the pairs exhaustively:
//! each statement shape, as the whole of each body slot of each statement,
//! and as the last statement of that body, with a statement after the outer
//! one, with one led by a sign after it, and without, in each bracket a body
//! can be in (`builder { }`, `[ ]`, `[| |]`), with each statement and binding
//! the context and version allow.
//!
//! The table's names are [`super::check`]'s, so FCS's checker grades every
//! nesting too: a statement the types allow somewhere F#'s checker refuses it
//! (`return` in a list, a parenthesised `if` in a builder) fails here. The
//! statement led by a sign is a negative literal, whose type no leaf of the
//! checker's has, so the nestings before one ([`table_before_a_sign`]) are
//! graded apart: the checker must accept each in a builder, and in a list or
//! an array may refuse one for the literal's type and for nothing else.

use borzoi_print::names::{
    EntityRef, Ident, InfixOperator, LongIdent, Operator, PrefixOperator, ValueName, ValueRef,
};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AndBang, Args, Binding, BindingHead, Comp, CompClause, CompItem, Const, ConstructorArgs,
    Context, Expr, FileContents, Float64, ForDirection, ForSource, ImplFile, InBuilder,
    InCollection, InstanceMember, InterfaceImpl, LetBang, LetBindings, ListBody, ListComp,
    LocalBindings, MatchClause, MemberBody, MemberDefn, MemberParams, ModuleBindings, ModuleDecl,
    NamedType, Pat, Range, SelfId, Stmt, StmtExpr, Type, TypeAppHead, UseBang, UseBinding, UseName,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{
    Gate, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::{CheckFailure, check_failures, check_report};
use super::{linear_pat, parameters, round_trips};
use crate::common::par_map;

fn ident(s: &str) -> Ident {
    Ident::new(s).expect("an identifier")
}

fn name<V: Version>(s: &str) -> Expr<V> {
    Expr::Name(ValueRef::single(ident(s)))
}

fn var<V: Version>(s: &str) -> Pat<V> {
    Pat::Name(ValueRef::single(ident(s)))
}

fn last<V: Version, K: Context>(s: Stmt<V, K>) -> Comp<V, K> {
    Comp::stmt(s)
}

/// `item`, then `last`.
fn then<V: Version, K: Context>(item: CompItem<V, K>, last: Stmt<V, K>) -> Comp<V, K> {
    Comp {
        init: vec![item],
        last,
    }
}

/// A statement ending a body with a value: `return` in a builder, `yield` in
/// a list.
fn result<V: Version, K: Context>(leaf: &str) -> Stmt<V, K> {
    match K::Bang::WITNESS {
        Some(gate) => Stmt::Return {
            gate,
            expr: name(leaf),
        },
        None => Stmt::Yield(name(leaf)),
    }
}

fn clauses<V: Version, K: Context>(body: &Comp<V, K>) -> Vec1<CompClause<V, K>> {
    let clause = |p: &str| CompClause {
        pat: linear_pat(var(p)),
        guard: None,
        body: body.clone(),
    };
    Vec1::new(clause("p"), vec![clause("q")])
}

/// Each statement shape the context and version allow, with every body slot
/// holding `body`.
fn statements<V: Version, K: Context>(body: &Comp<V, K>) -> Vec<Stmt<V, K>> {
    let b = || Box::new(body.clone());
    let mut out = vec![
        Stmt::IfThenElse {
            cond: name("c"),
            then_branch: b(),
            else_branch: None,
        },
        Stmt::IfThenElse {
            cond: name("c"),
            then_branch: b(),
            else_branch: Some(b()),
        },
        Stmt::Match {
            scrutinee: name("e"),
            clauses: clauses(body),
        },
        Stmt::While {
            cond: name("c"),
            body: b(),
        },
        Stmt::For {
            var: ident("i"),
            from: name("a"),
            direction: ForDirection::To,
            to: name("b"),
            body: b(),
        },
        Stmt::ForEach {
            pat: linear_pat(var("x")),
            source: ForSource::Expr(name("xs")),
            body: b(),
        },
        Stmt::ForEach {
            pat: linear_pat(var("x")),
            source: ForSource::Range(Range {
                from: name("a"),
                step: Some(name("s")),
                to: name("b"),
            }),
            body: b(),
        },
        Stmt::TryFinally {
            body: b(),
            finally: name("f"),
        },
    ];
    if let Some(gate) = K::Bang::WITNESS {
        out.push(Stmt::MatchBang {
            gate,
            scrutinee: name("e"),
            clauses: clauses(body),
        });
        if let Some(while_bang) = V::WhileBang::WITNESS {
            out.push(Stmt::WhileBang {
                gate: while_bang,
                bang: gate,
                cond: name("c"),
                body: b(),
            });
        }
    }
    if let Some(gate) = K::TryWith::<V>::WITNESS {
        out.push(Stmt::TryWith {
            gate,
            body: b(),
            clauses: clauses(body),
        });
    }
    out
}

/// The statements with no body the context and version allow, one of each
/// kind.
fn simple<V: Version, K: Context>() -> Vec<Stmt<V, K>> {
    let mut out = vec![
        Stmt::Expr(StmtExpr::new(name("u")).expect("a name is an expression statement")),
        // A bare `do`, which in a list is a statement, not an element.
        Stmt::Expr(
            StmtExpr::new(Expr::Do(Box::new(name("u")))).expect("`do` is an expression statement"),
        ),
        Stmt::Yield(name("e")),
        Stmt::YieldFrom(name("xs")),
    ];
    // An `if` expression in parentheses, not the `if` statement, and
    // `( * )`, which F# reads as a parenthesised wildcard.
    let parenthesised = [
        Expr::IfThenElse {
            cond: Box::new(name("c")),
            then_branch: Box::new(name("u")),
            else_branch: Some(Box::new(name("u"))),
        },
        Expr::OpValue(Operator::new("*").expect("an operator")),
    ];
    for e in parenthesised {
        if let Ok(paren) = StmtExpr::new(e) {
            out.push(Stmt::Expr(paren));
        }
    }
    if let Some(gate) = K::Bang::WITNESS {
        out.push(Stmt::DoBang {
            gate,
            expr: name("u"),
        });
        out.push(Stmt::Return {
            gate,
            expr: name("e"),
        });
        out.push(Stmt::ReturnFrom {
            gate,
            expr: name("xs"),
        });
    }
    out
}

/// What a `use` or `use!` binds: `x`, and `_` where `G` has it.
fn use_names<G: Gate>() -> Vec<UseName<G>> {
    let mut out = vec![UseName::Named(ValueName::Ident(ident("x")))];
    if let Some(gate) = G::WITNESS {
        out.push(UseName::Discard(gate));
    }
    out
}

/// Each kind of local `let` group the types take: `binding`, then mutable,
/// an inline function, a recursive pair, and a pattern.
fn local_groups<V: Version>(binding: Binding<V>) -> Vec<LocalBindings<V>> {
    let with_head = |head: BindingHead<V>, is_inline: bool| {
        let body = name(if matches!(head, BindingHead::Pattern(_)) {
            "t"
        } else {
            "v"
        });
        super::binding(Vec::new(), is_inline, head, body)
    };
    let function = |f: &str| BindingHead::Function {
        access: None,
        name: ValueName::Ident(ident(f)),
        params: parameters(Vec1::new(var("p"), Vec::new())),
    };
    let groups = vec![
        LetBindings::NonRec(Box::new(binding)),
        LetBindings::NonRec(Box::new(with_head(
            BindingHead::Name {
                is_mutable: true,
                access: None,
                name: ValueName::Ident(ident("x")),
            },
            false,
        ))),
        LetBindings::NonRec(Box::new(with_head(function("g"), true))),
        LetBindings::Rec(Vec1::new(
            with_head(function("g"), false),
            vec![with_head(function("h"), false)],
        )),
        LetBindings::NonRec(Box::new(with_head(
            BindingHead::Pattern(linear_pat(Pat::Tuple(Vec2::new(
                var("x"),
                var("y"),
                Vec::new(),
            )))),
            false,
        ))),
    ];
    groups
        .into_iter()
        .map(|g| LocalBindings::new(g).expect("a local binding"))
        .collect()
}

/// Bodies worth nesting: each statement shape alone and followed by another,
/// over a body that yields and one that does not (which F# 4.6 can read as a
/// list literal's element), and each kind of binding over a statement.
fn bodies<V: Version, K: Context>() -> Vec<Comp<V, K>> {
    let r = || result::<V, K>("r");
    let u = || Stmt::Expr(StmtExpr::new(name("u")).expect("a name is an expression statement"));
    let mut shapes = simple::<V, K>();
    shapes.extend(statements(&last(r())));
    shapes.extend(statements(&last(u())));
    let mut out = Vec::new();
    for s in shapes {
        out.push(then(CompItem::Stmt(s.clone()), r()));
        out.push(last(s));
    }
    let x = super::binding(
        Vec::new(),
        false,
        BindingHead::Name {
            is_mutable: false,
            access: None,
            name: ValueName::Ident(ident("x")),
        },
        name("v"),
    );
    for group in local_groups(x) {
        out.push(then(CompItem::Let(group), r()));
    }
    for name in use_names() {
        let value = self::name("v");
        out.push(then(
            CompItem::Use(UseBinding {
                doc: None,
                name,
                value,
            }),
            r(),
        ));
    }
    if let Some(gate) = K::Bang::WITNESS {
        let mut ands = vec![Vec::new()];
        if let Some(and) = V::AndBang::WITNESS {
            ands.push(vec![AndBang {
                gate: and,
                pat: var("y"),
                value: name("v"),
            }]);
        }
        for ands in ands {
            let bang = LetBang::new(gate, var("x"), name("v"), ands).expect("names bound once");
            out.push(then(CompItem::LetBang(bang), r()));
        }
        for name in use_names() {
            let value = self::name("v");
            out.push(then(CompItem::UseBang(UseBang { gate, name, value }), r()));
        }
    }
    out
}

/// Each statement shape over each body, with a statement after it and
/// without.
fn nestings<V: Version, K: Context>() -> Vec<Comp<V, K>> {
    let mut out = Vec::new();
    for body in bodies::<V, K>() {
        for outer in statements(&body) {
            out.push(then(CompItem::Stmt(outer.clone()), result("z")));
            out.push(last(outer));
        }
    }
    out
}

/// Each statement shape over each body, with a statement after it that the
/// printer leads with a sign: a negative literal. F# reads a sign glued to
/// its operand as starting a statement wherever the line is, where an infix
/// operator left of a body by no more than its length and one continues the
/// body's last expression.
fn nestings_before_a_sign<V: Version, K: Context>() -> Vec<Comp<V, K>> {
    let signed = || {
        Stmt::Expr(
            StmtExpr::new(Expr::Const(Const::Double(Float64::new(-1.0))))
                .expect("a constant is an expression statement"),
        )
    };
    let mut out = Vec::new();
    for body in bodies::<V, K>() {
        for outer in statements(&body) {
            out.push(then(CompItem::Stmt(outer), signed()));
        }
    }
    out
}

/// `let x () = e`: a function, so a body that never yields, whose element
/// type is generic, is not a value the checker must generalise.
fn file<V: Version>(e: Expr<V>) -> ImplFile<V> {
    ImplFile::from(FileContents::AnonModule(super::one_list(vec![
        ModuleDecl::Let(
            ModuleBindings::new(LetBindings::NonRec(Box::new(super::binding(
                Vec::new(),
                false,
                BindingHead::Function {
                    access: None,
                    name: ValueName::Ident(ident("x")),
                    params: parameters(Vec1::new(Pat::Const(Const::Unit), Vec::new())),
                },
                e,
            ))))
            .expect("a module's group"),
        ),
    ])))
}

/// The table's files at `V`: each nesting in `builder { }`, `[ ]` and
/// `[| |]`, and the ranges a list can be.
fn table<V: Version>() -> Vec<ImplFile<V>> {
    let mut files = Vec::new();
    for body in nestings::<V, InBuilder>() {
        files.push(file(Expr::Computation {
            builder: Box::new(name("builder")),
            body: Box::new(body),
        }));
    }
    let mut lists: Vec<ListBody<V>> = nestings::<V, InCollection>()
        .into_iter()
        .filter_map(|c| ListComp::new(c).ok())
        .map(ListBody::Comp)
        .collect();
    for step in [None, Some(name("s"))] {
        lists.push(ListBody::Range(Range {
            from: name("a"),
            step,
            to: name("b"),
        }));
    }
    // A literal's elements, one and several, which F# 4.6 takes in
    // parentheses whatever they are.
    let paren_if = Expr::IfThenElse {
        cond: Box::new(name("c")),
        then_branch: Box::new(name("e")),
        else_branch: Some(Box::new(name("e"))),
    };
    for elements in [
        Vec1::new(name("e"), Vec::new()),
        Vec1::new(Expr::Do(Box::new(name("u"))), Vec::new()),
        Vec1::new(paren_if, vec![name("e"), name("r")]),
    ] {
        lists.push(ListBody::Elements(elements));
    }
    for body in lists {
        files.push(file(Expr::List(Some(Box::new(body.clone())))));
        files.push(file(Expr::Array(Some(Box::new(body)))));
    }
    files
}

/// Each of [`nestings_before_a_sign`] at `V` in `builder { }`.
fn builders_before_a_sign<V: Version>() -> Vec<ImplFile<V>> {
    nestings_before_a_sign::<V, InBuilder>()
        .into_iter()
        .map(|body| {
            file(Expr::Computation {
                builder: Box::new(name("builder")),
                body: Box::new(body),
            })
        })
        .collect()
}

/// Each of [`nestings_before_a_sign`] the types take at `V`, in `[ ]` and
/// `[| |]`.
fn collections_before_a_sign<V: Version>() -> Vec<ImplFile<V>> {
    let mut files = Vec::new();
    let lists = nestings_before_a_sign::<V, InCollection>()
        .into_iter()
        .filter_map(|c| ListComp::new(c).ok())
        .map(ListBody::Comp);
    for body in lists {
        files.push(file(Expr::List(Some(Box::new(body.clone())))));
        files.push(file(Expr::Array(Some(Box::new(body)))));
    }
    files
}

/// Each of [`nestings_before_a_sign`] at `V`, in `builder { }`, `[ ]` and
/// `[| |]`.
fn table_before_a_sign<V: Version>() -> Vec<ImplFile<V>> {
    let mut files = builders_before_a_sign::<V>();
    files.extend(collections_before_a_sign::<V>());
    files
}

/// Whether F# reads `comp` as a literal's elements whatever the version:
/// every statement an expression other than a bare `do`, and no binding.
fn is_elements<V: Version>(comp: &Comp<V, InCollection>) -> bool {
    let element =
        |s: &Stmt<V, InCollection>| matches!(s, Stmt::Expr(e) if !matches!(e.expr(), Expr::Do(_)));
    comp.init
        .iter()
        .all(|item| matches!(item, CompItem::Stmt(s) if element(s)))
        && element(&comp.last)
}

/// The table's comprehensions that [`ListComp::new`] refuses at `V` for any
/// reason but being a literal's elements, printed unchecked: F#'s checker
/// must reject each.
fn refused_lists<V: Version>() -> Vec<ImplFile<V>> {
    nestings::<V, InCollection>()
        .into_iter()
        .filter(|c| ListComp::new(c.clone()).is_err() && !is_elements(c))
        .map(|c| {
            file(Expr::List(Some(Box::new(ListBody::Comp(
                ListComp::unchecked(c),
            )))))
        })
        .collect()
}

/// What FCS's checker at `V` rejects in the table, and what it accepts of
/// what the table's types refuse, if anything.
fn statement_check_failures<V: Version>() -> Option<String> {
    let files = table::<V>();
    let failures = check_failures(&files, V::LANGUAGE);
    let refused = refused_lists::<V>();
    let rejected = check_failures(&refused, V::LANGUAGE).len();
    let mut report = Vec::new();
    if !failures.is_empty() {
        report.push(format!(
            "FCS's checker at {} rejects {} of {} nestings:\n\n{}",
            V::LANGUAGE,
            failures.len(),
            files.len(),
            check_report(&failures)
        ));
    }
    if rejected != refused.len() {
        let accepted: Vec<String> = refused
            .iter()
            .filter(|f| check_failures(std::slice::from_ref(*f), V::LANGUAGE).is_empty())
            .take(5)
            .map(print_impl_file)
            .collect();
        report.push(format!(
            "FCS's checker at {} accepts {} of the {} list bodies the types refuse, such as:\n{}",
            V::LANGUAGE,
            refused.len() - rejected,
            refused.len(),
            accepted.join("\n")
        ));
    }
    (!report.is_empty()).then(|| report.join("\n\n"))
}

#[test]
fn every_statement_checks_at_every_version() {
    // F# 4.6 refuses a list body of expressions and yield-free `if`s, so the
    // check that F# refuses what the types refuse has cases there.
    assert!(!refused_lists::<V4_6>().is_empty());
    let failures: Vec<String> = [
        statement_check_failures::<V4_6>(),
        statement_check_failures::<V4_7>(),
        statement_check_failures::<V5_0>(),
        statement_check_failures::<V6_0>(),
        statement_check_failures::<V7_0>(),
        statement_check_failures::<V8_0>(),
        statement_check_failures::<V9_0>(),
        statement_check_failures::<V10_0>(),
        statement_check_failures::<V11_0>(),
        statement_check_failures::<Preview>(),
    ]
    .into_iter()
    .flatten()
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// What FCS's checker at `V` makes of [`table_before_a_sign`] that is not as
/// stated. In a builder it must reject nothing. In a list or an array the
/// literal is an element where the body yields implicitly, and the checker's
/// other leaves are `obj`, so it rejects `for_the_type` of the files, each
/// with FS0001 naming `float` and nothing else.
fn before_a_sign_check_failures<V: Version>(for_the_type: usize) -> Option<String> {
    let builders = builders_before_a_sign::<V>();
    let in_builders = check_failures(&builders, V::LANGUAGE);
    let collections = collections_before_a_sign::<V>();
    let (typed, otherwise): (Vec<CheckFailure>, Vec<CheckFailure>) =
        check_failures(&collections, V::LANGUAGE)
            .into_iter()
            .partition(|(_, errors)| {
                errors
                    .iter()
                    .all(|(code, message)| *code == 1 && message.contains("float"))
            });
    let mut report = Vec::new();
    for (what, failures, of) in [
        ("builders", in_builders, builders.len()),
        ("lists and arrays", otherwise, collections.len()),
    ] {
        if !failures.is_empty() {
            report.push(format!(
                "FCS's checker at {} rejects {} of {of} {what} before a sign, not for the literal's type:\n\n{}",
                V::LANGUAGE,
                failures.len(),
                check_report(&failures)
            ));
        }
    }
    if typed.len() != for_the_type {
        report.push(format!(
            "FCS's checker at {} rejects {} of {} lists and arrays before a sign for the literal's type, not {for_the_type}:\n\n{}",
            V::LANGUAGE,
            typed.len(),
            collections.len(),
            check_report(&typed)
        ));
    }
    (!report.is_empty()).then(|| report.join("\n\n"))
}

/// Each version's count is of the lists and arrays FCS's checker refuses for
/// the literal's type, as measured.
#[test]
fn every_statement_before_a_sign_checks_but_for_the_literals_type() {
    let failures: Vec<String> = [
        before_a_sign_check_failures::<V4_6>(0),
        before_a_sign_check_failures::<V4_7>(32),
        before_a_sign_check_failures::<V5_0>(32),
        before_a_sign_check_failures::<V6_0>(16),
        before_a_sign_check_failures::<V7_0>(16),
        before_a_sign_check_failures::<V8_0>(18),
        before_a_sign_check_failures::<V9_0>(18),
        before_a_sign_check_failures::<V10_0>(18),
        before_a_sign_check_failures::<V11_0>(18),
        before_a_sign_check_failures::<Preview>(18),
    ]
    .into_iter()
    .flatten()
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

fn every_statement_nests<V: Version>() {
    let mut files = table::<V>();
    assert!(files.len() > 1000, "only {} files", files.len());
    files.extend(table_before_a_sign::<V>());
    let failures: Vec<String> = par_map(files.len(), |i| round_trips(&files[i]).err())
        .into_iter()
        .flatten()
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} nestings do not round-trip:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n\n")
    );
}

#[test]
fn every_statement_nests_in_every_body() {
    every_statement_nests::<Preview>();
}

/// [`table_before_a_sign`] holds the shape #1590's generated file shrinks
/// to: a builder's `if` whose `else` body is an `if` with an `else`, which
/// the printer indents by two columns, before a negative literal in the
/// builder's column.
#[test]
fn the_table_holds_an_else_body_before_a_sign() {
    let text = concat!(
        "let x () =\n",
        "  (builder {\n",
        "     if (c) then\n",
        "       if (c) then return (r)\n",
        "       else return (r)\n",
        "     else\n",
        "       if (c) then return (r)\n",
        "       else return (r)\n",
        "     -1.0 })",
    );
    let holders = table_before_a_sign::<V11_0>()
        .iter()
        .filter(|file| print_impl_file(file).trim_end() == text)
        .count();
    assert_eq!(holders, 1, "the files printed as {text:?}");
}

#[test]
fn every_statement_nests_in_every_body_at_the_oldest_version() {
    every_statement_nests::<V4_6>();
}

/// [`FORMS`], the name of each [`Expr`] variant, and [`form`], which of them an
/// expression is: one missing here is a match that is not exhaustive.
macro_rules! forms {
    ($($variant:ident),* $(,)?) => {
        const FORMS: &[&str] = &[$(stringify!($variant)),*];
        fn form<V: Version>(e: &Expr<V>) -> &'static str {
            match e {
                $(Expr::$variant { .. } => stringify!($variant),)*
            }
        }
    };
}

forms![
    Const,
    Null,
    Name,
    OpValue,
    App,
    MethodApp,
    Prefix,
    Infix,
    Tuple,
    List,
    Array,
    Record,
    FieldGet,
    Index,
    Slice,
    New,
    Object,
    TypeApp,
    Set,
    Lambda,
    Function,
    Match,
    IfThenElse,
    LetIn,
    Sequential,
    Typed,
    TypeTest,
    Upcast,
    Downcast,
    Cons,
    TryWith,
    TryFinally,
    While,
    For,
    ForEach,
    Lazy,
    Assert,
    Do,
    DotLambda,
    Computation
];

/// `{ new T with member this.M = a … }`, a member for each of `names`.
fn object<V: Version>(names: &[&str]) -> Expr<V> {
    let member = |member: &&str| InstanceMember {
        self_id: SelfId::Name(ident("this")),
        member: MemberDefn {
            doc: None,
            attributes: Vec::new(),
            name: ident(member),
            body: MemberBody::Expr {
                params: MemberParams::new(Vec::new()).expect("no parameter"),
                return_type: None,
                expr: name("a"),
            },
        },
    };
    Expr::Object(Box::new(InterfaceImpl {
        interface: NamedType {
            name: EntityRef::single(ident("T")),
            args: Vec::new(),
        },
        members: names.iter().map(member).collect(),
    }))
}

/// One expression of each form, over plain names: each infix and each prefix
/// operator of the generator's, an object expression of no members and one of
/// two, and every other [`Expr`] variant.
fn expression_forms<V: Version>() -> Vec<Expr<V>> {
    let n = || Box::new(name::<V>("a"));
    let ty = || Type::Name(EntityRef::single(ident("T")));
    let clause = || {
        Vec1::new(
            MatchClause {
                pat: linear_pat(var("p")),
                guard: None,
                result: name("a"),
            },
            Vec::new(),
        )
    };
    let mut out: Vec<Expr<V>> = super::generate::OPERATORS
        .iter()
        .filter_map(|op| Operator::new(op).ok().and_then(InfixOperator::new))
        .map(|op| Expr::Infix {
            op,
            lhs: n(),
            rhs: n(),
        })
        .collect();
    out.extend(
        super::generate::PREFIX_OPERATORS
            .iter()
            .filter_map(|op| PrefixOperator::new(op).ok())
            .map(|op| Expr::Prefix { op, arg: n() }),
    );
    out.extend([
        Expr::Const(Const::Int32(1)),
        Expr::Const(Const::Unit),
        Expr::Null,
        name("a"),
        Expr::OpValue(Operator::new("+").expect("an operator")),
        Expr::OpValue(Operator::new("*").expect("an operator")),
        Expr::App {
            func: n(),
            arg: n(),
        },
        super::called(name("a")),
        Expr::MethodApp {
            func: n(),
            args: Args::Positional(Vec2::new(name("a"), name("b"), Vec::new())),
        },
        Expr::Tuple(Vec2::new(name("a"), name("b"), Vec::new())),
        Expr::List(None),
        Expr::Array(None),
        Expr::Record {
            copy: None,
            fields: Vec1::new((LongIdent::single(ident("A")), name("a")), Vec::new()),
        },
        Expr::FieldGet {
            expr: n(),
            field: ident("f"),
        },
        Expr::Index {
            expr: n(),
            index: n(),
        },
        Expr::Slice {
            expr: n(),
            from: Some(n()),
            to: None,
        },
        Expr::Slice {
            expr: n(),
            from: None,
            to: None,
        },
        Expr::New {
            ty: NamedType {
                name: EntityRef::single(ident("T")),
                args: Vec::new(),
            },
            args: Box::new(ConstructorArgs::List(Args::Empty)),
        },
        object(&[]),
        object(&["M", "N"]),
        Expr::TypeApp {
            head: TypeAppHead::Name(ValueRef::single(ident("a"))),
            args: Vec1::new(Type::Name(EntityRef::single(ident("int"))), Vec::new()),
        },
        Expr::Set {
            target: ValueRef::single(ident("a")),
            value: n(),
        },
        Expr::Lambda {
            params: parameters(Vec1::new(var("p"), Vec::new())),
            body: n(),
        },
        Expr::Function(clause()),
        Expr::Match {
            scrutinee: n(),
            clauses: clause(),
        },
        Expr::IfThenElse {
            cond: n(),
            then_branch: n(),
            else_branch: Some(n()),
        },
        Expr::LetIn {
            bindings: LocalBindings::new(LetBindings::NonRec(Box::new(super::binding(
                Vec::new(),
                false,
                BindingHead::Name {
                    is_mutable: false,
                    access: None,
                    name: ValueName::Ident(ident("y")),
                },
                name("a"),
            ))))
            .expect("a local binding"),
            body: n(),
        },
        Expr::Sequential(n(), n()),
        Expr::Typed {
            expr: n(),
            ty: ty(),
        },
        Expr::TypeTest {
            expr: n(),
            ty: ty(),
        },
        Expr::Upcast {
            expr: n(),
            ty: ty(),
        },
        Expr::Downcast {
            expr: n(),
            ty: ty(),
        },
        Expr::Cons {
            head: n(),
            tail: n(),
        },
        Expr::TryWith {
            body: n(),
            clauses: clause(),
        },
        Expr::TryFinally {
            body: n(),
            finally: n(),
        },
        Expr::While {
            cond: n(),
            body: n(),
        },
        Expr::For {
            var: ident("i"),
            from: n(),
            direction: ForDirection::To,
            to: n(),
            body: n(),
        },
        Expr::ForEach {
            pat: linear_pat(var("x")),
            source: Box::new(ForSource::Expr(name("a"))),
            body: n(),
        },
        Expr::Lazy(n()),
        Expr::Assert(n()),
        Expr::Do(n()),
        Expr::Computation {
            builder: n(),
            body: Box::new(Comp::stmt(result("r"))),
        },
    ]);
    if let Some(gate) = V::AccessorFunctionShorthand::WITNESS {
        out.push(Expr::DotLambda {
            gate,
            path: LongIdent::single(ident("A")),
        });
    }
    out
}

/// Each expression form as an expression statement, where `K` at `V` takes
/// it, before another statement and last.
fn expression_statements<V: Version, K: Context>() -> Vec<Comp<V, K>> {
    expression_forms::<V>()
        .into_iter()
        .filter_map(|e| StmtExpr::<V, K>::new(e).ok())
        .flat_map(|e| {
            [
                then(CompItem::Stmt(Stmt::Expr(e.clone())), result("z")),
                last(Stmt::Expr(e)),
            ]
        })
        .collect()
}

fn every_expression_is_a_statement<V: Version>() -> Vec<String> {
    let mut files: Vec<ImplFile<V>> = expression_statements::<V, InBuilder>()
        .into_iter()
        .map(|body| {
            file(Expr::Computation {
                builder: Box::new(name("builder")),
                body: Box::new(body),
            })
        })
        .collect();
    for body in expression_statements::<V, InCollection>() {
        if let Ok(body) = ListComp::new(body) {
            files.push(file(Expr::List(Some(Box::new(ListBody::Comp(body))))));
        }
    }
    // Each form as a literal's element, alone and before another.
    for e in expression_forms::<V>() {
        for elements in [
            Vec1::new(e.clone(), Vec::new()),
            Vec1::new(e, vec![name("z")]),
        ] {
            files.push(file(Expr::List(Some(Box::new(ListBody::Elements(
                elements,
            ))))));
        }
    }
    par_map(files.len(), |i| round_trips(&files[i]).err())
        .into_iter()
        .flatten()
        .collect()
}

/// [`expression_forms`] holds each variant, at a version that has them all.
#[test]
fn every_expression_form_is_in_the_table() {
    let table: Vec<&str> = expression_forms::<Preview>().iter().map(form).collect();
    let missing: Vec<_> = FORMS.iter().filter(|form| !table.contains(form)).collect();
    assert!(missing.is_empty(), "no expression of {missing:?}");
}

#[test]
fn every_expression_form_is_a_statement_where_the_types_allow() {
    let mut failures = every_expression_is_a_statement::<V4_6>();
    failures.extend(every_expression_is_a_statement::<V4_7>());
    failures.extend(every_expression_is_a_statement::<Preview>());
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
