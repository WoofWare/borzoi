//! Each use that F# records, beside what the replay says of it.

use crate::read::{Answer, Item, On};
use crate::tree::*;
use crate::walk::{Outcome, Pos, Use};
use borzoi_corpus_diff::{ProjectUse, UseDecl, assembly_decl, path_key};
use borzoi_sema::{AssemblyEnv, Resolution, test_support::assembly_answer_agrees};
use borzoi_verdict::{Lookup, Verdict as Known};
use borzoi_sema::hash::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Right,
    /// The type and the name are right, and type inference picks one of
    /// several members.
    Group,
    /// A name after a value or a member: looked up in its type.
    Beyond,
    Declined(Cause, String),
    Wrong(String),
    /// No path of the walk ends here.
    NotAPath,
}

pub struct Grader<'g, 'a> {
    pub ctx: &'g Ctx<'a>,
    pub asm: &'g AssemblyEnv,
    pub files: HashMap<PathBuf, u32>,
}

/// The walk's paths by where each of their names ends.
pub struct Index<'u> {
    by_end: HashMap<u32, Vec<(&'u Use, usize)>>,
}
impl<'u> Index<'u> {
    pub fn new(uses: &'u [Use]) -> Self {
        let mut by_end: HashMap<u32, Vec<(&Use, usize)>> = HashMap::default();
        for u in uses {
            for (i, s) in u.segs.iter().enumerate() {
                by_end.entry(s.1.end().into()).or_default().push((u, i));
            }
        }
        Index { by_end }
    }
    pub fn at(&self, start: usize, end: usize) -> Option<(&'u Use, usize)> {
        let of = self.by_end.get(&(end as u32))?;
        let begins = |t: borzoi_cst::syntax::TextRange| usize::from(t.start()) == start;
        of.iter().find(|(u, i)| begins(u.segs[*i].1) || begins(u.segs[0].1)).copied()
    }
}

impl Grader<'_, '_> {
    pub fn grade(&self, w: &Use, i: usize, u: &ProjectUse) -> Verdict {
        match &w.outcome {
            Outcome::Path(Lookup::Unknown(m)) => Verdict::Declined(m.cause, m.detail.to_string()),
            Outcome::Path(Lookup::ProvedAbsent) => Verdict::Wrong("finds nothing".into()),
            Outcome::Path(Lookup::Found(a)) => {
                if i >= a.used {
                    return match a.item {
                        Item::New => Verdict::Wrong("a new name".into()),
                        _ => Verdict::Beyond,
                    };
                }
                if i + 1 == a.used {
                    return self.item(w, a, u);
                }
                match a.on.iter().find(|(k, _)| *k == i) {
                    Some((_, On::Module(c))) => self.module(std::slice::from_ref(c), w, i, u),
                    Some((_, On::Type(e))) => self.typ(e, u, false),
                    None => Verdict::Wrong(format!("reads nothing at name {i}")),
                }
            }
            Outcome::Modules(l, more) => {
                if i + 1 < w.segs.len() {
                    // A name on the way: that of an outer module or namespace.
                    return match (l.first(), more) {
                        (None, Some(m)) => Verdict::Declined(m.cause, m.detail.to_string()),
                        (None, None) => Verdict::Wrong("opens nothing".into()),
                        (Some(_), _) => self.outer(l, w.segs.len() - 1 - i, &self.name(w.segs[i].0), u),
                    };
                }
                match (self.module(l, w, i, u), more) {
                    (Verdict::Right, _) => Verdict::Right,
                    (_, Some(m)) => Verdict::Declined(m.cause, m.detail.to_string()),
                    (v, None) => v,
                }
            }
        }
    }

