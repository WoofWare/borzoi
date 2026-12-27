//! The environment: the log of additions, read newest first, by name. F#'s
//! `NameResolutionEnv` (NameResolution.fs:408) and the functions that add to
//! it. Nothing is folded into tables: a lookup asks each addition in turn.

use crate::tree::*;
use borzoi_verdict::Lookup;
use borzoi_sema::hash::{HashMap, HashSet};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// An addition of everything that some containers hold: an `open`, or an
/// `[<AutoOpen>]` module that came with what was declared.
pub enum Many {
    Contents(C),
    /// Something that isn't known was opened here.
    Unknown(Mark),
}
struct Bulk {
    seq: u32,
    many: Many,
    /// Where it was added: what is private is told by that.
    at: Rc<[Sym]>,
}
type Key = (Table, Sym);

/// A place to come back to when a scope ends.
#[derive(Clone, Copy)]
pub struct Scope {
    undo: usize,
    bulks: usize,
}

pub struct Env<'c, 'a> {
    pub ctx: &'c Ctx<'a>,
    single: HashMap<Key, Vec<(u32, Entry)>>,
    undo: Vec<Key>,
    bulks: Vec<Bulk>,
    seq: u32,
    /// The modules and namespaces that enclose the place, outermost first.
    pub pos: Vec<Sym>,
    /// Additions up to here are the references', and never change.
    base: (u32, usize),
    cache: RefCell<HashMap<Key, Rc<[Entry]>>>,
    pub lookups: Cell<usize>,
    /// The name `global`.
    pub global: Sym,
    /// The last library whose `[<assembly: AutoOpen>]`s opened something.
    opened_at: Option<u16>,
}

pub fn sees(pos: &[Sym], p: &Private) -> bool {
    p.iter().all(|within| pos.starts_with(within))
}

impl<'c, 'a> Env<'c, 'a> {
    /// The environment before the first file: each reference in the order of
    /// import (`CreateInitialTcEnv`, CheckDeclarations.fs:6105).
    pub fn new(ctx: &'c Ctx<'a>) -> Env<'c, 'a> {
        let mut e = Env {
            ctx,
            single: HashMap::default(),
            undo: Vec::new(),
            bulks: Vec::new(),
            seq: 1,
            pos: Vec::new(),
            base: (0, 0),
            cache: RefCell::default(),
            lookups: Cell::new(0),
            global: ctx.syms.intern("global"),
            opened_at: None,
        };
        for ccu in 0..ctx.libs.len() as u16 {
            // AddNonLocalCcu, 325: the root modules and namespaces, with the
            // [<AutoOpen>] ones among them, then the root types.
            let slots = ctx.root_slots(ccu);
            for (n, sub, _) in &slots {
                if ctx.f("import: no root modules") {
                    continue;
                }
                if let Some(c) = sub {
                    e.add_root(*n, c.clone(), ccu);
                }
            }
            for a in ctx.root_autos(ccu).into_iter().filter(|_| !ctx.f("import: root [<AutoOpen>] modules stay shut")) {
                e.open(C::Ent(a));
            }
            for (_, _, types) in &slots {
                // Whoever may see them (329).
                for t in types.iter().filter(|_| !ctx.f("import: no root types")) {
                    e.add_type(t, true, false);
                }
            }
            // AddCcuToTcEnv, 6065.
            let lib = &ctx.libs[ccu as usize];
            if lib.name == "FSharp.Core"
                && !ctx.f("import: `Microsoft` isn't opened")
                && let Some(C::Lib { ns, .. }) = ctx.at_logical_path(ccu, "Microsoft")
            {
                // Opened as if it were a root: its namespaces are roots too.
                let c = C::Lib { ns: ns.clone(), lo: ccu, hi: ccu };
                e.open(c.clone());
                let mut names = HashSet::default();
                ctx.names_in(&c, &mut names);
                let mut names: Vec<Sym> = names.into_iter().collect();
                names.sort();
                for n in names {
                    if let Lookup::Found(sub) = ctx.sub_in(&c, n) {
                        e.push(Table::RootModules, n, Entry::Mod(sub));
                    }
                }
            }
            let mut paths = lib.auto_opens.clone();
            if ctx.f("import: no [<assembly: AutoOpen>]") {
                paths.clear();
            }
            if ctx.f("import: [<assembly: AutoOpen>]s in reverse") {
                paths.reverse();
            }
            for path in &paths {
                if let Some(c) = ctx.at_logical_path(ccu, path) {
                    e.open(c);
                    e.opened_at = Some(ccu);
                }
            }
        }
        for m in ctx.root_marks() {
            // An unread reference may come anywhere in the order.
            e.bulk(Many::Unknown(m));
        }
        e.base = (e.seq, e.bulks.len());
        e.undo.clear();
        e
    }

