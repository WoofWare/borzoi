//! The tree's refusal of a pattern binding one name twice (FS0038), at the
//! sites of one pattern ([`LinearPat`]: a clause's, a `for`'s, a pattern
//! `let`'s) and at a `let!` with its `and!`s ([`LetBang`], whose patterns
//! share one set of names), held by two properties.
//!
//! * **The tree refuses what the reference refuses.** [`reference_binds_twice`]
//!   transcribes FCS's rule (`TcPatBindingName` and `TcPatOr` in
//!   `CheckPatterns.fs`): one set of taken names threads through the patterns
//!   from left to right, a name bound while the set holds it is bound twice,
//!   and an or-pattern's two sides each start from the set before it, the set
//!   after it being their union. It reads names as the tree does: a single
//!   name binds unless it starts with a capital every Unicode version agrees
//!   on ([`leads_stably_uppercase`]), an `as` alias that is a variable binds,
//!   and of a constructor's arguments only the last is a pattern.
//!   [`LinearPat::new`] and [`LetBang::new`] must refuse exactly what the
//!   reference refuses, on every pattern of up to [`FULL_SIZE`] nodes over
//!   [`full`], every one of up to [`DEEP_SIZE`] over [`deep`], every `let!` of
//!   up to three patterns of [`LET_BANG_SIZE`] nodes in all over either, and
//!   the patterns the round trip's generator draws. No FCS is involved.
//! * **The reference reads as FCS does, on the domain [`in_domain`].** There,
//!   every single name is a variable's ([`VarName`]) or `_`; the constructors
//!   are the prelude's one-field union case `One` and active patterns
//!   `Ap` and `Ap2`, which take one and two expressions before the pattern
//!   they match, each expression built of the prelude's values `x` and `y`,
//!   constants, tuples and lists; a type annotation is `_`; a record pattern's
//!   fields are the prelude's `a` and `b`, each once. FCS checks every
//!   pattern in the domain of up to [`DOMAIN_FULL_SIZE`] nodes over [`full`]
//!   and [`DOMAIN_DEEP_SIZE`] over [`deep`], and every `let!` of two or three
//!   such patterns of up to [`DOMAIN_LET_BANG_SIZE`] nodes in all, at each
//!   site where it is well typed ([`Infer`], which transcribes how FCS types
//!   a pattern's names). It must report nothing but FS0038 and FS0018, and
//!   FS0038 exactly when the tree refuses the cell, which the tree must do
//!   as [`BOUND_TWICE`] and exactly when the reference does. Each pattern is
//!   printed by [`render`], whose text must lower to the pattern it printed.
//!
//! FCS checks one pattern alike at every site, so the domain's patterns of
//! up to [`EVERY_SITE_SIZE`] nodes are checked at every site and the rest at
//! a `match`'s clause alone. The sites are each place the tree holds a
//! [`LinearPat`] (a module's, a function's, a builder's and a list's pattern
//! `let`, the clauses of `match` and `try … with` as expressions and as a
//! builder's or a list's statements, of `function` and a builder's `match!`,
//! and `for … in` in each), and a `let!` with its `and!`s.
//!
//! A function's or a lambda's parameters ([`Params`]) share one set of names
//! too, but FCS reads them by rules of their own, transcribed in
//! [`reference_params_bind_twice`]. There the claim is soundness: every list
//! of parameters the reference refuses, after any number of names the
//! declaration around it has drawn, [`Params::new`] refuses, on every list
//! of up to three parameters of [`PARAMS_SIZE`] nodes in all over [`full`],
//! [`deep`] and [`parameters_alphabet`], and the lists the generator draws.
//! It refuses some the reference admits (#1445, #1463), as many as the test
//! pins. The reference must read as FCS does on parameters of the domain
//! ([`param_in_domain`]) over
//! [`parameters_domain_alphabet`], of up to [`DOMAIN_PARAMS_EVERY_SITE_SIZE`]
//! nodes in all at each of [`PARAM_SITES`] and [`DOMAIN_PARAMS_SIZE`] at a
//! lambda: FCS reports nothing but FS0038 and FS0018, and FS0038 exactly
//! when the reference refuses; the tree refuses what the reference refuses,
//! as [`BOUND_TWICE`]; and each rule of the reference ([`Rules`]), dropped,
//! misreads some cell.
//!
//! Outside the domain the claim is the first property alone. There the
//! reference's reading, and so the tree's, differs from FCS's:
//!
//! * a name starting with a capital binds only if it resolves to nothing,
//!   which is name resolution's business, as whether a name is bound at all
//!   is: the tree counts no such name, so it admits a pattern repeating one
//!   that resolves to nothing, which FCS refuses
//!   ([`a_repeated_upper_case_name_is_refused_only_when_it_resolves_to_nothing`]);
//! * a name whose initial some Unicode version reads as upper-case and
//!   another does not, or that no version gives a case (#1457), is counted,
//!   which refuses more than FCS;
//! * an expression an active pattern with no result or `nameof` takes is
//!   read as a constructor's last argument, a pattern, which refuses more
//!   than FCS (#1449);
//! * a record or a cons where an active pattern takes an expression, which
//!   FCS refuses (FS0723), is admitted (#1454).
//!
//! Inside it too, an or-pattern whose sides bind different names is FS0018,
//! which the tree does not refuse (#1446).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use borzoi_print::names::{Ident, LongIdent, VarName, leads_stably_uppercase};
use borzoi_print::tree::{
    AliasPat, AndBang, AsAlias, Const, Expr, InBuilder, LetBang, LinearPat, Params, Pat, Type,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{DefaultVersion, Gate, Version};
use proptest::prelude::*;

use super::check::check_standalone_errors;
use super::generate;
use super::lower::{BOUND_TWICE, Decline, lambda_params, lone_binding_pattern, lower_file_strict};
use crate::common::normalised_ast::normalise_parse;
use crate::common::par_map;

type P = Pat<DefaultVersion>;

/// FCS's rule for a name bound twice, transcribed from `CheckPatterns.fs`,
/// over `pats` sharing one set of names, with names read as the tree reads
/// them: whether some name is bound while the set holds it.
fn reference_binds_twice(pats: &[&P]) -> bool {
    let mut taken = BTreeSet::new();
    let mut twice = false;
    for p in pats {
        take(p, &mut taken, &mut twice);
    }
    twice
}

/// `TcPatBindingName`: FS0038 if `taken` holds `name`, which it then holds.
fn bind(name: &str, taken: &mut BTreeSet<String>, twice: &mut bool) {
    if !taken.insert(name.to_owned()) {
        *twice = true;
    }
}

/// `TcPat` over `p`, threading `taken`.
fn take(p: &P, taken: &mut BTreeSet<String>, twice: &mut bool) {
    match p {
        Pat::Name(path) => {
            if let [only] = path.segments()
                && !leads_stably_uppercase(only.as_str())
            {
                bind(only.as_str(), taken, twice);
            }
        }
        Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
        // The arguments before the last are an active pattern's expressions.
        Pat::Ctor { args, .. } => take(args.as_slice().last().expect("one"), taken, twice),
        Pat::Tuple(ps) | Pat::Ands(ps) => {
            ps.as_slice().iter().for_each(|p| take(p, taken, twice));
        }
        Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|p| take(p, taken, twice)),
        Pat::Cons { head, tail } => {
            take(head, taken, twice);
            take(tail, taken, twice);
        }
        Pat::Typed { pat, .. } => take(pat, taken, twice),
        // `TcPatNamedAs` binds the alias before the pattern;
        // `TcPatUnnamedAs` checks the pattern before the alias.
        Pat::As { pat, alias } => match alias {
            AsAlias::Var(v) => {
                bind(v.as_str(), taken, twice);
                take(pat, taken, twice);
            }
            AsAlias::Pat(a) => {
                take(pat, taken, twice);
                take(a.pat(), taken, twice);
            }
        },
        // `TcPatOr`: each side from the set before; then their union.
        Pat::Or(l, r) => {
            let mut right = taken.clone();
            take(l, taken, twice);
            take(r, &mut right, twice);
            taken.extend(right);
        }
        Pat::Record(fields) => {
            fields
                .as_slice()
                .iter()
                .for_each(|(_, p)| take(p, taken, twice));
        }
    }
}

