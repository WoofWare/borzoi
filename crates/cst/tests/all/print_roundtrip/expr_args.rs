//! The tree's refusal of an argument a constructor pattern takes before its
//! last that F# does not read as an expression (FS0723, "Invalid argument to
//! parameterized pattern label"; [`ExprArg`]), held by two properties.
//!
//! FCS parses each argument of a constructor pattern as a pattern. Where the
//! constructor is an active pattern, it reads each argument but the last as
//! an expression, by converting the pattern it parsed (`ConvSynPatToSynExpr`,
//! which `TcPatLongIdentActivePatternCase` calls, in `CheckExpressions.fs`),
//! and the conversion refuses a pattern with no reading as an expression. A
//! constructor pattern of two arguments or more is an active pattern's
//! wherever FCS accepts it ([`only_an_active_pattern_takes_two_arguments`],
//! which pins two arguments and three over a table of what the name
//! resolves to), so FCS refuses such an argument whichever of those is in
//! scope.
//!
//! The cells are [`Shape`]s: a model of the tree's patterns that holds any
//! pattern as any argument, whatever the tree's constructors take.
//!
//! * **The tree refuses what the reference refuses.** [`unconverted`]
//!   transcribes the conversion, and [`refused`] says where FCS applies it:
//!   to each argument but the last of a constructor pattern, wherever the
//!   pattern sits in a pattern. Building a shape through the tree's
//!   constructors ([`build`]) must fail exactly when the reference refuses
//!   it, and otherwise hold the shape as given ([`shape_of`]), on every
//!   shape of up to [`TREE_SIZE`] nodes over [`compose`]'s alphabet, every
//!   kind of pattern under up to [`TREE_NESTING`] of the places a pattern
//!   holds another ([`slots`]), as an active pattern's argument and alone,
//!   each counted once and pinned by the kind the conversion refuses, and
//!   generated shapes ([`shape`]). No FCS is involved.
//! * **The reference reads as FCS does, on the domain [`cells`].** There an
//!   active pattern of the prelude, `Ap` or `Ap2`, takes its expressions
//!   from: every shape of up to [`ENUMERATED_SIZE`] nodes; every kind of
//!   pattern ([`sample`]) under up to [`NESTING`] of the places a converted
//!   pattern holds another ([`converting_slots`]); and the active pattern
//!   sits under up to [`CONTEXT_DEPTH`] of the places a pattern holds
//!   another ([`steps`]), where the pattern around it is well typed and
//!   binds as F# requires ([`is_context`], which leaves out only patterns
//!   FCS refuses for a reason of their own), and at every site of a pattern
//!   the tree has ([`sites`]). A shape FCS converts must be an expression
//!   [`expr_type`] types over the prelude's names, which are fewer than F#
//!   types; one it refuses is any at all. FCS must report FS0723 and nothing
//!   else exactly when the reference refuses, and the tree must decline the
//!   cell as
//!   [`NOT_AN_EXPRESSION`] exactly then. Each rule of the reference
//!   ([`Rules`]), changed, misreads some cell. The cells are checked at the
//!   default version, and those of [`EVERY_VERSION_GROUPS`] at every version
//!   the tree targets that reads their syntax. Each shape is printed by
//!   [`render`], whose text must lower to a pattern holding the shape
//!   ([`shape_of`]) where the tree builds it, and decline so where it does
//!   not.
//!
//! The last argument of a constructor pattern is a pattern to the tree. FCS
//! reads it as an expression where the constructor is an active pattern
//! that matches nothing after its expressions, or `nameof`, which is name
//! resolution's business (#1449): the tree admits `Eq { a = x; b = y }`,
//! which FCS refuses of such an `Eq` and accepts of a union case
//! ([`an_only_argument_is_a_pattern_unless_the_name_says_otherwise`]).

use std::collections::{BTreeMap, BTreeSet};

use borzoi_print::names::{EntityRef, Ident, LongIdent, ValueRef, VarName};
use borzoi_print::tree::{AliasPat, AsAlias, Const, ExprArg, Pat, Type};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{DefaultVersion, LanguageFeature, LanguageVersion, Version};
use proptest::prelude::*;

use super::binds_once;
use super::lower::{Decline, NOT_AN_EXPRESSION, lone_binding_pattern};
use crate::common::normalised_ast::normalise_parse;
use crate::common::par_map;

type P = Pat<DefaultVersion>;