    fn push(&mut self, t: Table, n: Sym, entry: Entry) {
        self.seq += 1;
        self.single.entry((t, n)).or_default().push((self.seq, entry));
        self.undo.push((t, n));
    }
    fn bulk(&mut self, many: Many) {
        self.seq += 1;
        self.bulks.push(Bulk { seq: self.seq, many, at: self.pos.as_slice().into() });
    }
    pub fn scope(&self) -> Scope {
        Scope { undo: self.undo.len(), bulks: self.bulks.len() }
    }
    pub fn leave(&mut self, s: Scope) {
        if self.ctx.f("scope: never ends") {
            return;
        }
        while self.undo.len() > s.undo {
            let k = self.undo.pop().expect("counted");
            self.single.get_mut(&k).expect("added").pop();
        }
        self.bulks.truncate(s.bulks);
    }

    // ---- additions ----------------------------------------------------------

    /// A library's root module or namespace, at `ccu`'s turn. The parts of a
    /// namespace that come one after another are one entry.
    fn add_root(&mut self, n: Sym, c: C, ccu: u16) {
        for t in [Table::Modules, Table::RootModules] {
            if let C::Lib { ns, .. } = &c
                && let Some((_, Entry::Mod(C::Lib { ns: last, lo, hi }))) =
                    self.single.get_mut(&(t, n)).and_then(|l| l.last_mut())
                && Rc::ptr_eq(ns, last)
                // Something was opened between the two.
                && (self.opened_at.is_none_or(|o| *lo > o || ccu <= o) || self.ctx.f("add_root: a namespace's parts are one whatever comes between"))
            {
                *hi = ccu;
                continue;
            }
            if let C::Ent(e) = &c
                && !sees(&[], &e.private)
            {
                continue;
            }
            self.push(t, n, Entry::Mod(c.clone()));
        }
    }
    /// `AddValRefToNameEnv`, 1016.
    pub fn add_val(&mut self, v: &V) {
        if !self.ctx.f("add_val: not its name") {
            self.push(Table::Unqualified, v.name, Entry::Val(v.clone()));
        }
        if let Some(a) = v.active.as_ref().filter(|_| !self.ctx.f("add_val: no active pattern")) {
            for &c in &a.cases {
                self.push(Table::Pattern, c, Entry::Active(v.clone(), c));
            }
        }
        match &v.literal {
            borzoi_verdict::Verdict::Certain(true) if self.ctx.f("add_val: no literal") => {}
            borzoi_verdict::Verdict::Certain(true) => self.push(Table::Pattern, v.name, Entry::Val(v.clone())),
            borzoi_verdict::Verdict::Certain(false) => {}
            borzoi_verdict::Verdict::Unknown(m) => self.push(Table::Pattern, v.name, Entry::Unknown(m.clone())),
        }
    }
    pub fn add_active_result(&mut self, case: Sym) {
        if self.ctx.f("add_active_result: does nothing") {
            return;
        }
        self.push(Table::Unqualified, case, Entry::ActiveResult);
    }
    pub fn add_unknown(&mut self, tables: &[Table], n: Sym, m: Mark) {
        for &t in tables {
            self.push(t, n, Entry::Unknown(m.clone()));
        }
    }
    pub fn add_everything_unknown(&mut self, m: Mark) {
        self.bulk(Many::Unknown(m));
    }
    /// `AddTyconRefsToNameEnv`, 1589, for one type; `AddExceptionDeclsToNameEnv`,
    /// 1611, with it for an exception.
    pub fn add_type(&mut self, e: &E, root: bool, own: bool) {
        self.add_entries(e, root, self.ctx.type_entries(e, own, false, &|p| sees(&self.pos, p)));
    }
    /// The name of a type whose representation isn't settled yet.
    pub fn add_type_name(&mut self, e: &E) {
        self.add_entries(e, false, self.ctx.type_entries(e, false, !self.ctx.f("add_type_name: all of the type"), &|_| true));
    }
    fn add_entries(&mut self, e: &E, root: bool, entries: Vec<(Table, Sym, Entry)>) {
        for (t, n, entry) in entries {
            // A root joins as types only (AddLocalRootModuleOrNamespace, 350),
            // so its exceptions are no constructors in later files.
            if root && matches!(entry, Entry::Exn(_)) && !self.ctx.f("add_file_root: its exceptions are constructors") {
                continue;
            }
            if root && t == Table::Types && !self.ctx.f("add_file_root: no `global` types") {
                self.push(Table::RootTypes, n, entry.clone());
            }
            self.push(t, n, entry);
        }
        if e.auto.get() && e.kind.get() == Kind::Abbrev {
            self.bulk(Many::Unknown(Mark::new(Cause::Unmodelled, "an [<AutoOpen>] abbreviation")));
        }
        if let Origin::Lib(_) = e.origin
            && let borzoi_verdict::Verdict::Unknown(m) = self.ctx.cases_of(e)
        {
            self.bulk(Many::Unknown(m));
        }
    }
    /// `AddModuleOrNamespaceRefsToNameEnv`, 1642.
    pub fn add_module(&mut self, e: &E, root: bool) {
        self.add_modules(std::slice::from_ref(e), root);
    }
    /// All the names first, and then what the `[<AutoOpen>]` ones hold.
    fn add_modules(&mut self, l: &[E], root: bool) {
        if self.ctx.f("add_modules: opened before they are named") {
            for e in l.iter().filter(|e| e.auto.get() && e.kind.get() == Kind::Module) {
                self.open(C::Ent(e.clone()));
            }
        }
        for e in l {
            if sees(&self.pos, &e.private) && !self.ctx.f("add_modules: no names") {
                self.push(Table::Modules, e.name, Entry::Mod(C::Ent(e.clone())));
                if root && !self.ctx.f("add_file_root: no `global` modules") {
                    self.push(Table::RootModules, e.name, Entry::Mod(C::Ent(e.clone())));
                }
            }
        }
        for e in l {
            if let Some(m) = &*e.attrs.borrow() {
                self.bulk(Many::Unknown(m.clone()));
            }
            if sees(&self.pos, &e.private) && e.auto.get() && e.kind.get() == Kind::Module
                && !self.ctx.f("add_modules: [<AutoOpen>] ones stay shut")
                && !self.ctx.f("add_modules: opened before they are named")
            {
                self.open(C::Ent(e.clone()));
            }
        }
    }
    /// `AddModuleAbbrevToNameEnv`, 1625.
    pub fn add_abbreviation(&mut self, n: Sym, to: &[C]) {
        if self.ctx.f("add_abbreviation: does nothing") {
            return;
        }
        let mut to = to.to_vec();
        if self.ctx.f("add_abbreviation: oldest first") {
            to.reverse();
        }
        for c in to.iter().rev() {
            self.push(Table::Modules, n, Entry::Mod(c.clone()));
        }
    }
    /// `AddModuleOrNamespaceContentsToNameEnv`, 1674.
    pub fn open(&mut self, c: C) {
        self.bulk(Many::Contents(c));
    }
    /// `AddLocalRootModuleOrNamespace`, CheckDeclarations.fs:350.
    pub fn add_file_root(&mut self, root: &E) {
        let (subs, types) = self.ctx.ents_of_root(root);
        if self.ctx.f("add_file_root: does nothing") {
            return;
        }
        let swap = self.ctx.f("add_file_root: types before modules");
        if !swap {
            self.add_modules(&subs, true);
        }
        for t in types.iter().filter(|_| !self.ctx.f("add_file_root: no types")) {
            self.add_type(t, true, false);
        }
        if swap {
            self.add_modules(&subs, true);
        }
    }
    /// `AddStaticContentOfTypeToNameEnv`, 1370.
    pub fn open_type(&mut self, e: &E) {
        let ctx = self.ctx;
        let t = match ctx.strip(e) {
            borzoi_verdict::Verdict::Certain(Some(t)) => t,
            borzoi_verdict::Verdict::Certain(None) => return,
            borzoi_verdict::Verdict::Unknown(m) => return self.bulk(Many::Unknown(m)),
        };
        if ctx.f("open_type: does nothing") {
            return;
        }
        if ctx.f("open_type: statics before cases") {
            for n in ctx.statics_of(&t, &|p| sees(&self.pos, p)) {
                self.push(Table::Unqualified, n, Entry::Static(t.clone(), n));
            }
        }
        // 1. Nested types. 2. Cases and labels. 3. The statics.
        let above = match ctx.hierarchy(&t) {
            borzoi_verdict::Verdict::Certain(l) => l,
            borzoi_verdict::Verdict::Unknown(m) => {
                self.bulk(Many::Unknown(m));
                vec![t.clone()]
            }
        };
        // By name, the nearest class last: 1459 groups the list and folds.
        let mut names: Vec<(Sym, E)> = Vec::new();
        for of in &above {
            let mut l = HashSet::default();
            ctx.names_in(&C::Ent(of.clone()), &mut l);
            names.extend(l.into_iter().map(|n| (n, of.clone())));
        }
        names.sort_by_key(|(n, _)| *n);
        for (n, of) in names.into_iter().filter(|_| !ctx.f("open_type: no nested types")) {
            match ctx.types_in(&C::Ent(of), n) {
                borzoi_verdict::Verdict::Certain(l) => {
                    for x in l.iter().rev() {
                        if sees(&self.pos, &x.private) {
                            self.add_type(x, false, false);
                        }
                    }
                }
                borzoi_verdict::Verdict::Unknown(m) => self.bulk(Many::Unknown(m)),
            }
        }
        if !t.rqa.get() && !ctx.f("open_type: no cases") {
            match ctx.cases_of(&t) {
                borzoi_verdict::Verdict::Certain(l) if t.kind.get() != Kind::Enum => {
                    for c in l {
                        self.push(Table::Unqualified, c, Entry::Case(t.clone(), c));
                        self.push(Table::Pattern, c, Entry::Case(t.clone(), c));
                    }
                }
                borzoi_verdict::Verdict::Certain(_) => {}
                borzoi_verdict::Verdict::Unknown(m) => self.bulk(Many::Unknown(m)),
            }
        }
        if !t.rqa.get() && !ctx.f("open_type: no labels") {
            for n in ctx.labels_of(&t) {
                self.push(Table::Labels, n, Entry::Label(t.clone()));
            }
        }
        // The extension members in scope of just this type, first (1378).
        let names: Vec<Sym> = ctx.extension_names.borrow().iter().copied().collect();
        let mut extended: Vec<Sym> = Vec::new();
        for n in names {
            let mut found = Vec::new();
            let mut unknown = None;
            let mut c = self.extensions(&t, n);
            loop {
                match c.next() {
                    Lookup::Found(Entry::Extension(of, m)) if Rc::ptr_eq(&of, &t) => found.push(m),
                    Lookup::Found(_) => {}
                    Lookup::ProvedAbsent => break,
                    Lookup::Unknown(m) => {
                        unknown = Some(m);
                        break;
                    }
                }
            }
            if let Some(m) = unknown {
                self.push(Table::Unqualified, n, Entry::Unknown(m));
            } else if !found.is_empty() {
                extended.push(n);
                self.push(Table::Unqualified, n, Entry::StaticExtension(t.clone(), found));
            }
        }
        for n in ctx.statics_of(&t, &|p| sees(&self.pos, p)) {
            if ctx.f("open_type: no statics") || ctx.f("open_type: statics before cases") {
                break;
            }
            if ctx.syms.text(n).starts_with("op_") {
                // An operator doesn't come (`IsLogicalOpName`, 1322); which
                // names are operators' isn't copied.
                self.push(Table::Unqualified, n, Entry::Unknown(Mark::new(Cause::Unmodelled, "an operator by its compiled name")));
                continue;
            }
            if extended.contains(&n) {
                self.push(Table::Unqualified, n, Entry::Unknown(Mark::new(Cause::Extension, "its own method, or an extension")));
                continue;
            }
            self.push(Table::Unqualified, n, Entry::Static(t.clone(), n));
        }
        // An accessor comes by its compiled name.
        for n in ctx.statics_of(&t, &|p| sees(&self.pos, p)) {
            for p in ["get_", "set_", "add_", "remove_"] {
                let name = ctx.syms.intern(&format!("{p}{}", ctx.syms.text(n)));
                self.push(Table::Unqualified, name, Entry::Unknown(Mark::new(Cause::Unmodelled, "an accessor by its compiled name")));
            }
        }
    }

