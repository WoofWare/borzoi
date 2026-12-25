//! Whether the typed generator's default run reaches the bare spellings that
//! only F#'s checker reads.
//!
//! The printer parenthesises every expression and pattern, with exceptions.
//! Eleven of them are spellings whose parentheses F#'s parser reads as nothing
//! and its checker as a difference, so a printer that wrote the parentheses
//! would print a file that parses back to the tree it was given and means
//! something else. Eight differ in what type-checks ([`Site`]), and are this
//! module's. The ninth is a unit parameter, whose two spellings both check
//! and differ in what is compiled, so no error shows it and no generated
//! file grades it: [`super::unit_parameter`] holds a closed table of it to
//! FCS's typed tree. The tenth, the name of the record a copy-and-update
//! copies, and the eleventh, a lambda a `let` binds, differ in what is
//! compiled too: [`super::check_level`] holds both to FCS on pairs of texts
//! and on the corpus. [`super::lower`] refuses each parenthesised spelling,
//! which shows the round trip a printer that writes one; but that refusal is
//! this oracle's own transcription of the checker's rule, and the eleven are
//! all of its refusals of a spelling in parentheses but a computation
//! expression's statement, which [`super::statements`] grades exhaustively.
//!
//! FCS's checker itself grades a site only where a typed tree holds it, and
//! only where its two spellings differ in what type-checks: `ignore (Meth.H
//! (()))` checks, as `H` has an overload taking an `obj`. Whether they differ
//! is the checker's to say, by the types around the site. [`sites`] reads a
//! closed list of shapes in which the site's own text says it, so what it
//! counts is a lower bound: a file it counts is one the checker rejects once
//! the site is in parentheses, unless the site is a type test of its
//! subject's own type, and a file it does not count may be one too (#1626).
//!
//! `spellings` holds each shape to FCS, at every version, on a file of its
//! own: the checker accepts the file as printed, and of the file with the
//! site in parentheses it reports the shape's own error where the site
//! applies. It pins the shapes [`sites`] leaves out as well, each as one the
//! checker reads alike in both spellings or as one it tells apart for the
//! types around it, and the one it counts that the checker reads alike.
//! `default_run` then holds, per site and version, that
//! [`typed`](super::typed)'s default run draws a file holding a counted
//! shape, which shows the checker grading the site in the ordinary suite.
//!
//! `spellings`' files are held to FCS in both spellings. So is each file of
//! the default run holding a counted shape of a type test's alias
//! (`default_run::a_type_test_in_parentheses_is_rejected`): its error is an
//! annotation's of a name at a type it does not have, or a constant's at the
//! type the test is matched at, and so is one only where the test's subject
//! is of another type than the one tested, which the tree does not say
//! ([`Reading::CountedAlike`]). That the checker rejects every other file
//! holding a counted shape, once the site is in parentheses, rests on what
//! the errors are: each is one the site's own text draws wherever it stands,
//! a rule of syntax (FS3350, FS3521), the arity, the overloads or the type
//! of the prelude's `B` and `Meth` and of F#'s `ToString`, or the prelude's
//! custom operation `pick`, which no name the generator binds hides
//! (`no_drawn_name_hides_a_shape`).
//!
//! The default run is held to a second reach here, by the same census: an
//! active pattern's arguments that F# reads as expressions ([`Argument`]),
//! where a name is a use of a value in scope and no binder. The checker
//! grades one only where a typed file holds it, so `default_run` holds the
//! run to a file of each class at every version.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use borzoi_print::names::{EntityName, Ident, InfixOperator, LongIdent, Operator, VarName};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AliasPat, Args, AsAlias, Attribute, Binding, BindingHead, Comp, CompClause, CompItem, Const,
    ConstructorArgs, Context, Expr, ExprArg, ForDirection, ForSource, ImplFile, InBuilder,
    InstanceMember, LetBindings, ListBody, LocalBindings, MatchClause, ModuleBindings, ModuleBody,
    ModuleDecl, NamedArgs, NestedModule, Pat, Range, RecDecls, Stmt, StmtExpr, Type, TypeAppHead,
    TypeRepr,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{
    Gate, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::{check_errors, check_text_errors};
use super::typed::run::{LANGUAGES, default_files};
use super::typed::{
    Active, BINDERS, TYPE_NAMES, arg_uses, last_is_expression, pat_names, pat_uses,
};
use super::{binding, linear_pat, one_list, parameters};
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
    /// `pick e w`: a custom operation applied to two arguments. F# reads the
    /// operation off the application's head, and `(pick e) w` has none there,
    /// so it is no use of the operation (FS3095 before another, else FS0708).
    ApplicationHead,
    /// `Meth.L (fun x -> …)` whose body is itself a function, of an argument
    /// whose type only `Meth.L` gives it. F# reads which overload takes
    /// functions of that many arguments off the nested functions, and stops
    /// at a parenthesis, so `fun x -> (fun y -> y.Length)` looks a member up
    /// on a value of no known type (FS0072).
    LambdaBody(Nested),
    /// `nameof (x : t)`, of a name or an operator's value. F# looks for the
    /// name through parentheses only until it meets an annotation, so `nameof
    /// ((x) : t)` has none (FS3250).
    AnnotatedName(Annotated),
    /// `:? t as x` in a clause whose guard or result holds `(x : t)`, the
    /// alias annotated with the type tested, outside every construct that
    /// binds names; and `:? t as c`, the alias a constant. `(:? t) as x`
    /// matches the alias at the type matched, which the annotation refuses,
    /// as a constant of another type does (FS0001).
    TypeTestAlias,
    /// `p as x`. Below F# 6, `p as (x)` is a pattern after `as`, which only
    /// F# 6 admits (FS3350); from F# 6 it is the same alias.
    VariableAlias,
    /// `let rec _ = e`, and `let _ = e` in a recursive module. `(_)` is a
    /// pattern, which a recursive binding does not take (FS3521).
    RecursiveWildcard,
}

/// The function a lambda's body is, where F# reads one in parentheses
/// otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Nested {
    /// `fun x -> fun y -> …`
    Lambda,
    /// `fun x -> function …`
    Function,
    /// `fun x -> _.Length`
    Accessor,
}

/// What an annotation in `nameof` annotates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Annotated {
    /// `x : t`
    Name,
    /// `( + ) : t`
    Operator,
}

impl Site {
    const ALL: [Site; 11] = [
        Site::UnitArgument,
        Site::Callee,
        Site::ApplicationHead,
        Site::LambdaBody(Nested::Lambda),
        Site::LambdaBody(Nested::Function),
        Site::LambdaBody(Nested::Accessor),
        Site::AnnotatedName(Annotated::Name),
        Site::AnnotatedName(Annotated::Operator),
        Site::TypeTestAlias,
        Site::VariableAlias,
        Site::RecursiveWildcard,
    ];