    fn here(&self, s: &Site, u: &ProjectUse) -> bool {
        match &u.decl {
            UseDecl::InProject(d) => {
                self.files.get(&path_key(&d.file)) == Some(&s.file) && (d.start, d.end) == (s.start as usize, s.end as usize)
            }
            _ => false,
        }
    }
    fn agrees(&self, r: Resolution, u: &ProjectUse) -> bool {
        !matches!(u.decl, UseDecl::InProject(_)) && assembly_decl(u).is_some_and(|d| assembly_answer_agrees(self.asm, r, &d))
    }
    /// Whether `parent` declares it, by the compiled names of all that enclose
    /// it: `N.YModule.X` for a `Y` that shares its name with a type.
    fn same_path(&self, parent: borzoi_sema::EntityHandle, u: &ProjectUse) -> bool {
        let Some(d) = &u.declaring else { return false };
        let Some(chain) = self.asm.enclosing_chain_from_root(parent) else { return false };
        u.assembly.as_deref() == Some(&self.asm.entity(parent).assembly.name)
            && d.namespace == self.asm.entity(chain[0]).namespace
            && d.path.len() == chain.len()
            && d.path.iter().zip(&chain).all(|((n, _), h)| n.split('`').next() == Some(&self.asm.entity(*h).name))
    }
    fn verdict(&self, ok: bool, what: String) -> Verdict {
        if ok { Verdict::Right } else { Verdict::Wrong(what) }
    }
    fn name(&self, n: Sym) -> String {
        self.ctx.syms.text(n).to_string()
    }
    fn say(&self, e: &E) -> String {
        match e.origin {
            Origin::Here(s) => format!("type {} at {}:{}", self.name(e.name), s.file, s.start),
            Origin::Lib(h) => format!("type {} of {}", self.asm.entity_full_name(h), self.asm.entity(h).assembly.name),
            Origin::Core(n) => format!("type {n} of FSharp.Core"),
            Origin::Missing(i) => format!("type {} of {}", self.name(e.name), self.ctx.libs[self.ctx.missing[i as usize].0 as usize].name),
        }
    }

