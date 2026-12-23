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
//! (`return` in a list) fails here. The tree also takes statements F#'s
//! checker refuses, which the table leaves out by rules of its own: an
//! expression statement that needs parentheses where the context refuses
//! them (a builder, and a list before F# 4.7), and a list body F# 4.6 reads
//! as a literal's elements with an `if` ([`refused_before_implicit_yields`]). The
//! statement led by a sign is a negative literal, whose type no leaf of the
//! checker's has, so the nestings before one ([`table_before_a_sign`]) are
//! graded apart: the checker must accept each in a builder, and in a list or
//! an array may refuse one for the literal's type and for nothing else.

use borzoi_print::names::{Ident, InfixOperator, LongIdent, Operator, PrefixOperator, ValueName};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AndBang, Args, Binding, BindingHead, Comp, CompClause, CompItem, Const, Context, Expr, Float64,
    ForDirection, ForSource, ImplFile, InBuilder, InCollection, LetBang, LetBindings, ListBody,
    ListComp, LocalBindings, MatchClause, ModuleBindings, ModuleDecl, Pat, Range, Stmt, StmtExpr,
    Type, UseBang, UseBinding, UseName, needs_parentheses,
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
    Expr::Name(LongIdent::single(ident(s)))
}

fn var<V: Version>(s: &str) -> Pat<V> {
    Pat::Name(LongIdent::single(ident(s)))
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
    // Printed in parentheses, which a builder refuses (FS0792) and a list
    // before F# 4.7 (FS0793): the table leaves them out there.
    for e in parenthesised {
        if !needs_parentheses::<V, K>(&e) || K::ParenExpr::<V>::WITNESS.is_some() {
            out.push(Stmt::Expr(StmtExpr::new(e).expect("an `if` and `( * )`")));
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
    groups.into_iter().map(|g| LocalBindings::new(g)).collect()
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
        out.push(then(CompItem::Use(UseBinding { name, value }), r()));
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
            let bang = LetBang::new(gate, var("x"), name("v"), ands);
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
    ImplFile::AnonModule(super::one_list(vec![ModuleDecl::Let(ModuleBindings::new(
        LetBindings::NonRec(Box::new(super::binding(
            Vec::new(),
            false,
            BindingHead::Function {
                access: None,
                name: ValueName::Ident(ident("x")),
                params: parameters(Vec1::new(Pat::Const(Const::Unit), Vec::new())),
            },
            e,
        ))),
    ))]))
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
        .filter(|c| !refused_before_implicit_yields(c))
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
        .filter(|c| !refused_before_implicit_yields(c))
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

/// Whether F# at `V`, before implicit yields (F# 4.7), reads `comp` as a
/// literal's elements and refuses it (FS0035): no binding, and every
/// statement an expression other than a bare `do`, or an `if` that yields
/// nothing, one statement at least an `if` (FCS's
/// `IsSimpleSemicolonSequenceElement` and `YieldFree` of that era). The
/// table leaves such bodies out of the lists it requires F# to accept, and
/// the typed generator ([`super::typed`]) does not draw them.
pub(super) fn refused_before_implicit_yields<V: Version>(comp: &Comp<V, InCollection>) -> bool {
    if V::ImplicitYield::WITNESS.is_some() {
        return false;
    }
    let simple = |s: &Stmt<V, InCollection>| match s {
        Stmt::Expr(e) => !matches!(e.expr(), Expr::Do(_)),
        Stmt::IfThenElse { .. } => yield_free_stmt(s),
        _ => false,
    };
    let is_if = |s: &Stmt<V, InCollection>| matches!(s, Stmt::IfThenElse { .. });
    comp.init
        .iter()
        .all(|item| matches!(item, CompItem::Stmt(s) if simple(s)))
        && simple(&comp.last)
        && (is_if(&comp.last)
            || comp
                .init
                .iter()
                .any(|item| matches!(item, CompItem::Stmt(s) if is_if(s))))
}

/// Whether `comp` has no `yield`, as F# before implicit yields reckoned it,
/// which counts `yield!` and a bare `do` as yielding.
fn yield_free<V: Version, K: Context>(comp: &Comp<V, K>) -> bool {
    comp.init.iter().all(|item| match item {
        CompItem::Stmt(s) => yield_free_stmt(s),
        _ => true,
    }) && yield_free_stmt(&comp.last)
}

fn yield_free_stmt<V: Version, K: Context>(s: &Stmt<V, K>) -> bool {
    let clauses = |cs: &Vec1<CompClause<V, K>>| cs.as_slice().iter().all(|c| yield_free(&c.body));
    match s {
        Stmt::Yield(_) | Stmt::YieldFrom(_) => false,
        Stmt::Expr(e) => !matches!(e.expr(), Expr::Do(_)),
        Stmt::DoBang { .. } | Stmt::Return { .. } | Stmt::ReturnFrom { .. } => true,
        Stmt::IfThenElse {
            then_branch,
            else_branch,
            ..
        } => yield_free(then_branch) && else_branch.as_deref().is_none_or(yield_free),
        Stmt::Match { clauses: cs, .. } | Stmt::MatchBang { clauses: cs, .. } => clauses(cs),
        Stmt::While { body, .. }
        | Stmt::WhileBang { body, .. }
        | Stmt::For { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::TryFinally { body, .. } => yield_free(body),
        Stmt::TryWith {
            body, clauses: cs, ..
        } => yield_free(body) && clauses(cs),
    }
}

/// The table's comprehensions it leaves out at `V`
/// ([`refused_before_implicit_yields`]), printed: F#'s checker must reject
/// each.
fn refused_lists<V: Version>() -> Vec<ImplFile<V>> {
    nestings::<V, InCollection>()
        .into_iter()
        .filter(refused_before_implicit_yields)
        .map(|c| {
            file(Expr::List(Some(Box::new(ListBody::Comp(
                ListComp::new(c).expect("a comprehension"),
            )))))
        })
        .collect()
}

/// What FCS's checker at `V` rejects in the table, and what it accepts of
/// what the table leaves out, if anything.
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
            "FCS's checker at {} accepts {} of the {} list bodies the table leaves out, such as:\n{}",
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
    // check that F# refuses what the table leaves out has cases there.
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
        "let x () = (builder { if (c) then if (c) then return (r)\n",
        "                                  else return (r)\n",
        "                      else\n",
        "                        if (c) then return (r)\n",
        "                        else return (r)\n",
        "                      -1.0 })",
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

/// One expression of each form, over plain names: each infix and each prefix
/// operator of the generator's, and every other [`Expr`] variant.
fn expression_forms<V: Version>() -> Vec<Expr<V>> {
    let n = || Box::new(name::<V>("a"));
    let ty = || Type::Name(LongIdent::single(ident("T")));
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
        Expr::Set {
            target: LongIdent::single(ident("a")),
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
            )))),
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

/// Each expression form as an expression statement, where the tree takes it
/// in `K` at `V`, before another statement and last. Those printed in
/// parentheses the checker may refuse; this reads only the parse.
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

#[test]
fn every_expression_form_is_a_statement_where_the_tree_takes_it() {
    let mut failures = every_expression_is_a_statement::<V4_6>();
    failures.extend(every_expression_is_a_statement::<V4_7>());
    failures.extend(every_expression_is_a_statement::<Preview>());
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Each place an attribute list prints, with one attribute whose argument
/// holds `let [<B>] y = a in y`: a module's `let`, `let rec` and `and`; a
/// type and a type's `and`; a nested module and a file's module; and a local
/// `let` in an expression, a builder's body and a list's. FCS's offside rule
/// misreads that argument after a `module` keyword, which is why a module's
/// attributes print on a line of their own (`print.rs`'s `attribute_line`);
/// each must read back as its tree.
fn attribute_table<V: Version>() -> Vec<(&'static str, ImplFile<V>)> {
    use borzoi_print::names::{EntityName, EntityPath};
    use borzoi_print::tree::{
        Attribute, AttributeArgs, ModuleBody, NamedModule, NestedModule, Params, RecDecls,
        TypeDefn, TypeRepr,
    };

    let attr = |n: &str, arg: Expr<V>| Attribute {
        name: LongIdent::single(ident(n)),
        args: AttributeArgs::Value(arg),
    };
    let named = |n: &str, attributes: Vec<Attribute<V>>, body: Expr<V>| {
        Binding::new(
            attributes,
            false,
            BindingHead::Name {
                is_mutable: false,
                access: None,
                name: ValueName::Ident(ident(n)),
            },
            None,
            body,
        )
    };
    let inner = || Expr::LetIn {
        bindings: LocalBindings::new(LetBindings::NonRec(Box::new(named(
            "y",
            vec![attr("B", Expr::Const(Const::Unit))],
            name("a"),
        )))),
        body: Box::new(name("y")),
    };
    let marked = || vec![attr("A", inner())];
    let function = |n: &str, attributes: Vec<Attribute<V>>| {
        Binding::new(
            attributes,
            false,
            BindingHead::Function {
                access: None,
                name: ValueName::Ident(ident(n)),
                params: Params::new(Vec1::new(var("p"), Vec::new())).expect("a parameter"),
            },
            None,
            name("p"),
        )
    };
    let entity = |n: &str| EntityName::new(ident(n)).expect("an entity's name");
    let defn = |n: &str, attributes: Vec<Attribute<V>>| {
        TypeDefn::new(
            attributes,
            None,
            entity(n),
            Vec::new(),
            TypeRepr::Abbrev(Type::Name(LongIdent::single(ident("int")))),
        )
    };
    let module_let =
        |b: Binding<V>| ModuleDecl::Let(ModuleBindings::new(LetBindings::NonRec(Box::new(b))));
    let anon = |decls: Vec<ModuleDecl<V>>| ImplFile::AnonModule(super::one_list(decls));
    let local = || {
        LocalBindings::new(LetBindings::NonRec(Box::new(named(
            "z",
            marked(),
            name("a"),
        ))))
    };
    let x = |e: Expr<V>| module_let(named("x", Vec::new(), e));
    let out = vec![
        (
            "let",
            anon(vec![module_let(named("x", marked(), name("a")))]),
        ),
        (
            "let rec",
            anon(vec![ModuleDecl::Let(ModuleBindings::new(
                LetBindings::Rec(Vec1::new(function("f", marked()), Vec::new())),
            ))]),
        ),
        (
            "and",
            anon(vec![ModuleDecl::Let(ModuleBindings::new(
                LetBindings::Rec(Vec1::new(
                    function("f", Vec::new()),
                    vec![function("g", marked())],
                )),
            ))]),
        ),
        (
            "type",
            anon(vec![ModuleDecl::Types(Vec1::new(
                defn("T", marked()),
                Vec::new(),
            ))]),
        ),
        (
            "a type's and",
            anon(vec![ModuleDecl::Types(Vec1::new(
                defn("T", Vec::new()),
                vec![defn("U", marked())],
            ))]),
        ),
        (
            "a nested module",
            anon(vec![ModuleDecl::NestedModule(NestedModule {
                attributes: marked(),
                access: None,
                name: entity("M"),
                body: ModuleBody::NonRec(super::one_list(vec![x(name("a"))])),
            })]),
        ),
        (
            "a recursive nested module",
            anon(vec![ModuleDecl::NestedModule(NestedModule {
                attributes: marked(),
                access: None,
                name: entity("M"),
                body: ModuleBody::Rec(RecDecls::new(super::one_list(vec![x(name("a"))]))),
            })]),
        ),
        (
            "a file's module",
            ImplFile::NamedModule(NamedModule {
                attributes: marked(),
                access: None,
                name: EntityPath(Vec1::new(entity("M"), Vec::new())),
                body: ModuleBody::NonRec(super::one_list(vec![x(name("a"))])),
            }),
        ),
        (
            "a local let",
            anon(vec![x(Expr::LetIn {
                bindings: local(),
                body: Box::new(name("z")),
            })]),
        ),
        (
            "a builder's let",
            anon(vec![x(Expr::Computation {
                builder: Box::new(name("builder")),
                body: Box::new(then(CompItem::Let(local()), result::<V, InBuilder>("z"))),
            })]),
        ),
        (
            "a list's let",
            anon(vec![x(Expr::List(Some(Box::new(ListBody::Comp(
                ListComp::new(then(CompItem::Let(local()), result::<V, InCollection>("z")))
                    .expect("a comprehension"),
            )))))]),
        ),
    ];
    out
}

/// What [`attribute_table`] at `V` does not round-trip.
fn attribute_table_failures<V: Version>() -> Vec<String> {
    attribute_table::<V>()
        .iter()
        .filter_map(|(place, file)| {
            round_trips(file)
                .err()
                .map(|why| format!("at {}, {place}: {why}", V::LANGUAGE))
        })
        .collect()
}

/// A `let` with attributes inside an attribute's argument reads back as its
/// tree at each place an attribute list prints, at every version, so a
/// local group's attributes are the compiler's to report (FS0824).
#[test]
fn a_let_with_attributes_in_an_attribute_reads_back_everywhere() {
    let failures: Vec<String> = [
        attribute_table_failures::<V4_6>(),
        attribute_table_failures::<V4_7>(),
        attribute_table_failures::<V5_0>(),
        attribute_table_failures::<V6_0>(),
        attribute_table_failures::<V7_0>(),
        attribute_table_failures::<V8_0>(),
        attribute_table_failures::<V9_0>(),
        attribute_table_failures::<V10_0>(),
        attribute_table_failures::<V11_0>(),
        attribute_table_failures::<Preview>(),
    ]
    .concat();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