fn id(text: &str) -> Ident {
    Ident::new(text).expect("an identifier")
}

fn name(text: &str) -> P {
    Pat::Name(LongIdent::single(id(text)))
}

fn ctor(head: &str, args: Vec<P>) -> P {
    Pat::Ctor {
        name: LongIdent::single(id(head)),
        args: Vec1::from_vec(args).expect("one"),
    }
}

fn two(ps: Vec<P>) -> Vec2<P> {
    Vec2::from_vec(ps).expect("two")
}

/// The patterns an enumeration builds from: its leaves, and whether it takes
/// the constructors of one place, of three, and `as` with a variable (a
/// node of its own). Every enumeration takes the constructors of two places.
struct Alphabet {
    leaves: Vec<P>,
    unary: bool,
    ternary: bool,
    as_var: bool,
    arrays: bool,
}

/// Every kind of leaf: `_`; the variables `x` and `y`; `X`, which starts
/// with a capital every version agrees on; `Ē`, which some Unicode version
/// reads as upper-case and another does not; a constant, `null`, a type
/// test, a dotted name and empty collections, which bind nothing.
fn full() -> Alphabet {
    Alphabet {
        leaves: vec![
            Pat::Wildcard,
            name("x"),
            name("y"),
            name("X"),
            name("Ē"),
            Pat::Const(Const::Int32(1)),
            Pat::Null,
            Pat::IsInst(Type::Name(LongIdent::single(id("int")))),
            Pat::Name(LongIdent(
                Vec1::from_vec(vec![id("A"), id("B")]).expect("one"),
            )),
            Pat::List(Vec::new()),
            Pat::Array(Vec::new()),
        ],
        unary: true,
        ternary: true,
        as_var: true,
        arrays: true,
    }
}

/// Two variables and `_`, under the constructors of two places and `as` with
/// a variable, which reach deeper: two sets of several names joined.
fn deep() -> Alphabet {
    Alphabet {
        leaves: vec![Pat::Wildcard, name("x"), name("y")],
        unary: false,
        ternary: false,
        as_var: true,
        arrays: false,
    }
}

/// The largest pattern over [`full`].
const FULL_SIZE: usize = 5;
/// The largest pattern over [`deep`].
const DEEP_SIZE: usize = 7;
/// The most nodes a `let!`'s patterns hold in all.
const LET_BANG_SIZE: usize = 5;
/// The largest of the domain's patterns checked at every site.
const EVERY_SITE_SIZE: usize = 3;
/// The largest pattern over [`full`] FCS checks.
const DOMAIN_FULL_SIZE: usize = 4;
/// The largest pattern over [`deep`] FCS checks.
const DOMAIN_DEEP_SIZE: usize = 5;
/// The most nodes a `let!`'s patterns FCS checks hold in all.
const DOMAIN_LET_BANG_SIZE: usize = 4;

fn alias_gate() -> <DefaultVersion as Version>::NonVariablePatternsToRightOfAsPatterns {
    <DefaultVersion as Version>::NonVariablePatternsToRightOfAsPatterns::WITNESS
        .expect("F# 6 at the default version")
}

/// Every pattern over `alphabet` of `n` nodes, built from `smaller`, every
/// one of fewer by size.
fn compose(alphabet: &Alphabet, n: usize, smaller: &[Vec<P>], out: &mut dyn FnMut(P)) {
    let boxed = |p: &P| Box::new(p.clone());
    if n == 1 {
        alphabet.leaves.iter().cloned().for_each(&mut *out);
    }
    if alphabet.unary && n >= 2 {
        for p in &smaller[n - 1] {
            out(Pat::Typed {
                pat: boxed(p),
                ty: Type::Anon,
            });
            out(ctor("One", vec![p.clone()]));
            out(Pat::List(vec![p.clone()]));
            out(Pat::Array(vec![p.clone()]));
            out(Pat::Record(
                Vec1::from_vec(vec![(LongIdent::single(id("a")), p.clone())]).expect("one"),
            ));
        }
    }
    if alphabet.as_var && n >= 3 {
        for p in &smaller[n - 2] {
            for v in ["x", "y"] {
                out(Pat::As {
                    pat: boxed(p),
                    alias: AsAlias::Var(VarName::new(id(v)).expect("a variable")),
                });
            }
        }
    }
    for i in 1..n.saturating_sub(1) {
        let j = n - 1 - i;
        for p in &smaller[i] {
            for q in &smaller[j] {
                out(Pat::Tuple(two(vec![p.clone(), q.clone()])));
                out(Pat::Ands(two(vec![p.clone(), q.clone()])));
                out(Pat::Or(boxed(p), boxed(q)));
                out(Pat::Cons {
                    head: boxed(p),
                    tail: boxed(q),
                });
                out(Pat::List(vec![p.clone(), q.clone()]));
                if alphabet.arrays {
                    out(Pat::Array(vec![p.clone(), q.clone()]));
                }
                out(ctor("Ap", vec![p.clone(), q.clone()]));
                if let Ok(alias) = AliasPat::new(alias_gate(), q.clone()) {
                    out(Pat::As {
                        pat: boxed(p),
                        alias: AsAlias::Pat(alias),
                    });
                }
                out(Pat::Record(
                    Vec1::from_vec(vec![
                        (LongIdent::single(id("a")), p.clone()),
                        (LongIdent::single(id("b")), q.clone()),
                    ])
                    .expect("one"),
                ));
            }
        }
    }
    if alphabet.ternary {
        for i in 1..n {
            for j in 1..n {
                let Some(k) = (n - 1).checked_sub(i + j).filter(|k| *k >= 1) else {
                    continue;
                };
                for p in &smaller[i] {
                    for q in &smaller[j] {
                        for r in &smaller[k] {
                            let ps = || vec![p.clone(), q.clone(), r.clone()];
                            out(Pat::Tuple(two(ps())));
                            out(Pat::Ands(two(ps())));
                            out(Pat::List(ps()));
                            out(ctor("Ap2", ps()));
                        }
                    }
                }
            }
        }
    }
}

/// Every pattern over `alphabet` of up to `max` nodes, by size (index 0
/// empty).
fn up_to(alphabet: &Alphabet, max: usize) -> Vec<Vec<P>> {
    let mut by_size = vec![Vec::new()];
    for n in 1..=max {
        let mut these = Vec::new();
        compose(alphabet, n, &by_size, &mut |p| these.push(p));
        by_size.push(these);
    }
    by_size
}

/// Calls `f` on every pattern over `alphabet` of up to `max` nodes, keeping
/// only the smaller ones.
fn for_each_up_to(alphabet: &Alphabet, max: usize, f: &mut dyn FnMut(&P)) {
    let smaller = up_to(alphabet, max - 1);
    smaller.iter().flatten().for_each(&mut *f);
    compose(alphabet, max, &smaller, &mut |p| f(&p));
}