    /// `AddValRefToExtensionMembers`, 978.
    pub fn add_extension(&mut self, of: &E, m: Mem) {
        if self.ctx.f("add_extension: does nothing") {
            return;
        }
        self.push(Table::Extensions, m.name, Entry::Extension(of.clone(), m));
    }

    // ---- reading ------------------------------------------------------------

    pub fn scan(&self, table: Table, n: Sym) -> Cursor<'_, 'c, 'a> {
        self.lookups.set(self.lookups.get() + 1);
        let key = (table, n);
        let single = self.single.get(&key).map_or(0, |l| l.len());
        Cursor { env: self, key, single, bulk: self.bulks.len(), held: Vec::new(), at_base: false, stopped: None, no_library: false }
    }
    /// The static extension members `n` that may be `t`'s. A library's, which
    /// the reader names and doesn't give, are passed where none can be.
    pub fn extensions(&self, t: &E, n: Sym) -> Cursor<'_, 'c, 'a> {
        let mut c = self.scan(Table::Extensions, n);
        c.no_library = !self.ctx.library_may_extend(t, n);
        c
    }

    /// What one bulk addition puts in `table` for `n`, *oldest* first, so
    /// that the newest is popped off first.
    fn of_bulk(&self, b: &Bulk, table: Table, n: Sym) -> Vec<Entry> {
        let mut out = Vec::new();
        match &b.many {
            Many::Unknown(_) if self.ctx.f("mark: passed") => {}
            Many::Unknown(m) => out.push(Entry::Unknown(m.clone())),
            // What is opened adds nothing to the root tables.
            Many::Contents(_) if matches!(table, Table::RootModules | Table::RootTypes) && !self.ctx.f("open: `global` too") => {}
            Many::Contents(c) => self.ctx.contents(c, table, n, &|p| sees(&b.at, p), &mut out),
        }
        out.reverse();
        out
    }
    /// The references' entries for `n`, oldest first, kept once worked out.
    fn of_base(&self, key: Key) -> Rc<[Entry]> {
        if let Some(l) = self.cache.borrow().get(&key) {
            return l.clone();
        }
        let single = self.single.get(&key).map(|l| l.as_slice()).unwrap_or_default();
        let mut single = single.iter().take_while(|(s, _)| *s <= self.base.0).peekable();
        let mut out = Vec::new();
        for b in &self.bulks[..self.base.1] {
            while let Some((_, e)) = single.next_if(|(s, _)| *s < b.seq) {
                out.push(e.clone());
            }
            out.extend(self.of_bulk(b, key.0, key.1));
        }
        out.extend(single.map(|(_, e)| e.clone()));
        let l: Rc<[Entry]> = out.into();
        self.cache.borrow_mut().insert(key, l.clone());
        l
    }

    /// Every name that some addition in force has under `table`, for a
    /// comparison of whole tables.
    pub fn names(&self) -> HashSet<Sym> {
        let mut out: HashSet<Sym> = self.single.iter().filter(|(_, l)| !l.is_empty()).map(|((_, n), _)| *n).collect();
        for b in &self.bulks {
            if let Many::Contents(c) = &b.many {
                self.ctx.names_in(c, &mut out);
            }
        }
        out
    }
}