    /// Whether F#'s checker at `V` rejects the site's shapes in parentheses.
    fn applies<V: Version>(self) -> bool {
        match self {
            Site::VariableAlias => V::NonVariablePatternsToRightOfAsPatterns::WITNESS.is_none(),
            Site::LambdaBody(Nested::Accessor) => V::AccessorFunctionShorthand::WITNESS.is_some(),
            Site::AnnotatedName(_) => has_nameof::<V>(),
            Site::UnitArgument
            | Site::Callee
            | Site::ApplicationHead
            | Site::LambdaBody(Nested::Lambda | Nested::Function)
            | Site::TypeTestAlias
            | Site::RecursiveWildcard => true,
        }
    }
}

/// Whether `V` has `nameof`, a function of FSharp.Core's to a tree.
fn has_nameof<V: Version>() -> bool {
    V::LANGUAGE >= LanguageVersion::V5_0
}

/// A node of a file, as [`each_node`] visits it.
enum Node<'a, V: Version> {
    Expr(&'a Expr<V>),
    /// A pattern, where F# reads one.
    Pat(&'a Pat<V>),
    /// An argument of an active pattern that F# reads as an expression, in
    /// the pattern's syntax it is written in: whole, its parts not visited.
    Arg(&'a Pat<V>),
    /// A `let` group, and whether it is a recursive module's own, which makes
    /// it recursive whether or not it says `rec`.
    Let(&'a LetBindings<V>, bool),
    /// A clause of a `match`, a `function` or a `try … with` expression.
    Clause(&'a MatchClause<V>),
}

type Visit<'a, 'f, V> = &'f mut dyn FnMut(Node<'a, V>);

/// Call `f` on every expression, pattern, argument of an active pattern,
/// `let` group and expression clause of `file`, each before the nodes inside
/// it.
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
        constructor_nodes(&a.args, f);
    }
}

fn constructor_nodes<'a, V: Version>(args: &'a ConstructorArgs<V>, f: Visit<'a, '_, V>) {
    match args {
        ConstructorArgs::Value(e) => expr_nodes(e, f),
        ConstructorArgs::List(args) => args_nodes(args, f),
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
                    match d.repr() {
                        TypeRepr::Record { fields, .. } => {
                            for field in fields.as_slice() {
                                attributes_nodes(&field.attributes, f);
                            }
                        }
                        TypeRepr::Slots(slots) => {
                            for slot in slots.as_slice() {
                                attributes_nodes(&slot.attributes, f);
                                let params = slot.params.groups().iter();
                                for param in params.flat_map(|group| group.as_slice()) {
                                    if let Some(label) = &param.label {
                                        attributes_nodes(&label.attributes, f);
                                    }
                                }
                            }
                        }
                        TypeRepr::Abbrev(_) | TypeRepr::Union { .. } => {}
                    }
                }
            }
            ModuleDecl::Open(_)
            | ModuleDecl::ModuleAbbrev { .. }
            | ModuleDecl::Extension(_)
            | ModuleDecl::Exception(_) => {}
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
            for arg in named.as_slice() {
                expr_nodes(&arg.value, f);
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
        Expr::Prefix { arg, .. } => expr_nodes(arg, f),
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
        Expr::TypeApp {
            head: TypeAppHead::Name(_),
            ..
        } => {}
        Expr::TypeApp {
            head: TypeAppHead::Member { expr, .. },
            ..
        }
        | Expr::FieldGet { expr, .. }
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
        Expr::Index { expr, index } => {
            expr_nodes(expr, f);
            expr_nodes(index, f);
        }
        Expr::New { args, .. } => constructor_nodes(args, f),
        Expr::Slice { expr, from, to } => {
            expr_nodes(expr, f);
            for bound in [from, to].into_iter().flatten() {
                expr_nodes(bound, f);
            }
        }
        Expr::Object(object) => {
            for InstanceMember { member, .. } in &object.members {
                attributes_nodes(&member.attributes, f);
                for group in member.params.groups() {
                    group.args().iter().for_each(|p| pat_nodes(p, f));
                }
                expr_nodes(&member.body, f);
            }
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
        Pat::Ctor { name, exprs, last } => {
            for e in exprs {
                f(Node::Arg(e.pat()));
            }
            if last_is_expression(name, exprs) {
                f(Node::Arg(last));
            } else {
                pat_nodes(last, f);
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

/// Whether `e` holds `(name : ty)` outside every construct that binds names
/// of its own, so that `name` there is the one the caller means.
fn annotates<V: Version>(e: &Expr<V>, name: &Ident, ty: &Type) -> bool {
    let at = |e: &Expr<V>| annotates(e, name, ty);
    match e {
        Expr::Typed {
            expr,
            ty: annotation,
        } => {
            let named = matches!(
                &**expr,
                Expr::Name(n) if n.segments() == std::slice::from_ref(name)
            );
            (named && annotation == ty) || at(expr)
        }
        Expr::Const(_) | Expr::Null | Expr::Name(_) | Expr::OpValue(_) | Expr::DotLambda { .. } => {
            false
        }
        Expr::App { func, arg } => at(func) || at(arg),
        Expr::Prefix { arg, .. } => at(arg),
        Expr::MethodApp { func, args } => {
            at(func)
                || match args {
                    Args::Positional(items) => items.as_slice().iter().any(at),
                    Args::Named { positional, named } => {
                        positional.iter().any(at)
                            || named.as_slice().iter().any(|arg| at(&arg.value))
                    }
                }
        }
        Expr::New { args, .. } => match &**args {
            ConstructorArgs::Value(e) => at(e),
            ConstructorArgs::List(Args::Positional(items)) => items.as_slice().iter().any(at),
            ConstructorArgs::List(Args::Named { positional, named }) => {
                positional.iter().any(at) || named.as_slice().iter().any(|arg| at(&arg.value))
            }
        },
        Expr::Infix { lhs, rhs, .. } => at(lhs) || at(rhs),
        Expr::Tuple(items) => items.as_slice().iter().any(at),
        Expr::List(body) | Expr::Array(body) => match body.as_deref() {
            None | Some(ListBody::Comp(_)) => false,
            Some(ListBody::Elements(items)) => items.as_slice().iter().any(at),
            Some(ListBody::Range(r)) => at(&r.from) || r.step.as_ref().is_some_and(at) || at(&r.to),
        },
        Expr::Record { copy, fields } => {
            copy.as_deref().is_some_and(at) || fields.as_slice().iter().any(|(_, e)| at(e))
        }
        Expr::TypeApp {
            head: TypeAppHead::Name(_),
            ..
        } => false,
        Expr::TypeApp {
            head: TypeAppHead::Member { expr, .. },
            ..
        }
        | Expr::FieldGet { expr, .. }
        | Expr::TypeTest { expr, .. }
        | Expr::Upcast { expr, .. }
        | Expr::Downcast { expr, .. } => at(expr),
        Expr::Set { value, .. } => at(value),
        Expr::IfThenElse {
            cond,
            then_branch,
            else_branch,
        } => at(cond) || at(then_branch) || else_branch.as_deref().is_some_and(at),
        Expr::Sequential(a, b) => at(a) || at(b),
        Expr::Cons { head, tail } => at(head) || at(tail),
        Expr::Index { expr, index } => at(expr) || at(index),
        Expr::Slice { expr, from, to } => {
            at(expr) || [from, to].into_iter().flatten().any(|bound| at(bound))
        }
        Expr::TryFinally { body, finally } => at(body) || at(finally),
        Expr::While { cond, body } => at(cond) || at(body),
        Expr::Lazy(e) | Expr::Assert(e) | Expr::Do(e) => at(e),
        // Each binds names of its own.
        Expr::Lambda { .. }
        | Expr::Function(_)
        | Expr::Match { .. }
        | Expr::LetIn { .. }
        | Expr::TryWith { .. }
        | Expr::For { .. }
        | Expr::ForEach { .. }
        | Expr::Object(_)
        | Expr::Computation { .. } => false,
    }
}

/// Whether `c` is `… :? t as x … -> …` with `(x : t)` in its guard or its
/// result ([`annotates`]).
fn annotates_a_type_tests_alias<V: Version>(c: &MatchClause<V>) -> bool {
    let mut found = false;
    pat_nodes(c.pat.pat(), &mut |node| {
        if let Node::Pat(Pat::As { pat, alias }) = node
            && let Pat::IsInst(tested) = &**pat
            && let Some(name) = alias_name(alias)
            && (c.guard.as_ref().is_some_and(|g| annotates(g, name, tested))
                || annotates(&c.result, name, tested))
        {
            found = true;
        }
    });
    found
}

/// Which function the lambda `arg` has for a body, if it is one that reads
/// the length of an argument of its own before anything gives that argument a
/// type: `fun x -> fun y -> y.Length`, alone or added to something.
fn nested_function<V: Version>(arg: &Expr<V>) -> Option<Nested> {
    let Expr::Lambda { params, body } = arg else {
        return None;
    };
    let [_] = params.pats().as_slice() else {
        return None;
    };
    let reads_length = |y: &Pat<V>, body: &Expr<V>| {
        let first = match body {
            Expr::Infix { op, lhs, .. } if op.operator().as_str() == "+" => lhs,
            e => e,
        };
        matches!(
            (y, first),
            (Pat::Name(y), Expr::Name(read))
                if matches!((y.segments(), read.segments()),
                    ([y], [of, member]) if y == of && member.as_str() == "Length")
        )
    };
    match &**body {
        Expr::Lambda { params, body } => {
            matches!(params.pats().as_slice(), [y] if reads_length(y, body))
                .then_some(Nested::Lambda)
        }
        Expr::Function(clauses) => {
            let (last, before) = clauses.as_slice().split_last()?;
            (before.iter().all(|c| matches!(c.pat.pat(), Pat::Null))
                && last.guard.is_none()
                && reads_length(last.pat.pat(), &last.result))
            .then_some(Nested::Function)
        }
        Expr::DotLambda { path, .. } => {
            matches!(path.segments(), [member] if member.as_str() == "Length")
                .then_some(Nested::Accessor)
        }
        _ => None,
    }
}

/// The sites `file` holds, each in a shape of its own ([`Site`]). The shapes
/// are read as [`typed`](super::typed) draws them: `B`, `Meth` and `pick` are
/// the prelude's, and `nameof` is F#'s. A type test's alias is counted whatever the type of the test's
/// subject.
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
        Node::Expr(Expr::App { func, .. }) if matches!(&**func, Expr::App { func, .. } if names(func, "pick")) =>
        {
            out.insert(Site::ApplicationHead);
        }
        Node::Expr(Expr::App { func, arg }) if names(func, "Meth.L") => {
            out.extend(nested_function(arg).map(Site::LambdaBody));
        }
        Node::Expr(Expr::App { func, arg }) if names(func, "nameof") => {
            if let Expr::Typed { expr, .. } = &**arg {
                match &**expr {
                    Expr::Name(_) => {
                        out.insert(Site::AnnotatedName(Annotated::Name));
                    }
                    Expr::OpValue(_) => {
                        out.insert(Site::AnnotatedName(Annotated::Operator));
                    }
                    _ => {}
                }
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
        Node::Pat(Pat::As { pat, alias }) => match alias {
            AsAlias::Var(_) => {
                out.insert(Site::VariableAlias);
            }
            AsAlias::Pat(a) => {
                if matches!(**pat, Pat::IsInst(_)) && matches!(a.pat(), Pat::Const(_)) {
                    out.insert(Site::TypeTestAlias);
                }
            }
        },
        Node::Pat(_) | Node::Arg(_) => {}
        Node::Let(group, in_rec_module) => {
            let wildcard = group.as_slice().iter().any(
                |b| matches!(b.head(), BindingHead::Pattern(p) if matches!(p.pat(), Pat::Wildcard)),
            );
            if wildcard && (in_rec_module || matches!(group, LetBindings::Rec(_))) {
                out.insert(Site::RecursiveWildcard);
            }
        }
        Node::Clause(c) => {
            if annotates_a_type_tests_alias(c) {
                out.insert(Site::TypeTestAlias);
            }
        }
    });
    out
}

/// What a file holds of an active pattern's arguments that F# reads as
/// expressions, each a class the typed generator's default run must draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Argument {
    /// An argument F# reads as an expression, wherever it stands.
    Expression,
    /// One before a last argument that is a pattern: `Keep e p`.
    BeforeAPattern,
    /// One holding the name of a value in scope, which is a use there.
    Name,
    /// One holding a name that the pattern it stands in also binds, as
    /// `(c, Keep c y)` does `c`: the argument's is the value around the
    /// pattern.
    NameThePatternBinds,
    /// One that is its active pattern's last, every argument an expression:
    /// `DivBy e`.
    Last,
    /// An application of this active pattern of the prelude's.
    Of(Active),
}

impl Argument {
    const ALL: [Argument; 8] = [
        Argument::Expression,
        Argument::BeforeAPattern,
        Argument::Name,
        Argument::NameThePatternBinds,
        Argument::Last,
        Argument::Of(Active::DivBy),
        Argument::Of(Active::Keep),
        Argument::Of(Active::Given),
    ];
}

/// The classes of argument `file` holds ([`Argument`]), its active patterns
/// read as [`typed`](super::typed) draws them: by the prelude's names, and
/// through the generator's walks ([`pat_names`], [`pat_uses`]), which its
/// reference grades on every pattern
/// `every_drawn_or_pattern_has_sides_binding_alike` draws.
pub fn arguments<V: Version>(file: &ImplFile<V>) -> BTreeSet<Argument> {
    let mut out = BTreeSet::new();
    each_node(file, &mut |node| match node {
        Node::Arg(e) => {
            out.insert(Argument::Expression);
            let mut used = Vec::new();
            arg_uses(e, &mut used);
            if !used.is_empty() {
                out.insert(Argument::Name);
            }
        }
        Node::Pat(p) => {
            if let Pat::Ctor { name, exprs, .. } = p {
                if let Some(active) = Active::named(name) {
                    out.insert(Argument::Of(active));
                }
                if last_is_expression(name, exprs) {
                    out.insert(Argument::Last);
                } else if !exprs.is_empty() {
                    out.insert(Argument::BeforeAPattern);
                }
            }
            let (mut bound, mut used) = (Vec::new(), Vec::new());
            pat_names(p, &mut bound);
            pat_uses(p, &mut used);
            if used.iter().any(|u| bound.contains(u)) {
                out.insert(Argument::NameThePatternBinds);
            }
        }
        Node::Expr(_) | Node::Let(..) | Node::Clause(_) => {}
    });
    out
}

/// What FCS's checker makes of a row's parenthesised spelling where the site
/// applies, and whether [`sites`] counts the row's shape.
enum Reading {
    /// Rejected, with these errors (each code once, in order), whatever
    /// stands around the site: [`sites`] counts the shape.
    Counted(&'static [i64]),
    /// Rejected with these errors for the types around the site, which
    /// [`sites`] does not read: it leaves the shape out (#1626).
    LeftOut(&'static [i64]),
    /// Accepted, as the bare spelling is.
    Alike,
    /// Accepted, as the bare spelling is, for the types around the site,
    /// which [`sites`] does not read: it counts the shape all the same.
    CountedAlike,
}

/// A file holding one site, bare as the printer writes it, and the same
/// text with the site in parentheses.
struct Row<V: Version> {
    site: Site,
    reading: Reading,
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

/// `match e with | pat when guard -> result | _ -> ()`, over the prelude's
/// `e : obj`.
fn match_file<V: Version>(pat: Pat<V>, guard: Option<Expr<V>>, result: Expr<V>) -> ImplFile<V> {
    let clause = |pat, guard, result| MatchClause {
        pat: linear_pat(pat),
        guard,
        result,
    };
    expr_file(Expr::Match {
        scrutinee: Box::new(name("e")),
        clauses: Vec1::new(
            clause(pat, guard, result),
            vec![clause(Pat::Wildcard, None, unit())],
        ),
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

/// `(e : int)`.
fn typed_int<V: Version>(e: Expr<V>) -> Expr<V> {
    Expr::Typed {
        expr: Box::new(e),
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

/// `picker { pick x w … }`, a use of the custom operation for each of `xs`.
fn picks<V: Version>(xs: &[&str]) -> ImplFile<V> {
    let pick = |x: &&str| {
        let e = apply(apply(name("pick"), name(x)), name("w"));
        Stmt::Expr(StmtExpr::new(e).expect("an application needs no parentheses"))
    };
    let (last, init) = xs.split_last().expect("a use");
    expr_file(ignore(Expr::Computation {
        builder: Box::new(name("picker")),
        body: Box::new(Comp::<V, InBuilder> {
            init: init.iter().map(|x| CompItem::Stmt(pick(x))).collect(),
            last: pick(last),
        }),
    }))
}

/// `fun x -> body`, of `body`'s one parameter.
fn fun<V: Version>(x: &str, body: Expr<V>) -> Expr<V> {
    Expr::Lambda {
        params: parameters(Vec1::new(Pat::Name(path(x)), Vec::new())),
        body: Box::new(body),
    }
}

/// `function | null -> 0 | y -> y.Length`, the first clause if `null`.
fn length_function<V: Version>(null: bool) -> Expr<V> {
    let clause = |pat, result| MatchClause {
        pat: linear_pat(pat),
        guard: None,
        result,
    };
    let mut clauses = Vec::new();
    if null {
        clauses.push(clause(Pat::Null, name("a")));
    }
    clauses.push(clause(Pat::Name(path("y")), name("y.Length")));
    Expr::Function(Vec1::from_vec(clauses).expect("non-empty"))
}

/// One row for each shape [`sites`] counts, and rows for shapes of each site
/// that it does not count.
fn rows<V: Version>() -> Vec<Row<V>> {
    use Reading::{Alike, Counted, CountedAlike, LeftOut};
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
    let meth_h = || apply(name("Meth.H"), unit());
    let meth_l = |f| expr_file(ignore(apply(name("Meth.L"), f)));
    let counted_down_from = |from| {
        expr_file(Expr::For {
            var: ident("t"),
            from: Box::new(from),
            direction: ForDirection::Downto,
            to: Box::new(Expr::Const(Const::Int32(0))),
            body: Box::new(unit()),
        })
    };
    let row = |site, reading, file, bare, parenthesised| Row {
        site,
        reading,
        file,
        bare,
        parenthesised,
    };
    let type_test_row = |reading, alias, guard, result| {
        row(
            Site::TypeTestAlias,
            reading,
            match_file(type_test(alias), guard, result),
            ":? (int) as x",
            "(:? (int)) as x",
        )
    };
    let mut rows = vec![
        row(
            Site::UnitArgument,
            Counted(&[501]),
            expr_file(ignore(apply(name("B"), unit()))),
            "B ()",
            "B (())",
        ),
        row(
            Site::UnitArgument,
            Counted(&[41]),
            to_string("a"),
            "ToString ()",
            "ToString (())",
        ),
        row(
            Site::UnitArgument,
            Counted(&[501]),
            to_string("e"),
            "ToString ()",
            "ToString (())",
        ),
        // `Meth.H (())` is `H`'s overload taking an `obj`, which returns a
        // `string`: the spellings differ only where an `int` is wanted, as a
        // loop's bound is.
        row(
            Site::UnitArgument,
            Alike,
            expr_file(ignore(meth_h())),
            "Meth.H ()",
            "Meth.H (())",
        ),
        row(
            Site::UnitArgument,
            LeftOut(&[1]),
            counted_down_from(meth_h()),
            "Meth.H ()",
            "Meth.H (())",
        ),
        // Likewise `(Meth.H) ()`, which returns a `string` too.
        row(
            Site::Callee,
            Alike,
            expr_file(ignore(meth_h())),
            "Meth.H",
            "(Meth.H)",
        ),
        row(
            Site::Callee,
            LeftOut(&[1]),
            counted_down_from(meth_h()),
            "Meth.H",
            "(Meth.H)",
        ),
        // Whether `(x.ToString) ()` checks is by the overloads of `x`'s type:
        // an `obj` has the one.
        row(
            Site::Callee,
            Alike,
            to_string("e"),
            "(e).ToString",
            "((e).ToString)",
        ),
        row(
            Site::Callee,
            LeftOut(&[41]),
            to_string("a"),
            "(a).ToString",
            "((a).ToString)",
        ),
        row(
            Site::Callee,
            Counted(&[1]),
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
            Counted(&[1]),
            meth_f(Args::Named {
                positional: vec![name("a")],
                named: NamedArgs::one(ident("b"), name("b")),
            }),
            "Meth.F",
            "(Meth.F)",
        ),
        // The function value `(Meth.F)` takes the two required arguments.
        row(
            Site::Callee,
            Alike,
            meth_f(Args::Positional(Vec2::new(
                name("a"),
                name("b"),
                Vec::new(),
            ))),
            "Meth.F",
            "(Meth.F)",
        ),
        row(
            Site::ApplicationHead,
            Counted(&[708]),
            picks(&["a"]),
            "pick (a)",
            "(pick (a))",
        ),
        // Beside another use: before it, what is no use has a use after it;
        // after it, F# reads what is no use as the body of a loop.
        row(
            Site::ApplicationHead,
            Counted(&[3095]),
            picks(&["a", "b"]),
            "pick (a)",
            "(pick (a))",
        ),
        row(
            Site::ApplicationHead,
            Counted(&[708]),
            picks(&["a", "b"]),
            "pick (b)",
            "(pick (b))",
        ),
        // A function's application is the same either way.
        row(
            Site::ApplicationHead,
            Alike,
            expr_file(ignore(apply(
                apply(
                    Expr::OpValue(Operator::new("+").expect("an operator")),
                    name("a"),
                ),
                name("b"),
            ))),
            "(( + )) (a)",
            "((( + )) (a))",
        ),
        row(
            Site::LambdaBody(Nested::Lambda),
            Counted(&[72]),
            meth_l(fun("x", fun("y", name("y.Length")))),
            "fun (y) -> (y.Length)",
            "(fun (y) -> (y.Length))",
        ),
        row(
            Site::LambdaBody(Nested::Lambda),
            Counted(&[72]),
            meth_l(fun(
                "x",
                fun(
                    "y",
                    Expr::Infix {
                        op: InfixOperator::new(Operator::new("+").expect("an operator"))
                            .expect("infix"),
                        lhs: Box::new(name("y.Length")),
                        rhs: Box::new(name("a")),
                    },
                ),
            )),
            "fun (y) -> ((y.Length) + (a))",
            "(fun (y) -> ((y.Length) + (a)))",
        ),
        // `ignore` has no overloads to choose among.
        row(
            Site::LambdaBody(Nested::Lambda),
            Alike,
            expr_file(ignore(fun("x", fun("y", name("y"))))),
            "fun (y) -> (y)",
            "(fun (y) -> (y))",
        ),
        row(
            Site::LambdaBody(Nested::Function),
            Counted(&[72]),
            meth_l(fun("x", length_function(false))),
            "function | (y) -> (y.Length)",
            "(function | (y) -> (y.Length))",
        ),
        row(
            Site::LambdaBody(Nested::Function),
            Counted(&[72]),
            meth_l(fun("x", length_function(true))),
            "function | (null) -> (a) | (y) -> (y.Length)",
            "(function | (null) -> (a) | (y) -> (y.Length))",
        ),
        type_test_row(Counted(&[1]), var("x"), None, ignore(typed_int(name("x")))),
        // In the guard.
        type_test_row(
            Counted(&[1]),
            var("x"),
            Some(apply(
                Expr::FieldGet {
                    expr: Box::new(typed_int(name("x"))),
                    field: ident("Equals"),
                },
                name("a"),
            )),
            unit(),
        ),
        // The subject, the prelude's `e`, is an `obj`: tested for one, its
        // alias has the one type in either spelling.
        row(
            Site::TypeTestAlias,
            CountedAlike,
            match_file(
                Pat::As {
                    pat: Box::new(Pat::IsInst(named("obj"))),
                    alias: var("x"),
                },
                None,
                ignore(Expr::Typed {
                    expr: Box::new(name("x")),
                    ty: named("obj"),
                }),
            ),
            ":? (obj) as x",
            "(:? (obj)) as x",
        ),
        // Unused, `x` may have either type.
        type_test_row(Alike, var("x"), None, unit()),
        // The value annotated is the prelude's `a`, an `int` under either
        // alias.
        type_test_row(Alike, var("x"), None, ignore(typed_int(name("a")))),
        // The annotation names no type.
        type_test_row(
            Alike,
            var("x"),
            None,
            ignore(Expr::Typed {
                expr: Box::new(name("x")),
                ty: Type::Anon,
            }),
        ),
        // The `x` annotated is the lambda's.
        type_test_row(
            Alike,
            var("x"),
            None,
            apply(
                Expr::Lambda {
                    params: parameters(Vec1::new(
                        Pat::Typed {
                            pat: Box::new(Pat::Name(path("x"))),
                            ty: named("int"),
                        },
                        Vec::new(),
                    )),
                    body: Box::new(ignore(typed_int(name("x")))),
                },
                name("a"),
            ),
        ),
        // Used at its type with no annotation: what `Meth.G` takes says so.
        type_test_row(
            LeftOut(&[1]),
            var("x"),
            None,
            ignore(apply(name("Meth.G"), name("x"))),
        ),
        row(
            Site::VariableAlias,
            Counted(&[3350]),
            match_file(
                Pat::As {
                    pat: Box::new(Pat::Wildcard),
                    alias: var("x"),
                },
                None,
                unit(),
            ),
            "as x",
            "as (x)",
        ),
        row(
            Site::RecursiveWildcard,
            Counted(&[3521]),
            let_file(true),
            "rec _",
            "rec (_)",
        ),
        row(
            Site::RecursiveWildcard,
            Counted(&[3521]),
            ImplFile::AnonModule(one_list(vec![recursive_module(module_let())])),
            "let _",
            "let (_)",
        ),
        // A module in a recursive one is recursive.
        row(
            Site::RecursiveWildcard,
            Counted(&[3521]),
            ImplFile::AnonModule(one_list(vec![recursive_module(module(
                "N",
                ModuleBody::NonRec(one_list(vec![module_let()])),
            ))])),
            "let _",
            "let (_)",
        ),
        row(
            Site::RecursiveWildcard,
            Alike,
            ImplFile::AnonModule(one_list(vec![module(
                "M",
                ModuleBody::NonRec(one_list(vec![module_let()])),
            )])),
            "let _",
            "let (_)",
        ),
        row(
            Site::RecursiveWildcard,
            Alike,
            let_file(false),
            "let _",
            "let (_)",
        ),
    ];
    if let Some(gate) = V::AccessorFunctionShorthand::WITNESS {
        rows.push(row(
            Site::LambdaBody(Nested::Accessor),
            Counted(&[72]),
            meth_l(fun(
                "x",
                Expr::DotLambda {
                    gate,
                    path: path("Length"),
                },
            )),
            "_.Length",
            "(_.Length)",
        ));
    }
    if has_nameof::<V>() {
        let nameof = |e| expr_file(ignore(apply(name("nameof"), e)));
        rows.push(row(
            Site::AnnotatedName(Annotated::Name),
            Counted(&[3250]),
            nameof(typed_int(name("a"))),
            "a : (int)",
            "(a) : (int)",
        ));
        rows.push(row(
            Site::AnnotatedName(Annotated::Name),
            Counted(&[3250]),
            nameof(typed_int(name("w.Length"))),
            "w.Length : (int)",
            "(w.Length) : (int)",
        ));
        rows.push(row(
            Site::AnnotatedName(Annotated::Operator),
            Counted(&[3250]),
            nameof(Expr::Typed {
                expr: Box::new(Expr::OpValue(Operator::new("+").expect("an operator"))),
                ty: Type::Anon,
            }),
            "( + ) : (_)",
            "(( + )) : (_)",
        ));
        // With no annotation, F# looks through the parentheses.
        rows.push(row(
            Site::AnnotatedName(Annotated::Name),
            Alike,
            nameof(name("a")),
            "nameof (a)",
            "nameof ((a))",
        ));
    }
    // Any other annotation reads its value through the parentheses.
    rows.push(row(
        Site::AnnotatedName(Annotated::Name),
        Alike,
        expr_file(ignore(typed_int(name("a")))),
        "a : (int)",
        "(a) : (int)",
    ));
    // A name F# could read as a constructor's is an alias only as a pattern.
    if let Some(gate) = V::NonVariablePatternsToRightOfAsPatterns::WITNESS {
        let alias = AliasPat::new(gate, Pat::Name(path("Item"))).expect("no variable");
        rows.push(row(
            Site::TypeTestAlias,
            Counted(&[1]),
            match_file(
                type_test(AsAlias::Pat(alias)),
                None,
                ignore(typed_int(name("Item"))),
            ),
            ":? (int) as (Item)",
            "(:? (int)) as (Item)",
        ));
        let constant = |c| AsAlias::Pat(AliasPat::new(gate, c).expect("no variable"));
        rows.push(row(
            Site::TypeTestAlias,
            Counted(&[1]),
            match_file(
                type_test(constant(Pat::Const(Const::Int32(0)))),
                None,
                unit(),
            ),
            ":? (int) as (0)",
            "(:? (int)) as (0)",
        ));
        rows.push(row(
            Site::TypeTestAlias,
            Counted(&[1]),
            match_file(
                Pat::As {
                    pat: Box::new(Pat::IsInst(named("string"))),
                    alias: constant(Pat::Const(Const::String("s".into()))),
                },
                None,
                unit(),
            ),
            ":? (string) as (\"s\")",
            "(:? (string)) as (\"s\")",
        ));
        // `null` is of the type matched as well as of the type tested.
        rows.push(row(
            Site::TypeTestAlias,
            Alike,
            match_file(
                Pat::As {
                    pat: Box::new(Pat::IsInst(named("string"))),
                    alias: constant(Pat::Null),
                },
                None,
                unit(),
            ),
            ":? (string) as (null)",
            "(:? (string)) as (null)",
        ));
    }
    rows
}

/// Where the rows of `V` do not hold: [`sites`] counts each row's shape as
/// the row says, FCS's checker accepts each file as printed, and of the file
/// with the site in parentheses it reports the row's errors where the site
/// applies at `V`, and none where it does not or the row has none. A site of
/// [`Site::ALL`] that applies at `V` and that no row holds to a rejection is a
/// failure too.
fn spelling_failures<V: Version>() -> Vec<String> {
    let rows = rows::<V>();
    let files: Vec<ImplFile<V>> = rows.iter().map(|r| r.file.clone()).collect();
    let printed: Vec<String> = files.iter().map(print_impl_file).collect();
    let mut failures: Vec<String> = Site::ALL
        .into_iter()
        .filter(|site| site.applies::<V>())
        .filter(|site| {
            !rows
                .iter()
                .any(|r| r.site == *site && matches!(r.reading, Reading::Counted(_)))
        })
        .map(|site| {
            format!(
                "{} {site:?}: no row is rejected in parentheses",
                V::LANGUAGE
            )
        })
        .collect();
    // Each respelled text, with its row's index.
    let mut respelled: Vec<(usize, String)> = Vec::new();
    for (i, (row, printed)) in rows.iter().zip(&printed).enumerate() {
        let label = format!("{} {:?}, `{}`", V::LANGUAGE, row.site, printed.trim_end());
        let counted = sites(&row.file).contains(&row.site);
        if counted != matches!(row.reading, Reading::Counted(_) | Reading::CountedAlike) {
            failures.push(format!("{label}: counted is {counted}"));
        }
        if printed.matches(row.bare).count() != 1 {
            failures.push(format!("{label}: `{}` is not there once", row.bare));
        }
        respelled.push((i, printed.replace(row.bare, row.parenthesised)));
        // A type test's row is read as well in the spelling the default
        // run's files are put in.
        if row.site == Site::TypeTestAlias {
            let (moved, count) = type_tests_parenthesised(printed);
            if count != 1 {
                failures.push(format!("{label}: {count} type tests under `as`"));
            }
            respelled.push((i, moved));
        }
    }
    for ((row, printed), bare) in rows
        .iter()
        .zip(&printed)
        .zip(check_errors(&files, V::LANGUAGE))
    {
        if !bare.is_empty() {
            failures.push(format!(
                "{} {:?}: `{}`: {bare:?}",
                V::LANGUAGE,
                row.site,
                printed.trim_end()
            ));
        }
    }
    let texts: Vec<String> = respelled.iter().map(|(_, text)| text.clone()).collect();
    for ((i, respelled), parenthesised) in
        respelled.iter().zip(check_text_errors(&texts, V::LANGUAGE))
    {
        let row = &rows[*i];
        let label = format!("{} {:?}", V::LANGUAGE, row.site);
        let expected: &[i64] = match row.reading {
            Reading::Counted(errors) | Reading::LeftOut(errors) if row.site.applies::<V>() => {
                assert!(!errors.is_empty(), "{label}: a rejection with no error");
                errors
            }
            Reading::Counted(_) | Reading::LeftOut(_) | Reading::Alike | Reading::CountedAlike => {
                &[]
            }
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

/// How many type tests under `as` `file` holds.
fn type_tests_under_as<V: Version>(file: &ImplFile<V>) -> usize {
    let mut count = 0;
    each_node(file, &mut |node| {
        if let Node::Pat(Pat::As { pat, .. }) = node
            && matches!(**pat, Pat::IsInst(_))
        {
            count += 1;
        }
    });
    count
}

/// `printed`, a file's printing, with each type test under `as` in
/// parentheses, and how many there are: `(:? t) as x` for `:? (t) as x`,
/// the type's own parentheses moved out around the test, so that no column
/// after them moves and the text's layout stands. F# reads a type in
/// parentheses as the type, so this is what its checker makes of a printer
/// that writes a type test there as it writes any other pattern, `(:? (t))
/// as x`; `spellings` holds FCS to reading the two alike on its rows.
fn type_tests_parenthesised(printed: &str) -> (String, usize) {
    const TEST: &str = ":? ";
    let mut out = String::with_capacity(printed.len());
    let mut count = 0;
    let mut rest = printed;
    while let Some(at) = rest.find(":? (") {
        out.push_str(&rest[..at]);
        let ty = &rest[at + TEST.len()..];
        // The type tested is in parentheses, which nest.
        let mut depth = 0usize;
        let end = ty
            .char_indices()
            .find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(i + c.len_utf8())
            })
            .expect("a type's closing parenthesis");
        let (ty, after) = ty.split_at(end);
        if after.starts_with(" as ") {
            out.push('(');
            out.push_str(TEST);
            out.push_str(&ty[1..]);
            count += 1;
        } else {
            out.push_str(TEST);
            out.push_str(ty);
        }
        rest = after;
    }
    out.push_str(rest);
    (out, count)
}

/// How many files of the default run hold each site, at one version.
struct Reach {
    lang: LanguageVersion,
    /// The sites that apply at the version.
    applies: BTreeSet<Site>,
    files: BTreeMap<Site, usize>,
    /// How many files hold each class of argument.
    arguments: BTreeMap<Argument, usize>,
    /// Each file holding [`Site::TypeTestAlias`], printed with every type
    /// test under `as` in parentheses ([`type_tests_parenthesised`]).
    type_tests_parenthesised: Vec<String>,
}

fn reach<V: Version>() -> Reach {
    let mut files = BTreeMap::new();
    let mut held = BTreeMap::new();
    let mut respelled = Vec::new();
    for file in default_files::<V>() {
        for argument in arguments(&file) {
            *held.entry(argument).or_default() += 1;
        }
        let sites = sites(&file);
        if sites.contains(&Site::TypeTestAlias) {
            let printed = print_impl_file(&file);
            let (text, count) = type_tests_parenthesised(&printed);
            assert_eq!(
                count,
                type_tests_under_as(&file),
                "the type tests under `as` of a file and of its printing:\n{text}"
            );
            assert_eq!(text.len(), printed.len(), "a text of the same layout");
            respelled.push(text);
        }
        for site in sites {
            *files.entry(site).or_default() += 1;
        }
    }
    Reach {
        lang: V::LANGUAGE,
        applies: Site::ALL.into_iter().filter(|s| s.applies::<V>()).collect(),
        files,
        arguments: held,
        type_tests_parenthesised: respelled,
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

/// The versions of `run` at which `site` applies and no file holds a counted
/// shape of it.
fn unreached(site: Site, run: &[Reach]) -> Vec<LanguageVersion> {
    run.iter()
        .filter(|r| r.applies.contains(&site))
        .filter(|r| r.files.get(&site).copied().unwrap_or(0) == 0)
        .map(|r| r.lang)
        .collect()
}

/// At each version where `site` applies, the default run holds a file with
/// a counted shape of it.
fn assert_reach(site: Site) {
    let census: Vec<String> = DEFAULT_RUN
        .iter()
        .filter(|r| r.applies.contains(&site))
        .map(|r| {
            let files = r.files.get(&site).copied().unwrap_or(0);
            format!("{}: {files}", r.lang)
        })
        .collect();
    eprintln!(
        "{site:?}: files of the default run holding a counted shape, by version: {}",
        census.join(", ")
    );
    assert!(!census.is_empty(), "{site:?} applies at no version");
    let unreached = unreached(site, &DEFAULT_RUN);
    assert!(
        unreached.is_empty(),
        "{site:?}: no file of the default run at {unreached:?}"
    );
}

/// The versions of `run` at which no file holds `argument`.
fn undrawn(argument: Argument, run: &[Reach]) -> Vec<LanguageVersion> {
    run.iter()
        .filter(|r| r.arguments.get(&argument).copied().unwrap_or(0) == 0)
        .map(|r| r.lang)
        .collect()
}

/// At each version, the default run holds a file with each class of
/// argument.
fn assert_arguments() {
    for argument in Argument::ALL {
        let census: Vec<String> = DEFAULT_RUN
            .iter()
            .map(|r| {
                let files = r.arguments.get(&argument).copied().unwrap_or(0);
                format!("{}: {files}", r.lang)
            })
            .collect();
        eprintln!(
            "{argument:?}: files of the default run holding one, by version: {}",
            census.join(", ")
        );
    }
    let undrawn: Vec<String> = Argument::ALL
        .into_iter()
        .map(|a| (a, undrawn(a, &DEFAULT_RUN)))
        .filter(|(_, versions)| !versions.is_empty())
        .map(|(a, versions)| format!("{a:?}: no file of the default run at {versions:?}"))
        .collect();
    assert!(undrawn.is_empty(), "{}", undrawn.join("\n"));
}

/// What is wrong with `reach`'s files holding a type test's alias: each
/// that FCS's checker does not reject for a type (FS0001) with its type
/// tests under `as` in parentheses, or that there is none to ask it about.
fn type_tests_unrejected(reach: &Reach) -> Vec<String> {
    let texts = &reach.type_tests_parenthesised;
    if texts.is_empty() {
        return vec![format!("{}: no file to ask about", reach.lang)];
    }
    check_text_errors(texts, reach.lang)
        .into_iter()
        .zip(texts)
        .filter(|(errors, _)| !errors.iter().any(|(code, _)| *code == 1))
        .map(|(errors, text)| format!("{}: {errors:?} of\n{text}", reach.lang))
        .collect()
}

/// A run at `V` holding no site, whose files holding a type test's alias
/// print, in parentheses, as `texts`.
fn run_of<V: Version>(texts: Vec<String>) -> Reach {
    Reach {
        lang: V::LANGUAGE,
        applies: Site::ALL.into_iter().filter(|s| s.applies::<V>()).collect(),
        files: BTreeMap::new(),
        arguments: BTreeMap::new(),
        type_tests_parenthesised: texts,
    }
}

/// Where [`type_tests_unrejected`] does not report, at `V`, a text FCS's
/// checker does not reject for a type: each row [`sites`] counts that the
/// checker reads alike, a text it rejects for a name, and a run with none.
fn unreported<V: Version>() -> Vec<String> {
    let mut texts: Vec<String> = rows::<V>()
        .iter()
        .filter(|r| matches!(r.reading, Reading::CountedAlike))
        .map(|r| type_tests_parenthesised(&print_impl_file(&r.file)).0)
        .collect();
    assert!(!texts.is_empty(), "a row counted and read alike");
    texts.push("(noSuchName)\n".to_owned());
    let mut failures = Vec::new();
    let reported = type_tests_unrejected(&run_of::<V>(texts.clone()));
    if reported.len() != texts.len() {
        failures.push(format!(
            "{}: {} of {} texts reported: {reported:?}",
            V::LANGUAGE,
            reported.len(),
            texts.len()
        ));
    }
    if type_tests_unrejected(&run_of::<V>(Vec::new())).len() != 1 {
        failures.push(format!("{}: a run with no file passes", V::LANGUAGE));
    }
    failures
}

/// Each site's reach in the default run: a generator that stops drawing a
/// site's shape at a version fails the site's test, naming the version.
mod default_run {
    use super::{
        Annotated, DEFAULT_RUN, Nested, Site, assert_arguments, assert_reach, par_map,
        type_tests_unrejected,
    };

    /// The checker grades an active pattern's arguments in the ordinary
    /// suite: the default run draws each class of them at every version,
    /// in files `every_typed_file_checks` holds to the checker.
    #[test]
    fn active_pattern_arguments() {
        assert_arguments();
    }

    /// A printer that wrote a type test under `as` in parentheses would fail
    /// `every_typed_file_checks` at every version: FCS's checker rejects each
    /// file of the default run that holds a counted shape of the site, so
    /// printed, and there is one at each version.
    #[test]
    fn a_type_test_in_parentheses_is_rejected() {
        let unrejected: Vec<String> = par_map(DEFAULT_RUN.len(), |i| {
            type_tests_unrejected(&DEFAULT_RUN[i])
        })
        .into_iter()
        .flatten()
        .collect();
        assert!(unrejected.is_empty(), "{}", unrejected.join("\n"));
    }

    #[test]
    fn unit_argument() {
        assert_reach(Site::UnitArgument);
    }

    #[test]
    fn callee() {
        assert_reach(Site::Callee);
    }

    #[test]
    fn application_head() {
        assert_reach(Site::ApplicationHead);
    }

    #[test]
    fn a_lambdas_body_that_is_a_lambda() {
        assert_reach(Site::LambdaBody(Nested::Lambda));
    }

    #[test]
    fn a_lambdas_body_that_is_a_function() {
        assert_reach(Site::LambdaBody(Nested::Function));
    }

    #[test]
    fn a_lambdas_body_that_is_an_accessor() {
        assert_reach(Site::LambdaBody(Nested::Accessor));
    }

    #[test]
    fn a_name_annotated_in_nameof() {
        assert_reach(Site::AnnotatedName(Annotated::Name));
    }

    #[test]
    fn an_operator_annotated_in_nameof() {
        assert_reach(Site::AnnotatedName(Annotated::Operator));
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

/// A site is unreached at each version where it applies and no file holds
/// it, and at no other.
#[test]
fn a_site_no_file_holds_is_unreached() {
    let mut run = vec![run_of::<V5_0>(Vec::new()), run_of::<V6_0>(Vec::new())];
    assert_eq!(
        unreached(Site::Callee, &run),
        [LanguageVersion::V5_0, LanguageVersion::V6_0]
    );
    // A variable alias's parentheses are read alike from F# 6.
    assert_eq!(
        unreached(Site::VariableAlias, &run),
        [LanguageVersion::V5_0]
    );
    run[0].files.insert(Site::Callee, 1);
    run[1].files.insert(Site::Callee, 0);
    assert_eq!(unreached(Site::Callee, &run), [LanguageVersion::V6_0]);
}

/// A class of argument is undrawn at each version where no file holds it,
/// and at no other.
#[test]
fn an_argument_no_file_holds_is_undrawn() {
    let mut run = vec![run_of::<V5_0>(Vec::new()), run_of::<V6_0>(Vec::new())];
    assert_eq!(
        undrawn(Argument::Name, &run),
        [LanguageVersion::V5_0, LanguageVersion::V6_0]
    );
    run[0].arguments.insert(Argument::Name, 1);
    run[1].arguments.insert(Argument::Name, 0);
    run[1].arguments.insert(Argument::Expression, 1);
    assert_eq!(undrawn(Argument::Name, &run), [LanguageVersion::V6_0]);
    assert_eq!(undrawn(Argument::Expression, &run), [LanguageVersion::V5_0]);
}

/// [`arguments`] reads each class off a pattern that holds it, and none off
/// one that does not: a union case's pattern, and names that are binders.
#[test]
fn arguments_are_read_off_the_pattern() {
    type P = Pat<V8_0>;
    let name = |s: &str| P::Name(path(s));
    let arg = |p: P| ExprArg::new(p).expect("an expression");
    let ctor = |head: &str, exprs: Vec<P>, last: P| P::Ctor {
        name: path(head),
        exprs: exprs.into_iter().map(arg).collect(),
        last: Box::new(last),
    };
    let read = |p: P| arguments(&match_file(p, None, unit()));
    let of = |classes: &[Argument]| classes.iter().copied().collect::<BTreeSet<_>>();
    use Argument::{BeforeAPattern, Expression, Last, Name, NameThePatternBinds, Of};
    assert_eq!(read(ctor("Some", vec![], name("x"))), of(&[]));
    assert_eq!(
        read(P::Tuple(Vec2::new(name("c"), name("y"), Vec::new()))),
        of(&[])
    );
    assert_eq!(
        read(ctor("Keep", vec![P::Const(Const::Bool(true))], name("c"))),
        of(&[Expression, BeforeAPattern, Of(Active::Keep)])
    );
    assert_eq!(
        read(ctor("Keep", vec![name("c")], name("y"))),
        of(&[Expression, BeforeAPattern, Name, Of(Active::Keep)])
    );
    assert_eq!(
        read(P::Tuple(Vec2::new(
            name("c"),
            ctor("Keep", vec![name("c")], name("y")),
            Vec::new()
        ))),
        of(&[
            Expression,
            BeforeAPattern,
            Name,
            NameThePatternBinds,
            Of(Active::Keep)
        ])
    );
    assert_eq!(
        read(ctor("DivBy", vec![], P::Const(Const::Int32(3)))),
        of(&[Expression, Last, Of(Active::DivBy)])
    );
    assert_eq!(
        read(ctor("DivBy", vec![name("a")], P::Const(Const::Unit))),
        of(&[Expression, BeforeAPattern, Name, Of(Active::DivBy)])
    );
    assert_eq!(
        read(ctor(
            "Given",
            vec![
                P::Tuple(Vec2::new(
                    P::List(Vec::new()),
                    P::Array(Vec::new()),
                    Vec::new()
                )),
                ctor("Some", vec![], ctor("Failure", vec![], name("w"))),
            ],
            name("y")
        )),
        of(&[Expression, BeforeAPattern, Name, Of(Active::Given)])
    );
    assert_eq!(
        read(ctor("Keep", vec![name("c")], name("c"))),
        of(&[
            Expression,
            BeforeAPattern,
            Name,
            NameThePatternBinds,
            Of(Active::Keep)
        ])
    );
}

/// The check of the default run's files reports a file FCS's checker does
/// not reject for a type, and a run with no file to ask about.
#[test]
fn an_unrejected_type_test_is_reported() {
    let checks: [fn() -> Vec<String>; 10] = at_each_version!(unreported);
    let failures: Vec<String> = par_map(checks.len(), |i| checks[i]())
        .into_iter()
        .flatten()
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The names a counted shape reads are none the generator binds, as a
/// value's or in the type namespace.
#[test]
fn no_drawn_name_hides_a_shape() {
    for name in ["B", "Meth", "ToString", "pick", "picker"] {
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