/// Calls `f` on every list of one to three patterns from `by_size`, of up
/// to `max` nodes in all.
fn for_each_slot_list<'a>(by_size: &'a [Vec<P>], max: usize, f: &mut dyn FnMut(&[&'a P])) {
    fn extend<'a>(
        by_size: &'a [Vec<P>],
        room: usize,
        list: &mut Vec<&'a P>,
        f: &mut dyn FnMut(&[&'a P]),
    ) {
        if list.len() == 3 {
            return;
        }
        for n in 1..=room {
            for p in by_size.get(n).into_iter().flatten() {
                list.push(p);
                f(list);
                extend(by_size, room - n, list, f);
                list.pop();
            }
        }
    }
    extend(by_size, max, &mut Vec::new(), f);
}

/// Calls `f` on every list of one to three patterns over `alphabet`, of up
/// to `max` nodes in all, keeping only the patterns of fewer nodes: one of
/// `max` nodes fills the budget, so it stands alone, and is checked as it is
/// made.
fn for_each_slot_list_up_to(alphabet: &Alphabet, max: usize, f: &mut dyn FnMut(&[&P])) {
    let smaller = up_to(alphabet, max - 1);
    for_each_slot_list(&smaller, max, &mut |slots| f(slots));
    compose(alphabet, max, &smaller, &mut |p| f(&[&p]));
}

/// How many nodes `p` holds, as [`compose`] counts them.
fn size(p: &P) -> usize {
    1 + match p {
        Pat::Name(_) | Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => 0,
        Pat::Ctor { args, .. } => args.as_slice().iter().map(size).sum(),
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().map(size).sum(),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().map(size).sum(),
        Pat::Cons { head, tail } => size(head) + size(tail),
        Pat::Typed { pat, .. } => size(pat),
        Pat::As { pat, alias } => {
            size(pat)
                + match alias {
                    AsAlias::Var(_) => 1,
                    AsAlias::Pat(a) => size(a.pat()),
                }
        }
        Pat::Or(l, r) => size(l) + size(r),
        Pat::Record(fields) => fields.as_slice().iter().map(|(_, p)| size(p)).sum(),
    }
}

/// `let! p = ()` with an `and! q = ()` for each of `ands`.
fn let_bang(p: &P, ands: &[&P]) -> Result<(), ()> {
    let unit = || Expr::<DefaultVersion>::Const(Const::Unit);
    let ands = ands
        .iter()
        .map(|q| AndBang {
            gate: <DefaultVersion as Version>::AndBang::WITNESS.expect("and! by default"),
            pat: (*q).clone(),
            value: unit(),
        })
        .collect();
    let bang = <InBuilder as borzoi_print::tree::Context>::Bang::WITNESS.expect("a builder");
    LetBang::<DefaultVersion, InBuilder>::new(bang, p.clone(), unit(), ands)
        .map(|_| ())
        .map_err(|_| ())
}

/// The first `LIMIT` of `failures`, and how many there are.
fn report(failures: &[String]) -> String {
    const LIMIT: usize = 40;
    let shown: Vec<&str> = failures.iter().take(LIMIT).map(String::as_str).collect();
    format!("{} disagreements:\n{}", failures.len(), shown.join("\n"))
}

#[test]
fn linear_pat_refuses_what_the_reference_refuses() {
    let mut failures = Vec::new();
    // How many patterns of each alphabet the reference refuses and admits.
    let mut census: BTreeMap<(&str, bool), usize> = BTreeMap::new();
    for (label, alphabet, max) in [("full", full(), FULL_SIZE), ("deep", deep(), DEEP_SIZE)] {
        for_each_up_to(&alphabet, max, &mut |p| {
            let expected = reference_binds_twice(&[p]);
            *census.entry((label, expected)).or_default() += 1;
            if LinearPat::new(p.clone()).is_err() != expected {
                failures.push(format!("the reference refuses: {expected}: {p:?}"));
            }
        });
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(alphabet, the reference refuses) -> patterns: {census:?}");
    for label in ["full", "deep"] {
        for refuses in [false, true] {
            assert!(
                census.get(&(label, refuses)).copied().unwrap_or(0) > 0,
                "{label} has no pattern the reference refuses: {refuses}: {census:?}"
            );
        }
    }
}

#[test]
fn let_bang_refuses_what_the_reference_refuses() {
    let mut failures = Vec::new();
    let mut census: BTreeMap<(usize, bool), usize> = BTreeMap::new();
    for alphabet in [full(), deep()] {
        for_each_slot_list_up_to(&alphabet, LET_BANG_SIZE, &mut |slots| {
            let expected = reference_binds_twice(slots);
            *census.entry((slots.len(), expected)).or_default() += 1;
            if let_bang(slots[0], &slots[1..]).is_err() != expected {
                failures.push(format!("the reference refuses: {expected}: {slots:?}"));
            }
        });
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(patterns, the reference refuses) -> let!s: {census:?}");
    for slots in 1..=3 {
        for refuses in [false, true] {
            assert!(
                census.get(&(slots, refuses)).copied().unwrap_or(0) > 0,
                "no let! of {slots} the reference refuses: {refuses}: {census:?}"
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 1024,
        max_local_rejects: u32::MAX,
        ..ProptestConfig::default()
    })]

    #[test]
    fn generated_patterns_are_refused_as_the_reference_refuses(
        p in generate::pat::<DefaultVersion>(),
        ands in prop::collection::vec(generate::pat::<DefaultVersion>(), 0..=2),
    ) {
        prop_assert_eq!(LinearPat::new(p.clone()).is_err(), reference_binds_twice(&[&p]));
        let slots: Vec<&P> = std::iter::once(&p).chain(&ands).collect();
        let and_refs: Vec<&P> = ands.iter().collect();
        prop_assert_eq!(let_bang(&p, &and_refs).is_err(), reference_binds_twice(&slots));
    }
}

/// The values an expression in the domain names: the prelude's.
const VALUES: &[&str] = &["x", "y"];

/// Whether FCS reads `p` as the reference does ([the module's
/// docs](self)).
fn in_domain(p: &P) -> bool {
    match p {
        Pat::Wildcard | Pat::Const(Const::Int32(_)) => true,
        Pat::Const(_) | Pat::Null | Pat::IsInst(_) => false,
        Pat::Name(path) => match path.segments() {
            [only] => VarName::new(only.clone()).is_ok(),
            _ => false,
        },
        Pat::Ctor { name, args } => match (name.segments(), args.as_slice()) {
            ([head], [p]) if head.as_str() == "One" => in_domain(p),
            ([head], [e, p]) if head.as_str() == "Ap" => is_expression(e) && in_domain(p),
            ([head], [e, f, p]) if head.as_str() == "Ap2" => {
                is_expression(e) && is_expression(f) && in_domain(p)
            }
            _ => false,
        },
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().all(in_domain),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().all(in_domain),
        Pat::Cons { head, tail } => in_domain(head) && in_domain(tail),
        Pat::Typed { pat, ty } => *ty == Type::Anon && in_domain(pat),
        Pat::As { pat, alias } => {
            in_domain(pat)
                && match alias {
                    AsAlias::Var(_) => true,
                    AsAlias::Pat(a) => in_domain(a.pat()),
                }
        }
        Pat::Or(l, r) => in_domain(l) && in_domain(r),
        Pat::Record(fields) => {
            let names: Vec<&str> = fields
                .as_slice()
                .iter()
                .filter_map(|(f, _)| match f.segments() {
                    [only] => Some(only.as_str()),
                    _ => None,
                })
                .collect();
            names.len() == fields.as_slice().len()
                && names.iter().all(|n| matches!(*n, "a" | "b"))
                && names.iter().collect::<BTreeSet<_>>().len() == names.len()
                && fields.as_slice().iter().all(|(_, p)| in_domain(p))
        }
    }
}

/// Whether FCS reads `e`, where an active pattern takes an expression, as an
/// expression built of [`VALUES`], constants, tuples and lists.
fn is_expression(e: &P) -> bool {
    match e {
        Pat::Name(path) => {
            matches!(path.segments(), [only] if VALUES.contains(&only.as_str()))
        }
        Pat::Const(Const::Int32(_)) => true,
        Pat::Tuple(es) => es.as_slice().iter().all(is_expression),
        Pat::List(es) | Pat::Array(es) => es.iter().all(is_expression),
        _ => false,
    }
}

/// A type as FCS infers it for a pattern of the domain.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ty {
    Var(usize),
    Int,
    Exn,
    Tuple(Vec<Ty>),
    List(Box<Ty>),
    Array(Box<Ty>),
    /// The prelude's record, `R<'a, 'b>`.
    Record(Box<Ty>, Box<Ty>),
    /// The prelude's union, `O<'a>`.
    One(Box<Ty>),
}

/// How FCS types a pattern of the domain: each binding gets the type of its
/// place, the names a pattern binds are kept in a map, the later binding of
/// a name replacing the earlier, and an or-pattern unifies the type of each
/// name its left side's map holds with the type the right side's holds for
/// it (`TcPatOr`). A pattern is well typed if every unification succeeds.
#[derive(Default)]
struct Infer {
    vars: Vec<Option<Ty>>,
}

impl Infer {
    fn fresh(&mut self) -> Ty {
        self.vars.push(None);
        Ty::Var(self.vars.len() - 1)
    }

    fn resolve(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        while let Ty::Var(v) = t {
            match &self.vars[v] {
                Some(u) => t = u.clone(),
                None => break,
            }
        }
        t
    }

    fn occurs(&self, v: usize, t: &Ty) -> bool {
        match self.resolve(t) {
            Ty::Var(u) => u == v,
            Ty::Int | Ty::Exn => false,
            Ty::Tuple(ts) => ts.iter().any(|t| self.occurs(v, t)),
            Ty::List(t) | Ty::Array(t) | Ty::One(t) => self.occurs(v, &t),
            Ty::Record(a, b) => self.occurs(v, &a) || self.occurs(v, &b),
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        match (self.resolve(a), self.resolve(b)) {
            (Ty::Var(u), Ty::Var(v)) if u == v => true,
            (Ty::Var(v), t) | (t, Ty::Var(v)) => {
                if self.occurs(v, &t) {
                    return false;
                }
                self.vars[v] = Some(t);
                true
            }
            (Ty::Int, Ty::Int) | (Ty::Exn, Ty::Exn) => true,
            (Ty::Tuple(xs), Ty::Tuple(ys)) => {
                xs.len() == ys.len() && xs.iter().zip(&ys).all(|(x, y)| self.unify(x, y))
            }
            (Ty::List(x), Ty::List(y))
            | (Ty::Array(x), Ty::Array(y))
            | (Ty::One(x), Ty::One(y)) => self.unify(&x, &y),
            (Ty::Record(a1, b1), Ty::Record(a2, b2)) => {
                self.unify(&a1, &a2) && self.unify(&b1, &b2)
            }
            _ => false,
        }
    }

    /// The type of the expression `e`, if it has one.
    fn expr(&mut self, e: &P) -> Option<Ty> {
        match e {
            Pat::Name(_) | Pat::Const(_) => Some(Ty::Int),
            Pat::Tuple(es) => Some(Ty::Tuple(
                es.as_slice()
                    .iter()
                    .map(|e| self.expr(e))
                    .collect::<Option<_>>()?,
            )),
            Pat::List(es) | Pat::Array(es) => {
                let elem = self.fresh();
                for e in es {
                    let t = self.expr(e)?;
                    if !self.unify(&elem, &t) {
                        return None;
                    }
                }
                Some(match e {
                    Pat::List(_) => Ty::List(Box::new(elem)),
                    _ => Ty::Array(Box::new(elem)),
                })
            }
            _ => None,
        }
    }

    /// Whether `p` is well typed at `ty`, binding its names in `names`.
    fn pat(&mut self, p: &P, ty: &Ty, names: &mut BTreeMap<String, Ty>) -> bool {
        match p {
            Pat::Wildcard => true,
            Pat::Const(_) => self.unify(ty, &Ty::Int),
            Pat::Name(path) => {
                names.insert(path.segments()[0].as_str().to_owned(), ty.clone());
                true
            }
            Pat::Ctor { name, args } => match (name.segments()[0].as_str(), args.as_slice()) {
                ("One", [q]) => {
                    let a = self.fresh();
                    self.unify(ty, &Ty::One(Box::new(a.clone()))) && self.pat(q, &a, names)
                }
                (_, [es @ .., q]) => {
                    es.iter().all(|e| self.expr(e).is_some()) && self.pat(q, ty, names)
                }
                (_, []) => unreachable!("a constructor takes an argument"),
            },
            Pat::Tuple(ps) => {
                let ts: Vec<Ty> = ps.as_slice().iter().map(|_| self.fresh()).collect();
                self.unify(ty, &Ty::Tuple(ts.clone()))
                    && ps
                        .as_slice()
                        .iter()
                        .zip(&ts)
                        .all(|(p, t)| self.pat(p, t, names))
            }
            Pat::List(ps) | Pat::Array(ps) => {
                let elem = self.fresh();
                let whole = match p {
                    Pat::List(_) => Ty::List(Box::new(elem.clone())),
                    _ => Ty::Array(Box::new(elem.clone())),
                };
                self.unify(ty, &whole) && ps.iter().all(|p| self.pat(p, &elem, names))
            }
            Pat::Cons { head, tail } => {
                let elem = self.fresh();
                let list = Ty::List(Box::new(elem.clone()));
                self.unify(ty, &list)
                    && self.pat(head, &elem, names)
                    && self.pat(tail, &list, names)
            }
            Pat::Typed { pat, .. } => self.pat(pat, ty, names),
            Pat::As { pat, alias } => match alias {
                AsAlias::Var(v) => {
                    names.insert(v.as_str().to_owned(), ty.clone());
                    self.pat(pat, ty, names)
                }
                AsAlias::Pat(a) => self.pat(pat, ty, names) && self.pat(a.pat(), ty, names),
            },
            Pat::Or(l, r) => {
                let mut right = names.clone();
                if !(self.pat(l, ty, names) && self.pat(r, ty, &mut right)) {
                    return false;
                }
                let shared: Vec<(Ty, Ty)> = names
                    .iter()
                    .filter_map(|(n, t)| right.get(n).map(|u| (t.clone(), u.clone())))
                    .collect();
                if !shared.iter().all(|(t, u)| self.unify(t, u)) {
                    return false;
                }
                for (n, t) in right {
                    names.entry(n).or_insert(t);
                }
                true
            }
            Pat::Ands(ps) => ps.as_slice().iter().all(|p| self.pat(p, ty, names)),
            Pat::Record(fields) => {
                let (a, b) = (self.fresh(), self.fresh());
                self.unify(ty, &Ty::Record(Box::new(a.clone()), Box::new(b.clone())))
                    && fields.as_slice().iter().all(|(f, p)| {
                        let t = if f.segments()[0].as_str() == "a" {
                            &a
                        } else {
                            &b
                        };
                        self.pat(p, t, names)
                    })
            }
            Pat::Null | Pat::IsInst(_) => false,
        }
    }

    /// `t` in F#, each type variable left `int`.
    fn print(&self, t: &Ty) -> String {
        match self.resolve(t) {
            Ty::Var(_) | Ty::Int => "int".to_owned(),
            Ty::Exn => "exn".to_owned(),
            Ty::Tuple(ts) => format!(
                "({})",
                ts.iter()
                    .map(|t| self.print(t))
                    .collect::<Vec<_>>()
                    .join(" * ")
            ),
            Ty::List(t) => format!("({} list)", self.print(&t)),
            Ty::Array(t) => format!("({}[])", self.print(&t)),
            Ty::Record(a, b) => format!("R<{}, {}>", self.print(&a), self.print(&b)),
            Ty::One(t) => format!("O<{}>", self.print(&t)),
        }
    }
}

/// `p` in F#, every pattern but a name parenthesised.
fn render(p: &P) -> String {
    let all = |ps: &[P], sep: &str| ps.iter().map(render).collect::<Vec<_>>().join(sep);
    match p {
        Pat::Wildcard => "_".to_owned(),
        Pat::Name(path) => path
            .segments()
            .iter()
            .map(Ident::as_str)
            .collect::<Vec<_>>()
            .join("."),
        Pat::Const(Const::Int32(n)) => n.to_string(),
        Pat::Const(Const::Unit) => "()".to_owned(),
        Pat::Ctor { name, args } => format!(
            "({} {})",
            render(&Pat::Name(name.clone())),
            all(args.as_slice(), " ")
        ),
        Pat::Tuple(ps) => format!("({})", all(ps.as_slice(), ", ")),
        Pat::List(ps) => format!("[{}]", all(ps, "; ")),
        Pat::Array(ps) => format!("[|{}|]", all(ps, "; ")),
        Pat::Cons { head, tail } => format!("({} :: {})", render(head), render(tail)),
        Pat::Typed {
            pat,
            ty: Type::Anon,
        } => format!("({} : _)", render(pat)),
        Pat::As { pat, alias } => match alias {
            AsAlias::Var(v) => format!("({} as {})", render(pat), v.as_str()),
            AsAlias::Pat(a) => format!("({} as ({}))", render(pat), render(a.pat())),
        },
        Pat::Or(l, r) => format!("({} | {})", render(l), render(r)),
        Pat::Ands(ps) => format!("({})", all(ps.as_slice(), " & ")),
        Pat::Record(fields) => format!(
            "{{ {} }}",
            fields
                .as_slice()
                .iter()
                .map(|(f, p)| format!("{} = {}", render(&Pat::Name(f.clone())), render(p)))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        _ => unreachable!("not in the domain: {p:?}"),
    }
}

/// What the cells' names refer to. `O`'s case `One` has one field; `R` is
/// the record a record pattern's fields `a` and `b` name; `Ap` and `Ap2` are
/// active patterns taking one and two expressions and matching their
/// result; `x` and `y` are values those expressions name. `U`'s case `A`
/// and the literal `Lit` are what upper-case names resolve to.
const PRELUDE: &str = "type O<'a> = | One of 'a
type R<'a, 'b> = { a : 'a; b : 'b }
type U = | A
[<Literal>]
let Lit = 1
type Bld() =
    member _.Bind(m : 'a, f : 'a -> int) = f m
    member _.MergeSources(a : 'a, b : 'b) = (a, b)
    member _.For(xs : seq<'a>, f : 'a -> int) = 0
    member _.Return(x : int) = x
    member _.Zero() = 0
    member _.Delay(f : unit -> int) = f ()
    member _.TryWith(b : int, h : exn -> int) = b
let bld = Bld()
let (|Ap|) (e : 'e) (v : 'v) = v
let (|Ap2|) (e : 'e) (f : 'f) (v : 'v) = v
let x = 1
let y = 1
";

/// The placeholders of a site: the pattern, and the type of the value it
/// matches.
const HOLE: &str = "⟨h⟩";
const TYPE: &str = "⟨t⟩";

/// A site holding one pattern, [`HOLE`], in a declaration named `{g}`, and
/// the type its pattern matches, if the site fixes one.
const SITES: &[(&str, &str, Option<Ty>)] = &[
    (
        "module let",
        "module M{g} =\n    let (⟨h⟩) = (failwith \"\" : ⟨t⟩)",
        None,
    ),
    (
        "local let",
        "let {g} () =\n    let (⟨h⟩) = failwith \"\"\n    0",
        None,
    ),
    (
        "match",
        "let {g} () = match failwith \"\" with ⟨h⟩ -> 0",
        None,
    ),
    ("function", "let {g} : _ -> int = function ⟨h⟩ -> 0", None),
    (
        "try",
        "let {g} () = try failwith \"\" with ⟨h⟩ -> 0",
        Some(Ty::Exn),
    ),
    ("for", "let {g} () = for ⟨h⟩ in [failwith \"\"] do ()", None),
    (
        "computation match",
        "let {g} = bld { match failwith \"\" with | ⟨h⟩ -> return 0 }",
        None,
    ),
    (
        "computation try",
        "let {g} = bld { try return 0 with | ⟨h⟩ -> return 0 }",
        Some(Ty::Exn),
    ),
    (
        "computation match!",
        "let {g} = bld { match! failwith \"\" with | ⟨h⟩ -> return 0 }",
        None,
    ),
    (
        "computation let",
        "let {g} =\n    bld {\n        let (⟨h⟩) = failwith \"\"\n        return 0\n    }",
        None,
    ),
    (
        "computation for",
        "let {g} = bld { for ⟨h⟩ in [failwith \"\"] do () }",
        None,
    ),
    (
        "list match",
        "let {g} = [ match failwith \"\" with | ⟨h⟩ -> yield 0 ]",
        None,
    ),
    (
        "list for",
        "let {g} = [ for ⟨h⟩ in [failwith \"\"] -> 0 ]",
        None,
    ),
    (
        "list try",
        "let {g} = [ try yield 0 with | ⟨h⟩ -> yield 0 ]",
        Some(Ty::Exn),
    ),
    (
        "list let",
        "let {g} =\n    [\n        let (⟨h⟩) = failwith \"\"\n        yield 0\n    ]",
        None,
    ),
    (
        "let!",
        "let {g} =\n    bld {\n        let! ⟨h⟩ = failwith \"\"\n        return 0\n    }",
        None,
    ),
];

/// A `let!` and its `and!`s, one pattern each, in a declaration named `{g}`.
fn let_bang_text(pats: &[&P]) -> String {
    let mut out = String::from("let {g} =\n    bld {\n");
    for (i, p) in pats.iter().enumerate() {
        let keyword = if i == 0 { "let!" } else { "and!" };
        out.push_str(&format!(
            "        {keyword} {} = failwith \"\"\n",
            render(p)
        ));
    }
    out.push_str("        return 0\n    }");
    out
}

/// One cell: its site, its text, and whether the reference refuses it.
#[derive(Debug, Clone)]
struct Cell {
    site: &'static str,
    text: String,
    refuses: bool,
}

/// The type `p` matches at a site fixing `site_ty`, if `p` is well typed
/// there.
fn typed_at(p: &P, site_ty: &Option<Ty>) -> Option<String> {
    let mut infer = Infer::default();
    let ty = match site_ty {
        Some(t) => t.clone(),
        None => infer.fresh(),
    };
    infer
        .pat(p, &ty, &mut BTreeMap::new())
        .then(|| infer.print(&ty))
}

/// Whether the patterns of a `let!` and its `and!`s are well typed together.
fn typed_together(pats: &[&P]) -> bool {
    let mut infer = Infer::default();
    let mut names = BTreeMap::new();
    pats.iter().all(|p| {
        let ty = infer.fresh();
        infer.pat(p, &ty, &mut names)
    })
}

/// The domain's patterns of the enumerations: those of up to
/// [`EVERY_SITE_SIZE`] nodes, and the rest.
fn domain_patterns() -> (Vec<P>, Vec<P>) {
    let (mut small, mut rest) = (Vec::new(), Vec::new());
    for (alphabet, max) in [(full(), DOMAIN_FULL_SIZE), (deep(), DOMAIN_DEEP_SIZE)] {
        for_each_up_to(&alphabet, max, &mut |p| {
            if in_domain(p) {
                if size(p) <= EVERY_SITE_SIZE {
                    small.push(p.clone());
                } else {
                    rest.push(p.clone());
                }
            }
        });
    }
    for ps in [&mut small, &mut rest] {
        let mut seen = BTreeMap::new();
        ps.retain(|p| first_rendering(&mut seen, p));
    }
    (small, rest)
}

/// Whether `p` is the first pattern `seen` meets that renders as it does,
/// recording it if so. The enumerations share patterns, and two that differ
/// must not render alike, or the second would go unchecked.
fn first_rendering(seen: &mut BTreeMap<String, P>, p: &P) -> bool {
    match seen.entry(render(p)) {
        Entry::Vacant(v) => {
            v.insert(p.clone());
            true
        }
        Entry::Occupied(o) => {
            assert_eq!(o.get(), p, "two patterns render as {:?}", o.key());
            false
        }
    }
}

/// Every cell of the domain.
fn cells() -> Vec<Cell> {
    let (small, rest) = domain_patterns();
    let mut out = Vec::new();
    let mut at = |site: &'static str, template: &str, site_ty: &Option<Ty>, p: &P| {
        if let Some(ty) = typed_at(p, site_ty) {
            out.push(Cell {
                site,
                text: template.replace(HOLE, &render(p)).replace(TYPE, &ty),
                refuses: reference_binds_twice(&[p]),
            });
        }
    };
    for (site, template, site_ty) in SITES {
        for p in &small {
            at(site, template, site_ty, p);
        }
    }
    let (_, template, site_ty) = SITES
        .iter()
        .find(|(site, ..)| *site == "match")
        .expect("a match site");
    for p in &rest {
        at("match", template, site_ty, p);
    }
    let by_size: Vec<Vec<P>> = {
        let mut by_size = vec![Vec::new(); DOMAIN_LET_BANG_SIZE + 1];
        for p in small.iter().chain(&rest) {
            if size(p) <= DOMAIN_LET_BANG_SIZE {
                by_size[size(p)].push(p.clone());
            }
        }
        by_size
    };
    for_each_slot_list(&by_size, DOMAIN_LET_BANG_SIZE, &mut |slots| {
        if slots.len() >= 2 && typed_together(slots) {
            out.push(Cell {
                site: "let! and!",
                text: let_bang_text(slots),
                refuses: reference_binds_twice(slots),
            });
        }
    });
    out
}

/// The tree's verdict on `text`: whether the strict lowering admits it, or
/// the decline it gives.
fn tree_verdict(text: &str) -> Result<(), Decline> {
    let parse = borzoi_cst::parser::parse(text);
    assert!(parse.errors.is_empty(), "{text:?}: {:?}", parse.errors);
    lower_file_strict::<DefaultVersion>(&normalise_parse(&parse)).map(|_| ())
}

/// How many cells one checked file holds.
const CELLS_PER_FILE: usize = 300;

/// FCS's error codes for each of `texts`, checked as one file after the
/// prelude.
fn fcs_codes(texts: &[String]) -> Vec<Vec<i64>> {
    let mut source = format!("module M\n{PRELUDE}");
    let mut lines = source.lines().count() as u64;
    let mut ranges = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        let text = text.replace("{g}", &format!("g{i}"));
        source.push_str(&text);
        source.push('\n');
        let first = lines + 1;
        lines += text.lines().count() as u64;
        ranges.push(first..=lines);
    }
    debug_assert_eq!(lines, source.lines().count() as u64);
    let mut codes = vec![Vec::new(); texts.len()];
    for (line, code, message) in check_standalone_errors(&source, DefaultVersion::LANGUAGE) {
        let i = ranges
            .iter()
            .position(|r| r.contains(&line))
            .unwrap_or_else(|| panic!("an error outside every cell, line {line}: {message}"));
        codes[i].push(code);
    }
    codes
}

#[test]
fn every_domain_pattern_renders_as_itself() {
    let (small, rest) = domain_patterns();
    let mut failures = Vec::new();
    for p in small.iter().chain(&rest) {
        let text = format!("let ({}) = 0", render(p));
        let parse = borzoi_cst::parser::parse(&text);
        let read = lone_binding_pattern::<DefaultVersion>(&normalise_parse(&parse));
        if !parse.errors.is_empty() || read.as_ref() != Ok(p) {
            failures.push(format!("{text}: {:?}, {read:?}", parse.errors));
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
}

#[test]
fn the_reference_refuses_what_fcs_reports_bound_twice_on_the_domain() {
    let cells = cells();
    let chunks: Vec<&[Cell]> = cells.chunks(CELLS_PER_FILE).collect();
    let checked = par_map(chunks.len(), |i| {
        let texts: Vec<String> = chunks[i].iter().map(|c| c.text.clone()).collect();
        fcs_codes(&texts)
    });
    let mut failures = Vec::new();
    // How many cells of each site the tree refuses, and how many draw
    // FS0018, keyed (site, the tree refuses, FCS reports FS0018).
    let mut census: BTreeMap<(&str, bool, bool), usize> = BTreeMap::new();
    for (cells, codes) in chunks.iter().zip(checked) {
        for (cell, codes) in cells.iter().zip(codes) {
            let text = cell.text.replace("{g}", "g");
            if codes.iter().any(|c| !matches!(c, 38 | 18)) {
                failures.push(format!(
                    "{}: FCS reports {codes:?}, not only FS0038 and FS0018: {text}",
                    cell.site
                ));
                continue;
            }
            let bound_twice = codes.contains(&38);
            let verdict = tree_verdict(&text);
            *census
                .entry((cell.site, verdict.is_err(), codes.contains(&18)))
                .or_default() += 1;
            let wrong = match verdict {
                Err(d) if d != BOUND_TWICE => Some(format!("declines as {d:?}")),
                v if v.is_err() != bound_twice || v.is_err() != cell.refuses => Some(format!(
                    "refuses: {}, the reference refuses: {}, FCS reports FS0038: {bound_twice}",
                    v.is_err(),
                    cell.refuses
                )),
                _ => None,
            };
            if let Some(wrong) = wrong {
                failures.push(format!("{}: {wrong}: {text}", cell.site));
            }
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(site, the tree refuses, FCS reports FS0018) -> cells: {census:#?}");
    let count = |site: &str, refuses: bool| -> usize {
        census
            .iter()
            .filter(|((s, r, _), _)| *s == site && *r == refuses)
            .map(|(_, n)| n)
            .sum()
    };
    for site in SITES.iter().map(|(s, ..)| *s).chain(["let! and!"]) {
        assert!(
            count(site, true) > 0 && count(site, false) > 0,
            "{site} graded no refused or no admitted cell: {census:?}"
        );
    }
    assert!(
        census.iter().any(|((_, _, fs0018), _)| *fs0018),
        "no cell drew FS0018: {census:?}"
    );
}

/// FCS's verdict on a repeated upper-case name depends on what it resolves
/// to, which is why the tree leaves it to name resolution: the same pattern
/// is accepted for a union case and a literal, and refused for a name that
/// resolves to nothing.
#[test]
fn a_repeated_upper_case_name_is_refused_only_when_it_resolves_to_nothing() {
    let texts: Vec<String> = ["A", "Lit", "Xy"]
        .iter()
        .map(|n| format!("let {{g}} () = match failwith \"\" with ({n}, {n}) -> 0"))
        .collect();
    let codes = fcs_codes(&texts);
    assert_eq!(codes, vec![vec![], vec![], vec![38]]);
}

/// Which of FCS's rules for parameters [`reference_params_bind_twice`]
/// applies: all of them, or all but one, to show that the domain's cells
/// tell each rule apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rules {
    /// A tuple parameter is one name per item (`SimplePatsOfPat`).
    split: bool,
    /// Generated names are drawn from the last parameter to the first
    /// (`PushCurriedPatternsToExpr`'s `foldBack`).
    right_to_left: bool,
    /// `()` is named `unitVar` and the count of names taken.
    unit_count: bool,
    /// A parameter that is not a name is matched, in a scope of its own,
    /// against the name FCS gives it.
    pushed: bool,
    /// After the first parameter, every name it spells as FCS's parser
    /// reads names is taken (`augmentTakenNamesFromFirstGroup`).
    augment: bool,
    /// That collection stops at a type annotation.
    augment_stops_at_typed: bool,
    /// It takes an active pattern's expressions as patterns.
    augment_reads_expressions: bool,
}

const FCS_RULES: Rules = Rules {
    split: true,
    right_to_left: true,
    unit_count: true,
    pushed: true,
    augment: true,
    augment_stops_at_typed: true,
    augment_reads_expressions: true,
};

/// Each rule of [`FCS_RULES`] dropped in turn.
fn ablations() -> Vec<(&'static str, Rules)> {
    let all = FCS_RULES;
    vec![
        (
            "split",
            Rules {
                split: false,
                ..all
            },
        ),
        (
            "right_to_left",
            Rules {
                right_to_left: false,
                ..all
            },
        ),
        (
            "unit_count",
            Rules {
                unit_count: false,
                ..all
            },
        ),
        (
            "pushed",
            Rules {
                pushed: false,
                ..all
            },
        ),
        (
            "augment",
            Rules {
                augment: false,
                ..all
            },
        ),
        (
            "augment_stops_at_typed",
            Rules {
                augment_stops_at_typed: false,
                ..all
            },
        ),
        (
            "augment_reads_expressions",
            Rules {
                augment_reads_expressions: false,
                ..all
            },
        ),
    ]
}

/// FCS's rule for a function's or a lambda's parameters `params`, under
/// `rules`, transcribed from `SimplePatsOfPat` (`SyntaxTreeOps.fs`) and
/// `TcSimplePats` and `TcIteratedLambdas` (`CheckPatterns.fs`,
/// `CheckExpressions.fs`), with names read as the tree reads them, and the
/// declaration's generator of parameter names having drawn `drawn` before:
/// whether some name is bound while the set holds it.
///
/// Each parameter is read as names: `()` as none; a tuple as one per item,
/// each item read as follows; a name as itself, through a type annotation;
/// `p as x` as `x`; anything else as `_argN`, the generator's next draw,
/// and, unless it is `_`, matched against it in a scope of its own, where
/// [`reference_binds_twice`] holds it. A name starting with a capital is
/// read as one that resolves, so FCS draws an `_argN` for it too. One set
/// of taken names threads through the parameters' names from the first;
/// `()` takes `unitVar` and the set's size; and after the first parameter,
/// the set takes every name it spells where FCS's parser reads a name.
fn reference_params_bind_twice(params: &[&P], drawn: usize, rules: Rules) -> bool {
    let mut counter = drawn;
    let mut groups: Vec<Option<Vec<SimplePat>>> = Vec::new();
    let order: Vec<usize> = if rules.right_to_left {
        (0..params.len()).rev().collect()
    } else {
        (0..params.len()).collect()
    };
    groups.resize(params.len(), None);
    for i in order {
        groups[i] = simple_pats(params[i], &mut counter, rules);
    }
    let mut taken = BTreeSet::new();
    let mut twice = false;
    for (i, (p, group)) in params.iter().zip(groups).enumerate() {
        match group {
            None => {
                let count = if rules.unit_count { taken.len() } else { 0 };
                bind(&format!("unitVar{count}"), &mut taken, &mut twice);
            }
            Some(items) => {
                for SimplePat { name, pushed } in items {
                    bind(&name, &mut taken, &mut twice);
                    if rules.pushed
                        && let Some(q) = pushed
                    {
                        twice |= reference_binds_twice(&[q]);
                    }
                }
            }
        }
        if i == 0 && rules.augment {
            collect(p, &mut taken, rules);
        }
    }
    twice
}

/// One name a parameter binds, and the pattern FCS matches against it in a
/// scope of its own, if any.
#[derive(Clone)]
struct SimplePat<'a> {
    name: String,
    pushed: Option<&'a P>,
}

/// `SimplePatsOfPat`: the names `p` binds as a parameter, each with the
/// pattern matched against it, or `None` for `()`.
fn simple_pats<'a>(p: &'a P, counter: &mut usize, rules: Rules) -> Option<Vec<SimplePat<'a>>> {
    match p {
        Pat::Const(Const::Unit) => None,
        Pat::Tuple(items) if rules.split => Some(
            items
                .as_slice()
                .iter()
                .map(|q| simple_pat(q, counter))
                .collect(),
        ),
        _ => Some(vec![simple_pat(p, counter)]),
    }
}

/// `SimplePatOfPat`: the name `q` binds as one parameter, and the pattern
/// matched against it.
fn simple_pat<'a>(q: &'a P, counter: &mut usize) -> SimplePat<'a> {
    let mut draw = || {
        *counter += 1;
        format!("_arg{counter}")
    };
    let (name, pushed) = match q {
        Pat::Typed { pat, .. } => return simple_pat(pat, counter),
        Pat::Name(path) => match path.segments() {
            [only] if !leads_stably_uppercase(only.as_str()) => (only.as_str().to_owned(), None),
            _ => (draw(), Some(q)),
        },
        Pat::As {
            alias: AsAlias::Var(v),
            ..
        } => (v.as_str().to_owned(), Some(q)),
        Pat::Wildcard => (draw(), None),
        _ => (draw(), Some(q)),
    };
    SimplePat { name, pushed }
}

/// `collectBoundIdTextsFromPat`: the names `p` spells where FCS's parser
/// reads a name (`SynPat.Named`), into `out`.
fn collect(p: &P, out: &mut BTreeSet<String>, rules: Rules) {
    let mut each = |ps: &mut dyn Iterator<Item = &P>| ps.for_each(|p| collect(p, out, rules));
    match p {
        Pat::Name(path) => {
            if let [only] = path.segments()
                && !leads_stably_uppercase(only.as_str())
            {
                out.insert(only.as_str().to_owned());
            }
        }
        Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
        Pat::Ctor { args, .. } => {
            if rules.augment_reads_expressions {
                each(&mut args.as_slice().iter());
            } else {
                each(&mut args.as_slice().last().into_iter());
            }
        }
        Pat::Tuple(ps) | Pat::Ands(ps) => each(&mut ps.as_slice().iter()),
        Pat::List(ps) | Pat::Array(ps) => each(&mut ps.iter()),
        Pat::Cons { head, tail } => each(&mut [&**head, &**tail].into_iter()),
        Pat::Typed { pat, .. } => {
            if !rules.augment_stops_at_typed {
                collect(pat, out, rules);
            }
        }
        Pat::As { pat, alias } => {
            collect(pat, out, rules);
            match alias {
                AsAlias::Var(v) => {
                    out.insert(v.as_str().to_owned());
                }
                AsAlias::Pat(a) => collect(a.pat(), out, rules),
            }
        }
        Pat::Or(l, r) => each(&mut [&**l, &**r].into_iter()),
        Pat::Record(fields) => each(&mut fields.as_slice().iter().map(|(_, p)| p)),
    }
}

/// Whether FCS refuses `params` after some number of draws: the tree cannot
/// see how many names the declaration around it has drawn.
///
/// Which number matters only through the `_argN` the parameters draw, and
/// those meet only an `_argK` the parameters spell. From the largest such
/// `K` on, every count draws past all of them and reads the parameters
/// alike, which the assertion checks against a count past every draw; so
/// every count up to that `K` is tried, at a cost linear in it. Each `K` is
/// read after `_arg` anywhere in the parameters' `Debug` text, which holds
/// each of their identifiers; a `K` read where no name is spelled only adds
/// counts to try, and one past `usize` is never drawn.
fn reference_params_may_bind_twice(params: &[&P]) -> bool {
    let draws: usize = params.iter().map(|p| size(p)).sum();
    let text = format!("{params:?}");
    let last = text
        .split("_arg")
        .skip(1)
        .filter_map(|after| {
            let digits = after.bytes().take_while(u8::is_ascii_digit).count();
            after[..digits].parse::<usize>().ok()
        })
        .max()
        .unwrap_or(0);
    let past = reference_params_bind_twice(params, last, FCS_RULES);
    assert_eq!(
        past,
        reference_params_bind_twice(params, last.saturating_add(draws + 1), FCS_RULES),
        "two counts past every spelled `_argK` read {params:?} apart"
    );
    past || (0..last).any(|drawn| reference_params_bind_twice(params, drawn, FCS_RULES))
}

/// Whether the tree refuses `params` as parameters.
fn params_refused(params: &[&P]) -> bool {
    let pats = Vec1::from_vec(params.iter().map(|p| (*p).clone()).collect()).expect("one");
    Params::<DefaultVersion>::new(pats).is_err()
}

fn generated_name_leaves() -> Vec<P> {
    ["_arg1", "_arg2", "unitVar0", "unitVar1"]
        .into_iter()
        .map(name)
        .collect()
}

/// The parameters' own leaves: `()`, the names FCS generates for
/// parameters, and `_arg`, which it never generates.
fn parameters_alphabet() -> Alphabet {
    let mut leaves = vec![
        Pat::Wildcard,
        name("x"),
        name("y"),
        name("X"),
        Pat::Name(LongIdent(
            Vec1::from_vec(vec![id("A"), id("B")]).expect("one"),
        )),
        Pat::Const(Const::Unit),
        name("_arg"),
    ];
    leaves.extend(generated_name_leaves());
    Alphabet {
        leaves,
        unary: true,
        ternary: false,
        as_var: true,
        arrays: false,
    }
}

/// The most nodes a list of parameters holds in all.
const PARAMS_SIZE: usize = 5;

/// A spelled `_argK` collides with a parameter's draw after however many
/// draws put the draw on `K`, which no fixed bound on `K` covers.
#[test]
fn every_spelled_draw_is_reached() {
    for k in [1, 2, 3, 4, 5, 9, 10, 64, 1_000_000] {
        let spelled = name(&format!("_arg{k}"));
        let wildcards = Pat::Tuple(two(vec![Pat::Wildcard, Pat::Wildcard, Pat::Wildcard]));
        for params in [
            vec![&spelled, &Pat::Wildcard],
            vec![&spelled, &wildcards],
            vec![&wildcards, &spelled],
        ] {
            assert!(
                reference_params_may_bind_twice(&params),
                "the reference never draws onto `_arg{k}`: {params:?}"
            );
            assert!(params_refused(&params), "admitted: {params:?}");
        }
    }
}

/// A draw that misses every spelled `_argK` leaves one more name taken than
/// a draw onto one, so `()` takes a larger `unitVar`: after one draw, the
/// parameters `(One _arg1) () unitVar2` give `()` the name `unitVar2`, which
/// the last parameter binds again, where after none `()` takes `unitVar1`.
#[test]
fn a_draw_past_every_spelled_name_is_tried() {
    let one = ctor("One", vec![name("_arg1")]);
    let unit_var = name("unitVar2");
    let params = [&one, &Pat::Const(Const::Unit), &unit_var];
    assert!(
        !reference_params_bind_twice(&params, 0, FCS_RULES),
        "refused after no draws: {params:?}"
    );
    assert!(
        reference_params_bind_twice(&params, 1, FCS_RULES),
        "admitted after one draw: {params:?}"
    );
    assert!(
        reference_params_may_bind_twice(&params),
        "the reference never draws past `_arg1`: {params:?}"
    );
    assert!(params_refused(&params), "admitted: {params:?}");
}

#[test]
fn params_refuse_what_the_reference_refuses() {
    let mut failures = Vec::new();
    // (parameters, the reference refuses, the tree refuses) -> lists.
    let mut census: BTreeMap<(usize, bool, bool), usize> = BTreeMap::new();
    for alphabet in [full(), deep(), parameters_alphabet()] {
        for_each_slot_list_up_to(&alphabet, PARAMS_SIZE, &mut |slots| {
            let expected = reference_params_may_bind_twice(slots);
            let refused = params_refused(slots);
            *census.entry((slots.len(), expected, refused)).or_default() += 1;
            if expected && !refused {
                failures.push(format!("admitted, the reference refuses: {slots:?}"));
            }
        });
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(parameters, the reference refuses, the tree refuses) -> lists: {census:?}");
    // The tree's verdicts, pinned: the reference bounds its refusals from
    // below, and this from above, so a refusal it gains or loses shows.
    let pinned: BTreeMap<(usize, bool, bool), usize> = BTreeMap::from([
        ((1, false, false), 597_301),
        ((1, false, true), 191_828),
        ((1, true, true), 44_825),
        ((2, false, false), 764_577),
        ((2, false, true), 251_089),
        ((2, true, true), 169_607),
        ((3, false, false), 638_713),
        ((3, false, true), 240_098),
        ((3, true, true), 287_785),
    ]);
    assert_eq!(census, pinned);
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 1024,
        max_local_rejects: u32::MAX,
        ..ProptestConfig::default()
    })]

    #[test]
    fn generated_params_are_refused_when_the_reference_refuses(
        ps in prop::collection::vec(generate::pat::<DefaultVersion>(), 1..=3),
    ) {
        let slots: Vec<&P> = ps.iter().collect();
        if reference_params_may_bind_twice(&slots) {
            prop_assert!(params_refused(&slots));
        }
    }
}

/// Whether FCS reads `p` as a parameter as the reference does: `()`, or a
/// pattern of the domain.
fn param_in_domain(p: &P) -> bool {
    matches!(p, Pat::Const(Const::Unit)) || in_domain(p)
}

/// The leaves of the parameters FCS checks.
fn parameters_domain_alphabet() -> Alphabet {
    let mut leaves = vec![Pat::Wildcard, name("x"), name("y"), Pat::Const(Const::Unit)];
    leaves.extend(generated_name_leaves());
    Alphabet {
        leaves,
        unary: true,
        ternary: false,
        as_var: true,
        arrays: false,
    }
}

/// The most nodes the parameters FCS checks at every site hold in all.
const DOMAIN_PARAMS_EVERY_SITE_SIZE: usize = 3;
/// The most nodes the parameters FCS checks at a lambda hold in all.
const DOMAIN_PARAMS_SIZE: usize = 4;

/// A site holding parameters, [`HOLE`], in a declaration named `{g}`, as
/// the first in its declaration to draw a generated name.
const PARAM_SITES: &[(&str, &str)] = &[
    ("module function", "let {g} ⟨h⟩ = 0"),
    ("local function", "let {g} () =\n    let f ⟨h⟩ = 0\n    0"),
    ("lambda", "let {g} = fun ⟨h⟩ -> 0"),
];

/// Every parameters cell of the domain, each with its parameters.
fn param_cells() -> Vec<(Cell, Vec<P>)> {
    let by_size: Vec<Vec<P>> = {
        let mut seen = BTreeMap::new();
        up_to(&parameters_domain_alphabet(), DOMAIN_PARAMS_SIZE)
            .into_iter()
            .map(|ps| {
                ps.into_iter()
                    .filter(|p| {
                        param_in_domain(p)
                            && (matches!(p, Pat::Const(Const::Unit))
                                || typed_at(p, &None).is_some())
                    })
                    .filter(|p| first_rendering(&mut seen, p))
                    .collect()
            })
            .collect()
    };
    let mut out = Vec::new();
    for_each_slot_list(&by_size, DOMAIN_PARAMS_SIZE, &mut |slots| {
        let total: usize = slots.iter().map(|p| size(p)).sum();
        let text = slots
            .iter()
            .map(|p| render(p))
            .collect::<Vec<_>>()
            .join(" ");
        let refuses = reference_params_bind_twice(slots, 0, FCS_RULES);
        for (site, template) in PARAM_SITES {
            if total <= DOMAIN_PARAMS_EVERY_SITE_SIZE || *site == "lambda" {
                out.push((
                    Cell {
                        site,
                        text: template.replace(HOLE, &text),
                        refuses,
                    },
                    slots.iter().map(|p| (*p).clone()).collect(),
                ));
            }
        }
    });
    out
}

#[test]
fn every_domain_parameter_list_renders_as_itself() {
    let mut failures = Vec::new();
    for (cell, params) in param_cells() {
        if cell.site != "lambda" {
            continue;
        }
        let text = cell.text.replace("{g}", "g");
        let parse = borzoi_cst::parser::parse(&text);
        let read = lambda_params::<DefaultVersion>(&normalise_parse(&parse));
        if !parse.errors.is_empty() || read.as_deref() != Ok(params.as_slice()) {
            failures.push(format!("{text}: {:?}, {read:?}", parse.errors));
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
}

#[test]
fn the_params_reference_refuses_what_fcs_reports_bound_twice_on_the_domain() {
    let cells = param_cells();
    let chunks: Vec<&[(Cell, Vec<P>)]> = cells.chunks(CELLS_PER_FILE).collect();
    let checked = par_map(chunks.len(), |i| {
        let texts: Vec<String> = chunks[i].iter().map(|(c, _)| c.text.clone()).collect();
        fcs_codes(&texts)
    });
    let mut failures = Vec::new();
    // (site, the reference refuses, the tree refuses) -> cells.
    let mut census: BTreeMap<(&str, bool, bool), usize> = BTreeMap::new();
    // How many cells each reference with one rule dropped misreads.
    let mut misread: BTreeMap<&str, usize> = ablations().iter().map(|(r, _)| (*r, 0)).collect();
    for (cells, codes) in chunks.iter().zip(checked) {
        for ((cell, params), codes) in cells.iter().zip(codes) {
            let text = cell.text.replace("{g}", "g");
            if codes.iter().any(|c| !matches!(c, 38 | 18)) {
                failures.push(format!(
                    "{}: FCS reports {codes:?}, not only FS0038 and FS0018: {text}",
                    cell.site
                ));
                continue;
            }
            let bound_twice = codes.contains(&38);
            let verdict = tree_verdict(&text);
            *census
                .entry((cell.site, cell.refuses, verdict.is_err()))
                .or_default() += 1;
            let wrong = match verdict {
                Err(d) if d != BOUND_TWICE => Some(format!("declines as {d:?}")),
                _ if cell.refuses != bound_twice => Some(format!(
                    "the reference refuses: {}, FCS reports FS0038: {bound_twice}",
                    cell.refuses
                )),
                Ok(()) if cell.refuses => Some("admitted, the reference refuses".to_owned()),
                _ => None,
            };
            if let Some(wrong) = wrong {
                failures.push(format!("{}: {wrong}: {text}", cell.site));
            }
            let slots: Vec<&P> = params.iter().collect();
            for (rule, rules) in ablations() {
                if reference_params_bind_twice(&slots, 0, rules) != bound_twice {
                    *misread.get_mut(rule).expect("an ablation") += 1;
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(site, the reference refuses, the tree refuses) -> cells: {census:#?}");
    eprintln!("rule dropped -> cells misread: {misread:?}");
    for (site, _) in PARAM_SITES {
        for (refuses, refused) in [(false, false), (true, true), (false, true)] {
            assert!(
                census.get(&(*site, refuses, refused)).copied().unwrap_or(0) > 0,
                "{site} graded no cell the reference refuses: {refuses}, the tree: \
                 {refused}: {census:?}"
            );
        }
    }
    for (rule, n) in &misread {
        assert!(*n > 0, "no cell tells FCS's rule {rule} apart: {misread:?}");
    }
}