/// The entries of one table for one name, newest first. After a mark it gives
/// that mark for ever, so nothing behind it can be reached.
pub struct Cursor<'e, 'c, 'a> {
    env: &'e Env<'c, 'a>,
    key: Key,
    single: usize,
    bulk: usize,
    held: Vec<Entry>,
    at_base: bool,
    stopped: Option<Mark>,
    /// No library's extension member of the name can count.
    no_library: bool,
}
impl Cursor<'_, '_, '_> {
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Look<Entry> {
        if let Some(m) = &self.stopped {
            return Lookup::Unknown(m.clone());
        }
        loop {
            match self.held.pop() {
                Some(Entry::Unknown(m)) => {
                    if self.env.ctx.f("mark: passed") || self.no_library && m.cause == Cause::Extension {
                        continue;
                    }
                    self.stopped = Some(m.clone());
                    return Lookup::Unknown(m);
                }
                Some(e) => return Lookup::Found(e),
                None if self.at_base => return Lookup::ProvedAbsent,
                None => {}
            }
            let env = self.env;
            let (base_seq, base_bulks) = env.base;
            let single = env.single.get(&self.key).map(|l| l.as_slice()).unwrap_or_default();
            let one = self.single.checked_sub(1).map(|i| &single[i]).filter(|(s, _)| *s > base_seq);
            let many = (self.bulk > base_bulks).then(|| &env.bulks[self.bulk - 1]);
            match (one, many) {
                (Some((s, _)), Some(b)) if (b.seq > *s) != env.ctx.f("log: an `open` is older than what is declared") => self.take_bulk(),
                (Some((_, e)), _) => {
                    self.held.push(e.clone());
                    self.single -= 1;
                }
                (None, Some(_)) => self.take_bulk(),
                (None, None) => {
                    self.at_base = true;
                    self.held = env.of_base(self.key).to_vec();
                }
            }
        }
    }
    fn take_bulk(&mut self) {
        self.bulk -= 1;
        self.held = self.env.of_bulk(&self.env.bulks[self.bulk], self.key.0, self.key.1);
    }
}
