//! Whether the typed generator's default run reaches the bare spellings that
//! only F#'s checker reads.
//!
//! The printer parenthesises every expression and pattern, with exceptions.
//! Five of them are spellings whose parentheses F#'s parser reads as nothing
//! and its checker as a difference, so a printer that wrote the parentheses
//! would print a file that parses back to the tree it was given and means
//! something else ([`Site`]). [`super::lower`] refuses each parenthesised
//! spelling, which shows the round trip a printer that writes one; but that
//! refusal is this oracle's own transcription of the checker's rule, and they
//! are all of its refusals of a spelling in parentheses but a computation
//! expression's statement, which [`super::statements`] grades exhaustively.
//!
//! FCS's checker itself grades a site only where a typed tree holds it, and
//! only in a shape whose two spellings differ in what type-checks:
//! `ignore (Meth.H (()))` checks, as `H` has an overload taking an `obj`.
//! [`sites`] reads those shapes off a file. `spellings` holds each shape to
//! FCS, at every version, on a file of its own: the checker accepts the file
//! as printed, and of the file with the site in parentheses it reports the
//! shape's own error where the site applies, and none of a shape [`sites`]
//! does not count. `default_run` then says, per site and version, whether
//! [`typed`](super::typed)'s default run draws a file holding the shape, so
//! that the checker grades the site in the ordinary suite; a site and
//! version it does not is pinned in [`UNREACHED`].
//!
//! Only `spellings`' files are held to FCS in both spellings. That the
//! checker rejects every other file holding a counted shape, once the site is
//! in parentheses, rests on what the errors are: each is one the site's own
//! text draws wherever it stands, a rule of syntax (FS3350, FS3521) or the
//! arity, the overloads or the type of the prelude's `B` and `Meth` and of
//! F#'s `ignore` and `ToString`, which no name the generator binds hides
//! (`no_drawn_name_hides_a_shape`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use borzoi_print::names::{EntityName, Ident, LongIdent, VarName};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AliasPat, Args, AsAlias, Attribute, AttributeArgs, Binding, BindingHead, Comp, CompClause,
    CompItem, Const, Context, Expr, ForSource, ImplFile, LetBindings, ListBody, LocalBindings,
    MatchClause, ModuleBindings, ModuleBody, ModuleDecl, NestedModule, Pat, Range, RecDecls, Stmt,
    Type,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{
    Gate, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::{check_errors, check_text_errors};
use super::typed::run::{LANGUAGES, default_files};
use super::typed::{BINDERS, TYPE_NAMES};
use super::{binding, linear_pat, one_list};
use crate::common::par_map;

/// A spelling the printer writes bare because F#'s checker reads its
/// parentheses, in the shapes where the checker's two readings differ in
/// what type-checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Site {
    /// `B ()` and `e.ToString ()`: a constructor or a method taking nothing.
    /// `B (())` gives it an argument (FS0501; FS0041 where `ToString` has
    /// overloads to choose among).
    UnitArgument,
    /// `Meth.F (…)` given its optional third parameter or an argument by
    /// name. `(Meth.F) (…)` makes the method a function value first, which
    /// has no optional or named parameter (FS0001).
    Callee,
    /// `:? t as x -> ignore (x : t); …`: a type test's alias, used first at
    /// the type tested. `(:? t) as x` binds `x` at the type matched.
    TypeTestAlias,
    /// `p as x`. Below F# 6, `p as (x)` is a pattern after `as`, which only
    /// F# 6 admits (FS3350); from F# 6 it is the same alias.
    VariableAlias,
    /// `let rec _ = e`, and `let _ = e` in a recursive module. `(_)` is a
    /// pattern, which a recursive binding does not take (FS3521).
    RecursiveWildcard,
}

impl Site {
    const ALL: [Site; 5] = [
        Site::UnitArgument,
        Site::Callee,
        Site::TypeTestAlias,
        Site::VariableAlias,
        Site::RecursiveWildcard,
    ];

    /// Whether F#'s checker at `V` rejects the site's shapes in parentheses.
    fn applies<V: Version>(self) -> bool {
        match self {
            Site::VariableAlias => V::NonVariablePatternsToRightOfAsPatterns::WITNESS.is_none(),
            Site::UnitArgument | Site::Callee | Site::TypeTestAlias | Site::RecursiveWildcard => {
                true
            }
        }
    }
}

