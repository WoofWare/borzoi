//! F#'s own tables at a use, against the replay's, key by key.

use crate::env::Env;
use crate::tree::*;
use borzoi_oracle_harness::fcs_position::LineIndex;
use borzoi_verdict::Lookup;
use borzoi_sema::hash::{HashMap, HashSet};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub struct RawTables {
    #[serde(rename = "Unqualified")]
    pub unqualified: Vec<Vec<usize>>,
    #[serde(rename = "Pattern")]
    pub pattern: Vec<Vec<usize>>,
    #[serde(rename = "Modules")]
    pub modules: Vec<Vec<usize>>,
    #[serde(rename = "RootModules")]
    pub root_modules: Vec<Vec<usize>>,
    #[serde(rename = "Types")]
    pub types: Vec<Vec<usize>>,
    #[serde(rename = "TypesByArity")]
    pub by_arity: Vec<Vec<usize>>,
    #[serde(rename = "RootTypes")]
    pub root_types: Vec<Vec<usize>>,
    #[serde(rename = "Labels")]
    pub labels: Vec<Vec<usize>>,
}

#[derive(Default)]
pub struct Tally {
    /// (table, verdict) -> keys.
    pub keys: BTreeMap<(&'static str, String), usize>,
    pub environments: usize,
    pub examples: BTreeMap<(&'static str, String), BTreeMap<String, (usize, String)>>,
    /// The use is in a type or an attribute, which F# reads at several stages
    /// of checking a group.
    in_type: bool,
    at: String,
}
impl Tally {
    fn add(&mut self, t: &'static str, v: &'static str, say: impl FnOnce() -> String) {
        let v = if self.in_type && v != "equal" { format!("{v} (at a type)") } else { v.to_owned() };
        *self.keys.entry((t, v.clone())).or_default() += 1;
        if v != "equal" {
            let e = self.examples.entry((t, v)).or_default().entry(say()).or_default();
            if e.0 == 0 {
                e.1 = self.at.clone();
            }
            e.0 += 1;
        }
    }
}

pub struct Names<'t, 'g, 'a> {
    pub ctx: &'g Ctx<'a>,
    pub paths: &'t [String],
    pub lines: &'t [LineIndex<'t>],
}
impl Names<'_, '_, '_> {
    fn site(&self, s: Site) -> String {
        let (l, c) = self.lines[s.file as usize].position(s.start as usize);
        format!("@{}:{l}:{c}", self.paths[s.file as usize])
    }
    fn text(&self, s: Sym) -> String {
        self.ctx.syms.text(s).to_string()
    }
    fn lib(&self, h: borzoi_sema::EntityHandle) -> String {
        let asm = self.ctx.asm;
        let chain = asm.enclosing_chain_from_root(h).unwrap_or_else(|| vec![h]);
        let top = asm.entity(chain[0]);
        let mut path: Vec<String> = top.namespace.clone();
        for h in &chain {
            let e = asm.entity(*h);
            let module = e.kind == borzoi_assembly::EntityKind::Module;
            let name = if module { &e.name } else { e.source_name.as_ref().unwrap_or(&e.name) };
            let arity = self.ctx.entity_of(*h).map_or(0, |e| e.key_arity.get());
            path.push(if arity > 0 { format!("{name}`{arity}") } else { name.clone() });
        }
        format!("{}|{}", top.assembly.name, path.join("/"))
    }
    fn ent(&self, e: &E) -> String {
        match e.origin {
            Origin::Here(s) => self.site(s),
            Origin::Lib(h) => self.lib(h),
            Origin::Missing(i) => {
                let (ccu, f) = &self.ctx.missing[i as usize];
                let arity = if e.key_arity.get() > 0 { format!("`{}", e.key_arity.get()) } else { String::new() };
                format!("{}|{}{arity}", self.ctx.libs[*ccu as usize].name, f.path.join("/"))
            }
            Origin::Core(n) if e.key_arity.get() == 0 => format!("FSharp.Core|Microsoft/FSharp/Core/{n}"),
            Origin::Core(n) => format!("FSharp.Core|Microsoft/FSharp/Core/{n}`{}", e.key_arity.get()),
        }
    }
    fn val(&self, v: &V) -> String {
        match (v.site, v.lib) {
            (Some(s), _) => self.site(s),
            (None, Some((h, _))) => format!("{}/{}", self.lib(h), self.text(v.name)),
            (None, None) => "?".into(),
        }
    }
    fn module(&self, c: &C, out: &mut Vec<String>) {
        match c {
            C::Ent(e) => out.push(self.ent(e)),
            C::Lib { ns, lo, hi } => {
                let path: Vec<String> = ns.path.iter().map(|s| self.text(*s)).collect();
                for ccu in self.ctx.libraries_in(ns, *lo, *hi).into_iter().rev() {
                    out.push(format!("{}|{}", self.ctx.libs[ccu as usize].name, path.join("/")));
                }
            }
        }
    }
}