    pub fn describe(&self, i: &Item) -> String {
        match i {
            Item::Val(v) => format!("value {} {:?}", self.name(v.name), v.lib.map(|l| self.asm.entity_full_name(l.0))),
            Item::Case(e, n) => format!("case {} of {}", self.name(*n), self.say(e)),
            Item::Active(v, n) => format!("active case {} of {} {:?}", self.name(*n), self.name(v.name), v.site),
            Item::Member(Found::Lib(h, i)) => format!("member {:?} of {} {:?} {:?} {:?}", i.map(|i| self.asm.member_at(*h, i).clone()).map(|m| match m { borzoi_assembly::Member::Method(m) => format!("method {}", m.name), borzoi_assembly::Member::Property(m) => format!("property {}", m.name), borzoi_assembly::Member::Field(m) => format!("field {}", m.name), borzoi_assembly::Member::Event(m) => format!("event {}", m.name) }), self.asm.entity_full_name(*h), self.asm.entity(*h).kind, self.asm.entity(*h).union_cases, self.asm.entity(*h).definition_range.as_ref().map(|r| (r.file.clone(), r.start_line))),
            Item::Exn(e) | Item::Ctor(e) | Item::Type(e) => self.say(e),
            i => format!("{i:?}"),
        }
    }
    fn typ(&self, e: &E, u: &ProjectUse, built: bool) -> Verdict {
        let one = |e: &E| match e.origin {
            Origin::Here(s) => {
                self.here(&s, u)
                    // A constructor written `new` is declared inside its type.
                    || built && u.is_constructor && matches!(&u.decl, UseDecl::InProject(d)
                        if self.files.get(&path_key(&d.file)) == Some(&s.file) && (e.span.0 as usize..e.span.1 as usize).contains(&d.start))
            }
            Origin::Missing(i) => u.assembly.as_ref() == Some(&self.ctx.libs[self.ctx.missing[i as usize].0 as usize].name) && u.name == self.name(e.name),
            Origin::Core(n) => u.assembly.as_deref() == Some("FSharp.Core") && u.name == n && u.symbol_kind.as_deref() == Some("type"),
            Origin::Lib(h) => {
                self.agrees(Resolution::Entity(h), u)
                    || built && u.is_constructor && u.declaring.as_ref().is_some_and(|d| {
                        let e = self.asm.entity(h);
                        let last = e.source_name.as_deref().unwrap_or(&e.name);
                        // FSharp.Core names a framework type through the facade
                        // that it was built against, and F# reports that.
                        let facade = u.assembly.as_deref() == Some("netstandard") && e.namespace == d.namespace;
                        (facade || Some(e.assembly.name.as_str()) == u.assembly.as_deref())
                            && self.asm.enclosing_chain_from_root(h).is_some_and(|c| c.len() == d.path.len() && self.asm.entity(c[0]).namespace == d.namespace)
                            && d.path.last().is_some_and(|(n, _)| {
                                let n = n.split('`').next().unwrap_or(n);
                                n == last || n == e.name
                            })
                    })
            }
        };
        // A constructor is of what an abbreviation stands for.
        let to = match self.ctx.strip(e) {
            Known::Certain(Some(t)) if built => Some(t),
            _ => None,
        };
        self.verdict(one(e) || to.is_some_and(|t| one(&t)), self.say(e))
    }
    fn module(&self, l: &[C], w: &Use, i: usize, u: &ProjectUse) -> Verdict {
        let full = |ns: &[Sym]| ns.iter().map(|s| self.name(*s)).collect::<Vec<_>>().join(".");
        let one = |c: &C| match c {
            C::Ent(e) => match e.origin {
                Origin::Here(s) if e.kind.get() == Kind::Ns => {
                    // A namespace is declared at each of its fragments.
                    self.here(&s, u) || u.symbol_kind.as_deref() == Some("namespace") && u.name == self.name(e.name) && w.segs[i].0 == e.name
                }
                Origin::Here(s) => self.here(&s, u),
                // F# names what encloses it by the compiled names, as
                // `ArrayModule.Parallel`.
                Origin::Lib(h) => self.agrees(Resolution::Entity(h), u) || {
                    let chain = self.asm.enclosing_chain_from_root(h).unwrap_or_default();
                    chain.len() > 1 && u.symbol_kind.as_deref() == Some("module") && u.name == self.name(e.name) && self.same_path(chain[chain.len() - 2], u)
                },
                Origin::Core(_) | Origin::Missing(_) => false,
            },
            C::Lib { ns, .. } => {
                u.symbol_kind.as_deref() == Some("namespace")
                    && u.full_name.as_deref() == Some(&full(&ns.path))
            }
        };
        let say = || match l.first() {
            Some(C::Ent(e)) => self.say(e).replacen("type", "module", 1),
            Some(C::Lib { ns, .. }) => format!("namespace {}", full(&ns.path)),
            None => format!("no module {}", self.name(w.segs[i].0)),
        };
        self.verdict(l.iter().any(one), say())
    }
    /// The namespace or module `up` levels out from those opened.
    fn outer(&self, l: &[C], up: usize, name: &str, u: &ProjectUse) -> Verdict {
        let ok = l.iter().any(|c| match c {
            C::Lib { ns, .. } => {
                let n = ns.path.len();
                n > up && self.name(ns.path[n - 1 - up]) == u.name
            }
            // What encloses a module of the project isn't kept: by its kind.
            C::Ent(e) => match e.origin {
                Origin::Core(_) | Origin::Missing(_) => false,
                Origin::Here(_) => matches!(u.symbol_kind.as_deref(), Some("namespace" | "module")) && u.name == name,
                Origin::Lib(h) => {
                    let full = self.asm.entity_full_name(h);
                    let parts: Vec<&str> = full.split('.').collect();
                    parts.len() > up && parts[parts.len() - 1 - up].trim_end_matches("Module") == u.name
                }
            },
        });
        self.verdict(ok, format!("{up} above what is opened"))
    }