/// A node of a file, as [`each_node`] visits it.
enum Node<'a, V: Version> {
    Expr(&'a Expr<V>),
    Pat(&'a Pat<V>),
    /// A `let` group, and whether it is a recursive module's own, which makes
    /// it recursive whether or not it says `rec`.
    Let(&'a LetBindings<V>, bool),
    /// A clause of a `match`, a `function` or a `try … with` expression.
    Clause(&'a MatchClause<V>),
}

type Visit<'a, 'f, V> = &'f mut dyn FnMut(Node<'a, V>);

/// Call `f` on every expression, pattern, `let` group and expression clause
/// of `file`, each before the nodes inside it.
fn each_node<'a, V: Version>(file: &'a ImplFile<V>, f: Visit<'a, '_, V>) {
    match file {
        ImplFile::AnonModule(decls) => decls_nodes(decls.decls(), false, f),
        ImplFile::NamedModule(m) => {
            attributes_nodes(&m.attributes, f);
            decls_nodes(m.body.decls(), m.body.is_rec(), f);
        }
        ImplFile::Namespaces(namespaces) => {
            for ns in namespaces.as_slice() {
                decls_nodes(ns.body().decls(), ns.body().is_rec(), f);
            }
        }
    }
}

fn attributes_nodes<'a, V: Version>(attributes: &'a [Attribute<V>], f: Visit<'a, '_, V>) {
    for a in attributes {
        match &a.args {
            AttributeArgs::Value(e) => expr_nodes(e, f),
            AttributeArgs::List(args) => args_nodes(args, f),
        }
    }
}

/// The nodes of a module's `decls`; `in_rec` if the module is recursive or
/// sits in a recursive one.
fn decls_nodes<'a, V: Version>(decls: &'a [ModuleDecl<V>], in_rec: bool, f: Visit<'a, '_, V>) {
    for d in decls {
        match d {
            ModuleDecl::Let(group) => let_nodes(group.bindings(), in_rec, f),
            ModuleDecl::Expr(e) => expr_nodes(e, f),
            ModuleDecl::NestedModule(m) => {
                attributes_nodes(&m.attributes, f);
                decls_nodes(m.body.decls(), in_rec || m.body.is_rec(), f);
            }
            ModuleDecl::Types(defs) => {
                for d in defs.as_slice() {
                    attributes_nodes(d.attributes(), f);
                }
            }
            ModuleDecl::Open(_) | ModuleDecl::ModuleAbbrev { .. } | ModuleDecl::Exception(_) => {}
        }
    }
}

fn let_nodes<'a, V: Version>(group: &'a LetBindings<V>, in_rec: bool, f: Visit<'a, '_, V>) {
    f(Node::Let(group, in_rec));
    for b in group.as_slice() {
        attributes_nodes(b.attributes(), f);
        match b.head() {
            BindingHead::Name { .. } => {}
            BindingHead::Function { params, .. } => {
                for p in params.pats().as_slice() {
                    pat_nodes(p, f);
                }
            }
            BindingHead::Pattern(p) => pat_nodes(p.pat(), f),
        }
        expr_nodes(b.body(), f);
    }
}

fn args_nodes<'a, V: Version>(args: &'a Args<V>, f: Visit<'a, '_, V>) {
    match args {
        Args::Positional(items) => {
            for e in items.as_slice() {
                expr_nodes(e, f);
            }
        }
        Args::Named { positional, named } => {
            for e in positional {
                expr_nodes(e, f);
            }
            for (_, e) in named.as_slice() {
                expr_nodes(e, f);
            }
        }
    }
}

fn clauses_nodes<'a, V: Version>(clauses: &'a [MatchClause<V>], f: Visit<'a, '_, V>) {
    for c in clauses {
        f(Node::Clause(c));
        pat_nodes(c.pat.pat(), f);
        if let Some(guard) = &c.guard {
            expr_nodes(guard, f);
        }
        expr_nodes(&c.result, f);
    }
}

fn range_nodes<'a, V: Version>(r: &'a Range<V>, f: Visit<'a, '_, V>) {
    expr_nodes(&r.from, f);
    if let Some(step) = &r.step {
        expr_nodes(step, f);
    }
    expr_nodes(&r.to, f);
}

fn for_source_nodes<'a, V: Version>(source: &'a ForSource<V>, f: Visit<'a, '_, V>) {
    match source {
        ForSource::Expr(e) => expr_nodes(e, f),
        ForSource::Range(r) => range_nodes(r, f),
    }
}

fn list_nodes<'a, V: Version>(body: &'a Option<Box<ListBody<V>>>, f: Visit<'a, '_, V>) {
    match body.as_deref() {
        None => {}
        Some(ListBody::Elements(items)) => {
            for e in items.as_slice() {
                expr_nodes(e, f);
            }
        }
        Some(ListBody::Range(r)) => range_nodes(r, f),
        Some(ListBody::Comp(c)) => comp_nodes(c.comp(), f),
    }
}

