//! The tree's refusal of a pattern binding one name twice (FS0038) or holding
//! an or-pattern whose sides bind different names (FS0018), at the sites of
//! one pattern ([`LinearPat`]: a clause's, a `for`'s, a pattern `let`'s) and
//! at a `let!` with its `and!`s ([`LetBang`], whose patterns share one set of
//! names), held by two properties.
//!
//! * **The tree refuses what the reference refuses.** [`reference`]
//!   transcribes FCS's rules (`TcPatBindingName` and `TcPatOr` in
//!   `CheckPatterns.fs`): one set of taken names threads through the patterns
//!   from left to right, a name bound while the set holds it is bound twice
//!   (FS0038), and an or-pattern's two sides each start from the set before
//!   it, FS0018 if they leave different sets, the set after it being their
//!   union. It reads names as the tree does: a single name binds unless it
//!   starts with a capital every Unicode version agrees on
//!   ([`leads_stably_uppercase`]), an `as` alias that is a variable binds,
//!   and of a constructor's arguments only the last is a pattern.
//!   [`LinearPat::new`] and [`LetBang::new`] must refuse exactly what the
//!   reference refuses, and why ([`Reading::refusal`]: a name bound twice
//!   before sides that differ), on every pattern of up to [`FULL_SIZE`] nodes
//!   over [`full`], every one of up to [`DEEP_SIZE`] over [`deep`], every
//!   `let!` of up to three patterns of [`LET_BANG_SIZE`] nodes in all over
//!   either, and the patterns the round trip's generator draws. No FCS is
//!   involved.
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
//!   a pattern's names, an or-pattern's sides binding each name at one type).
//!   It must report nothing but FS0038 and FS0018, each exactly when the
//!   reference does, and the tree must decline the cell for the reference's
//!   refusal ([`pat_refused`]). Each rule of an or-pattern's ([`OrRules`]),
//!   dropped, misreads some cell. Each pattern is printed by [`render`],
//!   whose text must lower to the pattern it printed.
//!
//! FCS checks one pattern alike at every site, so the domain's patterns of
//! up to [`EVERY_SITE_SIZE`] nodes are checked at every site and the rest at
//! a `match`'s clause alone. The sites are each place the tree holds a
//! [`LinearPat`] (a module's, a function's, a builder's and a list's pattern
//! `let`, the clauses of `match` and `try … with` as expressions and as a
//! builder's or a list's statements, of `function` and a builder's `match!`,
//! and `for … in` in each), and a `let!` with its `and!`s. The cells are
//! checked at the default version; FCS reads them alike at every version the
//! tree targets, which [`the_reference_reads_as_fcs_at_every_version`] holds
//! on a `match`'s clause of up to [`EVERY_SITE_SIZE`] nodes, every `let!`
//! with its `and!`s, and every lambda's parameters of the domains, where the
//! version reads their syntax.
//!
//! A function's or a lambda's parameters ([`Params`]) share one set of names
//! too, but FCS reads them by rules of their own, transcribed in
//! [`reference_params`]: a parameter that is not a name is matched in a
//! scope of its own, which [`reference`] reads, so every or-pattern among
//! them is read as at a clause. There the claim is soundness: every list
//! of parameters the reference finds a name bound twice in, after any number
//! of names the declaration around it has drawn, [`Params::new`] refuses as
//! bound twice; it refuses so some the reference finds none in (#1445,
//! #1463), as many as the test pins; and a list it does not refuse so, it
//! refuses for its sides exactly when the reference finds an or-pattern's
//! sides differ ([`params_wrong`]), on every list of up to three parameters
//! of [`PARAMS_SIZE`] nodes in all over [`full`], [`deep`] and
//! [`parameters_alphabet`], and the lists the generator draws. The reference
//! must read as FCS does on parameters of the domain ([`param_in_domain`]) over
//! [`parameters_domain_alphabet`], of up to [`DOMAIN_PARAMS_EVERY_SITE_SIZE`]
//! nodes in all at each of [`PARAM_SITES`] and [`DOMAIN_PARAMS_SIZE`] at a
//! lambda: FCS reports nothing but FS0038 and FS0018, each exactly when the
//! reference does; the tree refuses as [`params_wrong`] allows; and each rule
//! of the reference ([`Rules`]), dropped, misreads some cell.
//!
//! Outside the domain the claim is the first property alone. There the
//! reference's reading, and so the tree's, differs from FCS's:
//!
//! * a name starting with a capital binds only if it resolves to nothing,
//!   which is name resolution's business, as whether a name is bound at all
//!   is: the tree counts no such name, so it admits a pattern repeating one
//!   that resolves to nothing, which FCS refuses
//!   ([`a_repeated_upper_case_name_is_refused_only_when_it_resolves_to_nothing`]),
//!   and an or-pattern with one on a side, such as `(X | _)`, which FCS
//!   refuses when it resolves to nothing
//!   ([`an_upper_case_name_on_one_side_is_refused_only_when_it_resolves_to_nothing`]);
//! * a name whose initial some Unicode version reads as upper-case and
//!   another does not, or that no version gives a case (#1457), is counted,
//!   which refuses more than FCS, `(Ā, Ā)` and `(Ā | _)` with `Ā` a literal
//!   ([`a_name_of_an_unsure_initial_is_counted`]);
//! * an expression an active pattern with no result or `nameof` takes is
//!   read as a constructor's last argument, a pattern, which refuses more
//!   than FCS, `(Eq x, x)` and `(Eq x | _)` with `Eq` matching nothing after
//!   its expression (#1449,
//!   [`an_expression_of_an_active_pattern_with_no_result_is_counted`]).
//!
//! The alphabets apply `Ap` and `Ap2` to every pattern, and hold each
//! application whose arguments before its last F# reads as expressions
//! ([`reads_as_expression`]).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use borzoi_print::names::{Ident, LongIdent, VarName, leads_stably_uppercase};
use borzoi_print::tree::{
    AliasPat, AndBang, AsAlias, Const, Expr, ExprArg, InBuilder, LetBang, LinearPat, Params, Pat,
    PatRefusal, Type,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{DefaultVersion, Gate, LanguageFeature, LanguageVersion, Version};
use proptest::prelude::*;

use super::check::check_standalone_errors;
use super::ctor_args;
use super::generate;
use super::lower::{Decline, lambda_params, lone_binding_pattern, lower_file_strict, pat_refused};
use crate::common::normalised_ast::normalise_parse;
use crate::common::par_map;

pub(super) type P = Pat<DefaultVersion>;

/// What FCS's checker reports of patterns sharing one set of names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Reading {
    /// FS0038: a name bound while the set holds it.
    twice: bool,
    /// FS0018: an or-pattern whose two sides leave different sets.
    differ: bool,
}