/// A pattern of the tree's, over a closed pool of names: what a parse may
/// hold.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Shape {
    /// `_`
    Wildcard,
    /// A name or a dotted path.
    Name(&'static str),
    /// A name applied to arguments, one at least.
    Ctor(&'static str, Vec<Shape>),
    /// `1`
    Const,
    Null,
    Tuple(Vec<Shape>),
    List(Vec<Shape>),
    Array(Vec<Shape>),
    Cons(Box<Shape>, Box<Shape>),
    /// `p : _`
    Typed(Box<Shape>),
    /// `p as v`
    AsVar(Box<Shape>),
    /// `p as (q)`
    AsPat(Box<Shape>, Box<Shape>),
    Or(Box<Shape>, Box<Shape>),
    Ands(Vec<Shape>),
    /// A record pattern's fields, each of the prelude's `a` and `b`.
    Record(Vec<(&'static str, Shape)>),
    /// `:? int`
    IsInst,
}

/// The tree's kinds of pattern: [`Pat`]'s variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Wildcard,
    Name,
    Ctor,
    Const,
    Null,
    Tuple,
    List,
    Array,
    Cons,
    Typed,
    As,
    Or,
    Ands,
    Record,
    IsInst,
}

const KINDS: [Kind; 15] = [
    Kind::Wildcard,
    Kind::Name,
    Kind::Ctor,
    Kind::Const,
    Kind::Null,
    Kind::Tuple,
    Kind::List,
    Kind::Array,
    Kind::Cons,
    Kind::Typed,
    Kind::As,
    Kind::Or,
    Kind::Ands,
    Kind::Record,
    Kind::IsInst,
];

impl Shape {
    fn kind(&self) -> Kind {
        match self {
            Shape::Wildcard => Kind::Wildcard,
            Shape::Name(_) => Kind::Name,
            Shape::Ctor(..) => Kind::Ctor,
            Shape::Const => Kind::Const,
            Shape::Null => Kind::Null,
            Shape::Tuple(_) => Kind::Tuple,
            Shape::List(_) => Kind::List,
            Shape::Array(_) => Kind::Array,
            Shape::Cons(..) => Kind::Cons,
            Shape::Typed(_) => Kind::Typed,
            Shape::AsVar(..) | Shape::AsPat(..) => Kind::As,
            Shape::Or(..) => Kind::Or,
            Shape::Ands(_) => Kind::Ands,
            Shape::Record(_) => Kind::Record,
            Shape::IsInst => Kind::IsInst,
        }
    }

    /// The patterns `self` holds, in order.
    fn parts(&self) -> Vec<&Shape> {
        match self {
            Shape::Wildcard | Shape::Name(_) | Shape::Const | Shape::Null | Shape::IsInst => {
                Vec::new()
            }
            Shape::Ctor(_, ps) | Shape::Tuple(ps) | Shape::List(ps) | Shape::Array(ps) => {
                ps.iter().collect()
            }
            Shape::Ands(ps) => ps.iter().collect(),
            Shape::Cons(a, b) | Shape::AsPat(a, b) | Shape::Or(a, b) => vec![a, b],
            Shape::Typed(p) | Shape::AsVar(p) => vec![p],
            Shape::Record(fields) => fields.iter().map(|(_, p)| p).collect(),
        }
    }
}

/// What FCS's `ConvSynPatToSynExpr` makes of a pattern of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Conv {
    /// No expression: FS0723.
    Refused,
    /// An expression, whatever the pattern holds.
    Whole,
    /// An expression of the patterns it holds, each converted.
    Parts,
}

/// The reference's rules: FCS's ([`fcs_rules`]), or those with one changed
/// ([`ablations`]), to show that the domain's cells tell each apart.
#[derive(Debug, Clone)]
struct Rules {
    /// `ConvSynPatToSynExpr`'s arm for each kind of pattern.
    conv: BTreeMap<Kind, Conv>,
    /// A converted application's last argument is converted like the rest;
    /// changed, it is left as it is.
    application_converts_last: bool,
    /// A constructor pattern's last argument is a pattern; changed, it is
    /// converted like those before it.
    last_is_a_pattern: bool,
    /// The kinds of pattern whose parts FCS checks as patterns, so that it
    /// meets an active pattern in one: each that holds a pattern.
    descends: BTreeSet<Kind>,
}

/// The kinds of pattern that hold a pattern.
const HOLDERS: [Kind; 10] = [
    Kind::Ctor,
    Kind::Tuple,
    Kind::List,
    Kind::Array,
    Kind::Cons,
    Kind::Typed,
    Kind::As,
    Kind::Or,
    Kind::Ands,
    Kind::Record,
];

/// FCS's rules. `ConvSynPatToSynExpr` has an arm for a constant, a name
/// (`SynPat.Named`, and `SynPat.LongIdent` without arguments), a type
/// annotation, an application (`SynPat.LongIdent` with arguments, each
/// converted), a tuple, a list or an array, and `null`; and one for
/// parentheses, a quotation and a parse error, which the tree has no pattern
/// for. Every other pattern is FS0723.
fn fcs_rules() -> Rules {
    let conv = KINDS
        .into_iter()
        .map(|k| {
            let conv = match k {
                Kind::Name | Kind::Const | Kind::Null => Conv::Whole,
                Kind::Ctor | Kind::Tuple | Kind::List | Kind::Array | Kind::Typed => Conv::Parts,
                Kind::Wildcard
                | Kind::Cons
                | Kind::As
                | Kind::Or
                | Kind::Ands
                | Kind::Record
                | Kind::IsInst => Conv::Refused,
            };
            (k, conv)
        })
        .collect();
    Rules {
        conv,
        application_converts_last: true,
        last_is_a_pattern: true,
        descends: HOLDERS.into_iter().collect(),
    }
}

/// Each of [`fcs_rules`] changed in turn: each kind's arm to each other arm
/// (a kind that holds nothing has no [`Conv::Parts`] apart from
/// [`Conv::Whole`]), each flag flipped, and each kind not descended into.
fn ablations() -> Vec<(String, Rules)> {
    let fcs = fcs_rules();
    let mut out = Vec::new();
    for k in KINDS {
        for conv in [Conv::Refused, Conv::Whole, Conv::Parts] {
            if conv == fcs.conv[&k] || (conv == Conv::Parts && !HOLDERS.contains(&k)) {
                continue;
            }
            let mut rules = fcs.clone();
            rules.conv.insert(k, conv);
            out.push((format!("{k:?} converted as {conv:?}"), rules));
        }
    }
    out.push((
        "an application's last argument left unconverted".to_owned(),
        Rules {
            application_converts_last: false,
            ..fcs.clone()
        },
    ));
    out.push((
        "a constructor pattern's last argument converted".to_owned(),
        Rules {
            last_is_a_pattern: false,
            ..fcs.clone()
        },
    ));
    for k in HOLDERS {
        let mut rules = fcs.clone();
        rules.descends.remove(&k);
        out.push((format!("{k:?} not descended into"), rules));
    }
    out
}

/// `ConvSynPatToSynExpr`: the kind of the first pattern in `s`, as written,
/// that FCS does not read as an expression, under `rules`; none if it reads
/// `s` as one.
fn unconverted(s: &Shape, rules: &Rules) -> Option<Kind> {
    match rules.conv[&s.kind()] {
        Conv::Refused => Some(s.kind()),
        Conv::Whole => None,
        Conv::Parts => {
            let mut parts = s.parts();
            if matches!(s, Shape::Ctor(..)) && !rules.application_converts_last {
                parts.pop();
            }
            parts.into_iter().find_map(|p| unconverted(p, rules))
        }
    }
}

/// Whether FCS refuses the pattern `s` for an argument that is no
/// expression (FS0723), under `rules`, and if so the kind of the first
/// pattern its conversion refuses: `TcPat` reaches each pattern `s` holds,
/// and converts each argument of a constructor pattern but the last.
fn refused(s: &Shape, rules: &Rules) -> Option<Kind> {
    if let Shape::Ctor(_, args) = s {
        let (last, exprs) = args.split_last().expect("an argument");
        if let Some(kind) = exprs.iter().find_map(|e| unconverted(e, rules)) {
            return Some(kind);
        }
        if !rules.last_is_a_pattern {
            return unconverted(last, rules);
        }
    }
    if !rules.descends.contains(&s.kind()) {
        return None;
    }
    match s {
        Shape::Ctor(_, args) => refused(args.last().expect("an argument"), rules),
        _ => s.parts().into_iter().find_map(|p| refused(p, rules)),
    }
}

fn id(text: &str) -> Ident {
    Ident::new(text).expect("an identifier")
}

fn path(text: &str) -> LongIdent {
    LongIdent(Vec1::from_vec(text.split('.').map(id).collect()).expect("a segment"))
}

/// `s` built through the tree's constructors, or the argument
/// [`ExprArg::new`] refuses.
fn build(s: &Shape) -> Result<P, Box<P>> {
    let all = |ps: &[Shape]| ps.iter().map(build).collect::<Result<Vec<P>, _>>();
    let boxed = |p: &Shape| build(p).map(Box::new);
    Ok(match s {
        Shape::Wildcard => Pat::Wildcard,
        Shape::Name(n) => Pat::Name(ValueRef::Plain(path(n))),
        Shape::Ctor(head, args) => {
            let (last, exprs) = args.split_last().expect("an argument");
            let exprs = exprs
                .iter()
                .map(|e| {
                    let e = build(e)?;
                    ExprArg::new(e.clone()).inspect_err(|back| {
                        assert_eq!(**back, e, "the tree hands back another pattern");
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Pat::Ctor {
                name: ValueRef::Plain(path(head)),
                exprs,
                last: boxed(last)?,
            }
        }
        Shape::Const => Pat::Const(Const::Int32(1)),
        Shape::Null => Pat::Null,
        Shape::Tuple(ps) => Pat::Tuple(Vec2::from_vec(all(ps)?).expect("two")),
        Shape::List(ps) => Pat::List(all(ps)?),
        Shape::Array(ps) => Pat::Array(all(ps)?),
        Shape::Cons(head, tail) => Pat::Cons {
            head: boxed(head)?,
            tail: boxed(tail)?,
        },
        Shape::Typed(p) => Pat::Typed {
            pat: boxed(p)?,
            ty: Type::Anon,
        },
        Shape::AsVar(p) => Pat::As {
            pat: boxed(p)?,
            alias: AsAlias::Var(VarName::new(id("v")).expect("a variable")),
        },
        Shape::AsPat(p, q) => Pat::As {
            pat: boxed(p)?,
            alias: AsAlias::Pat(
                AliasPat::new(binds_once::alias_gate(), build(q)?)
                    .expect("an alias the tree admits"),
            ),
        },
        Shape::Or(l, r) => Pat::Or(boxed(l)?, boxed(r)?),
        Shape::Ands(ps) => Pat::Ands(Vec2::from_vec(all(ps)?).expect("two")),
        Shape::Record(fields) => Pat::Record(
            Vec1::from_vec(
                fields
                    .iter()
                    .map(|(f, p)| Ok((path(f), build(p)?)))
                    .collect::<Result<Vec<_>, Box<P>>>()?,
            )
            .expect("a field"),
        ),
        Shape::IsInst => Pat::IsInst(Type::Name(EntityRef::Plain(path("int")))),
    })
}

/// Every name a shape spells: a pattern's, a constructor's and a record
/// field's.
const NAMES: [&str; 13] = [
    "x", "y", "A", "N.v", "One", "Ap", "Ap2", "add", "Eq", "Part", "nameof", "a", "b",
];

/// The shape the tree's pattern `p` holds, read through the tree's
/// accessors: [`build`]'s inverse. It names every variant, so a variant the
/// tree gains has no shape until this module gives it one.
fn shape_of(p: &P) -> Shape {
    let all = |ps: &[P]| ps.iter().map(shape_of).collect::<Vec<_>>();
    let boxed = |p: &P| Box::new(shape_of(p));
    // A name of the shapes' is the path of its segments, so `N.v` is two
    // identifiers and not one holding a dot.
    let spelled = |path: &LongIdent| {
        let segments: Vec<&str> = path.segments().iter().map(Ident::as_str).collect();
        NAMES
            .into_iter()
            .find(|n| n.split('.').eq(segments.iter().copied()))
            .unwrap_or_else(|| panic!("no shape spells the path {segments:?}"))
    };
    let named = |name: &ValueRef| match name {
        ValueRef::Plain(path) => spelled(path),
        ValueRef::Global(_) => panic!("no shape spells a name from `global`"),
    };
    match p {
        Pat::Wildcard => Shape::Wildcard,
        Pat::Name(name) => Shape::Name(named(name)),
        Pat::Ctor { name, exprs, last } => Shape::Ctor(
            named(name),
            super::ctor_args(exprs, last).map(shape_of).collect(),
        ),
        Pat::Const(c) => {
            assert_eq!(*c, Const::Int32(1), "no shape holds this constant");
            Shape::Const
        }
        Pat::Null => Shape::Null,
        Pat::Tuple(ps) => Shape::Tuple(all(ps.as_slice())),
        Pat::List(ps) => Shape::List(all(ps)),
        Pat::Array(ps) => Shape::Array(all(ps)),
        Pat::Cons { head, tail } => Shape::Cons(boxed(head), boxed(tail)),
        Pat::Typed { pat, ty } => {
            assert_eq!(*ty, Type::Anon, "no shape holds this annotation");
            Shape::Typed(boxed(pat))
        }
        Pat::As { pat, alias } => match alias {
            AsAlias::Var(v) => {
                assert_eq!(v.as_str(), "v", "no shape binds this alias");
                Shape::AsVar(boxed(pat))
            }
            AsAlias::Pat(q) => Shape::AsPat(boxed(pat), boxed(q.pat())),
        },
        Pat::Or(l, r) => Shape::Or(boxed(l), boxed(r)),
        Pat::Ands(ps) => Shape::Ands(all(ps.as_slice())),
        Pat::Record(fields) => Shape::Record(
            fields
                .as_slice()
                .iter()
                .map(|(f, p)| (spelled(f), shape_of(p)))
                .collect(),
        ),
        Pat::IsInst(ty) => {
            assert_eq!(
                *ty,
                Type::Name(EntityRef::Plain(path("int"))),
                "no shape tests this type"
            );
            Shape::IsInst
        }
    }
}

/// `s` in F#, every pattern that holds another parenthesised.
fn render(s: &Shape) -> String {
    let all = |ps: &[Shape], sep: &str| ps.iter().map(render).collect::<Vec<_>>().join(sep);
    // `:? t as x` binds `x` at `t` only where the type test is bare, which
    // is the tree's.
    let aliased = |p: &Shape| match p {
        Shape::IsInst => ":? int".to_owned(),
        _ => render(p),
    };
    match s {
        Shape::Wildcard => "_".to_owned(),
        Shape::Name(n) => (*n).to_owned(),
        Shape::Ctor(head, args) => format!("({head} {})", all(args, " ")),
        Shape::Const => "1".to_owned(),
        Shape::Null => "null".to_owned(),
        Shape::Tuple(ps) => format!("({})", all(ps, ", ")),
        Shape::List(ps) => format!("[{}]", all(ps, "; ")),
        Shape::Array(ps) => format!("[|{}|]", all(ps, "; ")),
        Shape::Cons(head, tail) => format!("({} :: {})", render(head), render(tail)),
        Shape::Typed(p) => format!("({} : _)", render(p)),
        Shape::AsVar(p) => format!("({} as v)", aliased(p)),
        Shape::AsPat(p, q) => format!("({} as ({}))", aliased(p), render(q)),
        Shape::Or(l, r) => format!("({} | {})", render(l), render(r)),
        Shape::Ands(ps) => format!("({})", all(ps, " & ")),
        Shape::Record(fields) => format!(
            "{{ {} }}",
            fields
                .iter()
                .map(|(f, p)| format!("{f} = {}", render(p)))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        Shape::IsInst => "(:? int)".to_owned(),
    }
}

/// Whether [`AliasPat`] takes `s`: any pattern but a variable.
fn is_alias(s: &Shape) -> bool {
    !matches!(s, Shape::Name(n) if VarName::new(id(n)).is_ok())
}

/// A leaf of each kind that has one, and of each spelling of a name FCS
/// parses apart: a variable (`SynPat.Named`), a name leading with a capital
/// and a dotted one (`SynPat.LongIdent`).
fn leaves() -> Vec<Shape> {
    vec![
        Shape::Wildcard,
        Shape::Name("x"),
        Shape::Name("A"),
        Shape::Name("N.v"),
        Shape::Const,
        Shape::Null,
        Shape::IsInst,
        Shape::List(Vec::new()),
    ]
}

/// Every shape of `n` nodes, built from `smaller`, every one of fewer by
/// size: each kind of pattern over each of fewer nodes, a constructor of
/// one, two and three arguments among them.
fn compose(n: usize, smaller: &[Vec<Shape>], out: &mut dyn FnMut(Shape)) {
    let boxed = |p: &Shape| Box::new(p.clone());
    if n == 1 {
        leaves().into_iter().for_each(&mut *out);
    }
    if n >= 2 {
        for p in &smaller[n - 1] {
            out(Shape::Typed(boxed(p)));
            out(Shape::Ctor("One", vec![p.clone()]));
            out(Shape::List(vec![p.clone()]));
            out(Shape::Array(vec![p.clone()]));
            out(Shape::Record(vec![("a", p.clone())]));
            out(Shape::AsVar(boxed(p)));
        }
    }
    for i in 1..n.saturating_sub(1) {
        let j = n - 1 - i;
        for p in &smaller[i] {
            for q in &smaller[j] {
                let both = || vec![p.clone(), q.clone()];
                out(Shape::Tuple(both()));
                out(Shape::Ands(both()));
                out(Shape::Or(boxed(p), boxed(q)));
                out(Shape::Cons(boxed(p), boxed(q)));
                out(Shape::List(both()));
                out(Shape::Array(both()));
                out(Shape::Ctor("Ap", both()));
                out(Shape::Ctor("add", both()));
                if is_alias(q) {
                    out(Shape::AsPat(boxed(p), boxed(q)));
                }
                out(Shape::Record(vec![("a", p.clone()), ("b", q.clone())]));
            }
        }
    }
    for i in 1..n {
        for j in 1..n {
            let Some(k) = (n - 1).checked_sub(i + j).filter(|k| *k >= 1) else {
                continue;
            };
            for p in &smaller[i] {
                for q in &smaller[j] {
                    for r in &smaller[k] {
                        let three = || vec![p.clone(), q.clone(), r.clone()];
                        out(Shape::Tuple(three()));
                        out(Shape::Ctor("Ap2", three()));
                    }
                }
            }
        }
    }
}

/// Every shape of up to `max` nodes, by size (index 0 empty).
fn up_to(max: usize) -> Vec<Vec<Shape>> {
    let mut by_size = vec![Vec::new()];
    for n in 1..=max {
        let mut these = Vec::new();
        compose(n, &by_size, &mut |s| these.push(s));
        by_size.push(these);
    }
    by_size
}

/// Calls `f` on every shape of up to `max` nodes, keeping only the smaller
/// ones.
fn for_each_up_to(max: usize, f: &mut dyn FnMut(&Shape)) {
    let smaller = up_to(max - 1);
    smaller.iter().flatten().for_each(&mut *f);
    compose(max, &smaller, &mut |s| f(&s));
}

/// A small pattern of each kind, the names in it the prelude's values.
fn sample(kind: Kind) -> Shape {
    let x = || Shape::Name("x");
    let boxed = || Box::new(x());
    match kind {
        Kind::Wildcard => Shape::Wildcard,
        Kind::Name => x(),
        Kind::Ctor => Shape::Ctor("One", vec![x()]),
        Kind::Const => Shape::Const,
        Kind::Null => Shape::Null,
        Kind::Tuple => Shape::Tuple(vec![x(), x()]),
        Kind::List => Shape::List(vec![x()]),
        Kind::Array => Shape::Array(vec![x()]),
        Kind::Cons => Shape::Cons(boxed(), boxed()),
        Kind::Typed => Shape::Typed(boxed()),
        Kind::As => Shape::AsVar(boxed()),
        Kind::Or => Shape::Or(boxed(), boxed()),
        Kind::Ands => Shape::Ands(vec![x(), x()]),
        Kind::Record => Shape::Record(vec![("a", x())]),
        Kind::IsInst => Shape::IsInst,
    }
}

/// A place a pattern holds another: the pattern around the hole `·`, its
/// other parts `o`.
#[derive(Clone, Copy)]
struct Slot {
    label: &'static str,
    kind: Kind,
    wrap: fn(Shape, Shape) -> Shape,
}

/// Every place a pattern holds another: each part of each kind that holds
/// one. A list's two elements are both the hole, as they are of one type.
fn slots() -> Vec<Slot> {
    let slot = |label, kind, wrap| Slot { label, kind, wrap };
    vec![
        slot("(·, o)", Kind::Tuple, |h, o| Shape::Tuple(vec![h, o])),
        slot("(o, ·)", Kind::Tuple, |h, o| Shape::Tuple(vec![o, h])),
        slot("[·]", Kind::List, |h, _| Shape::List(vec![h])),
        slot("[·; ·]", Kind::List, |h, _| {
            Shape::List(vec![h.clone(), h])
        }),
        slot("[|·|]", Kind::Array, |h, _| Shape::Array(vec![h])),
        slot("(· : _)", Kind::Typed, |h, _| Shape::Typed(Box::new(h))),
        slot("(One ·)", Kind::Ctor, |h, _| Shape::Ctor("One", vec![h])),
        slot("(add · o)", Kind::Ctor, |h, o| {
            Shape::Ctor("add", vec![h, o])
        }),
        slot("(add o ·)", Kind::Ctor, |h, o| {
            Shape::Ctor("add", vec![o, h])
        }),
        slot("(· :: o)", Kind::Cons, |h, o| {
            Shape::Cons(Box::new(h), Box::new(o))
        }),
        slot("(o :: ·)", Kind::Cons, |h, o| {
            Shape::Cons(Box::new(o), Box::new(h))
        }),
        slot("(· as v)", Kind::As, |h, _| Shape::AsVar(Box::new(h))),
        slot("(· as (o))", Kind::As, |h, o| {
            Shape::AsPat(Box::new(h), Box::new(o))
        }),
        slot("(o as (·))", Kind::As, |h, o| {
            Shape::AsPat(Box::new(o), Box::new(h))
        }),
        slot("(· | o)", Kind::Or, |h, o| {
            Shape::Or(Box::new(h), Box::new(o))
        }),
        slot("(o | ·)", Kind::Or, |h, o| {
            Shape::Or(Box::new(o), Box::new(h))
        }),
        slot("(· & o)", Kind::Ands, |h, o| Shape::Ands(vec![h, o])),
        slot("(o & ·)", Kind::Ands, |h, o| Shape::Ands(vec![o, h])),
        slot("{ a = · }", Kind::Record, |h, _| {
            Shape::Record(vec![("a", h)])
        }),
        slot("{ a = o; b = · }", Kind::Record, |h, o| {
            Shape::Record(vec![("a", o), ("b", h)])
        }),
    ]
}

/// The slots of the kinds FCS converts by their parts: the places a
/// converted pattern holds another.
fn converting_slots() -> Vec<Slot> {
    let fcs = fcs_rules();
    slots()
        .into_iter()
        .filter(|s| fcs.conv[&s.kind] == Conv::Parts)
        .collect()
}

/// Calls `f` on `inner` under each list of up to `depth` of `slots`, each
/// slot's other parts `other`, with the list's labels from the outermost. A
/// slot that would make a variable the alias of `p as (q)` is passed over:
/// that is `p as v`.
fn for_each_nesting(
    slots: &[Slot],
    depth: usize,
    other: &Shape,
    inner: &Shape,
    labels: &mut Vec<&'static str>,
    f: &mut dyn FnMut(&[&'static str], &Shape),
) {
    f(labels, inner);
    if depth == 0 {
        return;
    }
    for slot in slots {
        let wrapped = (slot.wrap)(inner.clone(), other.clone());
        if matches!(&wrapped, Shape::AsPat(_, alias) if !is_alias(alias)) {
            continue;
        }
        labels.insert(0, slot.label);
        for_each_nesting(slots, depth - 1, other, &wrapped, labels, f);
        labels.remove(0);
    }
}

/// The largest shape the tree is held to the reference on.
const TREE_SIZE: usize = 5;
/// The most places nested around each kind of pattern the tree is held to
/// the reference on.
const TREE_NESTING: usize = 3;

/// Whether the tree builds `s`, checked against `expected`, the kind of
/// pattern the reference refuses in it; a failure's description otherwise.
fn tree_agrees(s: &Shape, expected: Option<Kind>) -> Result<bool, String> {
    match (build(s), expected) {
        (Ok(p), Some(kind)) => Err(format!(
            "built, the reference refuses a pattern of kind {kind:?}: {p:?}"
        )),
        (Err(e), None) => Err(format!("refuses {e:?}, the reference admits: {s:?}")),
        (Ok(p), None) if shape_of(&p) != *s => Err(format!("{s:?} built as {p:?}")),
        (Ok(_), None) => Ok(true),
        (Err(_), Some(_)) => Ok(false),
    }
}

/// The tree builds a shape exactly when the reference admits it, holding the
/// pattern it was given in each argument ([`shape_of`] reads the shape back).
/// The shapes are pinned by the kind of the first pattern the conversion
/// refuses (`None`: a shape the reference admits) and by whether the tree
/// builds them: it builds every shape the reference admits and none it
/// refuses. The counts are of distinct shapes: the enumeration draws each
/// once, and the nestings draw some shapes in several ways.
#[test]
fn the_tree_refuses_what_the_reference_refuses() {
    let fcs_rules = fcs_rules();
    let mut failures = Vec::new();
    // (how the shapes are drawn, the kind the conversion refuses, whether
    // the tree builds it) -> shapes.
    let mut census: BTreeMap<(&str, Option<Kind>, bool), usize> = BTreeMap::new();
    // Each way of drawing counts a shape once: `check` says whether `s` is
    // new to its way.
    let mut seen: BTreeSet<(&str, Shape)> = BTreeSet::new();
    let mut check = |drawn: &'static str, s: &Shape| -> bool {
        if !seen.insert((drawn, s.clone())) {
            return false;
        }
        let kind = refused(s, &fcs_rules);
        match tree_agrees(s, kind) {
            Ok(built) => *census.entry((drawn, kind, built)).or_default() += 1,
            Err(why) => failures.push(why),
        }
        true
    };
    for_each_up_to(TREE_SIZE, &mut |s| {
        assert!(check("enumerated", s), "enumerated twice: {s:?}");
    });
    let all = slots();
    for kind in KINDS {
        for other in [Shape::Name("x"), Shape::Wildcard] {
            for_each_nesting(
                &all,
                TREE_NESTING,
                &other,
                &sample(kind),
                &mut Vec::new(),
                &mut |_, inner| {
                    check(
                        "nested",
                        &Shape::Ctor("Ap", vec![inner.clone(), Shape::Wildcard]),
                    );
                    check("nested", inner);
                },
            );
        }
    }
    assert!(failures.is_empty(), "{}", binds_once::report(&failures));
    eprintln!(
        "(drawn, the kind the conversion refuses, the tree builds it) -> shapes: {census:#?}"
    );
    let pinned: BTreeMap<(&str, Option<Kind>, bool), usize> = BTreeMap::from([
        (("enumerated", None, true), 255_064),
        (("enumerated", Some(Kind::Wildcard), false), 10_112),
        (("enumerated", Some(Kind::Cons), false), 1_024),
        (("enumerated", Some(Kind::As), false), 4_736),
        (("enumerated", Some(Kind::Or), false), 1_024),
        (("enumerated", Some(Kind::Ands), false), 1_024),
        (("enumerated", Some(Kind::Record), false), 4_864),
        (("enumerated", Some(Kind::IsInst), false), 10_112),
        (("nested", None, true), 183_513),
        (("nested", Some(Kind::Wildcard), false), 39_304),
        (("nested", Some(Kind::Cons), false), 40_647),
        (("nested", Some(Kind::As), false), 48_216),
        (("nested", Some(Kind::Or), false), 40_647),
        (("nested", Some(Kind::Ands), false), 40_647),
        (("nested", Some(Kind::Record), false), 38_964),
        (("nested", Some(Kind::IsInst), false), 2_184),
    ]);
    assert_eq!(census, pinned);
}

/// A shape: any of the tree's kinds of pattern over any, to a depth.
fn shape() -> BoxedStrategy<Shape> {
    let leaf = prop::sample::select(leaves());
    leaf.prop_recursive(5, 48, 3, |inner| {
        let b = inner.clone().prop_map(Box::new);
        let some = |n| prop::collection::vec(inner.clone(), n);
        prop_oneof![
            (
                prop::sample::select(vec!["One", "Ap", "Ap2", "add"]),
                some(1..=3)
            )
                .prop_map(|(head, args)| Shape::Ctor(head, args)),
            some(2..=3).prop_map(Shape::Tuple),
            some(0..=2).prop_map(Shape::List),
            some(0..=2).prop_map(Shape::Array),
            (b.clone(), b.clone()).prop_map(|(h, t)| Shape::Cons(h, t)),
            b.clone().prop_map(Shape::Typed),
            b.clone().prop_map(Shape::AsVar),
            (b.clone(), b.clone())
                .prop_filter("an alias that is a variable", |(_, q)| is_alias(q))
                .prop_map(|(p, q)| Shape::AsPat(p, q)),
            (b.clone(), b.clone()).prop_map(|(l, r)| Shape::Or(l, r)),
            some(2..=3).prop_map(Shape::Ands),
            (inner.clone(), prop::option::of(inner.clone())).prop_map(|(p, q)| {
                Shape::Record(
                    std::iter::once(("a", p))
                        .chain(q.map(|q| ("b", q)))
                        .collect(),
                )
            }),
        ]
    })
    .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 4096,
        ..ProptestConfig::default()
    })]

    #[test]
    fn generated_shapes_are_refused_as_the_reference_refuses(s in shape()) {
        if let Err(why) = tree_agrees(&s, refused(&s, &fcs_rules())) {
            prop_assert!(false, "{}", why);
        }
    }
}

/// A type of the domain's expressions.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ExprTy {
    Int,
    /// The prelude's union `U`.
    U,
    /// `null`'s.
    Null,
    Tuple(Vec<ExprTy>),
    /// A list's, with its elements' if it has any.
    List(Option<Box<ExprTy>>),
    Array(Option<Box<ExprTy>>),
    /// The prelude's union `O<'a>`.
    One(Box<ExprTy>),
}

/// The type of the pattern `s` read as an expression over the prelude's
/// names, if it is one F# types whatever it infers: a list's elements are of
/// one type, spelled alike.
fn expr_type(s: &Shape) -> Option<ExprTy> {
    let elements = |es: &[Shape]| -> Option<Option<Box<ExprTy>>> {
        let mut types = es.iter().map(expr_type);
        let Some(first) = types.next() else {
            return Some(None);
        };
        let first = first?;
        for t in types {
            if t? != first {
                return None;
            }
        }
        Some(Some(Box::new(first)))
    };
    match s {
        Shape::Name("x" | "N.v") | Shape::Const => Some(ExprTy::Int),
        Shape::Name("A") => Some(ExprTy::U),
        Shape::Null => Some(ExprTy::Null),
        Shape::Tuple(es) => Some(ExprTy::Tuple(
            es.iter().map(expr_type).collect::<Option<_>>()?,
        )),
        Shape::List(es) => Some(ExprTy::List(elements(es)?)),
        Shape::Array(es) => Some(ExprTy::Array(elements(es)?)),
        Shape::Typed(e) => expr_type(e),
        Shape::Ctor("One", args) => match args.as_slice() {
            [e] => Some(ExprTy::One(Box::new(expr_type(e)?))),
            _ => None,
        },
        Shape::Ctor("add", args) => match args.as_slice() {
            [a, b] => {
                expr_type(a)?;
                expr_type(b)?;
                Some(ExprTy::Int)
            }
            _ => None,
        },
        _ => None,
    }
}

/// Whether `e` is an expression of the domain: one FCS refuses to convert,
/// which it reads no further, or one it converts that is well typed.
fn is_domain_expression(e: &Shape) -> bool {
    unconverted(e, &fcs_rules()).is_some() || expr_type(e).is_some()
}

/// What the cells' names refer to, beside [`binds_once::PRELUDE`]'s: `N.v`
/// is a value in a module, and `add` a function of two arguments. `Part` is
/// an active pattern that may match nothing after its expression, and `Two`,
/// `Ex` and `Ex2` are a union case of two fields and exceptions of one and
/// two.
const PRELUDE: &str = "module N =
    let v = 1
let add (a : 'a) (b : 'b) = 0
let (|Part|_|) (e : 'e) (v : 'v) = Some v
let (|Even|Odd|) (v : int) = if v % 2 = 0 then Even else Odd
type O2<'a, 'b> = | Two of 'a * 'b
exception Ex of int
exception Ex2 of int * int
";

/// FCS's error codes for each of `texts` at `lang`, checked as one file
/// after the preludes.
fn fcs_codes_at(texts: &[String], lang: LanguageVersion) -> Vec<Vec<i64>> {
    let prelude = format!("{}{PRELUDE}", binds_once::PRELUDE);
    binds_once::fcs_codes_under(&prelude, texts, lang)
}

/// The largest shape an active pattern takes as its one expression.
const ENUMERATED_SIZE: usize = 4;
/// The largest shape `Ap2` takes as either of its expressions.
const ENUMERATED_PAIR_SIZE: usize = 2;
/// The most converting places nested around each kind of pattern.
const NESTING: usize = 2;
/// The most places nested around an active pattern.
const CONTEXT_DEPTH: usize = 2;
/// The largest shape an active pattern under one place takes.
const CONTEXT_SIZE: usize = 2;

/// One cell: how its pattern is drawn, its site, its text in a declaration
/// named `{g}`, and its pattern.
#[derive(Debug, Clone)]
struct Cell {
    group: &'static str,
    site: &'static str,
    text: String,
    pat: Shape,
}

/// `Ap e _`: the prelude's active pattern of one expression, matching
/// anything.
fn ap(e: Shape) -> Shape {
    Shape::Ctor("Ap", vec![e, Shape::Wildcard])
}

/// The site of a `match`'s clause.
fn match_site() -> &'static str {
    binds_once::SITES
        .iter()
        .find(|(site, ..)| *site == "match")
        .expect("a match site")
        .1
}

/// Whether a pattern of type `list` may be `s`, a pattern of the contexts.
fn may_be_a_list(s: &Shape) -> bool {
    match s {
        Shape::Wildcard | Shape::List(_) | Shape::Cons(..) => true,
        Shape::Ctor("Ap", args) => may_be_a_list(args.last().expect("an argument")),
        Shape::Typed(p) | Shape::AsVar(p) => may_be_a_list(p),
        Shape::AsPat(a, b) | Shape::Or(a, b) => may_be_a_list(a) && may_be_a_list(b),
        Shape::Ands(ps) => ps.iter().all(may_be_a_list),
        _ => false,
    }
}

/// How many variables `s` binds: its `as` aliases that are one, but for
/// those in a constructor pattern's arguments before the last, which F# reads
/// as expressions and which bind nothing.
fn variables(s: &Shape) -> usize {
    let binding = match s {
        Shape::Ctor(_, args) => vec![args.last().expect("an argument")],
        _ => s.parts(),
    };
    usize::from(matches!(s, Shape::AsVar(..))) + binding.into_iter().map(variables).sum::<usize>()
}

/// Whether the context `s`, patterns around an active pattern with `_` for
/// their other parts, is well typed and binds as F# requires: a cons's tail
/// is a list, the one name the contexts bind is bound once, and an
/// or-pattern's sides bind nothing. FCS refuses each pattern this leaves out
/// for a reason of its own
/// ([`a_pattern_the_contexts_leave_out_is_refused_otherwise`]).
fn is_context(s: &Shape) -> bool {
    fn well_typed(s: &Shape) -> bool {
        let here = match s {
            Shape::Cons(_, tail) => may_be_a_list(tail),
            Shape::Or(l, r) => variables(l) + variables(r) == 0,
            _ => true,
        };
        here && match s {
            // An active pattern's expressions are the domain's.
            Shape::Ctor("Ap", args) => well_typed(args.last().expect("an argument")),
            _ => s.parts().into_iter().all(well_typed),
        }
    }
    variables(s) <= 1 && well_typed(s)
}

/// The places a pattern holds a pattern, for the contexts: every slot but an
/// application's, and an active pattern's last argument.
fn steps() -> Vec<Slot> {
    slots()
        .into_iter()
        .filter(|s| !s.label.contains("add"))
        .chain([Slot {
            label: "(Ap x ·)",
            kind: Kind::Ctor,
            wrap: |h, _| Shape::Ctor("Ap", vec![Shape::Name("x"), h]),
        }])
        .collect()
}

/// Every pattern the contexts draw around an active pattern, by its group
/// of cells: `Ap` taking `x` and taking `_` under each list of up to
/// [`CONTEXT_DEPTH`] of [`steps`], and `Ap` taking each expression of the
/// domain of up to [`CONTEXT_SIZE`] nodes under each one step, the other
/// parts `_`. Those that are contexts ([`is_context`]) are cells.
fn around_an_active_pattern() -> Vec<(&'static str, Shape)> {
    let mut out = Vec::new();
    let mut under = |group: &'static str, depth: usize, e: &Shape| {
        for_each_nesting(
            &steps(),
            depth,
            &Shape::Wildcard,
            &ap(e.clone()),
            &mut Vec::new(),
            &mut |labels, pat| {
                if !labels.is_empty() {
                    out.push((group, pat.clone()));
                }
            },
        );
    };
    for e in [Shape::Name("x"), Shape::Wildcard] {
        under("in a context", CONTEXT_DEPTH, &e);
    }
    for e in up_to(CONTEXT_SIZE)
        .iter()
        .flatten()
        .filter(|e| is_domain_expression(e))
    {
        under("enumerated in a context", 1, e);
    }
    out
}

/// Every site of a pattern the tree has, by name, with [`binds_once::HOLE`]
/// where its pattern goes: each site of one pattern, a `let!`'s among them
/// ([`binds_once::SITES`]); each site of parameters, with one parameter
/// ([`binds_once::PARAM_SITES`]); and a `let!`'s `and!`, which shares its
/// names with the `let!` before it.
fn sites() -> Vec<(&'static str, &'static str)> {
    const AND_BANG: (&str, &str) = (
        "and!",
        "let {g} =\n    bld {\n        let! _ = failwith \"\"\n        and! ⟨h⟩ = failwith \"\"\n        return 0\n    }",
    );
    binds_once::SITES
        .iter()
        .map(|(site, template, _)| (*site, *template))
        .chain(binds_once::PARAM_SITES.iter().copied())
        .chain([AND_BANG])
        .collect()
}

/// The site `template` holding `pat`, in a declaration named `{g}`.
fn text_at(template: &str, pat: &Shape) -> String {
    template
        .replace(binds_once::HOLE, &render(pat))
        .replace(binds_once::TYPE, "int")
}

/// Every cell of the domain.
fn cells() -> Vec<Cell> {
    let mut out: Vec<Cell> = Vec::new();
    let mut seen: BTreeMap<(&'static str, String), Shape> = BTreeMap::new();
    let mut at = |group: &'static str, site: &'static str, template: &str, pat: &Shape| {
        let text = text_at(template, pat);
        // Two shapes that differ must not render alike, or the second would
        // go unchecked.
        if let Some(first) = seen.insert((site, text.clone()), pat.clone()) {
            assert_eq!(&first, pat, "two shapes render as {text:?}");
            return;
        }
        out.push(Cell {
            group,
            site,
            text,
            pat: pat.clone(),
        });
    };
    let matched = match_site();
    let x = || Shape::Name("x");
    for kind in KINDS {
        for_each_nesting(
            &converting_slots(),
            NESTING,
            &x(),
            &sample(kind),
            &mut Vec::new(),
            &mut |_, e| {
                assert!(is_domain_expression(e), "ill typed: {e:?}");
                at("nested", "match", matched, &ap(e.clone()));
            },
        );
    }
    for (group, pat) in around_an_active_pattern() {
        if is_context(&pat) {
            at(group, "match", matched, &pat);
        }
    }
    let by_size = up_to(ENUMERATED_SIZE);
    let enumerated = |max: usize| {
        by_size[..=max]
            .iter()
            .flatten()
            .filter(|e| is_domain_expression(e))
    };
    for e in enumerated(ENUMERATED_SIZE) {
        at("enumerated", "match", matched, &ap(e.clone()));
    }
    let mut pair = |e: &Shape, f: &Shape| {
        let args = vec![e.clone(), f.clone(), Shape::Wildcard];
        at(
            "enumerated in a pair",
            "match",
            matched,
            &Shape::Ctor("Ap2", args),
        );
    };
    for e in enumerated(ENUMERATED_PAIR_SIZE) {
        pair(e, &x());
        pair(&x(), e);
    }
    for e in enumerated(1) {
        for f in enumerated(1) {
            pair(e, f);
        }
    }
    for e in enumerated(1) {
        for (site, template) in sites() {
            at("at a site", site, template, &ap(e.clone()));
        }
    }
    out
}

/// The groups of cells checked at every version: each kind of pattern as an
/// active pattern's expression, alone and under converting places, and an
/// active pattern taking `x` and taking `_` under the places of a pattern.
const EVERY_VERSION_GROUPS: [&str; 2] = ["nested", "in a context"];

/// Whether `s` holds an `as` whose alias is a pattern, which F# reads from
/// F# 6.
fn holds_alias_pattern(s: &Shape) -> bool {
    matches!(s, Shape::AsPat(..)) || s.parts().into_iter().any(holds_alias_pattern)
}

/// The tree's reading of the pattern `s`: the pattern [`lone_binding_pattern`]
/// lowers its text to, or its decline.
fn lowered(s: &Shape) -> Result<P, Decline> {
    let text = format!("let ({}) = 0", render(s));
    let parse = borzoi_cst::parser::parse(&text);
    assert!(parse.errors.is_empty(), "{text:?}: {:?}", parse.errors);
    lone_binding_pattern::<DefaultVersion>(&normalise_parse(&parse))
}

/// The largest shape whose lowering is read back.
const LOWERED_SIZE: usize = 4;

/// [`render`]'s text for a shape lowers to a pattern holding that shape
/// ([`shape_of`]), so a cell's text is its shape's, where the tree builds
/// the shape; where it refuses it, the text declines as
/// [`NOT_AN_EXPRESSION`].
#[test]
fn every_shape_lowers_to_itself() {
    let mut failures = Vec::new();
    // Whether the tree builds it -> shapes.
    let mut census: BTreeMap<bool, usize> = BTreeMap::new();
    let mut check = |s: &Shape| {
        let lowered = lowered(s);
        let expected = build(s).map(|_| s.clone()).map_err(|_| NOT_AN_EXPRESSION);
        *census.entry(expected.is_ok()).or_default() += 1;
        if lowered.as_ref().map(shape_of).map_err(|d| *d) != expected {
            failures.push(format!("{}: lowers to {lowered:?}", render(s)));
        }
    };
    for_each_up_to(LOWERED_SIZE, &mut check);
    for cell in cells() {
        check(&cell.pat);
    }
    assert!(failures.is_empty(), "{}", binds_once::report(&failures));
    for built in [true, false] {
        assert!(
            census.get(&built).copied().unwrap_or(0) > 0,
            "no shape the tree builds: {built}: {census:?}"
        );
    }
}

#[test]
fn the_reference_reads_as_fcs_on_the_domain() {
    let cells = cells();
    let chunks: Vec<&[Cell]> = cells.chunks(binds_once::CELLS_PER_FILE).collect();
    let checked = par_map(chunks.len(), |i| {
        let texts: Vec<String> = chunks[i].iter().map(|c| c.text.clone()).collect();
        fcs_codes_at(&texts, DefaultVersion::LANGUAGE)
    });
    let fcs_rules = fcs_rules();
    let ablations = ablations();
    let mut failures = Vec::new();
    // (group, site, FCS refuses) -> cells.
    let mut census: BTreeMap<(&str, &str, bool), usize> = BTreeMap::new();
    // How many cells each reference with one rule changed misreads.
    let mut misread: BTreeMap<&str, usize> =
        ablations.iter().map(|(r, _)| (r.as_str(), 0)).collect();
    for (cells, codes) in chunks.iter().zip(checked) {
        for (cell, codes) in cells.iter().zip(codes) {
            let text = cell.text.replace("{g}", "g");
            if codes.iter().any(|c| *c != 723) {
                failures.push(format!(
                    "{}, {}: FCS reports {codes:?}, not only FS0723: {text}",
                    cell.group, cell.site
                ));
                continue;
            }
            let fcs = !codes.is_empty();
            *census.entry((cell.group, cell.site, fcs)).or_default() += 1;
            let reference = refused(&cell.pat, &fcs_rules).is_some();
            let verdict = binds_once::tree_verdict(&text).err();
            let expected = reference.then_some(NOT_AN_EXPRESSION);
            if reference != fcs {
                failures.push(format!(
                    "{}, {}: the reference refuses: {reference}, FCS reports {codes:?}: {text}",
                    cell.group, cell.site
                ));
            } else if verdict != expected {
                failures.push(format!(
                    "{}, {}: declines as {verdict:?}, not {expected:?}: {text}",
                    cell.group, cell.site
                ));
            }
            for (rule, rules) in &ablations {
                if refused(&cell.pat, rules).is_some() != fcs {
                    *misread.get_mut(rule.as_str()).expect("an ablation") += 1;
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", binds_once::report(&failures));
    eprintln!("(group, site, FCS refuses) -> cells: {census:#?}");
    eprintln!("rule changed -> cells misread: {misread:#?}");
    for (site, _) in sites() {
        for fcs in [true, false] {
            assert!(
                census
                    .iter()
                    .any(|((_, at, refuses), n)| *at == site && *refuses == fcs && *n > 0),
                "{site} graded no cell FCS refuses: {fcs}: {census:?}"
            );
        }
    }
    for group in [
        "nested",
        "in a context",
        "enumerated in a context",
        "enumerated",
        "enumerated in a pair",
    ] {
        for fcs in [true, false] {
            assert!(
                census.get(&(group, "match", fcs)).copied().unwrap_or(0) > 0,
                "no cell {group} that FCS refuses: {fcs}: {census:?}"
            );
        }
    }
    for (rule, n) in &misread {
        assert!(
            *n > 0,
            "no cell tells FCS's rule apart from: {rule}: {misread:?}"
        );
    }
}

/// The domain holds each kind of pattern where `Ap` takes its expression,
/// alone and under every list of up to [`NESTING`] converting places, and
/// `Ap` taking `x`, taking `_` and taking `x as v` under each place a pattern
/// holds one: an alias in an expression binds nothing, so the last sits
/// under an alias `v` and in an or-pattern as the others do.
#[test]
fn the_domain_holds_every_kind_in_every_place() {
    let cells = cells();
    let patterns: BTreeSet<&Shape> = cells.iter().map(|c| &c.pat).collect();
    let converting = converting_slots();
    let mut nestings = 0usize;
    for kind in KINDS {
        for_each_nesting(
            &converting,
            NESTING,
            &Shape::Name("x"),
            &sample(kind),
            &mut Vec::new(),
            &mut |labels, e| {
                nestings += 1;
                assert!(
                    patterns.contains(&ap(e.clone())),
                    "no cell with {kind:?} under {labels:?}"
                );
            },
        );
    }
    let lists = 1 + converting.len() + converting.len() * converting.len();
    assert_eq!(nestings, KINDS.len() * lists);
    let aliased = Shape::AsVar(Box::new(Shape::Name("x")));
    for step in steps() {
        for e in [Shape::Name("x"), Shape::Wildcard, aliased.clone()] {
            let pat = (step.wrap)(ap(e), Shape::Wildcard);
            assert!(
                patterns.contains(&pat),
                "no cell with an active pattern at {}: {pat:?}",
                step.label
            );
        }
    }
}

/// The contexts leave out no pattern FCS would grade: each pattern drawn
/// around an active pattern that is no context ([`is_context`]) FCS refuses
/// with a code that is not the conversion's, at the default version.
#[test]
fn a_pattern_the_contexts_leave_out_is_refused_otherwise() {
    let left_out: Vec<Shape> = around_an_active_pattern()
        .into_iter()
        .map(|(_, pat)| pat)
        .filter(|pat| !is_context(pat))
        .collect();
    let texts: Vec<String> = left_out
        .iter()
        .map(|pat| text_at(match_site(), pat))
        .collect();
    let mut failures = Vec::new();
    // FCS's codes -> patterns left out.
    let mut census: BTreeMap<Vec<i64>, usize> = BTreeMap::new();
    for ((pat, text), codes) in left_out
        .iter()
        .zip(&texts)
        .zip(fcs_codes_at(&texts, DefaultVersion::LANGUAGE))
    {
        if codes.iter().all(|c| *c == 723) {
            failures.push(format!(
                "left out, and FCS reports only {codes:?}: {text}: {pat:?}"
            ));
        }
        *census.entry(codes).or_default() += 1;
    }
    eprintln!("FCS's codes -> patterns the contexts leave out: {census:?}");
    assert!(failures.is_empty(), "{}", binds_once::report(&failures));
    assert_eq!(left_out.len(), 20, "{left_out:#?}");
}

/// FCS converts an active pattern's expressions alike at every version the
/// tree targets.
#[test]
fn the_reference_reads_as_fcs_at_every_version() {
    let all: Vec<Cell> = cells()
        .into_iter()
        .filter(|c| EVERY_VERSION_GROUPS.contains(&c.group))
        .collect();
    let versions: Vec<LanguageVersion> = LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .filter(|v| *v != DefaultVersion::LANGUAGE)
        .collect();
    let mut jobs: Vec<(LanguageVersion, Vec<&Cell>)> = Vec::new();
    for v in &versions {
        let reads = |c: &&Cell| {
            v.supports(LanguageFeature::NonVariablePatternsToRightOfAsPatterns)
                || !holds_alias_pattern(&c.pat)
        };
        let these: Vec<&Cell> = all.iter().filter(reads).collect();
        for chunk in these.chunks(binds_once::CELLS_PER_FILE) {
            jobs.push((*v, chunk.to_vec()));
        }
    }
    let checked = par_map(jobs.len(), |i| {
        let texts: Vec<String> = jobs[i].1.iter().map(|c| c.text.clone()).collect();
        fcs_codes_at(&texts, jobs[i].0)
    });
    let fcs_rules = fcs_rules();
    let mut failures = Vec::new();
    // (version, group, the reference refuses) -> cells.
    let mut census: BTreeMap<(LanguageVersion, &str, bool), usize> = BTreeMap::new();
    for ((v, cells), codes) in jobs.iter().zip(checked) {
        for (cell, codes) in cells.iter().zip(codes) {
            let reference = refused(&cell.pat, &fcs_rules).is_some();
            *census.entry((*v, cell.group, reference)).or_default() += 1;
            if codes.iter().any(|c| *c != 723) || codes.is_empty() == reference {
                failures.push(format!(
                    "{v}, {}: the reference refuses: {reference}, FCS reports {codes:?}: {}",
                    cell.group,
                    cell.text.replace("{g}", "g")
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", binds_once::report(&failures));
    eprintln!("(version, group, the reference refuses) -> cells: {census:?}");
    for v in &versions {
        for group in EVERY_VERSION_GROUPS {
            for reference in [true, false] {
                assert!(
                    census.get(&(*v, group, reference)).copied().unwrap_or(0) > 0,
                    "{v}: no cell {group} the reference refuses: {reference}: {census:?}"
                );
            }
        }
    }
}

/// A constructor pattern of two arguments or of three is an active
/// pattern's wherever FCS accepts it, and an active pattern is one wherever
/// it is bound: in a module, as a parameter (which takes as many expressions
/// as it is given) or by a `let` in a body. FCS refuses one whose name
/// resolves to a union case, an exception, a literal of F#'s or a .NET
/// field that is one (an enumeration's among them), a static field that is
/// none, a value by its path in a module, an active pattern of several
/// cases, a type or nothing (no name of a pattern is a record's field, a
/// value in scope, a static property, a method or `nameof`), for a reason
/// of its own. With `_` before the last argument FCS refuses every one, and
/// one it otherwise accepts for that alone (FS0723). So an argument before
/// the last is an active pattern's expression whichever of these its name
/// resolves to, and the tree, which builds each of them with names for
/// arguments, builds none with `_` before the last.
#[test]
fn only_an_active_pattern_takes_two_arguments() {
    /// Where a head's name is bound: in the preludes, as a parameter of the
    /// cell's function, or by a `let` in its body.
    #[derive(Clone, Copy)]
    enum Bound {
        Prelude,
        Parameter,
        Local,
    }
    use Bound::{Local, Parameter, Prelude};
    // A name, where it is bound, and FCS's codes for it applied to `x _` and
    // to `x y _`.
    let heads: [(&str, Bound, &[i64], &[i64]); 25] = [
        ("Ap", Prelude, &[], &[3868]),
        ("Ap2", Prelude, &[], &[]),
        ("Part", Prelude, &[], &[3868]),
        ("Eq", Prelude, &[], &[3868]),
        ("P", Parameter, &[], &[]),
        ("L", Local, &[], &[3868]),
        ("One", Prelude, &[726], &[726]),
        ("Two", Prelude, &[727], &[727]),
        ("A", Prelude, &[725], &[725]),
        ("Ex", Prelude, &[726], &[726]),
        ("Ex2", Prelude, &[727], &[727]),
        ("Lit", Prelude, &[3191], &[3191]),
        ("System.Int32.MaxValue", Prelude, &[3191], &[3191]),
        ("System.String.Empty", Prelude, &[729], &[729]),
        ("a", Prelude, &[39], &[39]),
        ("y", Prelude, &[39], &[39]),
        ("N.v", Prelude, &[689], &[689]),
        ("System.Environment.NewLine", Prelude, &[39], &[39]),
        ("System.Console.WriteLine", Prelude, &[39], &[39]),
        ("System.DayOfWeek.Monday", Prelude, &[3191], &[3191]),
        ("nameof", Prelude, &[39], &[39]),
        ("Even", Prelude, &[3868], &[3868]),
        ("System.String", Prelude, &[730], &[730]),
        ("z", Prelude, &[39], &[39]),
        ("Zed", Prelude, &[39], &[39]),
    ];
    // Whether the tree builds `head` applied to `args`, each `_` or a name.
    let tree_takes = |head: &'static str, args: &str| {
        let args = args.split(' ').map(|a| match a {
            "_" => Shape::Wildcard,
            "x" => Shape::Name("x"),
            "y" => Shape::Name("y"),
            other => unreachable!("an argument {other}"),
        });
        build(&Shape::Ctor(head, args.collect())).is_ok()
    };
    // Arguments that are names, and the same with `_` before the last.
    let arguments: [(&str, &[&str]); 2] = [("x _", &["_ _"]), ("x y _", &["_ y _", "x _ _"])];
    let per_head: usize = arguments.iter().map(|(_, ws)| 1 + ws.len()).sum();
    let text = |head: &str, bound: Bound, args: &str| {
        let matched = format!("match failwith \"\" with ({head} {args}) -> 0");
        match bound {
            Prelude => format!("let {{g}} () = {matched}"),
            Parameter => format!("let {{g}} (|{head}|) = {matched}"),
            Local => {
                format!("let {{g}} () =\n    let (|{head}|) (e : 'e) (v : 'v) = v\n    {matched}")
            }
        }
    };
    let texts: Vec<String> = heads
        .iter()
        .flat_map(|(head, bound, ..)| {
            arguments
                .iter()
                .flat_map(|(names, wildcards)| std::iter::once(names).chain(*wildcards))
                .map(|args| text(head, *bound, args))
        })
        .collect();
    let versions = LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview]);
    let mut failures = Vec::new();
    for v in versions {
        let codes = fcs_codes_at(&texts, v);
        assert_eq!(codes.len(), heads.len() * per_head);
        for ((head, _, two, three), codes) in heads.iter().zip(codes.chunks(per_head)) {
            let mut codes = codes.iter();
            for ((names, wildcards), expected) in arguments.iter().zip([two, three]) {
                let taking_names = codes.next().expect("a cell");
                if taking_names != expected {
                    failures.push(format!("{v}: {head} {names}: {taking_names:?}"));
                }
                assert!(tree_takes(head, names), "{head} {names}");
                for args in *wildcards {
                    assert!(!tree_takes(head, args), "{head} {args}");
                    let taking_wildcard = codes.next().expect("a cell");
                    let refused = if expected.is_empty() {
                        taking_wildcard == &[723]
                    } else {
                        !taking_wildcard.is_empty()
                    };
                    if !refused {
                        failures.push(format!("{v}: {head} {args}: {taking_wildcard:?}"));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", binds_once::report(&failures));
}

/// The last argument of a constructor pattern is a pattern to the tree, and
/// an expression to FCS where the name is an active pattern's that matches
/// nothing after its expressions, or `nameof`: FCS refuses `Eq { a = x; b =
/// y }`, `Part _` and `nameof _` (FS0723), and accepts `One { a = x; b = y
/// }` and `One _`, a union case's; the reference refuses none of them, and
/// the tree builds them all (#1615).
#[test]
fn an_only_argument_is_a_pattern_unless_the_name_says_otherwise() {
    let record = || Shape::Record(vec![("a", Shape::Name("x")), ("b", Shape::Name("y"))]);
    let cases: [(Shape, &[i64]); 6] = [
        (Shape::Ctor("Eq", vec![record()]), &[723]),
        (Shape::Ctor("One", vec![record()]), &[]),
        (Shape::Ctor("Part", vec![Shape::Wildcard]), &[723]),
        (Shape::Ctor("One", vec![Shape::Wildcard]), &[]),
        (Shape::Ctor("nameof", vec![Shape::Wildcard]), &[723]),
        (Shape::Ctor("Ap", vec![Shape::Wildcard]), &[]),
    ];
    let texts: Vec<String> = cases
        .iter()
        .map(|(s, _)| format!("let {{g}} () = match failwith \"\" with {} -> 0", render(s)))
        .collect();
    let codes = fcs_codes_at(&texts, DefaultVersion::LANGUAGE);
    for ((s, expected), codes) in cases.iter().zip(codes) {
        assert_eq!(&codes, expected, "{}", render(s));
        assert_eq!(refused(s, &fcs_rules()), None, "{s:?}");
        let built = build(s).expect("a last argument is any pattern");
        assert_eq!(shape_of(&built), *s);
        assert_eq!(lowered(s).as_ref().map(shape_of), Ok(s.clone()));
    }
}