fn expr_nodes<'a, V: Version>(e: &'a Expr<V>, f: Visit<'a, '_, V>) {
    f(Node::Expr(e));
    match e {
        Expr::Const(_) | Expr::Null | Expr::Name(_) | Expr::OpValue(_) | Expr::DotLambda { .. } => {
        }
        Expr::App { func, arg } => {
            expr_nodes(func, f);
            expr_nodes(arg, f);
        }
        Expr::MethodApp { func, args } => {
            expr_nodes(func, f);
            args_nodes(args, f);
        }
        Expr::Infix { lhs, rhs, .. } => {
            expr_nodes(lhs, f);
            expr_nodes(rhs, f);
        }
        Expr::Tuple(items) => {
            for e in items.as_slice() {
                expr_nodes(e, f);
            }
        }
        Expr::List(body) | Expr::Array(body) => list_nodes(body, f),
        Expr::Record { copy, fields } => {
            if let Some(copy) = copy {
                expr_nodes(copy, f);
            }
            for (_, e) in fields.as_slice() {
                expr_nodes(e, f);
            }
        }
        Expr::FieldGet { expr, .. }
        | Expr::Typed { expr, .. }
        | Expr::TypeTest { expr, .. }
        | Expr::Upcast { expr, .. }
        | Expr::Downcast { expr, .. } => expr_nodes(expr, f),
        Expr::Set { value, .. } => expr_nodes(value, f),
        Expr::Lambda { params, body } => {
            for p in params.pats().as_slice() {
                pat_nodes(p, f);
            }
            expr_nodes(body, f);
        }
        Expr::Function(clauses) => clauses_nodes(clauses.as_slice(), f),
        Expr::Match { scrutinee, clauses } => {
            expr_nodes(scrutinee, f);
            clauses_nodes(clauses.as_slice(), f);
        }
        Expr::IfThenElse {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_nodes(cond, f);
            expr_nodes(then_branch, f);
            if let Some(e) = else_branch {
                expr_nodes(e, f);
            }
        }
        Expr::LetIn { bindings, body } => {
            let_nodes(bindings.bindings(), false, f);
            expr_nodes(body, f);
        }
        Expr::Sequential(a, b) => {
            expr_nodes(a, f);
            expr_nodes(b, f);
        }
        Expr::Cons { head, tail } => {
            expr_nodes(head, f);
            expr_nodes(tail, f);
        }
        Expr::TryWith { body, clauses } => {
            expr_nodes(body, f);
            clauses_nodes(clauses.as_slice(), f);
        }
        Expr::TryFinally { body, finally } => {
            expr_nodes(body, f);
            expr_nodes(finally, f);
        }
        Expr::While { cond, body } => {
            expr_nodes(cond, f);
            expr_nodes(body, f);
        }
        Expr::For { from, to, body, .. } => {
            expr_nodes(from, f);
            expr_nodes(to, f);
            expr_nodes(body, f);
        }
        Expr::ForEach { pat, source, body } => {
            pat_nodes(pat.pat(), f);
            for_source_nodes(source, f);
            expr_nodes(body, f);
        }
        Expr::Lazy(e) | Expr::Assert(e) | Expr::Do(e) => expr_nodes(e, f),
        Expr::Computation { builder, body } => {
            expr_nodes(builder, f);
            comp_nodes(body, f);
        }
    }
}

fn comp_nodes<'a, V: Version, K: Context>(c: &'a Comp<V, K>, f: Visit<'a, '_, V>) {
    for item in &c.init {
        match item {
            CompItem::Stmt(s) => stmt_nodes(s, f),
            CompItem::Let(group) => let_nodes(group.bindings(), false, f),
            CompItem::Use(u) => expr_nodes(&u.value, f),
            CompItem::LetBang(b) => {
                pat_nodes(b.pat(), f);
                expr_nodes(b.value(), f);
                for and in b.ands() {
                    pat_nodes(&and.pat, f);
                    expr_nodes(&and.value, f);
                }
            }
            CompItem::UseBang(u) => expr_nodes(&u.value, f),
        }
    }
    stmt_nodes(&c.last, f);
}

fn comp_clauses_nodes<'a, V: Version, K: Context>(
    clauses: &'a [CompClause<V, K>],
    f: Visit<'a, '_, V>,
) {
    for c in clauses {
        pat_nodes(c.pat.pat(), f);
        if let Some(guard) = &c.guard {
            expr_nodes(guard, f);
        }
        comp_nodes(&c.body, f);
    }
}