impl Reading {
    /// The reading of FCS's error codes `codes`.
    fn of_codes(codes: &[i64]) -> Reading {
        Reading {
            twice: codes.contains(&38),
            differ: codes.contains(&18),
        }
    }

    /// The tree's refusal of a site its patterns are read so at: FS0038's
    /// before FS0018's.
    fn refusal(self) -> Option<PatRefusal> {
        if self.twice {
            Some(PatRefusal::BoundTwice)
        } else if self.differ {
            Some(PatRefusal::SidesBindDifferently)
        } else {
            None
        }
    }

    fn or(self, other: Reading) -> Reading {
        Reading {
            twice: self.twice || other.twice,
            differ: self.differ || other.differ,
        }
    }
}

/// Which of FCS's rules for an or-pattern (`TcPatOr`) [`reference_under`]
/// applies: all of them, or all but one, to show that the domain's cells
/// tell each rule apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OrRules {
    /// The sides' sets are compared, FS0018 if they differ.
    compared: bool,
    /// Each side starts from the set before the or-pattern; dropped, the
    /// right side starts from the set the left leaves.
    from_before: bool,
    /// The set after the or-pattern is the union of its sides'; dropped, it
    /// is the left side's.
    union: bool,
    /// The sides' whole sets are compared, so a side binding a name the set
    /// before held leaves it as it was; dropped, the names each side binds
    /// are compared.
    whole_sets: bool,
}

const FCS_OR: OrRules = OrRules {
    compared: true,
    from_before: true,
    union: true,
    whole_sets: true,
};

/// Each rule of [`FCS_OR`] dropped in turn.
fn or_ablations() -> Vec<(&'static str, OrRules)> {
    let all = FCS_OR;
    vec![
        (
            "compared",
            OrRules {
                compared: false,
                ..all
            },
        ),
        (
            "from_before",
            OrRules {
                from_before: false,
                ..all
            },
        ),
        (
            "union",
            OrRules {
                union: false,
                ..all
            },
        ),
        (
            "whole_sets",
            OrRules {
                whole_sets: false,
                ..all
            },
        ),
    ]
}

/// FCS's rules for a name bound twice and an or-pattern's sides, transcribed
/// from `CheckPatterns.fs`, over `pats` sharing one set of names, with names
/// read as the tree reads them.
fn reference(pats: &[&P]) -> Reading {
    reference_under(pats, FCS_OR)
}

/// [`reference`], with FCS's rules for an or-pattern `rules`.
fn reference_under(pats: &[&P], rules: OrRules) -> Reading {
    let mut walk = Walk {
        taken: BTreeSet::new(),
        reading: Reading::default(),
        rules,
    };
    for p in pats {
        walk.take(p);
    }
    walk.reading
}

/// `TcPatBindingName`: FS0038 if `taken` holds `name`, which it then holds.
fn bind(name: &str, taken: &mut BTreeSet<String>, twice: &mut bool) {
    if !taken.insert(name.to_owned()) {
        *twice = true;
    }
}

/// `TcPat`'s walk: the set of names taken, threaded through the patterns
/// from left to right, and what it has reported.
struct Walk {
    taken: BTreeSet<String>,
    reading: Reading,
    rules: OrRules,
}

impl Walk {
    fn bind(&mut self, name: &str) {
        bind(name, &mut self.taken, &mut self.reading.twice);
    }

    /// `TcPat` over `p`.
    fn take(&mut self, p: &P) {
        match p {
            Pat::Name(path) => {
                if let [only] = path.segments()
                    && !leads_stably_uppercase(only.as_str())
                {
                    self.bind(only.as_str());
                }
            }
            Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
            // The arguments before the last are an active pattern's
            // expressions.
            Pat::Ctor { last, .. } => self.take(last),
            Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().for_each(|p| self.take(p)),
            Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|p| self.take(p)),
            Pat::Cons { head, tail } => {
                self.take(head);
                self.take(tail);
            }
            Pat::Typed { pat, .. } => self.take(pat),
            // `TcPatNamedAs` binds the alias before the pattern;
            // `TcPatUnnamedAs` checks the pattern before the alias.
            Pat::As { pat, alias } => match alias {
                AsAlias::Var(v) => {
                    self.bind(v.as_str());
                    self.take(pat);
                }
                AsAlias::Pat(a) => {
                    self.take(pat);
                    self.take(a.pat());
                }
            },
            // `TcPatOr`: each side from the set before; FS0018 if they leave
            // different sets; then their union.
            Pat::Or(l, r) => {
                let before = self.taken.clone();
                self.take(l);
                let start = if self.rules.from_before {
                    before
                } else {
                    self.taken.clone()
                };
                let left = std::mem::replace(&mut self.taken, start);
                self.take(r);
                let right = std::mem::take(&mut self.taken);
                if self.rules.compared {
                    self.reading.differ |= if self.rules.whole_sets {
                        left != right
                    } else {
                        side_binds(l) != side_binds(r)
                    };
                }
                self.taken = if self.rules.union {
                    left.union(&right).cloned().collect()
                } else {
                    left
                };
            }
            Pat::Record(fields) => fields.as_slice().iter().for_each(|(_, p)| self.take(p)),
        }
    }
}