    fn item(&self, w: &Use, a: &Answer, u: &ProjectUse) -> Verdict {
        let kind = u.symbol_kind.as_deref();
        if kind.is_none() && matches!(a.item, Item::Ctor(_) | Item::Case(..)) && u.name == self.name(w.segs[a.used - 1].0) {
            // F# has it, and its constructor or case is private: it records
            // the name, and nothing that it means.
            return Verdict::Right;
        }
        match &a.item {
            Item::Val(v) => match (v.site, v.lib) {
                (Some(s), _) => self.verdict(self.here(&s, u), format!("value {} at {}:{}", self.name(v.name), s.file, s.start)),
                (None, Some((parent, idx))) => {
                    let ok = self.agrees(Resolution::Member { parent, idx }, u) || self.same_path(parent, u) && u.name == self.name(v.name);
                    self.verdict(ok, format!("value {}.{}", self.asm.entity_full_name(parent), self.name(v.name)))
                }
                (None, None) => unreachable!("a value is declared somewhere"),
            },
            Item::Case(e, n) => {
                let Lookup::Found(c) = self.ctx.case_there(e, *n) else { unreachable!("its case was found") };
                let ok = match (c.site, e.origin, c.lib) {
                    (Some(s), _, _) => self.here(&s, u),
                    (None, Origin::Lib(union), Some(case)) => self.agrees(Resolution::UnionCase { union, case }, u),
                    // A private case, which `main`'s reader doesn't have.
                    (None, Origin::Lib(union), None) => u.symbol_kind.as_deref() == Some("unioncase") && u.name == self.name(*n) && self.same_path(union, u),
                    _ => false,
                };
                self.verdict(ok, format!("case {} of {}", self.name(*n), self.say(e)))
            }
            Item::Exn(e) | Item::Type(e) => {
                let v = self.typ(e, u, true);
                match v {
                    Verdict::Wrong(_) if w.pos == Pos::Attribute => self.typ(e, u, true),
                    v => v,
                }
            }
            Item::Ctor(e) => self.typ(e, u, true),
            Item::Active(v, n) => {
                let ok = kind == Some("activepatterncase")
                    && u.name == self.name(*n)
                    && match (v.site, v.lib) {
                        (Some(s), _) => match &u.decl {
                            UseDecl::InProject(d) => {
                                self.files.get(&path_key(&d.file)) == Some(&s.file)
                                    && s.start as usize <= d.start
                                    && d.end <= s.end as usize
                            }
                            _ => false,
                        },
                        (None, _) => !matches!(u.decl, UseDecl::InProject(_)),
                    };
                self.verdict(ok, format!("active pattern case {}", self.name(*n)))
            }
            Item::ActiveResult => self.verdict(kind == Some("activepatterncase"), "a case of this active pattern".into()),
            Item::Member(m) => self.member(m, &self.name(w.segs[a.used - 1].0), u),
            Item::Static(e, n) => match self.ctx.member_there(e, *n, &|_| true) {
                Lookup::Found(m) => self.member(&m, &self.name(*n), u),
                _ => Verdict::Wrong(format!("static {} of {}", self.name(*n), self.say(e))),
            },
            Item::New => {
                // The other side of an or-pattern names what the first declares.
                let alias = matches!(&u.decl, UseDecl::InProject(d) if d.end <= u.start) && u.name == self.name(w.segs[0].0)
                    && u.value.as_ref().is_some_and(|v| v.kind == Some(borzoi_corpus_diff::ValueKind::Local));
                self.verdict(alias, "a new name".into())
            }
            Item::Module(_) => Verdict::Wrong("a module".into()),
        }
    }
    fn member(&self, m: &Found, name: &str, u: &ProjectUse) -> Verdict {
        match m {
            Found::Here(e, l) => {
                let ok = l.iter().any(|m| self.here(&m.site, u));
                let what = format!("member {} of {}", l.first().map(|m| self.name(m.name)).unwrap_or_default(), self.say(e));
                match self.verdict(ok, what) {
                    Verdict::Right if l.len() > 1 => Verdict::Group,
                    v => v,
                }
            }
            Found::Lib(parent, Some(idx)) => {
                let ok = self.agrees(Resolution::Member { parent: *parent, idx: *idx }, u);
                self.verdict(ok, format!("member of {}", self.asm.entity_full_name(*parent)))
            }
            Found::Lib(parent, None) => {
                // Which of them, or which base has it, isn't said: a member of
                // the name, of a library.
                let ok = matches!(u.symbol_kind.as_deref(), Some("member" | "field")) && u.name == name && !matches!(u.decl, UseDecl::InProject(_));
                match self.verdict(ok, format!("some member of {}", self.asm.entity_full_name(*parent))) {
                    Verdict::Right => Verdict::Group,
                    v => v,
                }
            }
        }
    }
}