fn stmt_nodes<'a, V: Version, K: Context>(s: &'a Stmt<V, K>, f: Visit<'a, '_, V>) {
    match s {
        Stmt::Expr(e) => expr_nodes(e.expr(), f),
        Stmt::DoBang { expr, .. }
        | Stmt::Return { expr, .. }
        | Stmt::ReturnFrom { expr, .. }
        | Stmt::Yield(expr)
        | Stmt::YieldFrom(expr) => expr_nodes(expr, f),
        Stmt::IfThenElse {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_nodes(cond, f);
            comp_nodes(then_branch, f);
            if let Some(e) = else_branch {
                comp_nodes(e, f);
            }
        }
        Stmt::Match { scrutinee, clauses }
        | Stmt::MatchBang {
            scrutinee, clauses, ..
        } => {
            expr_nodes(scrutinee, f);
            comp_clauses_nodes(clauses.as_slice(), f);
        }
        Stmt::While { cond, body } | Stmt::WhileBang { cond, body, .. } => {
            expr_nodes(cond, f);
            comp_nodes(body, f);
        }
        Stmt::For { from, to, body, .. } => {
            expr_nodes(from, f);
            expr_nodes(to, f);
            comp_nodes(body, f);
        }
        Stmt::ForEach { pat, source, body } => {
            pat_nodes(pat.pat(), f);
            for_source_nodes(source, f);
            comp_nodes(body, f);
        }
        Stmt::TryWith { body, clauses, .. } => {
            comp_nodes(body, f);
            comp_clauses_nodes(clauses.as_slice(), f);
        }
        Stmt::TryFinally { body, finally } => {
            comp_nodes(body, f);
            expr_nodes(finally, f);
        }
    }
}

fn pat_nodes<'a, V: Version>(p: &'a Pat<V>, f: Visit<'a, '_, V>) {
    f(Node::Pat(p));
    match p {
        Pat::Wildcard | Pat::Name(_) | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
        Pat::Ctor { exprs, last, .. } => {
            for a in super::ctor_args(exprs, last) {
                pat_nodes(a, f);
            }
        }
        Pat::Tuple(ps) | Pat::Ands(ps) => {
            for a in ps.as_slice() {
                pat_nodes(a, f);
            }
        }
        Pat::List(ps) | Pat::Array(ps) => {
            for a in ps {
                pat_nodes(a, f);
            }
        }
        Pat::Cons { head, tail } => {
            pat_nodes(head, f);
            pat_nodes(tail, f);
        }
        Pat::Typed { pat, .. } => pat_nodes(pat, f),
        Pat::As { pat, alias } => {
            pat_nodes(pat, f);
            if let AsAlias::Pat(a) = alias {
                pat_nodes(a.pat(), f);
            }
        }
        Pat::Or(l, r) => {
            pat_nodes(l, f);
            pat_nodes(r, f);
        }
        Pat::Record(fs) => {
            for (_, p) in fs.as_slice() {
                pat_nodes(p, f);
            }
        }
    }
}

fn ident(s: &str) -> Ident {
    Ident::new(s).expect("an identifier")
}

fn path(s: &str) -> LongIdent {
    LongIdent(Vec1::from_vec(s.split('.').map(ident).collect()).expect("non-empty"))
}

/// Whether `e` is the name `dotted`.
fn names<V: Version>(e: &Expr<V>, dotted: &str) -> bool {
    matches!(e, Expr::Name(name) if *name == path(dotted))
}

/// The one name `alias` binds, if it is a name.
fn alias_name<V: Version>(alias: &AsAlias<V>) -> Option<&Ident> {
    match alias {
        AsAlias::Var(v) => Some(v.ident()),
        AsAlias::Pat(a) => match a.pat() {
            Pat::Name(name) => match name.segments() {
                [only] => Some(only),
                _ => None,
            },
            _ => None,
        },
    }
}

/// Whether `c` is `… :? t as x … -> ignore (x : t); …`.
fn uses_a_type_tests_alias<V: Version>(c: &MatchClause<V>) -> bool {
    let Expr::Sequential(first, _) = &c.result else {
        return false;
    };
    let Expr::App { func, arg } = &**first else {
        return false;
    };
    let Expr::Typed { expr, ty } = &**arg else {
        return false;
    };
    let Expr::Name(used) = &**expr else {
        return false;
    };
    if !names(func, "ignore") {
        return false;
    }
    let mut found = false;
    pat_nodes(c.pat.pat(), &mut |node| {
        if let Node::Pat(Pat::As { pat, alias }) = node
            && matches!(&**pat, Pat::IsInst(tested) if tested == ty)
            && alias_name(alias).is_some_and(|n| used.segments() == std::slice::from_ref(n))
        {
            found = true;
        }
    });
    found
}

