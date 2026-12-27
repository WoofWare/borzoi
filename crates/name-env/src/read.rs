//! How F# reads a path: one function for each position, each a copy of the F#
//! function named beside it.

use crate::env::{Env, sees};
use crate::tree::*;
use crate::{certain, known};
use borzoi_verdict::{Lookup, Verdict};
use std::rc::Rc;

#[derive(Clone, Debug)]
pub enum Item {
    Val(V),
    Case(E, Sym),
    Exn(E),
    Active(V, Sym),
    ActiveResult,
    /// A member of a type, or several of one name.
    Member(Found),
    /// A static of a type that was opened.
    Static(E, Sym),
    /// The type whose constructor is used.
    Ctor(E),
    /// A type, where no constructor of it can be meant.
    Type(E),
    /// A name that the pattern binds.
    New,
    Module(C),
}
/// A module or type on the way to an item.
#[derive(Clone, Debug)]
pub enum On {
    Module(C),
    Type(E),
}
#[derive(Clone, Debug)]
pub struct Answer {
    pub item: Item,
    /// How many names of the path it takes; the others are looked up in the
    /// item's type.
    pub used: usize,
    /// The names before it, by their place in the path.
    pub on: Vec<(usize, On)>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Expr,
    Pattern,
    Label,
}

/// Who may see a thing: what encloses the reader, or anyone in F# code
/// (`AccessibleFromSomeFSharpCode`), which F# falls back on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Eyes {
    Here,
    All,
}

pub struct Reader<'e, 'c, 'a> {
    pub env: &'e Env<'c, 'a>,
    eyes: Eyes,
    /// `X<int>.M`: `X` is read as a type, and needs no constructor
    /// (`ResolveTypeNamesToTypeRefs`, CheckExpressions.fs:9200).
    refs: bool,
}

impl<'e, 'c, 'a> Reader<'e, 'c, 'a> {
    /// The type of `path<...>.`, by its number of type arguments.
    pub fn type_ref(env: &'e Env<'c, 'a>, path: &[Sym], targs: u32) -> Look<Answer> {
        Reader { env, eyes: Eyes::Here, refs: true }.expr(path, Some(targs))
    }
    pub fn new(env: &'e Env<'c, 'a>) -> Self {
        Reader { env, eyes: Eyes::Here, refs: false }
    }
    fn ctx(&self) -> &'c Ctx<'a> {
        self.env.ctx
    }
    fn sees(&self, p: &Private) -> bool {
        self.eyes == Eyes::All || sees(&self.env.pos, p)
    }
    fn sees_c(&self, c: &C) -> bool {
        match c {
            C::Ent(e) => self.sees(&e.private),
            C::Lib { .. } => true,
        }
    }
    /// `IsTyconReprAccessible`.
    fn sees_repr(&self, e: &E) -> bool {
        self.sees(&e.private) && self.sees(&e.repr_private)
    }