/// The names `p` binds, from a set of none, as [`Walk`] reads them.
fn side_binds(p: &P) -> BTreeSet<String> {
    let mut walk = Walk {
        taken: BTreeSet::new(),
        reading: Reading::default(),
        rules: FCS_OR,
    };
    walk.take(p);
    walk.taken
}

fn id(text: &str) -> Ident {
    Ident::new(text).expect("an identifier")
}

fn name(text: &str) -> P {
    Pat::Name(LongIdent::single(id(text)))
}

/// `head` applied to `args`, if F# reads each of them before the last as an
/// expression ([`reads_as_expression`]).
fn ctor(head: &str, mut args: Vec<P>) -> Option<P> {
    let last = args.pop().expect("one");
    if !args.iter().all(reads_as_expression) {
        return None;
    }
    Some(Pat::Ctor {
        name: LongIdent::single(id(head)),
        exprs: args.into_iter().map(ExprArg::new).collect(),
        last: Box::new(last),
    })
}

/// Whether F# reads `pat` as an expression where an active pattern takes
/// one (FCS's `ConvSynPatToSynExpr`): a name, a constant and `null`; a
/// tuple, a list, an array and a type annotation of such; and a
/// constructor applied to arguments whose last is one. Every other pattern
/// it refuses (FS0723).
fn reads_as_expression(pat: &P) -> bool {
    match pat {
        Pat::Name(_) | Pat::Const(_) | Pat::Null => true,
        Pat::Tuple(ps) => ps.as_slice().iter().all(reads_as_expression),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().all(reads_as_expression),
        Pat::Typed { pat, .. } => reads_as_expression(pat),
        Pat::Ctor { last, .. } => reads_as_expression(last),
        Pat::Wildcard
        | Pat::Cons { .. }
        | Pat::As { .. }
        | Pat::Or(..)
        | Pat::Ands(_)
        | Pat::Record(_)
        | Pat::IsInst(_) => false,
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

pub(super) fn alias_gate() -> <DefaultVersion as Version>::NonVariablePatternsToRightOfAsPatterns {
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
            out(ctor("One", vec![p.clone()]).expect("no argument before the last"));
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
                ctor("Ap", vec![p.clone(), q.clone()])
                    .into_iter()
                    .for_each(&mut *out);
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
                            ctor("Ap2", ps()).into_iter().for_each(&mut *out);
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
        Pat::Ctor { exprs, last, .. } => ctor_args(exprs, last).map(size).sum(),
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

/// `let! p = ()` with an `and! q = ()` for each of `ands`, or the tree's
/// refusal.
fn let_bang(p: &P, ands: &[&P]) -> Result<(), PatRefusal> {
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
        .map_err(|(why, _)| why)
}

/// The first `LIMIT` of `failures`, and how many there are.
pub(super) fn report(failures: &[String]) -> String {
    const LIMIT: usize = 40;
    let shown: Vec<&str> = failures.iter().take(LIMIT).map(String::as_str).collect();
    format!("{} disagreements:\n{}", failures.len(), shown.join("\n"))
}

/// Every refusal a site may give, and none.
const VERDICTS: [Option<PatRefusal>; 3] = [
    None,
    Some(PatRefusal::BoundTwice),
    Some(PatRefusal::SidesBindDifferently),
];

#[test]
fn linear_pat_refuses_what_the_reference_refuses() {
    let mut failures = Vec::new();
    // How many patterns of each alphabet the reference refuses, and why.
    let mut census: BTreeMap<(&str, Option<PatRefusal>), usize> = BTreeMap::new();
    for (label, alphabet, max) in [("full", full(), FULL_SIZE), ("deep", deep(), DEEP_SIZE)] {
        for_each_up_to(&alphabet, max, &mut |p| {
            let expected = reference(&[p]).refusal();
            *census.entry((label, expected)).or_default() += 1;
            let refused = LinearPat::new(p.clone()).err().map(|(why, _)| why);
            if refused != expected {
                failures.push(format!(
                    "refuses: {refused:?}, the reference refuses: {expected:?}: {p:?}"
                ));
            }
        });
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(alphabet, the reference refuses) -> patterns: {census:?}");
    for label in ["full", "deep"] {
        for refuses in VERDICTS {
            assert!(
                census.get(&(label, refuses)).copied().unwrap_or(0) > 0,
                "{label} has no pattern the reference refuses: {refuses:?}: {census:?}"
            );
        }
    }
}

#[test]
fn let_bang_refuses_what_the_reference_refuses() {
    let mut failures = Vec::new();
    let mut census: BTreeMap<(usize, Option<PatRefusal>), usize> = BTreeMap::new();
    for alphabet in [full(), deep()] {
        for_each_slot_list_up_to(&alphabet, LET_BANG_SIZE, &mut |slots| {
            let expected = reference(slots).refusal();
            *census.entry((slots.len(), expected)).or_default() += 1;
            let refused = let_bang(slots[0], &slots[1..]).err();
            if refused != expected {
                failures.push(format!(
                    "refuses: {refused:?}, the reference refuses: {expected:?}: {slots:?}"
                ));
            }
        });
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(patterns, the reference refuses) -> let!s: {census:?}");
    for slots in 1..=3 {
        for refuses in VERDICTS {
            assert!(
                census.get(&(slots, refuses)).copied().unwrap_or(0) > 0,
                "no let! of {slots} the reference refuses: {refuses:?}: {census:?}"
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
        prop_assert_eq!(
            LinearPat::new(p.clone()).err().map(|(why, _)| why),
            reference(&[&p]).refusal()
        );
        let slots: Vec<&P> = std::iter::once(&p).chain(&ands).collect();
        let and_refs: Vec<&P> = ands.iter().collect();
        prop_assert_eq!(let_bang(&p, &and_refs).err(), reference(&slots).refusal());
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
        Pat::Ctor { name, exprs, last } => match (name.segments(), exprs.as_slice()) {
            ([head], []) if head.as_str() == "One" => in_domain(last),
            ([head], [e]) if head.as_str() == "Ap" => is_expression(e.pat()) && in_domain(last),
            ([head], [e, f]) if head.as_str() == "Ap2" => {
                is_expression(e.pat()) && is_expression(f.pat()) && in_domain(last)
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
pub(super) enum Ty {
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
            Pat::Ctor { name, exprs, last } => {
                match (name.segments()[0].as_str(), exprs.as_slice()) {
                    ("One", []) => {
                        let a = self.fresh();
                        self.unify(ty, &Ty::One(Box::new(a.clone()))) && self.pat(last, &a, names)
                    }
                    (_, es) => {
                        es.iter().all(|e| self.expr(e.pat()).is_some()) && self.pat(last, ty, names)
                    }
                }
            }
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
pub(super) fn render(p: &P) -> String {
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
        Pat::Ctor { name, exprs, last } => format!(
            "({} {})",
            render(&Pat::Name(name.clone())),
            ctor_args(exprs, last)
                .map(render)
                .collect::<Vec<_>>()
                .join(" ")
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
/// result; `Eq` is one taking one expression and matching nothing; `x` and
/// `y` are values those expressions name. `U`'s cases `A` and `B` and the
/// literals `Lit` and `Ā` are what names not leading with a lower-case
/// letter resolve to.
pub(super) const PRELUDE: &str = "type O<'a> = | One of 'a
type R<'a, 'b> = { a : 'a; b : 'b }
type U = | A | B
[<Literal>]
let Lit = 1
[<Literal>]
let Ā = 1
type Bld() =
    member this.Bind(m : 'a, f : 'a -> int) = f m
    member this.MergeSources(a : 'a, b : 'b) = (a, b)
    member this.For(xs : seq<'a>, f : 'a -> int) = 0
    member this.Return(x : int) = x
    member this.Zero() = 0
    member this.Delay(f : unit -> int) = f ()
    member this.TryWith(b : int, h : exn -> int) = b
let bld = Bld()
let (|Ap|) (e : 'e) (v : 'v) = v
let (|Ap2|) (e : 'e) (f : 'f) (v : 'v) = v
let (|Eq|_|) (e : 'v) (v : 'v) = if e = v then Some () else None
let x = 1
let y = 1
";

/// The placeholders of a site: the pattern, and the type of the value it
/// matches.
pub(super) const HOLE: &str = "⟨h⟩";
pub(super) const TYPE: &str = "⟨t⟩";

/// A site holding one pattern, [`HOLE`], in a declaration named `{g}`, and
/// the type its pattern matches, if the site fixes one.
pub(super) const SITES: &[(&str, &str, Option<Ty>)] = &[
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

/// One cell: its site, its text, the patterns it holds, and the reference's
/// reading of them.
#[derive(Debug, Clone)]
struct Cell {
    site: &'static str,
    text: String,
    pats: Vec<P>,
    reading: Reading,
}

/// The type `p` matches at a site fixing `site_ty`, if `p` is well typed
/// there.
pub(super) fn typed_at(p: &P, site_ty: &Option<Ty>) -> Option<String> {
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
pub(super) fn domain_patterns() -> (Vec<P>, Vec<P>) {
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
                pats: vec![p.clone()],
                reading: reference(&[p]),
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
                pats: slots.iter().map(|p| (*p).clone()).collect(),
                reading: reference(slots),
            });
        }
    });
    out
}

/// The tree's verdict on `text`: whether the strict lowering admits it, or
/// the decline it gives.
pub(super) fn tree_verdict(text: &str) -> Result<(), Decline> {
    let parse = borzoi_cst::parser::parse(text);
    assert!(parse.errors.is_empty(), "{text:?}: {:?}", parse.errors);
    lower_file_strict::<DefaultVersion>(&normalise_parse(&parse)).map(|_| ())
}

/// How many cells one checked file holds.
pub(super) const CELLS_PER_FILE: usize = 300;

/// FCS's error codes for each of `texts`, checked as one file after the
/// prelude.
fn fcs_codes(texts: &[String]) -> Vec<Vec<i64>> {
    fcs_codes_at(texts, DefaultVersion::LANGUAGE)
}

/// FCS's error codes for each of `texts`, checked at `lang` as one file
/// after the prelude.
fn fcs_codes_at(texts: &[String], lang: LanguageVersion) -> Vec<Vec<i64>> {
    fcs_codes_under(PRELUDE, texts, lang)
}

/// FCS's error codes for each of `texts`, checked at `lang` as one file
/// after `prelude`.
pub(super) fn fcs_codes_under(
    prelude: &str,
    texts: &[String],
    lang: LanguageVersion,
) -> Vec<Vec<i64>> {
    let mut source = format!("module M\n{prelude}");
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
    for (line, code, message) in check_standalone_errors(&source, lang) {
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
fn the_reference_reads_as_fcs_on_the_domain() {
    let cells = cells();
    let chunks: Vec<&[Cell]> = cells.chunks(CELLS_PER_FILE).collect();
    let checked = par_map(chunks.len(), |i| {
        let texts: Vec<String> = chunks[i].iter().map(|c| c.text.clone()).collect();
        fcs_codes(&texts)
    });
    let mut failures = Vec::new();
    // How many cells of each site the tree declines, and why.
    let mut census: BTreeMap<(&str, Option<Decline>), usize> = BTreeMap::new();
    // How many cells each reference with one rule for an or-pattern dropped
    // misreads.
    let mut misread: BTreeMap<&str, usize> = or_ablations().iter().map(|(r, _)| (*r, 0)).collect();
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
            let fcs = Reading::of_codes(&codes);
            let verdict = tree_verdict(&text).err();
            *census.entry((cell.site, verdict)).or_default() += 1;
            let expected = cell.reading.refusal().map(pat_refused);
            if cell.reading != fcs {
                failures.push(format!(
                    "{}: the reference reads {:?}, FCS {fcs:?}: {text}",
                    cell.site, cell.reading
                ));
            } else if verdict != expected {
                failures.push(format!(
                    "{}: declines as {verdict:?}, not {expected:?}: {text}",
                    cell.site
                ));
            }
            let pats: Vec<&P> = cell.pats.iter().collect();
            for (rule, rules) in or_ablations() {
                if reference_under(&pats, rules) != fcs {
                    *misread.get_mut(rule).expect("an ablation") += 1;
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(site, the tree declines) -> cells: {census:#?}");
    eprintln!("rule dropped -> cells misread: {misread:?}");
    for site in SITES.iter().map(|(s, ..)| *s).chain(["let! and!"]) {
        for verdict in VERDICTS {
            let verdict = verdict.map(pat_refused);
            assert!(
                census.get(&(site, verdict)).copied().unwrap_or(0) > 0,
                "{site} graded no cell the tree declines as {verdict:?}: {census:?}"
            );
        }
    }
    for (rule, n) in &misread {
        assert!(*n > 0, "no cell tells FCS's rule {rule} apart: {misread:?}");
    }
}

/// Whether `p` holds an `as` whose alias is a pattern, which F# reads from
/// F# 6 (`NonVariablePatternsToRightOfAsPatterns`).
fn holds_alias_pattern(p: &P) -> bool {
    match p {
        Pat::Name(_) | Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => false,
        Pat::Ctor { exprs, last, .. } => ctor_args(exprs, last).any(holds_alias_pattern),
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().any(holds_alias_pattern),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().any(holds_alias_pattern),
        Pat::Cons { head, tail } | Pat::Or(head, tail) => {
            holds_alias_pattern(head) || holds_alias_pattern(tail)
        }
        Pat::Typed { pat, .. } => holds_alias_pattern(pat),
        Pat::As { pat, alias } => matches!(alias, AsAlias::Pat(_)) || holds_alias_pattern(pat),
        Pat::Record(fields) => fields
            .as_slice()
            .iter()
            .any(|(_, p)| holds_alias_pattern(p)),
    }
}

/// The sites whose cells are checked at every version, the default's aside.
const EVERY_VERSION_SITES: &[&str] = &["match", "let! and!", "lambda"];

/// FCS's rules for a name bound twice and an or-pattern's sides are the same
/// at every version the tree targets: the domain's cells of a `match`'s
/// clause of up to [`EVERY_SITE_SIZE`] nodes, of a `let!` with its `and!`s,
/// and of a lambda's parameters are read alike at each, where the version
/// reads their syntax.
#[test]
fn the_reference_reads_as_fcs_at_every_version() {
    let pattern_cells = cells().into_iter().filter(|c| {
        c.site == "let! and!"
            || (c.site == "match" && c.pats.iter().map(size).sum::<usize>() <= EVERY_SITE_SIZE)
    });
    let param_cells = param_cells().into_iter().filter(|c| c.site == "lambda");
    let all: Vec<Cell> = pattern_cells.chain(param_cells).collect();
    let versions: Vec<LanguageVersion> = LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .filter(|v| *v != DefaultVersion::LANGUAGE)
        .collect();
    let mut jobs: Vec<(LanguageVersion, Vec<&Cell>)> = Vec::new();
    for v in &versions {
        let reads = |c: &&Cell| {
            (c.site != "let! and!" || v.supports(LanguageFeature::AndBang))
                && (v.supports(LanguageFeature::NonVariablePatternsToRightOfAsPatterns)
                    || !c.pats.iter().any(holds_alias_pattern))
        };
        let these: Vec<&Cell> = all.iter().filter(reads).collect();
        for chunk in these.chunks(CELLS_PER_FILE) {
            jobs.push((*v, chunk.to_vec()));
        }
    }
    let checked = par_map(jobs.len(), |i| {
        let texts: Vec<String> = jobs[i].1.iter().map(|c| c.text.clone()).collect();
        fcs_codes_at(&texts, jobs[i].0)
    });
    let mut failures = Vec::new();
    // (version, site, the reference's reading) -> cells.
    let mut census: BTreeMap<(LanguageVersion, &str, Reading), usize> = BTreeMap::new();
    for ((v, cells), codes) in jobs.iter().zip(checked) {
        for (cell, codes) in cells.iter().zip(codes) {
            *census.entry((*v, cell.site, cell.reading)).or_default() += 1;
            if codes.iter().any(|c| !matches!(c, 38 | 18))
                || Reading::of_codes(&codes) != cell.reading
            {
                failures.push(format!(
                    "{v}, {}: the reference reads {:?}, FCS reports {codes:?}: {}",
                    cell.site,
                    cell.reading,
                    cell.text.replace("{g}", "g")
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(version, site, the reference's reading) -> cells: {census:?}");
    for v in &versions {
        for site in EVERY_VERSION_SITES {
            if *site == "let! and!" && !v.supports(LanguageFeature::AndBang) {
                continue;
            }
            for reading in [
                read_as(false, false),
                read_as(true, false),
                read_as(false, true),
            ] {
                assert!(
                    census.get(&(*v, *site, reading)).copied().unwrap_or(0) > 0,
                    "{v}, {site}: no cell read {reading:?}: {census:?}"
                );
            }
        }
        assert!(
            census
                .iter()
                .any(|((w, _, reading), n)| w == v && *reading == read_as(true, true) && *n > 0),
            "{v}: no cell read as both: {census:?}"
        );
    }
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

/// FCS's verdict on an or-pattern with an upper-case name on a side depends
/// on what the name resolves to, so the tree leaves it to name resolution and
/// admits it: FCS accepts `(A | _)` and `(Lit | _)`, a union case and a
/// literal, and `(A | B)`, two union cases, and refuses `(Xy | _)` and
/// `(Xy | Zw)`, names that resolve to nothing.
#[test]
fn an_upper_case_name_on_one_side_is_refused_only_when_it_resolves_to_nothing() {
    let pats: Vec<P> = [
        ("A", None),
        ("Lit", None),
        ("A", Some("B")),
        ("Xy", None),
        ("Xy", Some("Zw")),
    ]
    .into_iter()
    .map(|(l, r)| Pat::Or(Box::new(name(l)), Box::new(r.map_or(Pat::Wildcard, name))))
    .collect();
    for p in &pats {
        assert!(LinearPat::new(p.clone()).is_ok(), "refused: {p:?}");
    }
    let texts: Vec<String> = pats
        .iter()
        .map(|p| format!("let {{g}} () = match failwith \"\" with {} -> 0", render(p)))
        .collect();
    assert_eq!(
        fcs_codes(&texts),
        vec![vec![], vec![], vec![], vec![18], vec![18]]
    );
}

/// A name that does not start with a capital the tree is sure of is counted,
/// so the tree refuses it where FCS reads it as a literal's: FCS accepts
/// `(Ā, Ā)` and `(Ā | _)`, `Ā` a literal, and refuses `(Ē, Ē)` and `(Ē | _)`,
/// `Ē` resolving to nothing; the tree refuses all four (#1457).
#[test]
fn a_name_of_an_unsure_initial_is_counted() {
    let pats: Vec<P> = ["Ā", "Ē"]
        .into_iter()
        .flat_map(|n| {
            [
                Pat::Tuple(two(vec![name(n), name(n)])),
                Pat::Or(Box::new(name(n)), Box::new(Pat::Wildcard)),
            ]
        })
        .collect();
    let refused: Vec<Option<PatRefusal>> = pats
        .iter()
        .map(|p| LinearPat::new(p.clone()).err().map(|(why, _)| why))
        .collect();
    let (twice, sides) = (
        Some(PatRefusal::BoundTwice),
        Some(PatRefusal::SidesBindDifferently),
    );
    assert_eq!(refused, vec![twice, sides, twice, sides]);
    let texts: Vec<String> = pats
        .iter()
        .map(|p| format!("let {{g}} () = match failwith \"\" with {} -> 0", render(p)))
        .collect();
    assert_eq!(fcs_codes(&texts), vec![vec![], vec![], vec![38], vec![18]]);
}

/// An expression an active pattern with no result takes is read as a
/// constructor's last argument, a pattern, so the tree counts the name it
/// spells where FCS reads a value's: FCS accepts `((Eq x), x)` and
/// `((Eq x) | _)`, in which `Eq` takes `x` and matches nothing, and the tree
/// refuses both (#1449).
#[test]
fn an_expression_of_an_active_pattern_with_no_result_is_counted() {
    let eq = || ctor("Eq", vec![name("x")]).expect("no argument before the last");
    let pats = [
        Pat::Tuple(two(vec![eq(), name("x")])),
        Pat::Or(Box::new(eq()), Box::new(Pat::Wildcard)),
    ];
    let refused: Vec<Option<PatRefusal>> = pats
        .iter()
        .map(|p| LinearPat::new(p.clone()).err().map(|(why, _)| why))
        .collect();
    assert_eq!(
        refused,
        vec![
            Some(PatRefusal::BoundTwice),
            Some(PatRefusal::SidesBindDifferently)
        ]
    );
    let texts: Vec<String> = pats
        .iter()
        .map(|p| format!("let {{g}} () = match failwith \"\" with {} -> 0", render(p)))
        .collect();
    assert_eq!(fcs_codes(&texts), vec![Vec::<i64>::new(); 2]);
}

/// Which of FCS's rules for parameters [`reference_params`]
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
/// whether some name is bound while the set holds it, and whether an
/// or-pattern's sides bind different names.
///
/// Each parameter is read as names: `()` as none; a tuple as one per item,
/// each item read as follows; a name as itself, through a type annotation;
/// `p as x` as `x`; anything else as `_argN`, the generator's next draw,
/// and, unless it is `_`, matched against it in a scope of its own, which
/// [`reference`] reads. So every or-pattern is read there. A name starting with a capital is
/// read as one that resolves, so FCS draws an `_argN` for it too. One set
/// of taken names threads through the parameters' names from the first;
/// `()` takes `unitVar` and the set's size; and after the first parameter,
/// the set takes every name it spells where FCS's parser reads a name.
fn reference_params(params: &[&P], drawn: usize, rules: Rules) -> Reading {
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
    let mut pushed_reading = Reading::default();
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
                        pushed_reading = pushed_reading.or(reference(&[q]));
                    }
                }
            }
        }
        if i == 0 && rules.augment {
            collect(p, &mut taken, rules);
        }
    }
    pushed_reading.or(Reading {
        twice,
        differ: false,
    })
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
        Pat::Ctor { exprs, last, .. } => {
            if rules.augment_reads_expressions {
                each(&mut ctor_args(exprs, last));
            } else {
                each(&mut [&**last].into_iter());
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

/// What FCS reports of `params` after some number of draws: a name bound
/// twice if after any, as the tree cannot see how many names the declaration
/// around it has drawn. Whether an or-pattern's sides bind different names
/// does not depend on the number.
///
/// Which number matters only through the `_argN` the parameters draw, and
/// those meet only an `_argK` the parameters spell. From the largest such
/// `K` on, every count draws past all of them and reads the parameters
/// alike, which the assertion checks against a count past every draw; so
/// every count up to that `K` is tried, at a cost linear in it. Each `K` is
/// read after `_arg` anywhere in the parameters' `Debug` text, which holds
/// each of their identifiers; a `K` read where no name is spelled only adds
/// counts to try, and one past `usize` is never drawn.
fn reference_params_after_any_draws(params: &[&P]) -> Reading {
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
    let past = reference_params(params, last, FCS_RULES);
    assert_eq!(
        past,
        reference_params(params, last.saturating_add(draws + 1), FCS_RULES),
        "two counts past every spelled `_argK` read {params:?} apart"
    );
    let mut reading = past;
    for drawn in 0..last {
        let then = reference_params(params, drawn, FCS_RULES);
        assert_eq!(then.differ, past.differ, "{params:?} after {drawn} draws");
        reading = reading.or(then);
    }
    reading
}

/// Whether the tree refuses `params` as parameters.
fn params_refused(params: &[&P]) -> bool {
    params_refusal(params).is_some()
}

/// The tree's refusal of `params` as parameters, if it refuses them.
fn params_refusal(params: &[&P]) -> Option<PatRefusal> {
    let pats = Vec1::from_vec(params.iter().map(|p| (*p).clone()).collect()).expect("one");
    Params::<DefaultVersion>::new(pats)
        .err()
        .map(|(why, _)| why)
}

/// Why the tree's refusal `refused` of parameters the reference reads as
/// `reading` is wrong, if it is: it must refuse a name bound twice as
/// [`PatRefusal::BoundTwice`] (and may refuse more so, #1445, #1463), and
/// otherwise refuse as [`PatRefusal::SidesBindDifferently`] exactly when an
/// or-pattern's sides bind different names.
fn params_wrong(refused: Option<PatRefusal>, reading: Reading) -> Option<String> {
    match refused {
        Some(PatRefusal::BoundTwice) => None,
        _ if reading.twice => Some(format!("refuses as {refused:?}, not BoundTwice")),
        Some(PatRefusal::SidesBindDifferently) if !reading.differ => {
            Some("refuses as SidesBindDifferently, the reference admits".to_owned())
        }
        None if reading.differ => Some("admitted, the sides bind different names".to_owned()),
        _ => None,
    }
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
                reference_params_after_any_draws(&params).twice,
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
    let one = ctor("One", vec![name("_arg1")]).expect("no argument before the last");
    let unit_var = name("unitVar2");
    let params = [&one, &Pat::Const(Const::Unit), &unit_var];
    assert!(
        !reference_params(&params, 0, FCS_RULES).twice,
        "refused after no draws: {params:?}"
    );
    assert!(
        reference_params(&params, 1, FCS_RULES).twice,
        "admitted after one draw: {params:?}"
    );
    assert!(
        reference_params_after_any_draws(&params).twice,
        "the reference never draws past `_arg1`: {params:?}"
    );
    assert!(params_refused(&params), "admitted: {params:?}");
}

/// A reading, for the pinned census below.
const fn read_as(twice: bool, differ: bool) -> Reading {
    Reading { twice, differ }
}

#[test]
fn params_refuse_what_the_reference_refuses() {
    let mut failures = Vec::new();
    // (parameters, the reference's reading, the tree's refusal) -> lists.
    let mut census: BTreeMap<(usize, Reading, Option<PatRefusal>), usize> = BTreeMap::new();
    for alphabet in [full(), deep(), parameters_alphabet()] {
        for_each_slot_list_up_to(&alphabet, PARAMS_SIZE, &mut |slots| {
            let reading = reference_params_after_any_draws(slots);
            let refused = params_refusal(slots);
            *census.entry((slots.len(), reading, refused)).or_default() += 1;
            if let Some(wrong) = params_wrong(refused, reading) {
                failures.push(format!("{wrong}: {slots:?}"));
            }
        });
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(parameters, the reference's reading, the tree's refusal) -> lists: {census:?}");
    // The tree's verdicts, pinned: the reference bounds its refusals from
    // below, and this from above, so a refusal it gains or loses shows.
    use PatRefusal::{BoundTwice, SidesBindDifferently};
    let pinned: BTreeMap<(usize, Reading, Option<PatRefusal>), usize> = BTreeMap::from([
        ((1, read_as(false, false), None), 520_241),
        ((1, read_as(false, false), Some(BoundTwice)), 149_230),
        ((1, read_as(false, true), Some(BoundTwice)), 34_292),
        (
            (1, read_as(false, true), Some(SidesBindDifferently)),
            40_704,
        ),
        ((1, read_as(true, false), Some(BoundTwice)), 41_527),
        ((1, read_as(true, true), Some(BoundTwice)), 3_012),
        ((2, read_as(false, false), None), 711_015),
        ((2, read_as(false, false), Some(BoundTwice)), 220_265),
        ((2, read_as(false, true), Some(BoundTwice)), 27_222),
        (
            (2, read_as(false, true), Some(SidesBindDifferently)),
            29_756,
        ),
        ((2, read_as(true, false), Some(BoundTwice)), 154_191),
        ((2, read_as(true, true), Some(BoundTwice)), 13_282),
        ((3, read_as(false, false), None), 611_914),
        ((3, read_as(false, false), Some(BoundTwice)), 219_965),
        ((3, read_as(false, true), Some(BoundTwice)), 18_436),
        (
            (3, read_as(false, true), Some(SidesBindDifferently)),
            18_474,
        ),
        ((3, read_as(true, false), Some(BoundTwice)), 267_319),
        ((3, read_as(true, true), Some(BoundTwice)), 18_428),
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
    fn generated_params_are_refused_as_the_reference_refuses(
        ps in prop::collection::vec(generate::pat::<DefaultVersion>(), 1..=3),
    ) {
        let slots: Vec<&P> = ps.iter().collect();
        let reading = reference_params_after_any_draws(&slots);
        if let Some(wrong) = params_wrong(params_refusal(&slots), reading) {
            prop_assert!(false, "{}: {:?}", wrong, slots);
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
pub(super) const PARAM_SITES: &[(&str, &str)] = &[
    ("module function", "let {g} ⟨h⟩ = 0"),
    ("local function", "let {g} () =\n    let f ⟨h⟩ = 0\n    0"),
    ("lambda", "let {g} = fun ⟨h⟩ -> 0"),
];

/// Every parameters cell of the domain.
fn param_cells() -> Vec<Cell> {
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
        let reading = reference_params(slots, 0, FCS_RULES);
        for (site, template) in PARAM_SITES {
            if total <= DOMAIN_PARAMS_EVERY_SITE_SIZE || *site == "lambda" {
                out.push(Cell {
                    site,
                    text: template.replace(HOLE, &text),
                    pats: slots.iter().map(|p| (*p).clone()).collect(),
                    reading,
                });
            }
        }
    });
    out
}

#[test]
fn every_domain_parameter_list_renders_as_itself() {
    let mut failures = Vec::new();
    for cell in param_cells() {
        if cell.site != "lambda" {
            continue;
        }
        let text = cell.text.replace("{g}", "g");
        let parse = borzoi_cst::parser::parse(&text);
        let read = lambda_params::<DefaultVersion>(&normalise_parse(&parse));
        if !parse.errors.is_empty() || read.as_deref() != Ok(cell.pats.as_slice()) {
            failures.push(format!("{text}: {:?}, {read:?}", parse.errors));
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
}

/// The tree's refusal a pattern site's decline `d` stands for, if it is one.
fn refusal_of(d: Decline) -> Option<PatRefusal> {
    VERDICTS
        .into_iter()
        .flatten()
        .find(|r| pat_refused(*r) == d)
}

#[test]
fn the_params_reference_reads_as_fcs_on_the_domain() {
    let cells = param_cells();
    let chunks: Vec<&[Cell]> = cells.chunks(CELLS_PER_FILE).collect();
    let checked = par_map(chunks.len(), |i| {
        let texts: Vec<String> = chunks[i].iter().map(|c| c.text.clone()).collect();
        fcs_codes(&texts)
    });
    let mut failures = Vec::new();
    // (site, the reference's reading, the tree's refusal) -> cells.
    let mut census: BTreeMap<(&str, Reading, Option<PatRefusal>), usize> = BTreeMap::new();
    // How many cells each reference with one rule dropped misreads.
    let mut misread: BTreeMap<&str, usize> = ablations().iter().map(|(r, _)| (*r, 0)).collect();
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
            let fcs = Reading::of_codes(&codes);
            let refused = match tree_verdict(&text) {
                Ok(()) => None,
                Err(d) => match refusal_of(d) {
                    Some(r) => Some(r),
                    None => {
                        failures.push(format!("{}: declines as {d:?}: {text}", cell.site));
                        continue;
                    }
                },
            };
            *census
                .entry((cell.site, cell.reading, refused))
                .or_default() += 1;
            if cell.reading != fcs {
                failures.push(format!(
                    "{}: the reference reads {:?}, FCS {fcs:?}: {text}",
                    cell.site, cell.reading
                ));
            } else if let Some(wrong) = params_wrong(refused, cell.reading) {
                failures.push(format!("{}: {wrong}: {text}", cell.site));
            }
            let slots: Vec<&P> = cell.pats.iter().collect();
            for (rule, rules) in ablations() {
                if reference_params(&slots, 0, rules) != fcs {
                    *misread.get_mut(rule).expect("an ablation") += 1;
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("(site, the reference's reading, the tree's refusal) -> cells: {census:#?}");
    eprintln!("rule dropped -> cells misread: {misread:?}");
    // Each site grades an admitted cell, a refusal of each kind, and an
    // over-refusal.
    let graded = [
        (read_as(false, false), None),
        (read_as(true, false), Some(PatRefusal::BoundTwice)),
        (read_as(false, true), Some(PatRefusal::SidesBindDifferently)),
        (read_as(false, false), Some(PatRefusal::BoundTwice)),
    ];
    for (site, _) in PARAM_SITES {
        for (reading, refused) in graded {
            assert!(
                census.get(&(*site, reading, refused)).copied().unwrap_or(0) > 0,
                "{site} graded no cell the reference reads {reading:?} and the tree \
                 refuses as {refused:?}: {census:?}"
            );
        }
    }
    for (rule, n) in &misread {
        assert!(*n > 0, "no cell tells FCS's rule {rule} apart: {misread:?}");
    }
}