/// The sites `file` holds, each in a shape of its own ([`Site`]). The shapes
/// are read as [`typed`](super::typed) draws them: `B`, `Meth` and `ignore`
/// are the prelude's and F#'s, and a type test's subject is of another type
/// than the one tested.
pub fn sites<V: Version>(file: &ImplFile<V>) -> BTreeSet<Site> {
    let mut out = BTreeSet::new();
    each_node(file, &mut |node| match node {
        Node::Expr(Expr::App { func, arg }) if matches!(**arg, Expr::Const(Const::Unit)) => {
            match &**func {
                Expr::FieldGet { field, .. } if field.as_str() == "ToString" => {
                    out.insert(Site::UnitArgument);
                }
                func if names(func, "B") => {
                    out.insert(Site::UnitArgument);
                }
                _ => {}
            }
        }
        Node::Expr(Expr::MethodApp { func, args }) if names(func, "Meth.F") => {
            let third = match args {
                Args::Positional(items) => items.as_slice().len() == 3,
                Args::Named { .. } => true,
            };
            if third {
                out.insert(Site::Callee);
            }
        }
        Node::Expr(_) => {}
        Node::Pat(Pat::As {
            alias: AsAlias::Var(_),
            ..
        }) => {
            out.insert(Site::VariableAlias);
        }
        Node::Pat(_) => {}
        Node::Let(group, in_rec_module) => {
            let wildcard = group.as_slice().iter().any(
                |b| matches!(b.head(), BindingHead::Pattern(p) if matches!(p.pat(), Pat::Wildcard)),
            );
            if wildcard && (in_rec_module || matches!(group, LetBindings::Rec(_))) {
                out.insert(Site::RecursiveWildcard);
            }
        }
        Node::Clause(c) => {
            if uses_a_type_tests_alias(c) {
                out.insert(Site::TypeTestAlias);
            }
        }
    });
    out
}

/// A file holding one site, bare as the printer writes it, and the same
/// text with the site in parentheses.
struct Row<V: Version> {
    site: Site,
    /// The errors FCS's checker reports of the parenthesised spelling where
    /// the site applies, each code once and in order. [`sites`] counts the
    /// file's shape of the site unless there is none.
    errors: &'static [i64],
    file: ImplFile<V>,
    /// The site's text in the file's printing, and in parentheses.
    bare: &'static str,
    parenthesised: &'static str,
}

fn name<V: Version>(s: &str) -> Expr<V> {
    Expr::Name(path(s))
}

fn named(s: &str) -> Type {
    Type::Name(path(s))
}

fn unit<V: Version>() -> Expr<V> {
    Expr::Const(Const::Unit)
}

fn apply<V: Version>(func: Expr<V>, arg: Expr<V>) -> Expr<V> {
    Expr::App {
        func: Box::new(func),
        arg: Box::new(arg),
    }
}

/// `ignore e`, which takes a value of any type.
fn ignore<V: Version>(e: Expr<V>) -> Expr<V> {
    apply(name("ignore"), e)
}

/// `e` as a file's one declaration.
fn expr_file<V: Version>(e: Expr<V>) -> ImplFile<V> {
    ImplFile::AnonModule(one_list(vec![ModuleDecl::Expr(e)]))
}

/// `match e with | pat -> result | _ -> ()`, over the prelude's `e : obj`.
fn match_file<V: Version>(pat: Pat<V>, result: Expr<V>) -> ImplFile<V> {
    let clause = |pat, result| MatchClause {
        pat: linear_pat(pat),
        guard: None,
        result,
    };
    expr_file(Expr::Match {
        scrutinee: Box::new(name("e")),
        clauses: Vec1::new(clause(pat, result), vec![clause(Pat::Wildcard, unit())]),
    })
}

/// `_ = ()`.
fn wildcard_binding<V: Version>() -> Binding<V> {
    binding(
        Vec::new(),
        false,
        BindingHead::Pattern(linear_pat(Pat::Wildcard)),
        unit(),
    )
}

/// `let _ = () in ()`, or with `rec`.
fn let_file<V: Version>(is_rec: bool) -> ImplFile<V> {
    let group = if is_rec {
        LetBindings::Rec(Vec1::new(wildcard_binding(), Vec::new()))
    } else {
        LetBindings::NonRec(Box::new(wildcard_binding()))
    };
    expr_file(Expr::LetIn {
        bindings: LocalBindings::new(group).expect("a group F# admits in an expression"),
        body: Box::new(unit()),
    })
}