    /// `CheckForTypeLegitimacyAndMultipleGenericTypeAmbiguities`, 2794: later
    /// duplicates go, then fewest type parameters first, stably. A type with
    /// none is given as soon as it's met, since nothing older can come before
    /// it; the others wait until the whole list has been read.
    fn by_arity(&self, mut next: impl FnMut() -> Look<E>, mut each: impl FnMut(&E) -> Look<Answer>) -> Look<Answer> {
        let mut seen: Vec<E> = Vec::new();
        let mut held: Vec<E> = Vec::new();
        while let Some(t) = known!(next()) {
            if seen.iter().any(|s| Rc::ptr_eq(s, &t)) && !self.ctx().f("by_arity: keeps duplicates") {
                continue;
            }
            seen.push(t.clone());
            if t.typars == 0 || self.ctx().f("by_arity: unsorted") {
                if let Some(a) = known!(each(&t)) {
                    return Lookup::Found(a);
                }
            } else {
                held.push(t);
            }
        }
        held.sort_by_key(|t| t.typars);
        for t in held {
            if let Some(a) = known!(each(&t)) {
                return Lookup::Found(a);
            }
        }
        Lookup::ProvedAbsent
    }
    /// The types of a name in the environment, newest first
    /// (`LookupTypeNameInEnvNoArity`).
    fn env_types(&self, n: Sym, global: bool) -> impl FnMut() -> Look<E> + 'e {
        let mut c = self.env.scan(if global { Table::RootTypes } else { Table::Types }, n);
        move || loop {
            match known!(c.next()) {
                Some(Entry::Type(t)) => return Lookup::Found(t),
                Some(_) => {}
                None => return Lookup::ProvedAbsent,
            }
        }
    }
    fn list(l: Vec<E>) -> impl FnMut() -> Look<E> {
        let mut l = l.into_iter();
        move || l.next().map_or(Lookup::ProvedAbsent, Lookup::Found)
    }
    /// `eModulesAndNamespaces[n]`, newest first, each library's part of a
    /// namespace apart, and only those with something under `next`.
    fn modules(&self, n: Sym, next: Sym, global: bool, mut each: impl FnMut(&C) -> Look<Answer>) -> Look<Answer> {
        let mut c = self.env.scan(if global { Table::RootModules } else { Table::Modules }, n);
        while let Some(entry) = known!(c.next()) {
            let Entry::Mod(m) = entry else { continue };
            if !self.sees_c(&m) || self.ctx().f("modules: none before a dot") {
                continue;
            }
            for part in certain!(self.ctx().parts(&m, next)) {
                if let Some(a) = known!(each(&part)) {
                    return Lookup::Found(a);
                }
            }
            if self.ctx().f("modules: the newest only") {
                break;
            }
        }
        Lookup::ProvedAbsent
    }

    // ---- types as containers --------------------------------------------------

    /// `ResolveLongIdentInTypePrim`, 3062.
    fn in_type(&self, t: &E, path: &[Sym], used: usize, on: &[(usize, On)], mode: Mode) -> Look<Answer> {
        let ctx = self.ctx();
        let n = path[0];
        let mut on = on.to_vec();
        on.push((used - 1, On::Type(t.clone())));
        let Some(s) = certain!(ctx.strip(t)) else { return Lookup::ProvedAbsent };
        if mode != Mode::Label
            && let Some(c) = known!(ctx.case_of(&s, n))
        {
            return Lookup::Found(Answer { item: Item::Case(s, c.name), used: used + 1, on });
        }
        if let Some(m) = known!(ctx.member_of(&s, n, &|p| self.sees(p))) {
            // In a pattern only a field will do (3165, 3171).
            let field = match &m {
                Found::Here(_, l) => l.iter().any(|m| m.is_field),
                Found::Lib(h, i) => i.is_none_or(|i| {
                    matches!(ctx.asm.member_at(*h, i), borzoi_assembly::Member::Field(_))
                }),
            };
            // Several of one name are methods, whatever else.
            let method = !field || matches!(m, Found::Lib(_, None));
            if mode == Mode::Expr && method && !ctx.f("in_type: extension methods don't join its own") {
                // 3158: the extension methods in scope are overloads beside
                // the type's own, and inference picks one of them all.
                let mut c = self.env.extensions(&s, n);
                while let Some(e) = known!(c.next()) {
                    if let Entry::Extension(of, _) = e
                        && (Rc::ptr_eq(&of, &s) || ctx.may_derive(&s, &of))
                    {
                        return Lookup::Unknown(Mark::new(Cause::Extension, "its own method, or an extension"));
                    }
                }
            }
            if mode == Mode::Expr || field || ctx.f("in_type: any member in a pattern") {
                return Lookup::Found(Answer { item: Item::Member(m), used: used + 1, on });
            }
        }
        if mode == Mode::Expr && !ctx.f("in_type: no extension members") {
            // 3176, 3180: the extension members of just this type.
            let mut c = self.env.extensions(&s, n);
            let mut l = Vec::new();
            while let Some(e) = known!(c.next()) {
                let Entry::Extension(of, m) = e else { continue };
                if Rc::ptr_eq(&of, &s) {
                    if self.sees(&m.private) {
                        l.push(m);
                    }
                } else if l.is_empty() && ctx.may_derive(&s, &of) {
                    // Members of any type that this one derives from count
                    // (739), and which those are isn't followed here.
                    return Lookup::Unknown(Mark::new(Cause::Extension, "an extension of what may be a base"));
                }
            }
            if !l.is_empty() {
                return Lookup::Found(Answer { item: Item::Member(Found::Here(s, l)), used: used + 1, on });
            }
        }
        // GetNestedTyconRefsOfType, 1273.
        let mut nested: Vec<E> = Vec::new();
        for of in certain!(ctx.hierarchy(&s)) {
            let l = certain!(ctx.types_in(&C::Ent(of.clone()), n));
            nested.extend(l.into_iter().filter(|t| self.sees(&t.private) && !self.is_case_class(&of, t)));
        }
        if ctx.f("in_type: no nested types") {
            return Lookup::ProvedAbsent;
        }
        match &path[1..] {
            [] if mode == Mode::Label => Lookup::ProvedAbsent,
            [] => self.by_arity(Self::list(nested), |t| self.ctor(t, used + 1, &on)),
            rest => self.by_arity(Self::list(nested), |t| self.in_type(t, rest, used + 1, &on, mode)),
        }
    }
    /// The class that an F# union's case is compiled to, which F# doesn't see.
    fn is_case_class(&self, of: &E, t: &E) -> bool {
        matches!(of.kind.get(), Kind::Union { .. }) && !matches!(t.origin, Origin::Here(_)) && !self.ctx().f("in_type: the classes of a union's cases")
    }
    fn ctor(&self, t: &E, used: usize, on: &[(usize, On)]) -> Look<Answer> {
        if self.refs {
            return Lookup::Found(Answer { item: Item::Type(t.clone()), used, on: on.to_vec() });
        }
        if certain!(self.ctx().has_ctor(t)) {
            return Lookup::Found(Answer { item: Item::Ctor(t.clone()), used, on: on.to_vec() });
        }
        Lookup::ProvedAbsent
    }

    // ---- expressions --------------------------------------------------------

    /// `ResolveExprLongIdentInModuleOrNamespace`, 3328.
    fn expr_in(&self, c: &C, path: &[Sym], used: usize, on: &[(usize, On)], targs: Option<u32>) -> Look<Answer> {
        let ctx = self.ctx();
        let (n, rest) = (path[0], &path[1..]);
        let mut on = on.to_vec();
        on.push((used - 1, On::Module(c.clone())));
        let found = |item: Item, on: Vec<(usize, On)>| Lookup::Found(Answer { item, used: used + 1, on });
        if let Some(v) = known!(ctx.val_in(c, n))
            && self.sees(&v.private)
        {
            return found(Item::Val(v), on);
        }
        if let Some(e) = known!(ctx.exn_in(c, n))
            && self.sees_repr(&e)
        {
            return found(Item::Exn(e), on);
        }
        let union = known!(ctx.case_in(c, n)).filter(|u| self.sees_repr(u) || ctx.f("expr_in: a private union's cases"));
        if let Some(u) = &union
            && (!u.rqa.get() || ctx.f("expr_in: [<RequireQualifiedAccess>] cases first"))
        {
            return found(Item::Case(u.clone(), n), on);
        }
        if ctx.f("expr_in: nested modules before types")
            && !rest.is_empty()
            && let Some(sub) = known!(ctx.sub_in(c, n))
            && let Some(a) = known!(self.expr_in(&sub, rest, used + 1, &on, targs))
        {
            return Lookup::Found(a);
        }
        let types: Vec<E> = certain!(ctx.types_in(c, n)).into_iter().filter(|t| self.sees(&t.private)).collect();
        let a = if rest.is_empty() {
            let types = self.of_arity(types, targs);
            self.by_arity(Self::list(types), |t| self.ctor(t, used + 1, &on))
        } else {
            self.by_arity(Self::list(types), |t| self.in_type(t, rest, used + 1, &on, Mode::Expr))
        };
        if let Some(a) = known!(a) {
            return Lookup::Found(a);
        }
        if !rest.is_empty()
            && let Some(sub) = known!(ctx.sub_in(c, n))
            && self.sees_c(&sub)
            && let Some(a) = known!(self.expr_in(&sub, rest, used + 1, &on, targs))
        {
            return Lookup::Found(a);
        }
        match union {
            Some(u) if !ctx.f("expr_in: never a [<RequireQualifiedAccess>] case") => found(Item::Case(u, n), on),
            _ => Lookup::ProvedAbsent,
        }
    }
    /// The types that written type arguments leave (`LookupTypeNameInEntityMaybeHaveArity`).
    fn of_arity(&self, types: Vec<E>, targs: Option<u32>) -> Vec<E> {
        let Some(n) = targs.filter(|_| !self.ctx().f("of_arity: written type arguments are ignored")) else { return types };
        let exact: Vec<E> = types.iter().filter(|t| t.key_arity.get() == n).cloned().collect();
        if exact.is_empty() { types.into_iter().filter(|t| t.key_arity.get() == 0).collect() } else { exact }
    }

    /// `ResolveExprLongIdentPrim`, 3465. `targs`: how many type arguments are
    /// written after the path.
    pub fn expr(&self, path: &[Sym], targs: Option<u32>) -> Look<Answer> {
        let global = path[0] == self.env.global && path.len() > 1;
        if global && self.ctx().f("expr: `global` is dropped") {
            let mut a = self.expr_from(&path[1..], targs, false);
            if let Lookup::Found(a) = &mut a {
                shift(a);
            }
            return a;
        }
        if global {
            // One name after `global` is a bare one (3473).
            let mut a = self.expr_from(&path[1..], targs, path.len() > 2);
            if let Lookup::Found(a) = &mut a {
                shift(a);
            }
            return a;
        }
        self.expr_from(path, targs, false)
    }
    fn expr_from(&self, path: &[Sym], targs: Option<u32>, global: bool) -> Look<Answer> {
        let n = path[0];
        if path.len() == 1 && !global {
            return self.bare(n, targs);
        }
        let mut slot = self.env.scan(Table::Unqualified, n);
        let mut first = if global { None } else { known!(slot.next()) };
        let mut maybe = None;
        while let Some(Entry::MaybeCtor(m)) = first {
            // A type in the slot counts for nothing before a dot (3631), so
            // only what is under it matters, and only if that is no type.
            maybe.get_or_insert(m);
            first = known!(slot.next());
        }
        if let Some(m) = maybe
            && !matches!(first, None | Some(Entry::Ctor(_)))
        {
            return Lookup::Unknown(m);
        }
        let head = |item: Item| Lookup::Found(Answer { item, used: 1, on: Vec::new() });
        if let Some(Entry::Val(v)) = &first
            && !self.ctx().f("expr: a value isn't first before a dot")
        {
            return head(Item::Val(v.clone()));
        }
        // `search` with what is accessible, then with everything (3635, 3641).
        for eyes in [Eyes::Here, Eyes::All] {
            if eyes == Eyes::All && self.ctx().f("expr: not again with what is private") {
                break;
            }
            let r = Reader { env: self.env, eyes, refs: self.refs };
            if self.ctx().f("expr: types before modules")
                && let Some(a) = known!(r.by_arity(self.env_types(n, global), |t| r.in_type(t, &path[1..], 1, &[], Mode::Expr)))
            {
                return Lookup::Found(a);
            }
            let a = r.modules(n, path[1], global, |c| r.expr_in(c, &path[1..], 1, &[], targs));
            if let Some(a) = known!(a) {
                return Lookup::Found(a);
            }
            let types = self.env_types(n, global);
            if let Some(a) = known!(r.by_arity(types, |t| r.in_type(t, &path[1..], 1, &[], Mode::Expr))) {
                return Lookup::Found(a);
            }
            match &first {
                Some(Entry::Ctor(_)) | None => {}
                Some(_) if self.ctx().f("expr: the head is no item") => {}
                Some(e) => return head(item_of(e)),
            }
        }
        Lookup::ProvedAbsent
    }
    fn bare(&self, n: Sym, targs: Option<u32>) -> Look<Answer> {
        let ctx = self.ctx();
        let mut slot = self.env.scan(Table::Unqualified, n);
        let first = known!(slot.next());
        let mut was_type = false;
        match first {
            Some(Entry::Ctor(t)) => {
                was_type = true;
                // The types that follow one another in the slot share it (1569).
                let mut held = Some(t);
                let next = || {
                    if let Some(t) = held.take() {
                        return Lookup::Found(t);
                    }
                    if ctx.f("bare: the newest type of the slot only") {
                        return Lookup::ProvedAbsent;
                    }
                    match known!(slot.next()) {
                        Some(Entry::Ctor(t)) => Lookup::Found(t),
                        Some(Entry::MaybeCtor(m)) => Lookup::Unknown(m),
                        // Anything else ends the run: what's below isn't in it.
                        Some(_) | None => Lookup::ProvedAbsent,
                    }
                };
                let a = self.by_arity(next, |t| {
                    if targs.is_some_and(|n| n != t.typars) && !ctx.f("bare: written type arguments are ignored") {
                        return Lookup::ProvedAbsent;
                    }
                    self.ctor(t, 1, &[])
                });
                if let Some(a) = known!(a) {
                    return Lookup::Found(a);
                }
            }
            Some(Entry::MaybeCtor(m)) => return Lookup::Unknown(m),
            Some(e) => {
                if let Entry::Static(t, n) = &e {
                    // Whether it's one member, inference may have to say.
                    known!(ctx.member_of(t, *n, &|_| true));
                }
                return Lookup::Found(Answer { item: item_of(&e), used: 1, on: Vec::new() });
            }
            None => {}
        }
        // ctorSearch, 3516; then tyconSearch, 3539.
        let a = match targs {
            _ if ctx.f("bare: no search for constructors") => Lookup::ProvedAbsent,
            Some(k) => match known!(self.type_named(n, k, false)) {
                Some(t) => self.ctor(&t, 1, &[]),
                None => Lookup::ProvedAbsent,
            },
            None => self.by_arity(self.env_types(n, false), |t| self.ctor(t, 1, &[])),
        };
        if let Some(a) = known!(a) {
            return Lookup::Found(a);
        }
        if was_type || ctx.f("bare: no search for types") {
            return Lookup::ProvedAbsent;
        }
        self.by_arity(self.env_types(n, false), |t| {
            Lookup::Found(Answer { item: Item::Type(t.clone()), used: 1, on: Vec::new() })
        })
    }

    // ---- patterns -------------------------------------------------------------

    /// `ResolvePatternLongIdentInModuleOrNamespace`, 3682.
    fn pattern_in(&self, c: &C, path: &[Sym], used: usize, on: &[(usize, On)]) -> Look<Answer> {
        let ctx = self.ctx();
        let (n, rest) = (path[0], &path[1..]);
        let mut on = on.to_vec();
        on.push((used - 1, On::Module(c.clone())));
        let found = |item: Item, on: Vec<(usize, On)>| Lookup::Found(Answer { item, used: used + 1, on });
        if ctx.f("pattern_in: values before cases")
            && let Some(v) = known!(ctx.val_in(c, n))
        {
            return found(Item::Val(v), on);
        }
        if ctx.f("pattern_in: active patterns before cases")
            && let Some(v) = known!(ctx.active_in(c, n))
        {
            return found(Item::Active(v, n), on);
        }
        if let Some(u) = known!(ctx.case_in(c, n))
            && self.sees_repr(&u)
        {
            return found(Item::Case(u, n), on);
        }
        if let Some(e) = known!(ctx.exn_in(c, n))
            && self.sees(&e.private)
        {
            return found(Item::Exn(e), on);
        }
        if let Some(v) = known!(ctx.active_in(c, n))
            && self.sees(&v.private)
        {
            return found(Item::Active(v, n), on);
        }
        if let Some(v) = known!(ctx.val_in(c, n))
            && self.sees(&v.private)
        {
            return found(Item::Val(v), on);
        }
        let types: Vec<E> = certain!(ctx.types_in(c, n)).into_iter().filter(|t| self.sees(&t.private)).collect();
        for t in types.iter().filter(|_| !ctx.f("pattern_in: no types")) {
            let a = if rest.is_empty() {
                self.ctor(t, used + 1, &on)
            } else {
                self.in_type(t, rest, used + 1, &on, Mode::Pattern)
            };
            if let Some(a) = known!(a) {
                return Lookup::Found(a);
            }
        }
        if !rest.is_empty()
            && let Some(sub) = known!(ctx.sub_in(c, n))
            && self.sees_c(&sub)
        {
            return self.pattern_in(&sub, rest, used + 1, &on);
        }
        Lookup::ProvedAbsent
    }
    /// `ResolvePatternLongIdentPrim`, 3764.
    pub fn pattern(&self, path: &[Sym]) -> Look<Answer> {
        if path[0] == self.env.global && path.len() > 1 {
            let mut a = self.pattern_from(&path[1..], !self.ctx().f("pattern: `global` is dropped"));
            if let Lookup::Found(a) = &mut a {
                shift(a);
            }
            return a;
        }
        self.pattern_from(path, false)
    }
    fn pattern_from(&self, path: &[Sym], global: bool) -> Look<Answer> {
        let n = path[0];
        if path.len() == 1 {
            if global {
                return Lookup::ProvedAbsent;
            }
            if self.ctx().f("pattern: a bare name is always new") {
                return Lookup::Found(Answer { item: Item::New, used: 1, on: Vec::new() });
            }
            let item = match known!(self.env.scan(Table::Pattern, n).next()) {
                Some(e) => item_of(&e),
                None => Item::New,
            };
            return Lookup::Found(Answer { item, used: 1, on: Vec::new() });
        }
        for eyes in [Eyes::Here, Eyes::All] {
            if eyes == Eyes::All && self.ctx().f("pattern: not again with what is private") {
                break;
            }
            let r = Reader { env: self.env, eyes, refs: self.refs };
            // Types first here (3833), newest first and not by their arity.
            let types = || {
                let mut next = self.env_types(n, global);
                while let Some(t) = known!(next()) {
                    if let Some(a) = known!(r.in_type(&t, &path[1..], 1, &[], Mode::Pattern)) {
                        return Lookup::Found(a);
                    }
                }
                Lookup::ProvedAbsent
            };
            let modules = || r.modules(n, path[1], global, |c| r.pattern_in(c, &path[1..], 1, &[]));
            let swap = self.ctx().f("pattern: modules before types");
            let first = if swap { modules() } else { types() };
            if let Some(a) = known!(first) {
                return Lookup::Found(a);
            }
            let second = if swap { types() } else { modules() };
            if let Some(a) = known!(second) {
                return Lookup::Found(a);
            }
        }
        Lookup::ProvedAbsent
    }

    // ---- types ----------------------------------------------------------------

    /// `LookupTypeNameInEnvHaveArity`: the newest of the name and the number
    /// of type parameters; failing that, the newest of the name.
    fn type_named(&self, n: Sym, arity: u32, global: bool) -> Look<E> {
        let mut next = self.env_types(n, global);
        let mut newest = None;
        while let Some(t) = known!(next()) {
            if t.key_arity.get() == arity || self.ctx().f("type_named: the newest, whatever its arity") {
                return Lookup::Found(t);
            }
            newest.get_or_insert(t);
        }
        if self.ctx().f("type_named: exact arity only") {
            return Lookup::ProvedAbsent;
        }
        newest.map_or(Lookup::ProvedAbsent, Lookup::Found)
    }
    /// `ResolveTypeLongIdentInTyconRefPrim`, 3873.
    fn type_in_type(&self, t: &E, path: &[Sym], arity: u32, used: usize, on: &[(usize, On)]) -> Look<Answer> {
        let ctx = self.ctx();
        let mut on = on.to_vec();
        on.push((used - 1, On::Type(t.clone())));
        let of = certain!(ctx.through(t));
        if path.len() == 1 {
            let a = known!(ctx.type_in(&C::Ent(of.clone()), path[0], arity)).filter(|x| self.sees(&x.private) && !self.is_case_class(&of, x));
            return a.map_or(Lookup::ProvedAbsent, |x| Lookup::Found(Answer { item: Item::Type(x), used: used + 1, on }));
        }
        let l = certain!(ctx.types_in(&C::Ent(of.clone()), path[0]));
        let l: Vec<E> = l.into_iter().filter(|x| self.sees(&x.private) && !self.is_case_class(&of, x)).collect();
        self.by_arity(Self::list(l), |x| self.type_in_type(x, &path[1..], arity, used + 1, &on))
    }
    /// `ResolveTypeLongIdentInModuleOrNamespace`, 3944: every reading.
    fn types_in(&self, c: &C, path: &[Sym], arity: Option<u32>, used: usize, on: &[(usize, On)], out: &mut Vec<Answer>) -> Look<()> {
        let ctx = self.ctx();
        let (n, rest) = (path[0], &path[1..]);
        let mut on = on.to_vec();
        on.push((used - 1, On::Module(c.clone())));
        if rest.is_empty() {
            let l = match arity {
                Some(a) => known!(ctx.type_in(c, n, a)).into_iter().collect(),
                None => certain!(ctx.types_in(c, n)),
            };
            for t in l.into_iter().filter(|t| self.sees(&t.private)) {
                out.push(Answer { item: Item::Type(t), used: used + 1, on: on.clone() });
            }
            return Lookup::Found(());
        }
        for t in certain!(ctx.types_in(c, n)).into_iter().filter(|t| self.sees(&t.private) && !ctx.f("types_in: nothing nested in a type")) {
            if let Some(a) = known!(self.type_in_type(&t, rest, arity.unwrap_or(0), used + 1, &on)) {
                out.push(a);
            }
        }
        if let Some(sub) = known!(ctx.sub_in(c, n))
            && self.sees_c(&sub)
        {
            known!(self.types_in(&sub, rest, arity, used + 1, &on, out));
        }
        Lookup::Found(())
    }
    /// `ResolveTypeLongIdentPrim`, 3983.
    pub fn type_name(&self, path: &[Sym], arity: u32) -> Look<Answer> {
        if path[0] == self.env.global && path.len() > 1 {
            let mut a = self.type_from(&path[1..], arity, !self.ctx().f("type: `global` is dropped"));
            if let Lookup::Found(a) = &mut a {
                shift(a);
            }
            return a;
        }
        self.type_from(path, arity, false)
    }
    fn type_from(&self, path: &[Sym], arity: u32, global: bool) -> Look<Answer> {
        let n = path[0];
        if path.len() == 1 {
            let t = known!(self.type_named(n, arity, global));
            return t.map_or(Lookup::ProvedAbsent, |t| {
                Lookup::Found(Answer { item: Item::Type(t), used: 1, on: Vec::new() })
            });
        }
        let mut all: Vec<Answer> = Vec::new();
        if !global
            && !self.ctx().f("type: not in a type of the environment")
            && let Some(t) = known!(self.type_named(n, 0, false))
            && let Some(a) = known!(self.type_in_type(&t, &path[1..], arity, 1, &[]))
        {
            all.push(a);
        }
        let typars = |a: &Answer| match &a.item {
            Item::Type(t) => t.typars,
            _ => u32::MAX,
        };
        for (eyes, arity) in [(Eyes::Here, Some(arity)), (Eyes::All, None)] {
            if eyes == Eyes::All && self.ctx().f("type: not again with what is private") {
                break;
            }
            let r = Reader { env: self.env, eyes, refs: self.refs };
            let a = r.modules(n, path[1], global, |c| {
                let mut here = Vec::new();
                known!(r.types_in(c, &path[1..], arity, 1, &[], &mut here));
                all.extend(here);
                // The sort is stable, so nothing older comes before one with
                // no type parameters: the rest needn't be read.
                match all.iter().find(|a| typars(a) == 0) {
                    Some(a) if !self.ctx().f("type: unsorted") => Lookup::Found(a.clone()),
                    _ => Lookup::ProvedAbsent,
                }
            });
            if let Some(a) = known!(a) {
                return Lookup::Found(a);
            }
            if !all.is_empty() {
                break;
            }
        }
        if !self.ctx().f("type: unsorted") {
            all.sort_by_key(typars);
        }
        all.into_iter().next().map_or(Lookup::ProvedAbsent, Lookup::Found)
    }

    // ---- modules ----------------------------------------------------------------

    /// `ResolveLongIdentAsModuleOrNamespace`, 2847: every module and namespace
    /// of the path, newest first, and whether there may be more.
    pub fn modules_at(&self, path: &[Sym]) -> (Vec<C>, Option<Mark>) {
        let global = path[0] == self.env.global && path.len() > 1;
        let path = if global { &path[1..] } else { path };
        let mut out = Vec::new();
        let mut c = self.env.scan(if global { Table::RootModules } else { Table::Modules }, path[0]);
        loop {
            match c.next() {
                Lookup::Found(Entry::Mod(m)) => {
                    if let Some(mark) = self.follow(m, &path[1..], &mut out) {
                        return (out, Some(mark));
                    }
                }
                Lookup::Found(_) => {}
                Lookup::ProvedAbsent => return (out, None),
                Lookup::Unknown(m) => return (out, Some(m)),
            }
            if self.ctx().f("modules_at: the newest only") && !out.is_empty() {
                return (out, None);
            }
        }
    }
    fn follow(&self, m: C, path: &[Sym], out: &mut Vec<C>) -> Option<Mark> {
        if !self.sees_c(&m) && !self.ctx().f("modules_at: private ones too") {
            return None;
        }
        let Some((n, rest)) = path.split_first() else {
            out.push(m);
            return None;
        };
        let ctx = self.ctx();
        match ctx.parts(&m, *n) {
            Verdict::Unknown(mark) => {
                // Those that are known are still opened.
                Some(mark)
            }
            Verdict::Certain(parts) => {
                // Neighbouring parts of one namespace go on as one.
                let mut subs: Vec<C> = Vec::new();
                for p in parts {
                    match ctx.sub_in(&p, *n) {
                        Lookup::Found(C::Lib { ns, lo, hi }) => match subs.last_mut() {
                            Some(C::Lib { ns: last, lo: l, .. }) if Rc::ptr_eq(last, &ns) => *l = lo,
                            _ => subs.push(C::Lib { ns, lo, hi }),
                        },
                        Lookup::Found(c) => subs.push(c),
                        Lookup::ProvedAbsent => {}
                        Lookup::Unknown(m) => return Some(m),
                    }
                }
                subs.into_iter().find_map(|s| self.follow(s, rest, out))
            }
        }
    }

    // ---- record labels ----------------------------------------------------------

    /// `eFieldLabels[n]`: the one record type with the label, where there is
    /// only one. No answer: F# asks the type expected first (4244), and only
    /// then the table.
    pub fn label(&self, n: Sym) -> Look<E> {
        let mut c = self.env.scan(Table::Labels, n);
        let mut one: Option<E> = None;
        while let Some(e) = known!(c.next()) {
            let Entry::Label(t) = e else { continue };
            match &one {
                Some(o) if !Rc::ptr_eq(o, &t) => {
                    return Lookup::Unknown(Mark::new(Cause::Inference, "a label of several records"));
                }
                _ => one = Some(t),
            }
        }
        one.map_or(Lookup::ProvedAbsent, Lookup::Found)
    }
    /// The record type of a label written with a path (`ResolveFieldPrim`, 4262).
    pub fn label_path(&self, path: &[Sym]) -> Look<Answer> {
        for eyes in [Eyes::Here, Eyes::All] {
            let r = Reader { env: self.env, eyes, refs: self.refs };
            if self.ctx().f("label: types before modules") {
                let mut next = self.env_types(path[0], false);
                while let Some(t) = known!(next()) {
                    if let Some(a) = known!(r.in_type(&t, &path[1..], 1, &[], Mode::Label)) {
                        return Lookup::Found(a);
                    }
                }
            }
            let a = r.modules(path[0], path[1], false, |c| r.label_in(c, &path[1..], 1, &[]));
            if let Some(a) = known!(a) {
                return Lookup::Found(a);
            }
            let mut next = self.env_types(path[0], false);
            while let Some(t) = known!(next()) {
                if let Some(a) = known!(r.in_type(&t, &path[1..], 1, &[], Mode::Label)) {
                    return Lookup::Found(a);
                }
            }
        }
        Lookup::ProvedAbsent
    }
    /// `ResolveFieldInModuleOrNamespace`, 4110.
    fn label_in(&self, c: &C, path: &[Sym], used: usize, on: &[(usize, On)]) -> Look<Answer> {
        let ctx = self.ctx();
        let mut on = on.to_vec();
        on.push((used - 1, On::Module(c.clone())));
        if !ctx.f("label_in: no record of the module")
            && let Some(t) = known!(ctx.record_in(c, path[0])).filter(|t| self.sees(&t.private))
            && let Some(m) = known!(ctx.member_of(&t, path[0], &|_| true))
        {
            return Lookup::Found(Answer { item: Item::Member(m), used: used + 1, on });
        }
        if path.len() > 1 {
            for t in certain!(ctx.types_in(c, path[0])).into_iter().filter(|t| self.sees(&t.private)) {
                if let Some(a) = known!(self.in_type(&t, &path[1..], used + 1, &on, Mode::Label)) {
                    return Lookup::Found(a);
                }
            }
            if let Some(s) = known!(ctx.sub_in(c, path[0]))
                && self.sees_c(&s)
            {
                for part in certain!(ctx.parts(&s, path[1])) {
                    if let Some(a) = known!(self.label_in(&part, &path[1..], used + 1, &on)) {
                        return Lookup::Found(a);
                    }
                }
            }
        }
        Lookup::ProvedAbsent
    }
}

/// `global` stands before the path that was read.
fn shift(a: &mut Answer) {
    a.used += 1;
    for (i, _) in &mut a.on {
        *i += 1;
    }
}
pub fn item_of(e: &Entry) -> Item {
    match e {
        Entry::Val(v) => Item::Val(v.clone()),
        Entry::Case(t, c) => Item::Case(t.clone(), *c),
        Entry::Exn(t) => Item::Exn(t.clone()),
        Entry::Active(v, c) => Item::Active(v.clone(), *c),
        Entry::StaticExtension(t, l) => Item::Member(Found::Here(t.clone(), l.clone())),
        Entry::ActiveResult => Item::ActiveResult,
        Entry::Static(t, n) => Item::Static(t.clone(), *n),
        Entry::Ctor(t) | Entry::Type(t) | Entry::Label(t) => Item::Type(t.clone()),
        Entry::Mod(c) => Item::Module(c.clone()),
        Entry::Unknown(_) | Entry::MaybeCtor(_) | Entry::Extension(..) => unreachable!("a mark is never read as an item"),
    }
}