/// What the replay has: `None` where it meets a mark first.
fn ours(env: &Env<'_, '_>, names: &Names<'_, '_, '_>, table: &'static str, n: Sym, arity: Option<u32>) -> Option<Vec<String>> {
    let of = match table {
        "Unqualified" => Table::Unqualified,
        "Pattern" => Table::Pattern,
        "Modules" => Table::Modules,
        "RootModules" => Table::RootModules,
        "Types" | "TypesByArity" => Table::Types,
        "RootTypes" => Table::RootTypes,
        _ => Table::Labels,
    };
    let mut c = env.scan(of, n);
    let mut out: Vec<String> = Vec::new();
    let mut ctors: Vec<String> = Vec::new();
    // Which of the slot's types are certainly there isn't known past a mark.
    loop {
        let e = match c.next() {
            Lookup::Unknown(_) => return None,
            Lookup::ProvedAbsent => break,
            Lookup::Found(e) => e,
        };
        let one = match &e {
            Entry::Val(v) => format!("val {}", names.val(v)),
            Entry::Case(t, _) => format!("case {}", names.ent(t)),
            Entry::Exn(t) => format!("exn {}", names.ent(t)),
            Entry::Active(v, _) => format!("ap {}", names.val(v)),
            Entry::ActiveResult => "apresult".into(),
            Entry::Static(..) | Entry::StaticExtension(..) => "member".into(),
            Entry::Ctor(t) => {
                ctors.push(names.ent(t));
                continue;
            }
            Entry::Mod(c) => {
                names.module(c, &mut out);
                continue;
            }
            Entry::Type(t) => {
                if arity.is_none_or(|a| a == t.key_arity.get()) {
                    out.push(names.ent(t));
                    if arity.is_some() {
                        break;
                    }
                }
                continue;
            }
            Entry::Label(t) => {
                out.push(names.ent(t));
                continue;
            }
            Entry::Unknown(_) | Entry::MaybeCtor(_) | Entry::Extension(..) => return None,
        };
        // One thing for each name: the newest.
        if ctors.is_empty() {
            return Some(vec![one]);
        }
        break;
    }
    if !ctors.is_empty() {
        return Some(vec![format!("types {}", once(ctors).join(","))]);
    }
    Some(once(out))
}
/// Without later repeats: every reader takes the first of a thing.
fn once(l: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in l {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

pub fn compare(env: &Env<'_, '_>, names: &Names<'_, '_, '_>, raw: &RawTables, pool: &[String], only: Option<&HashSet<String>>, at: &str, in_type: bool, tally: &mut Tally) {
    tally.environments += 1;
    tally.in_type = in_type;
    tally.at = at.to_owned();
    let ctx = names.ctx;
    let known = env.names();
    let namespaces: HashSet<String> = HashSet::default();
    let _ = namespaces;
    for (table, rows) in [
        ("Unqualified", &raw.unqualified),
        ("Pattern", &raw.pattern),
        ("Modules", &raw.modules),
        ("RootModules", &raw.root_modules),
        ("Types", &raw.types),
        ("TypesByArity", &raw.by_arity),
        ("RootTypes", &raw.root_types),
        ("Labels", &raw.labels),
    ] {
        let mut theirs: HashMap<(Sym, Option<u32>), Vec<String>> = HashMap::default();
        for row in rows {
            let key = &pool[row[0]];
            let (name, arity) = match key.rsplit_once('`') {
                Some((n, a)) if table == "TypesByArity" => (n, a.parse().ok()),
                // ``List`1`` is a second key of the same type.
                Some((_, a)) if a.parse::<u32>().is_ok() => continue,
                _ => (key.as_str(), None),
            };
            let items = once(row[1..].iter().map(|i| normal(&pool[*i], table)).collect());
            // A table is emptied of a name by leaving it with no entry.
            if items.is_empty() {
                continue;
            }
            theirs.insert((ctx.syms.intern(name), arity), items);
        }
        for ((n, arity), items) in &theirs {
            let say = |o: &Option<Vec<String>>| {
                let of = |l: &[String]| l.iter().take(6).cloned().collect::<Vec<_>>().join("; ");
                format!("{}{} F# [{}] replay [{}]", names.text(*n), arity.map(|a| format!("`{a}")).unwrap_or_default(), of(items), o.as_ref().map_or("a mark".into(), |o| of(o)))
            };
            let o = ours(env, names, table, *n, *arity);
            match &o {
                None => tally.add(table, "under a mark", || say(&o)),
                Some(l) if l == items => tally.add(table, "equal", String::new),
                Some(l) if matches!(table, "Modules" | "RootModules") => {
                    // F#'s parts of a namespace that hold nothing public are
                    // no entity to our reader.
                    let there: Vec<String> = items.iter().filter(|i| i.starts_with('@') || l.contains(i)).cloned().collect();
                    let ours_ns: Vec<String> = l.clone();
                    let theirs_ns: Vec<String> = there.iter().map(|s| s.clone()).collect();
                    let same = theirs_ns.len() == ours_ns.len()
                        && theirs_ns.iter().zip(&ours_ns).all(|(a, b)| a == b);
                    if same && theirs_ns.len() == items.len() {
                        tally.add(table, "equal", String::new);
                    } else if same && !ours_ns.is_empty() {
                        tally.add(table, "equal but for an empty namespace part", || say(&o));
                    } else if ours_ns.is_empty() && items.iter().all(|i| !i.starts_with('@')) {
                        tally.add(table, "only F#", || say(&o));
                    } else {
                        tally.add(table, "DIFFERS", || say(&o));
                    }
                }
                Some(l) if l.is_empty() => tally.add(table, "only F#", || say(&o)),
                Some(_) => tally.add(table, "DIFFERS", || say(&o)),
            }
        }
        for &n in &known {
            let text = names.text(n);
            if only.is_some_and(|o| !o.contains(&text)) {
                continue;
            }
            if table == "TypesByArity" {
                continue;
            }
            if theirs.contains_key(&(n, None)) {
                continue;
            }
            if let Some(l) = ours(env, names, table, n, None)
                && !l.is_empty()
            {
                tally.add(table, "only the replay", || format!("{text} [{}]", l.join("; ")));
            }
        }
    }
}
/// FCS says `member MethodGroup` and the like; which kind isn't compared.
fn normal(s: &str, table: &str) -> String {
    match s.strip_prefix("types ") {
        _ if table != "Unqualified" => s.to_owned(),
        Some(l) => format!("types {}", once(l.split(',').map(str::to_owned).collect()).join(",")),
        None if s.starts_with("member") => "member".into(),
        None => s.to_owned(),
    }
}