/// `let _ = ()`, a module's.
fn module_let<V: Version>() -> ModuleDecl<V> {
    ModuleDecl::Let(
        ModuleBindings::new(LetBindings::NonRec(Box::new(wildcard_binding())))
            .expect("a group F# admits in a module"),
    )
}

/// `module name = body`.
fn module<V: Version>(name: &str, body: ModuleBody<V>) -> ModuleDecl<V> {
    ModuleDecl::NestedModule(NestedModule {
        attributes: Vec::new(),
        access: None,
        name: EntityName::new(ident(name)).expect("an entity's name"),
        body,
    })
}

/// `module rec M = decl`.
fn recursive_module<V: Version>(decl: ModuleDecl<V>) -> ModuleDecl<V> {
    module(
        "M",
        ModuleBody::Rec(RecDecls::new(one_list(vec![decl])).expect("a recursive group")),
    )
}

/// `(x : int)`.
fn typed_int<V: Version>(x: &str) -> Expr<V> {
    Expr::Typed {
        expr: Box::new(name(x)),
        ty: named("int"),
    }
}

/// `:? int as alias`.
fn type_test<V: Version>(alias: AsAlias<V>) -> Pat<V> {
    Pat::As {
        pat: Box::new(Pat::IsInst(named("int"))),
        alias,
    }
}

fn var<V: Version>(x: &str) -> AsAlias<V> {
    AsAlias::Var(VarName::new(ident(x)).expect("a variable's name"))
}

/// One row for each shape [`sites`] counts, and for each shape of a site
/// that it does not count.
fn rows<V: Version>() -> Vec<Row<V>> {
    let meth_f = |args| {
        expr_file(ignore(Expr::MethodApp {
            func: Box::new(name("Meth.F")),
            args,
        }))
    };
    let to_string = |of: &str| {
        expr_file(ignore(apply(
            Expr::FieldGet {
                expr: Box::new(name(of)),
                field: ident("ToString"),
            },
            unit(),
        )))
    };
    let used = |x: &str| Expr::Sequential(Box::new(ignore(typed_int(x))), Box::new(unit()));
    let row = |site, errors, file, bare, parenthesised| Row {
        site,
        errors,
        file,
        bare,
        parenthesised,
    };
    let mut rows = vec![
        row(
            Site::UnitArgument,
            &[501],
            expr_file(ignore(apply(name("B"), unit()))),
            "B ()",
            "B (())",
        ),
        row(
            Site::UnitArgument,
            &[41],
            to_string("a"),
            "ToString ()",
            "ToString (())",
        ),
        row(
            Site::UnitArgument,
            &[501],
            to_string("e"),
            "ToString ()",
            "ToString (())",
        ),
        // `Meth.H (())` is `H`'s overload taking an `obj`.
        row(
            Site::UnitArgument,
            &[],
            expr_file(ignore(apply(name("Meth.H"), unit()))),
            "Meth.H ()",
            "Meth.H (())",
        ),
        // Whether `(x.ToString) ()` checks is by the overloads of `x`'s type:
        // an `obj` has the one.
        row(
            Site::Callee,
            &[],
            to_string("e"),
            "(e).ToString",
            "((e).ToString)",
        ),
        row(
            Site::Callee,
            &[1],
            meth_f(Args::Positional(Vec2::new(
                name("a"),
                name("b"),
                vec![name("a")],
            ))),
            "Meth.F",
            "(Meth.F)",
        ),
        row(
            Site::Callee,
            &[1],
            meth_f(Args::Named {
                positional: vec![name("a")],
                named: Vec1::new((ident("b"), name("b")), Vec::new()),
            }),
            "Meth.F",
            "(Meth.F)",
        ),
        // The function value `(Meth.F)` takes the two required arguments.
        row(
            Site::Callee,
            &[],
            meth_f(Args::Positional(Vec2::new(
                name("a"),
                name("b"),
                Vec::new(),
            ))),
            "Meth.F",
            "(Meth.F)",
        ),
        row(
            Site::TypeTestAlias,
            &[1],
            match_file(type_test(var("x")), used("x")),
            ":? (int) as x",
            "(:? (int)) as x",
        ),
        // Unused, `x` may have either type.
        row(
            Site::TypeTestAlias,
            &[],
            match_file(type_test(var("x")), unit()),
            ":? (int) as x",
            "(:? (int)) as x",
        ),
        // The value used is the prelude's `a`, an `int` under either alias.
        row(
            Site::TypeTestAlias,
            &[],
            match_file(type_test(var("x")), used("a")),
            ":? (int) as x",
            "(:? (int)) as x",
        ),
        row(
            Site::VariableAlias,
            &[3350],
            match_file(
                Pat::As {
                    pat: Box::new(Pat::Wildcard),
                    alias: var("x"),
                },
                unit(),
            ),
            "as x",
            "as (x)",
        ),
        row(
            Site::RecursiveWildcard,
            &[3521],
            let_file(true),
            "rec _",
            "rec (_)",
        ),
        row(
            Site::RecursiveWildcard,
            &[3521],
            ImplFile::AnonModule(one_list(vec![recursive_module(module_let())])),
            "let _",
            "let (_)",
        ),
        // A module in a recursive one is recursive.
        row(
            Site::RecursiveWildcard,
            &[3521],
            ImplFile::AnonModule(one_list(vec![recursive_module(module(
                "N",
                ModuleBody::NonRec(one_list(vec![module_let()])),
            ))])),
            "let _",
            "let (_)",
        ),
        row(
            Site::RecursiveWildcard,
            &[],
            ImplFile::AnonModule(one_list(vec![module(
                "M",
                ModuleBody::NonRec(one_list(vec![module_let()])),
            )])),
            "let _",
            "let (_)",
        ),
        row(
            Site::RecursiveWildcard,
            &[],
            let_file(false),
            "let _",
            "let (_)",
        ),
    ];
    // A name F# could read as a constructor's is an alias only as a pattern.
    if let Some(gate) = V::NonVariablePatternsToRightOfAsPatterns::WITNESS {
        let alias = AliasPat::new(gate, Pat::Name(path("Item"))).expect("no variable");
        rows.push(row(
            Site::TypeTestAlias,
            &[1],
            match_file(type_test(AsAlias::Pat(alias)), used("Item")),
            ":? (int) as (Item)",
            "(:? (int)) as (Item)",
        ));
    }
    rows
}

/// Where the rows of `V` do not hold: [`sites`] counts each row's shape as
/// the row says, FCS's checker accepts each file as printed, and of the file
/// with the site in parentheses it reports the row's errors where the site
/// applies at `V`, and none where it does not.
fn spelling_failures<V: Version>() -> Vec<String> {
    let rows = rows::<V>();
    let files: Vec<ImplFile<V>> = rows.iter().map(|r| r.file.clone()).collect();
    let printed: Vec<String> = files.iter().map(print_impl_file).collect();
    let mut failures = Vec::new();
    let mut respelled = Vec::new();
    for (row, printed) in rows.iter().zip(&printed) {
        let label = format!("{} {:?}, `{}`", V::LANGUAGE, row.site, printed.trim_end());
        let counted = sites(&row.file).contains(&row.site);
        if counted == row.errors.is_empty() {
            failures.push(format!(
                "{label}: counted is {counted}, of {:?}",
                row.errors
            ));
        }
        if printed.matches(row.bare).count() != 1 {
            failures.push(format!("{label}: `{}` is not there once", row.bare));
        }
        respelled.push(printed.replace(row.bare, row.parenthesised));
    }
    let bare = check_errors(&files, V::LANGUAGE);
    let parenthesised = check_text_errors(&respelled, V::LANGUAGE);
    for (((row, printed), bare), (respelled, parenthesised)) in rows
        .iter()
        .zip(&printed)
        .zip(bare)
        .zip(respelled.iter().zip(parenthesised))
    {
        let label = format!("{} {:?}", V::LANGUAGE, row.site);
        if !bare.is_empty() {
            failures.push(format!("{label}: `{}`: {bare:?}", printed.trim_end()));
        }
        let expected: &[i64] = if row.site.applies::<V>() {
            row.errors
        } else {
            &[]
        };
        let codes: BTreeSet<i64> = parenthesised.iter().map(|(code, _)| *code).collect();
        if !codes.iter().eq(expected) {
            failures.push(format!(
                "{label}: `{}` should draw {expected:?}: {parenthesised:?}",
                respelled.trim_end(),
            ));
        }
    }
    failures
}

/// How many files of the default run hold each site, at one version.
struct Reach {
    lang: LanguageVersion,
    /// The sites that apply at the version.
    applies: BTreeSet<Site>,
    files: BTreeMap<Site, usize>,
}

fn reach<V: Version>() -> Reach {
    let mut files = BTreeMap::new();
    for file in default_files::<V>() {
        for site in sites(&file) {
            *files.entry(site).or_default() += 1;
        }
    }
    Reach {
        lang: V::LANGUAGE,
        applies: Site::ALL.into_iter().filter(|s| s.applies::<V>()).collect(),
        files,
    }
}

/// One function of `f`'s per version the typed generator runs at, in
/// [`LANGUAGES`]' order.
macro_rules! at_each_version {
    ($f:ident) => {
        [
            $f::<V4_6>,
            $f::<V4_7>,
            $f::<V5_0>,
            $f::<V6_0>,
            $f::<V7_0>,
            $f::<V8_0>,
            $f::<V9_0>,
            $f::<V10_0>,
            $f::<V11_0>,
            $f::<Preview>,
        ]
    };
}

/// The default run's reach at each version.
static DEFAULT_RUN: LazyLock<Vec<Reach>> = LazyLock::new(|| {
    let draws: [fn() -> Reach; 10] = at_each_version!(reach);
    let reached = par_map(draws.len(), |i| draws[i]());
    let languages: Vec<LanguageVersion> = reached.iter().map(|r| r.lang).collect();
    assert_eq!(
        languages, LANGUAGES,
        "the versions the typed generator runs at"
    );
    reached
});

/// The sites the default run does not reach at a version where they apply.
/// The checker grades none of them in the ordinary suite there (#1564).
const UNREACHED: &[(Site, LanguageVersion)] = &[
    (Site::TypeTestAlias, LanguageVersion::V4_6),
    (Site::TypeTestAlias, LanguageVersion::V4_7),
    (Site::TypeTestAlias, LanguageVersion::V5_0),
    (Site::TypeTestAlias, LanguageVersion::V6_0),
    (Site::TypeTestAlias, LanguageVersion::V7_0),
    (Site::TypeTestAlias, LanguageVersion::V8_0),
    (Site::TypeTestAlias, LanguageVersion::V9_0),
    (Site::TypeTestAlias, LanguageVersion::V10_0),
    (Site::TypeTestAlias, LanguageVersion::V11_0),
    (Site::TypeTestAlias, LanguageVersion::Preview),
];

/// At each version where `site` applies, the default run holds a file with
/// it unless [`UNREACHED`] says it holds none, and holds none where it says
/// so.
fn assert_reach(site: Site) {
    let mut wrong = Vec::new();
    let mut census = Vec::new();
    for reach in DEFAULT_RUN.iter() {
        let pinned = UNREACHED.contains(&(site, reach.lang));
        if !reach.applies.contains(&site) {
            if pinned {
                wrong.push(format!(
                    "{}: pinned unreached where it does not apply",
                    reach.lang
                ));
            }
            continue;
        }
        let files = reach.files.get(&site).copied().unwrap_or(0);
        census.push(format!("{}: {files}", reach.lang));
        match (files, pinned) {
            (0, false) => wrong.push(format!("{}: no file of the default run", reach.lang)),
            (1.., true) => wrong.push(format!(
                "{}: {files} files of the default run, pinned unreached",
                reach.lang
            )),
            _ => {}
        }
    }
    eprintln!(
        "{site:?}, version: files of the default run: {}",
        census.join(", ")
    );
    assert!(!census.is_empty(), "{site:?} applies at no version");
    assert!(wrong.is_empty(), "{site:?}: {}", wrong.join("; "));
}

/// Each site's reach in the default run: a generator that stops drawing a
/// site's shape at a version fails the site's test, naming the version.
mod default_run {
    use super::{Site, assert_reach};

    #[test]
    fn unit_argument() {
        assert_reach(Site::UnitArgument);
    }

    #[test]
    fn callee() {
        assert_reach(Site::Callee);
    }

    #[test]
    fn type_test_alias() {
        assert_reach(Site::TypeTestAlias);
    }

    #[test]
    fn variable_alias() {
        assert_reach(Site::VariableAlias);
    }

    #[test]
    fn recursive_wildcard() {
        assert_reach(Site::RecursiveWildcard);
    }
}

/// The names a counted shape reads are none the generator binds, as a
/// value's or in the type namespace.
#[test]
fn no_drawn_name_hides_a_shape() {
    for name in ["B", "Meth", "ignore", "ToString"] {
        assert!(!BINDERS.contains(&name), "{name} is a binder");
        assert!(!TYPE_NAMES.contains(&name), "{name} is a type's name");
    }
}

/// FCS's checker tells the two spellings of each shape [`sites`] counts
/// apart, at every version where the site applies, and of no other shape.
#[test]
fn spellings() {
    let checks: [fn() -> Vec<String>; 10] = at_each_version!(spelling_failures);
    let failures: Vec<String> = par_map(checks.len(), |i| checks[i]())
        .into_iter()
        .flatten()
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
