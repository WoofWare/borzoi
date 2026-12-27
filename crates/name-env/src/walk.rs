//! A file, walked in the order that F# checks it (CheckDeclarations.fs), with
//! each declaration and `open` added to the environment and each name read in
//! the environment as it is there.

use crate::env::{Env, Scope};
use crate::read::{Answer, Item, Reader};
use crate::tree::*;
use borzoi_cst::syntax::*;
use borzoi_sema::{FcsRange as _, id_text};
use borzoi_verdict::{Lookup, Verdict};
use borzoi_sema::hash::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Pos {
    Expr,
    Pattern,
    Type,
    Open,
    Attribute,
    Label,
    ModuleAbbrev,
}
#[derive(Clone, Debug)]
pub enum Outcome {
    Path(Look<Answer>),
    /// Every module of the path, and whether there may be more.
    Modules(Vec<C>, Option<Mark>),
}
#[derive(Clone, Debug)]
pub struct Use {
    pub pos: Pos,
    pub segs: Vec<(Sym, TextRange)>,
    pub outcome: Outcome,
}

/// Looks at the environment at each path that is read.
pub type Probe<'p> = Box<dyn FnMut(&Env<'_, '_>, Pos, &[(Sym, TextRange)]) + 'p>;

#[derive(Default, Clone, Copy)]
struct Flags {
    auto: bool,
    rqa: bool,
    literal: bool,
    is_struct: bool,
    measure: bool,
    class: bool,
    interface: bool,
    abstract_class: bool,
}
struct Attrs {
    flags: Flags,
    unknown: Option<Mark>,
}

/// A name that a pattern may bind.
struct Bound {
    name: Sym,
    range: TextRange,
    /// It's a new name only if a thing that isn't known is as it seems.
    unsure: Option<Mark>,
    /// `(|A|_|)` as a pattern: a value that is an active pattern.
    active: Option<ActivePattern>,
    /// `private` before the name.
    private: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Callee {
    Function,
    Method,
}

pub struct Walk<'p, 'c, 'a> {
    pub env: Env<'c, 'a>,
    pub file: u32,
    pub uses: Vec<Use>,
    pub probe: Option<Probe<'p>>,
    quiet: bool,
    computation: usize,
    /// The names that a query's `join` and `into` bind, for each computation
    /// expression that this is inside.
    query: Vec<HashSet<Sym>>,
    /// All that patterns bind in each of them.
    variables: Vec<HashSet<Sym>>,
    pub custom_operations: HashSet<Sym>,
    pub anon_name: Sym,
    /// The roots of the signature files met and not yet taken up, by the
    /// qualified name of the file (ParseAndCheckInputs.fs:61).
    pub signatures: Vec<(String, E)>,
    unsure: Option<Mark>,
    in_signature: bool,
}

const IN_GROUP: &str = "an extension in a recursive group";
/// All of a group has been checked: its extensions are where they belong.
fn settled(ctx: &Ctx<'_>, into: &E, node: &Node) {
    ctx.unmark(into, IN_GROUP);
    node.modules.iter().for_each(|(m, inner)| settled(ctx, m, inner));
}
enum Decl {
    Impl(ModuleDecl),
    Sig(SigDecl),
}
/// A type of a group, with the syntax it comes from.
struct Spec {
    e: E,
    defn: TypeDefn,
}
struct Node {
    decls: Vec<Decl>,
    modules: Vec<(E, Node)>,
    types: Vec<Spec>,
    exns: Vec<E>,
    vals: Vec<V>,
    /// The names of the members that its extensions declare.
    extended: Vec<Sym>,
}

fn is_private(t: Option<SyntaxToken>) -> bool {
    t.is_some_and(|t| t.text() == "private")
}
fn cover(segs: &[(Sym, TextRange)]) -> TextRange {
    segs[0].1.cover(segs[segs.len() - 1].1)
}

impl<'p, 'c, 'a> Walk<'p, 'c, 'a> {
    pub fn new(env: Env<'c, 'a>) -> Self {
        let anon_name = env.ctx.syms.intern("");
        Walk {
            env,
            file: 0,
            uses: Vec::new(),
            probe: None,
            quiet: false,
            computation: 0,
            query: Vec::new(),
            variables: Vec::new(),
            custom_operations: HashSet::default(),
            anon_name,
            signatures: Vec::new(),
            unsure: None,
            in_signature: false,
        }
    }
    fn ctx(&self) -> &'c Ctx<'a> {
        self.env.ctx
    }
    fn sym(&self, t: &SyntaxToken) -> Sym {
        self.ctx().syms.intern(&id_text(t))
    }
    fn site(&self, r: TextRange) -> Site {
        Site { file: self.file, start: r.start().into(), end: r.end().into() }
    }
    fn segs(&self, li: &LongIdent) -> Vec<(Sym, TextRange)> {
        li.idents().map(|t| (self.sym(&t), t.fcs_range())).collect()
    }
    fn private_here(&self, outer: &Private, private: bool) -> Private {
        if !private || self.ctx().f("private: ignored") {
            return outer.clone();
        }
        let mut v: Vec<Rc<[Sym]>> = outer.to_vec();
        v.push(self.env.pos.as_slice().into());
        v.into()
    }
    fn note(&mut self, pos: Pos, segs: Vec<(Sym, TextRange)>, outcome: Outcome) {
        if self.quiet || segs.is_empty() {
            return;
        }
        if let Some(p) = &mut self.probe {
            p(&self.env, pos, &segs);
        }
        self.uses.push(Use { pos, segs, outcome });
    }

    // ---- files ------------------------------------------------------------------

    /// `TcModuleOrNamespaceElementNonMutRec`'s `NamespaceFragment`, 5903, for
    /// each fragment; then the file joins the environment (ParseAndCheckInputs.fs:1123).
    pub fn file(&mut self, stem: &str, qualified: &str, modules: Vec<ModuleOrNamespace>, is_sig: bool) {
        let ctx = self.ctx();
        let nowhere = Site { file: self.file, start: 0, end: 0 };
        let anon = self.anon_name;
        let whole = |c: &Ctx<'_>| c.new_ent(anon, Kind::Ns, 0, c.public(), c.public(), nowhere, (0, 0));
        let file_root = whole(ctx);
        let file_scope = self.env.scope();
        self.in_signature = is_sig;
        if is_sig {
            // Signatures have an environment of their own, in which each
            // joins at once (ParseAndCheckInputs.fs:1035).
            for (_, root) in self.signatures.clone() {
                self.env.add_file_root(&root);
            }
        }
        for m in modules {
            let root = whole(ctx);
            let kind = m.kind();
            let mut path: Vec<(Sym, TextRange)> = m.long_id().map(|l| self.segs(&l)).unwrap_or_default();
            if path.first().is_some_and(|p| p.0 == self.env.global) {
                path.remove(0);
            }
            let decls: Vec<Decl> = if is_sig {
                m.sig_decls().map(Decl::Sig).collect()
            } else {
                m.decls().map(Decl::Impl).collect()
            };
            let is_module = matches!(kind, ModuleOrNamespaceKind::NamedModule | ModuleOrNamespaceKind::Anon);
            let module_name = if !is_module {
                None
            } else if path.is_empty() {
                let mut c = stem.chars();
                let name: String = c.next().into_iter().flat_map(char::to_uppercase).chain(c).collect();
                Some((ctx.syms.intern(&name), TextRange::empty(0.into())))
            } else {
                path.pop()
            };
            let scope = self.env.scope();
            self.env.pos = path.iter().map(|p| p.0).collect();
            if !path.is_empty() && ctx.f("file: every prefix of its namespace is opened") {
                let names: Vec<Sym> = path.iter().map(|p| p.0).collect();
                for k in 1..names.len() {
                    self.open_path(&names[..k]);
                }
            }
            if !path.is_empty() && !ctx.f("file: its own namespace isn't opened") {
                // ImplicitlyOpenOwnNamespace, 362: only the whole path.
                let names: Vec<Sym> = path.iter().map(|p| p.0).collect();
                self.open_path(&names);
            }
            // `[<A>] module N.M` is `[<A>] module M` inside `namespace N` (5910).
            let attrs = if m.is_rec() { self.attributes_quietly(m.attributes()) } else { self.attributes(m.attributes()) };
            let mut inner = root.clone();
            for (n, r) in &path {
                let ns = ctx.new_ent(*n, Kind::Ns, 0, ctx.public(), ctx.public(), self.site(*r), (0, 0));
                ctx.push_ent(&inner, &ns);
                inner = ns;
            }
            let is_rec = m.is_rec();
            match module_name {
                Some((n, r)) => {
                    let private = self.private_here(&ctx.public(), is_private(m.access()));
                    let e = ctx.new_ent(n, Kind::Module, 0, private.clone(), private, self.site(r), (0, 0));
                    self.set(&e, &attrs);
                    if is_rec {
                        ctx.push_ent(&inner, &e);
                        if !path.is_empty() {
                            self.env.add_file_root(&root);
                        }
                        self.env.add_module(&e, false);
                        self.attributes(m.attributes());
                        self.recursive(&e, decls, Some(n));
                    } else {
                        self.env.pos.push(n);
                        self.elements(&e, decls);
                        ctx.push_ent(&inner, &e);
                    }
                }
                None if is_rec => {
                    if !path.is_empty() {
                        self.env.add_file_root(&root);
                    }
                    self.recursive(&inner, decls, None);
                }
                None => self.elements(&inner, decls),
            }
            self.env.pos.clear();
            if !path.is_empty() || is_module {
                self.env.leave(scope);
                self.env.add_file_root(&root);
            }
            // What `namespace global` opened stays for the file's next fragment.
            ctx.merge(&file_root, &root);
        }
        self.env.leave(file_scope);
        if is_sig {
            if ctx.f("file: a signature joins at once") {
                self.env.add_file_root(&file_root);
            }
            self.signatures.push((qualified.to_owned(), file_root));
            return;
        }
        let sig = self.signatures.iter().position(|(q, _)| q == qualified).map(|i| self.signatures.remove(i).1);
        let root = sig.filter(|_| !ctx.f("file: the implementation, not the signature")).unwrap_or(file_root);
        self.env.add_file_root(&root);
    }

    /// `AddModuleOrNamespaceRefsContentsToNameEnv`, NameResolution.fs:1714,
    /// folds back over the list, so the newest part is opened last. A mark
    /// ends a list that is read newest first: what it stands for is older than
    /// all that was found, and is opened before it.
    fn open_all(&mut self, found: &[C], more: &Option<Mark>) {
        if self.ctx().f("open: does nothing") {
            return;
        }
        if self.ctx().f("open: the parts in reverse") {
            for c in found {
                self.env.open(c.clone());
            }
            return;
        }
        if let Some(m) = more {
            self.env.add_everything_unknown(m.clone());
        }
        for c in found.iter().rev() {
            self.env.open(c.clone());
        }
    }
    fn open_path(&mut self, path: &[Sym]) -> (Vec<C>, Option<Mark>) {
        let (found, more) = Reader::new(&self.env).modules_at(path);
        self.open_all(&found, &more);
        (found, more)
    }

    // ---- declarations, in order ---------------------------------------------------

    /// `TcModuleOrNamespaceElementsNonMutRec`, 5976.
    fn elements(&mut self, into: &E, decls: Vec<Decl>) {
        let ctx = self.ctx();
        for d in decls {
            match d {
                Decl::Impl(ModuleDecl::Expr(e)) => self.maybe_expr(e.expr()),
                Decl::Impl(ModuleDecl::Let(l)) => {
                    let private = into.private.clone();
                    for v in {
                        let lead = self.attributes(l.attributes());
                        self.let_bindings(l.bindings().collect(), l.is_rec(), Some(&private), lead)
                    } {
                        match v {
                            Ok(v) => {
                                ctx.push_val(into, &v);
                                self.env.add_val(&v);
                            }
                            Err((n, m)) => {
                                ctx.mark(into, Hides::Vals, Some(n), m.clone());
                                self.env.add_unknown(&[Table::Unqualified], n, m);
                            }
                        }
                    }
                }
                Decl::Impl(ModuleDecl::Extern(x)) => {
                    self.attributes(x.attributes());
                    if let Some(v) = self.extern_val(&x, into) {
                        ctx.push_val(into, &v);
                        self.env.add_val(&v);
                    }
                }
                Decl::Sig(SigDecl::Val(v)) => {
                    let attrs = self.attributes(v.attributes());
                    if let Some(v) = v.val_sig().and_then(|s| self.val_sig(&s, &attrs, into)) {
                        ctx.push_val(into, &v);
                        self.env.add_val(&v);
                    }
                }
                Decl::Impl(ModuleDecl::Open(o)) | Decl::Sig(SigDecl::Open(o)) => self.open(&o),
                Decl::Impl(ModuleDecl::ModuleAbbrev(a)) | Decl::Sig(SigDecl::ModuleAbbrev(a)) => self.abbreviation(&a),
                Decl::Impl(ModuleDecl::Types(t)) | Decl::Sig(SigDecl::Types(t)) => self.type_group(into, t.defns().collect()),
                Decl::Impl(ModuleDecl::Exception(x)) | Decl::Sig(SigDecl::Exception(x)) => {
                    let Some(e) = self.exception(&x, into) else { continue };
                    // TcExnDefn, 2562: its fields before it's in scope, and
                    // its members after.
                    self.exception_fields(&x);
                    ctx.push_ent(into, &e);
                    self.env.add_type(&e, false, false);
                    x.members().for_each(|m| self.member(&m));
                }
                Decl::Impl(ModuleDecl::NestedModule(m)) | Decl::Sig(SigDecl::NestedModule(m)) => {
                    let Some(e) = self.module_entity(&m, into) else { continue };
                    let decls: Vec<Decl> = nested(&m);
                    if m.is_rec() {
                        // One group with the module as its only member (5794).
                        self.recursive_module(into, e, decls);
                        continue;
                    }
                    let scope = self.env.scope();
                    self.env.pos.push(e.name);
                    self.elements(&e, decls);
                    self.env.pos.pop();
                    self.env.leave(scope);
                    ctx.push_ent(into, &e);
                    self.env.add_module(&e, false);
                }
                Decl::Impl(ModuleDecl::Attributes(a)) => {
                    self.attributes(a.attributes());
                }
                Decl::Impl(ModuleDecl::HashDirective(_)) | Decl::Sig(SigDecl::HashDirective(_)) => {}
            }
        }
    }
    fn module_entity(&mut self, m: &NestedModuleDecl, into: &E) -> Option<E> {
        let attrs = self.attributes(m.attributes());
        let id = m.long_id()?.idents().next()?;
        let private = self.private_here(&into.private, is_private(m.access()));
        let site = self.site(id.fcs_range());
        let e = self.ctx().new_ent(self.sym(&id), Kind::Module, 0, private.clone(), private, site, span(m.syntax()));
        self.set(&e, &attrs);
        Some(e)
    }
    fn set(&self, e: &E, a: &Attrs) {
        e.auto.set(a.flags.auto);
        e.rqa.set(a.flags.rqa);
        *e.attrs.borrow_mut() = a.unknown.clone();
    }

    /// `TcOpenDecl`, 795.
    fn open(&mut self, o: &OpenDecl) {
        if o.is_type() {
            let Some(ty) = o.ty() else { return };
            let args = if let Type::App(a) = &ty { a.type_args().len() as u32 } else { 0 };
            match self.typ(&ty) {
                // A generic type without its arguments is an error (FS0033),
                // and an `open` that F# refuses adds nothing.
                Lookup::Found(Some(e)) if e.typars != args => {}
                Lookup::Found(Some(e)) => self.env.open_type(&e),
                Lookup::Found(None) | Lookup::ProvedAbsent => {}
                Lookup::Unknown(m) => self.env.add_everything_unknown(m),
            }
            return;
        }
        let Some(li) = o.long_ident() else { return };
        let segs = self.segs(&li);
        if segs.is_empty() {
            return;
        }
        let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
        let (found, more) = Reader::new(&self.env).modules_at(&path);
        self.note(Pos::Open, segs, Outcome::Modules(found.clone(), more.clone()));
        self.open_all(&found, &more);
    }
    /// `TcModuleAbbrevDecl`: only modules, and not namespaces.
    fn abbreviation(&mut self, a: &ModuleAbbrevDecl) {
        let (Some(id), Some(to)) = (a.ident().and_then(|l| l.idents().next()), a.long_id()) else { return };
        let segs = self.segs(&to);
        if segs.is_empty() {
            return;
        }
        let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
        let (found, more) = Reader::new(&self.env).modules_at(&path);
        self.note(Pos::ModuleAbbrev, segs, Outcome::Modules(found.clone(), more.clone()));
        let modules: Vec<C> = found.into_iter().filter(|c| c.is_module()).collect();
        let n = self.sym(&id);
        if let Some(m) = more {
            self.env.add_unknown(&[Table::Modules], n, m);
        }
        if !modules.is_empty() {
            self.env.add_abbreviation(n, &modules);
        }
    }

    // ---- a recursive group ----------------------------------------------------------

    fn recursive_module(&mut self, into: &E, e: E, decls: Vec<Decl>) {
        let ctx = self.ctx();
        ctx.push_ent(into, &e);
        let scope = self.env.scope();
        let outer = self.env.pos.clone();
        self.env.pos.push(e.name);
        let node = self.build(&e, decls);
        for last in [false, true] {
            self.env.pos = outer.clone();
            self.env.leave(scope);
            self.env.add_module(&e, false);
            self.env.add_module(&e, false);
            self.env.pos.push(e.name);
            self.group(&e, &node, last);
        }
        settled(ctx, &e, &node);
        self.env.pos = outer;
        self.env.leave(scope);
        self.env.add_module(&e, false);
    }
    /// The declarations of a `namespace rec`, or a file's `module rec`.
    fn recursive(&mut self, into: &E, decls: Vec<Decl>, module: Option<Sym>) {
        self.env.pos.extend(module);
        let node = self.build(into, decls);
        let scope = self.env.scope();
        for last in [false, true] {
            self.env.leave(scope);
            self.group(into, &node, last);
        }
        settled(self.ctx(), into, &node);
    }
    /// Everything that the group declares, before any of it is checked.
    fn build(&mut self, into: &E, decls: Vec<Decl>) -> Node {
        let ctx = self.ctx();
        let mut node = Node { decls, modules: Vec::new(), types: Vec::new(), exns: Vec::new(), vals: Vec::new(), extended: Vec::new() };
        let quiet = std::mem::replace(&mut self.quiet, true);
        for d in &node.decls {
            match d {
                Decl::Impl(ModuleDecl::NestedModule(m)) | Decl::Sig(SigDecl::NestedModule(m)) => {
                    if let Some(e) = self.module_entity(m, into) {
                        ctx.push_ent(into, &e);
                        self.env.pos.push(e.name);
                        let inner = self.build(&e, nested(m));
                        self.env.pos.pop();
                        node.modules.push((e, inner));
                    }
                }
                Decl::Impl(ModuleDecl::Types(t)) | Decl::Sig(SigDecl::Types(t)) => {
                    for defn in t.defns() {
                        if let Some(e) = self.type_entity(&defn, into) {
                            node.types.push(Spec { e, defn });
                            continue;
                        }
                        // What an extension adds is in force in all of the
                        // group (1804), and here only once it's reached.
                        let body = match defn.repr() {
                            Some(TypeDefnRepr::ObjectModel(o)) => o.members().collect(),
                            _ => Vec::new(),
                        };
                        for m in body.iter().chain(&defn.members().collect::<Vec<_>>()) {
                            if let Some((_, t, _)) = self.member_name(m) {
                                node.extended.push(self.sym(&t));
                            }
                        }
                    }
                }
                Decl::Impl(ModuleDecl::Exception(x)) | Decl::Sig(SigDecl::Exception(x)) => {
                    node.exns.extend(self.exception(x, into));
                }
                Decl::Impl(ModuleDecl::Let(l)) => {
                    let lead = self.attributes(l.attributes()).flags.literal;
                    for (i, b) in l.bindings().enumerate() {
                        let a = self.attributes(b.attributes());
                        let literal = a.flags.literal || i == 0 && lead;
                        node.vals.extend(self.head_val(&b, literal, Some(&into.private)));
                    }
                }
                Decl::Sig(SigDecl::Val(v)) => {
                    let a = self.attributes(v.attributes());
                    node.vals.extend(v.val_sig().and_then(|s| self.val_sig(&s, &a, into)));
                }
                _ => {}
            }
        }
        for s in &node.types {
            ctx.push_ent(into, &s.e);
        }
        for e in &node.exns {
            ctx.push_ent(into, e);
        }
        for v in &node.vals {
            ctx.push_val(into, v);
        }
        for n in &node.extended {
            ctx.mark(into, Hides::Extension, Some(*n), Mark::new(Cause::Unmodelled, IN_GROUP));
        }
        self.quiet = quiet;
        node
    }
    /// `TcMutRecDefns_ComputeEnvs`, 1804: by kind, and not as written. The
    /// first time only settles what each abbreviation is.
    fn group(&mut self, into: &E, node: &Node, last: bool) {
        let ctx = self.ctx();
        let quiet = self.quiet;
        self.quiet = quiet || !last;
        for (m, _) in node.modules.iter().filter(|_| !ctx.f("rec group: modules not before its `open`s")) {
            self.env.add_module(m, false);
        }
        for d in &node.decls {
            if let Decl::Impl(ModuleDecl::Open(o)) | Decl::Sig(SigDecl::Open(o)) = d {
                self.open(o);
            }
        }
        for s in &node.types {
            self.env.add_type(&s.e, false, false);
        }
        for e in &node.exns {
            self.env.add_type(e, false, false);
        }
        for (m, _) in node.modules.iter().filter(|_| !ctx.f("rec group: modules not again after its types")) {
            self.env.add_module(m, false);
        }
        for d in &node.decls {
            if let Decl::Impl(ModuleDecl::ModuleAbbrev(a)) | Decl::Sig(SigDecl::ModuleAbbrev(a)) = d {
                self.abbreviation(a);
            }
        }
        if last {
            // AddLocalVals folds back: the first declared is added last.
            let mut vals = node.vals.clone();
            if ctx.f("rec group: values as declared") {
                vals.reverse();
            }
            for v in vals.iter().rev() {
                self.env.add_val(v);
            }
        } else {
            for s in &node.types {
                if let Some(case) = self.settle(&s.e, &s.defn) {
                    ctx.late_case(into, &s.e, case);
                }
            }
        }
        for n in &node.extended {
            self.env.add_unknown(&[Table::Extensions], *n, Mark::new(Cause::Unmodelled, IN_GROUP));
        }
        for (m, inner) in &node.modules {
            let scope = self.env.scope();
            self.env.pos.push(m.name);
            self.group(m, inner, last);
            self.env.pos.pop();
            self.env.leave(scope);
        }
        self.quiet = quiet;
        if !last {
            return;
        }
        for d in &node.decls {
            match d {
                Decl::Impl(ModuleDecl::Expr(e)) => self.maybe_expr(e.expr()),
                Decl::Impl(ModuleDecl::Let(l)) => {
                    self.attributes(l.attributes());
                    for b in l.bindings() {
                        self.attributes(b.attributes());
                        self.binding_body(&b);
                    }
                }
                Decl::Impl(ModuleDecl::Exception(x)) | Decl::Sig(SigDecl::Exception(x)) => {
                    self.attributes(x.attributes());
                    self.exception_body(x);
                }
                Decl::Impl(ModuleDecl::NestedModule(m)) | Decl::Sig(SigDecl::NestedModule(m)) => {
                    self.attributes(m.attributes());
                }
                Decl::Impl(ModuleDecl::Types(t)) | Decl::Sig(SigDecl::Types(t)) => {
                    for defn in t.defns() {
                        let e = node.types.iter().find(|s| s.defn == defn).map(|s| s.e.clone());
                        self.representation(&defn, e.as_ref());
                        self.type_body(&defn, e.as_ref(), into);
                    }
                }
                Decl::Impl(ModuleDecl::Attributes(a)) => {
                    self.attributes(a.attributes());
                }
                Decl::Sig(SigDecl::Val(v)) => {
                    let a = self.attributes(v.attributes());
                    if let Some(s) = v.val_sig() {
                        self.val_sig(&s, &a, into);
                    }
                }
                _ => {}
            }
        }
    }

    // ---- attributes ---------------------------------------------------------------

    fn attributes_quietly(&mut self, lists: impl Iterator<Item = AttributeList>) -> Attrs {
        let quiet = std::mem::replace(&mut self.quiet, true);
        let a = self.attributes(lists);
        self.quiet = quiet;
        a
    }
    fn attributes(&mut self, lists: impl Iterator<Item = AttributeList>) -> Attrs {
        let ctx = self.ctx();
        let mut out = Attrs { flags: Flags::default(), unknown: None };
        for a in lists.flat_map(|l| l.attributes().collect::<Vec<_>>()) {
            if let Some(li) = a.type_name() {
                let segs = self.segs(&li);
                let answer = self.attribute(&segs);
                match &answer {
                    Lookup::Found(Answer { item: Item::Type(t), .. }) => match ctx.strip(t) {
                        Verdict::Certain(Some(t)) => {
                            if let Origin::Lib(h) = t.origin {
                                let e = ctx.asm.entity(h);
                                let f = &mut out.flags;
                                if e.assembly.name == "FSharp.Core" {
                                    match &*e.name {
                                        "AutoOpenAttribute" => f.auto = true,
                                        "RequireQualifiedAccessAttribute" => f.rqa = true,
                                        "LiteralAttribute" => f.literal = true,
                                        "StructAttribute" => f.is_struct = true,
                                        "MeasureAttribute" => f.measure = true,
                                        "ClassAttribute" => f.class = true,
                                        "InterfaceAttribute" => f.interface = true,
                                        "AbstractClassAttribute" => f.abstract_class = true,
                                        _ => {}
                                    }
                                }
                            }
                        }
                        Verdict::Certain(None) => {}
                        Verdict::Unknown(m) => out.unknown = Some(m),
                    },
                    Lookup::Found(_) | Lookup::ProvedAbsent => {}
                    Lookup::Unknown(m) => out.unknown = Some(m.clone()),
                }
                self.note(Pos::Attribute, segs, Outcome::Path(answer));
            }
            if let Some(arg) = a.arg() {
                self.arguments(&arg, Callee::Method);
            }
        }
        out
    }
    /// `XAttribute` before `X` (CheckExpressions.fs:11918).
    fn attribute(&self, segs: &[(Sym, TextRange)]) -> Look<Answer> {
        let ctx = self.ctx();
        let mut path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
        let Some(last) = path.last().copied() else { return Lookup::ProvedAbsent };
        let long = ctx.syms.intern(&format!("{}Attribute", ctx.syms.text(last)));
        *path.last_mut().expect("not empty") = long;
        let r = Reader::new(&self.env);
        if ctx.f("attribute: the name as written first") {
            let mut short = path.clone();
            *short.last_mut().expect("not empty") = last;
            if let Lookup::Found(a) = r.type_name(&short, 0) {
                return Lookup::Found(a);
            }
        }
        if ctx.f("attribute: only with `Attribute`") {
            return r.type_name(&path, 0);
        }
        match r.type_name(&path, 0) {
            Lookup::ProvedAbsent => {
                *path.last_mut().expect("not empty") = last;
                r.type_name(&path, 0)
            }
            a => a,
        }
    }

    // ---- types ----------------------------------------------------------------------

    fn type_entity(&mut self, defn: &TypeDefn, into: &E) -> Option<E> {
        let ctx = self.ctx();
        let repr = defn.repr();
        if matches!(&repr, Some(TypeDefnRepr::ObjectModel(o)) if o.is_augmentation()) {
            return None;
        }
        let sig_augmentation = repr.is_none() && defn.members().next().is_some() && defn.implicit_ctor().is_none();
        let path: Vec<SyntaxToken> = defn.long_id()?.idents().collect();
        if path.len() != 1 {
            // Only an extension names its type by a path (2594).
            return None;
        }
        let id = path.into_iter().next()?;
        // Read again, for the record, once the group is in scope.
        let attrs = self.attributes_quietly(defn.attributes());
        let f = attrs.flags;
        if sig_augmentation && !f.measure {
            // `type X with ...`: always an extension in a signature (5168).
            return None;
        }
        let typars = defn.typar_decls().map_or(0, |t| t.typars().count()) as u32;
        // ComputeTyconName, 2592: a parameter that is a unit of measure isn't
        // counted in the name, but in an abbreviation's.
        let measures = defn.typar_decls().into_iter().flat_map(|t| t.typars().collect::<Vec<_>>()).filter(|t| self.attributes_quietly(t.attributes()).flags.measure).count() as u32;
        let members: Vec<MemberDefn> = match &repr {
            Some(TypeDefnRepr::ObjectModel(o)) => o.members().chain(defn.members()).collect(),
            _ => defn.members().collect(),
        };
        let has_new = members.iter().any(|m| matches!(m, MemberDefn::MemberSig(s) if s.leading_keyword() == MemberSigLeading::New) || self.member_name(m).is_some_and(|(_, t, _)| t.text() == "new"));
        let kind = match &repr {
            _ if f.measure => Kind::Measure,
            Some(TypeDefnRepr::Abbrev(_)) => Kind::Abbrev,
            Some(TypeDefnRepr::Record(_)) => Kind::Record { is_struct: f.is_struct },
            Some(TypeDefnRepr::Union(_)) => Kind::Union { is_struct: f.is_struct },
            Some(TypeDefnRepr::Enum(_)) => Kind::Enum,
            Some(TypeDefnRepr::Delegate(_)) => Kind::Delegate,
            Some(TypeDefnRepr::InlineIl(_)) => Kind::Opaque,
            Some(TypeDefnRepr::ObjectModel(o)) if o.is_struct() || f.is_struct => Kind::Struct,
            Some(TypeDefnRepr::ObjectModel(o)) if o.is_interface() || f.interface => Kind::Interface,
            Some(TypeDefnRepr::ObjectModel(o)) if o.is_class() || f.class => Kind::Class,
            Some(TypeDefnRepr::ObjectModel(_)) if f.abstract_class => Kind::Class,
            Some(TypeDefnRepr::ObjectModel(_)) if self.in_signature => {
                // InferTyconKind, 2612, where only a constructor is concrete.
                let slot = |m: &MemberDefn| matches!(m, MemberDefn::MemberSig(s) if matches!(s.leading_keyword(), MemberSigLeading::Abstract | MemberSigLeading::AbstractMember));
                if has_new || members.iter().any(|m| matches!(m, MemberDefn::ValField(_))) {
                    Kind::Class
                } else if members.iter().any(slot) {
                    Kind::Interface
                } else {
                    Kind::Opaque
                }
            }
            Some(TypeDefnRepr::ObjectModel(_)) => {
                // InferTyconKind: only abstract slots, and no constructor.
                let slots = members.iter().all(|m| match m {
                    MemberDefn::AbstractSlot(_) | MemberDefn::Inherit(_) => true,
                    MemberDefn::MemberSig(s) => matches!(s.leading_keyword(), MemberSigLeading::Abstract | MemberSigLeading::AbstractMember),
                    _ => false,
                });
                if slots && !members.is_empty() && defn.implicit_ctor().is_none() { Kind::Interface } else { Kind::Class }
            }
            None if defn.implicit_ctor().is_some() || has_new => Kind::Class,
            None => Kind::Opaque,
        };
        let repr_private = match &repr {
            Some(TypeDefnRepr::Union(u)) => is_private(u.access()),
            Some(TypeDefnRepr::Record(r)) => is_private(r.access()),
            _ => false,
        };
        let private = self.private_here(&into.private, is_private(defn.access()));
        let repr_private = self.private_here(&private, repr_private);
        let e = ctx.new_ent(self.sym(&id), kind, typars, private, repr_private, self.site(id.fcs_range()), span(defn.syntax()));
        self.set(&e, &attrs);
        e.key_arity.set(if kind == Kind::Abbrev { typars } else { typars - measures });
        e.struct_attribute.set(f.is_struct);
        e.ctor.set(defn.implicit_ctor().is_some() || has_new);
        e.interfaces.set(members.iter().any(|m| matches!(m, MemberDefn::Interface(_))) || kind == Kind::Interface && members.iter().any(|m| matches!(m, MemberDefn::Inherit(_))));
        match &repr {
            Some(TypeDefnRepr::Union(u)) => {
                for c in u.cases() {
                    let (name, range) = match (c.ident(), c.operator_name()) {
                        (_, Some((n, r))) => (ctx.syms.intern(n), r),
                        (Some(t), None) => (self.sym(&t), t.fcs_range()),
                        (None, None) => continue,
                    };
                    ctx.push_case(&e, Case { name, site: Some(self.site(range)), lib: None });
                }
            }
            Some(TypeDefnRepr::Record(r)) => {
                for t in r.fields().filter_map(|f| f.ident()) {
                    ctx.push_member(&e, Mem { name: self.sym(&t), site: self.site(t.fcs_range()), is_static: false, is_field: true, private: ctx.public() });
                }
            }
            Some(TypeDefnRepr::Enum(n)) => {
                for t in n.cases().filter_map(|c| c.ident()) {
                    ctx.push_member(&e, Mem { name: self.sym(&t), site: self.site(t.fcs_range()), is_static: true, is_field: true, private: ctx.public() });
                }
            }
            _ => {}
        }
        self.push_members(&e, &members);
        Some(e)
    }
    fn push_members(&mut self, e: &E, members: &[MemberDefn]) {
        let mut path = self.env.pos.clone();
        path.push(self.inside(e));
        let inside: Private = Rc::from([path.into()]);
        for m in members {
            if let Some((is_static, t, is_field)) = self.member_name(m)
                && t.text() != "new"
            {
                let mem = Mem { name: self.sym(&t), site: self.site(t.fcs_range()), is_static, is_field, private: if member_private(m) { inside.clone() } else { self.ctx().public() } };
                self.ctx().push_member(e, mem);
            }
        }
    }
    /// Whether it's static, its name, and whether it's a field.
    fn member_name(&self, m: &MemberDefn) -> Option<(bool, SyntaxToken, bool)> {
        match m {
            MemberDefn::Member(m) => {
                let t = match m.binding()?.pat()? {
                    Pat::Named(p) => p.ident()?,
                    Pat::LongIdent(p) => p.head()?.idents().last()?,
                    _ => return None,
                };
                Some((m.is_static(), t, false))
            }
            MemberDefn::GetSetMember(m) => Some((m.is_static(), m.name()?.idents().last()?, false)),
            MemberDefn::AutoProperty(p) => Some((p.is_static(), p.ident()?, false)),
            MemberDefn::AbstractSlot(s) => Some((s.is_static(), s.val_sig()?.ident()?, false)),
            MemberDefn::ValField(f) => Some((f.is_static(), f.ident()?, true)),
            MemberDefn::MemberSig(s) => {
                let is_static = matches!(s.leading_keyword(), MemberSigLeading::Static | MemberSigLeading::StaticMember | MemberSigLeading::StaticAbstract | MemberSigLeading::StaticAbstractMember);
                Some((is_static, s.val_sig()?.ident()?, false))
            }
            MemberDefn::LetBindings(_) | MemberDefn::Do(_) | MemberDefn::Inherit(_) | MemberDefn::Interface(_) => None,
        }
    }

    /// `type W = X`: an abbreviation, or a union of one case
    /// (`TyconCoreAbbrevThatIsReallyAUnion`, 2637). Gives the case.
    fn settle(&mut self, e: &E, defn: &TypeDefn) -> Option<Sym> {
        if let Some(TypeDefnRepr::ObjectModel(o)) = defn.repr() {
            for m in o.members().chain(defn.members()) {
                if let MemberDefn::Inherit(i) = m
                    && let Some(ty) = i.base_type()
                {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    *e.base.borrow_mut() = match self.typ(&ty) {
                        Lookup::Found(Some(b)) => Lookup::Found(b),
                        Lookup::Found(None) | Lookup::ProvedAbsent => Lookup::Unknown(Mark::new(Cause::UnknownBase, "names nothing")),
                        Lookup::Unknown(m) => Lookup::Unknown(m),
                    };
                    self.quiet = quiet;
                }
            }
        }
        let Some(TypeDefnRepr::Abbrev(a)) = defn.repr() else { return None };
        let mut ty = a.ty()?;
        while let Type::Paren(p) = &ty {
            ty = p.inner()?;
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let mut case = None;
        if e.kind.get() == Kind::Abbrev
            && let Type::LongIdent(l) = &ty
            && let Some(li) = l.long_ident()
            && let [(n, r)] = self.segs(&li).as_slice()
        {
            match self.env.scan(Table::Types, *n).next() {
                Lookup::Unknown(m) => {
                    self.ctx().mark(e, Hides::Cases, None, m.clone());
                    *e.abbrev.borrow_mut() = Abbrev::Unknown(m);
                    self.quiet = quiet;
                    return None;
                }
                found if (matches!(found, Lookup::ProvedAbsent) || *n == e.name) && !self.ctx().f("type W = X: never a case") => {
                    e.kind.set(Kind::Union { is_struct: e.struct_attribute.get() });
                    self.ctx().push_case(e, Case { name: *n, site: Some(self.site(*r)), lib: None });
                    case = Some(*n);
                }
                _ => {}
            }
        }
        if case.is_none() && e.kind.get() == Kind::Abbrev {
            let to = match self.typ(&ty) {
                Lookup::Found(Some(e)) => Abbrev::To { e, args: matches!(ty, Type::App(_)) },
                Lookup::Found(None) if matches!(&ty, Type::Tuple(t) if t.is_struct()) || matches!(&ty, Type::AnonRecd(r) if r.is_struct()) => Abbrev::StructShape,
                Lookup::Found(None) => Abbrev::Shape,
                Lookup::ProvedAbsent => Abbrev::Unknown(Mark::new(Cause::Abbreviation, "names nothing")),
                Lookup::Unknown(m) => Abbrev::Unknown(m),
            };
            *e.abbrev.borrow_mut() = to;
        }
        self.quiet = quiet;
        case
    }

    /// `TcMutRecDefinitions` for `type ... and ...`.
    fn type_group(&mut self, into: &E, defns: Vec<TypeDefn>) {
        let ctx = self.ctx();
        let mut specs = Vec::new();
        for defn in &defns {
            if let Some(e) = self.type_entity(defn, into) {
                specs.push(Spec { e, defn: defn.clone() });
            }
        }
        let scope = self.env.scope();
        for s in &specs {
            self.env.add_type(&s.e, false, false);
        }
        for s in &specs {
            self.settle(&s.e, &s.defn);
        }
        self.env.leave(scope);
        let scope = self.env.scope();
        for s in &specs {
            self.env.add_type_name(&s.e);
        }
        let of = |d: &TypeDefn| specs.iter().find(|s| s.defn == *d).map(|s| s.e.clone());
        for defn in &defns {
            self.representation(defn, of(defn).as_ref());
        }
        self.env.leave(scope);
        let scope = self.env.scope();
        for s in &specs {
            ctx.push_ent(into, &s.e);
            self.env.add_type(&s.e, false, false);
        }
        for defn in &defns {
            self.type_body(defn, of(defn).as_ref(), into);
        }
        // TcMutRecSignatureDecls, 5232, hands on the environment that the
        // group's representations were checked in: a signature's later lines
        // see its types, and not their cases or labels. (What an extension in
        // the group declares would go with them, so there they stay.)
        if self.in_signature && specs.len() == defns.len() {
            self.env.leave(scope);
            for s in &specs {
                self.env.add_type_name(&s.e);
            }
        }
    }

    /// What a type's representation reads: `TcTyconDefnCore`'s first phases,
    /// before any type of the group has cases, labels or a constructor.
    fn representation(&mut self, defn: &TypeDefn, e: Option<&E>) {
        self.attributes(defn.attributes());
        if let Some(t) = defn.typar_decls() {
            self.typars(&t);
        }
        for c in defn.constraints() {
            self.constraint(&c);
        }
        match defn.repr() {
            Some(TypeDefnRepr::Abbrev(a)) => {
                // A union's one case is no use of a type.
                if e.is_none_or(|e| !matches!(e.kind.get(), Kind::Union { .. })) {
                    self.maybe_type(a.ty());
                }
            }
            Some(TypeDefnRepr::Record(r)) => {
                for f in r.fields() {
                    self.attributes(f.attributes());
                    self.maybe_type(f.ty());
                }
            }
            Some(TypeDefnRepr::Union(u)) => {
                for c in u.cases() {
                    self.attributes(c.attributes());
                    for f in c.fields() {
                        self.maybe_type(f.ty());
                    }
                    self.maybe_type(c.full_type());
                }
            }
            Some(TypeDefnRepr::Enum(n)) => {
                for c in n.cases() {
                    self.attributes(c.attributes());
                    self.maybe_expr(c.value());
                }
            }
            Some(TypeDefnRepr::Delegate(d)) => self.maybe_type(d.ty()),
            Some(TypeDefnRepr::ObjectModel(_) | TypeDefnRepr::InlineIl(_)) | None => {}
        }
    }
    /// What the members of a type read.
    fn type_body(&mut self, defn: &TypeDefn, e: Option<&E>, into: &E) {
        let ctx = self.ctx();
        let mut members: Vec<MemberDefn> = match defn.repr() {
            Some(TypeDefnRepr::ObjectModel(o)) => o.members().collect(),
            _ => Vec::new(),
        };
        members.extend(defn.members());
        let mut after: Vec<(E, Mem)> = Vec::new();
        let mut own_type = None;
        let scope = self.env.scope();
        match e {
            // Added again, for its own members (1091, 1350).
            Some(e) if !self.in_signature && !self.ctx().f("type body: its own type isn't added again") => self.env.add_type(e, false, true),
            Some(_) => {}
            None => {
                let Some(li) = defn.long_id() else { return };
                let segs = self.segs(&li);
                let arity = defn.typar_decls().map_or(0, |t| t.typars().count()) as u32;
                let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
                if path.is_empty() {
                    return;
                }
                let a = Reader::new(&self.env).type_name(&path, arity);
                let own = match &a {
                    Lookup::Found(Answer { item: Item::Type(t), .. }) if ctx.declares(into, t) => Some(t.clone()),
                    _ => None,
                };
                self.note(Pos::Type, segs, Outcome::Path(a.clone()));
                match own {
                    Some(t) => {
                        self.push_members(&t, &members);
                        self.env.add_type(&t, false, true);
                        own_type = Some(t);
                    }
                    None => {
                        let of = match &a {
                            Lookup::Found(Answer { item: Item::Type(t), .. }) => ctx.strip(t),
                            _ => Verdict::Certain(None),
                        };
                        for m in &members {
                            let Some((true, t, _)) = self.member_name(m) else { continue };
                            let mem = Mem { name: self.sym(&t), site: self.site(t.fcs_range()), is_static: true, is_field: false, private: self.private_here(&ctx.public(), member_private(m)) };
                            match &of {
                                Verdict::Certain(Some(of)) => {
                                    ctx.push_extension(into, of, mem.clone());
                                    // It's in force once the group has been checked.
                                    after.push((of.clone(), mem));
                                }
                                Verdict::Certain(None) => {}
                                Verdict::Unknown(m) => {
                                    ctx.mark(into, Hides::Extension, Some(mem.name), m.clone());
                                    self.env.add_unknown(&[Table::Extensions], mem.name, m.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
        let outside = self.env.pos.len();
        if let Some(e) = e.cloned().or(own_type) {
            let inside = self.inside(&e);
            self.env.pos.push(inside);
        }
        // CheckDeclarations.fs:1359: two environments, one for what is static
        // and one for instances, which alone sees the constructor's
        // parameters, `as this` and the instance `let`s.
        let inner = self.env.scope();
        let mut log: Vec<(bool, Result<V, (Sym, Mark)>)> = Vec::new();
        let mut now = false;
        if let Some(c) = defn.implicit_ctor() {
            self.attributes(c.attributes());
            // InstanceCtorSafeThisVal goes in before the arguments (1376).
            if let Some(t) = c.self_id() {
                log.push((true, Ok(self.val(self.sym(&t), t.fcs_range(), None))));
            }
            if let Some(args) = c.args() {
                for b in self.pattern(&args) {
                    log.push((true, match b.unsure {
                        None => Ok(self.val(b.name, b.range, b.active)),
                        Some(m) => Err((b.name, m)),
                    }));
                }
            }
        }
        for m in &members {
            match m {
                MemberDefn::Inherit(i) => {
                    self.switch(inner, &log, &mut now, true);
                    self.maybe_type(i.base_type());
                    if let Some(a) = i.args() {
                        self.arguments(&a, Callee::Method);
                    }
                }
                MemberDefn::LetBindings(l) => {
                    let instance = !l.is_static();
                    self.switch(inner, &log, &mut now, instance);
                    let lead = self.attributes(l.attributes());
                    for v in self.let_bindings(l.bindings().collect(), l.is_rec(), None, lead) {
                        self.add(v.clone());
                        log.push((instance, v));
                    }
                }
                MemberDefn::Do(d) => {
                    self.switch(inner, &log, &mut now, !d.is_static());
                    self.maybe_expr(d.expr());
                }
                _ => {}
            }
        }
        self.switch(inner, &log, &mut now, false);
        for (of, m) in &after {
            self.env.add_extension(of, m.clone());
        }
        let inner = self.env.scope();
        now = false;
        for m in &members {
            if let MemberDefn::Interface(i) = m {
                self.switch(inner, &log, &mut now, true);
                self.maybe_type(i.interface_type());
                for m in i.members() {
                    self.switch(inner, &log, &mut now, instance_member(&m));
                    self.member(&m);
                }
                continue;
            }
            self.switch(inner, &log, &mut now, instance_member(m));
            self.member(m);
        }
        self.env.pos.truncate(outside);
        self.env.leave(scope);
        for (of, m) in after {
            self.env.add_extension(&of, m);
        }
    }
    /// Go over to the environment of instances, or to that of statics.
    fn switch(&mut self, inner: Scope, log: &[(bool, Result<V, (Sym, Mark)>)], now: &mut bool, instance: bool) {
        self.env.leave(inner);
        *now = instance;
        let all = instance || self.ctx().f("type body: statics see the instance's names");
        for (_, v) in log.iter().filter(|(i, _)| all || !*i) {
            self.add(v.clone());
        }
    }
    /// A type as a place: its logical name, which no module has.
    fn inside(&self, e: &E) -> Sym {
        let ctx = self.ctx();
        ctx.syms.intern(&format!("type {}`{}", ctx.syms.text(e.name), e.key_arity.get()))
    }
    fn local(&mut self, t: &SyntaxToken) {
        let v = self.val(self.sym(t), t.fcs_range(), None);
        self.env.add_val(&v);
    }
    fn val(&self, name: Sym, range: TextRange, active: Option<ActivePattern>) -> V {
        Rc::new(Val {
            name,
            site: Some(self.site(range)),
            lib: None,
            literal: Verdict::Certain(false),
            active,
            private: self.ctx().public(),
            local: true,
        })
    }
    fn member(&mut self, m: &MemberDefn) {
        match m {
            MemberDefn::Member(m) => {
                self.attributes(m.attributes());
                let Some(b) = m.binding() else { return };
                self.attributes(b.attributes());
                let scope = self.env.scope();
                if let Some(t) = b.ctor_self_id() {
                    self.local(&t);
                }
                match b.pat() {
                    Some(Pat::LongIdent(p)) => {
                        let ids: Vec<SyntaxToken> = p.head().map(|h| h.idents().collect()).unwrap_or_default();
                        if ids.len() > 1 {
                            self.local(&ids[0]);
                        }
                        if let Some(t) = p.typar_decls() {
                            self.typars(&t);
                        }
                        self.parameters(p.args().collect());
                    }
                    Some(Pat::Named(_)) | None => {}
                    Some(p) => {
                        let bound = self.pattern(&p);
                        self.bind(bound);
                    }
                }
                self.maybe_type(b.return_type());
                self.maybe_expr(b.expr());
                self.env.leave(scope);
            }
            MemberDefn::GetSetMember(m) => {
                self.attributes(m.attributes());
                for a in [m.getter(), m.setter()].into_iter().flatten() {
                    let scope = self.env.scope();
                    self.attributes(a.attributes());
                    let ids: Vec<SyntaxToken> = m.name().map(|h| h.idents().collect()).unwrap_or_default();
                    if ids.len() > 1 {
                        self.local(&ids[0]);
                    }
                    self.parameters(a.args().collect());
                    self.maybe_type(a.return_type());
                    self.maybe_expr(a.body());
                    self.env.leave(scope);
                }
            }
            MemberDefn::AutoProperty(p) => {
                self.attributes(p.attributes());
                self.maybe_type(p.ty());
                self.maybe_expr(p.expr());
            }
            MemberDefn::AbstractSlot(s) => {
                self.attributes(s.attributes());
                self.maybe_val_sig(s.val_sig());
            }
            MemberDefn::MemberSig(s) => {
                self.attributes(s.attributes());
                self.maybe_val_sig(s.val_sig());
            }
            MemberDefn::ValField(f) => {
                self.attributes(f.attributes());
                self.maybe_type(f.ty());
            }
            MemberDefn::Interface(i) => {
                self.maybe_type(i.interface_type());
                for m in i.members() {
                    self.member(&m);
                }
            }
            MemberDefn::LetBindings(_) | MemberDefn::Do(_) | MemberDefn::Inherit(_) => {}
        }
    }
    fn exception(&mut self, x: &ExceptionDefnDecl, into: &E) -> Option<E> {
        let attrs = self.attributes(x.attributes());
        let id = x.union_case()?.ident()?;
        let private = self.private_here(&into.private, is_private(x.access()));
        let e = self.ctx().new_ent(self.sym(&id), Kind::Exn, 0, private.clone(), private, self.site(id.fcs_range()), span(x.syntax()));
        self.set(&e, &attrs);
        let members: Vec<MemberDefn> = x.members().collect();
        self.push_members(&e, &members);
        Some(e)
    }
    fn exception_body(&mut self, x: &ExceptionDefnDecl) {
        self.exception_fields(x);
        x.members().for_each(|m| self.member(&m));
    }
    fn exception_fields(&mut self, x: &ExceptionDefnDecl) {
        if let Some(c) = x.union_case() {
            for f in c.fields() {
                self.maybe_type(f.ty());
            }
        }
        if let Some(p) = x.abbrev_path() {
            let segs = self.segs(&p);
            self.path_expr(segs, None);
        }
    }
    fn extern_val(&mut self, x: &ExternDecl, into: &E) -> Option<V> {
        let mut tys: Vec<LongIdent> = x.return_info().and_then(|r| r.ty()).into_iter().collect();
        for a in x.args() {
            self.attributes(a.attributes());
            tys.extend(a.ty());
        }
        for t in tys {
            let segs = self.segs(&t);
            self.type_path(segs, 0);
        }
        let id = x.name()?.idents().last()?;
        let private = self.private_here(&into.private, is_private(x.access()));
        Some(Rc::new(Val {
            name: self.sym(&id),
            site: Some(self.site(id.fcs_range())),
            lib: None,
            literal: Verdict::Certain(false),
            active: None,
            private,
            local: false,
        }))
    }
    fn maybe_val_sig(&mut self, s: Option<ValSig>) {
        let Some(s) = s else { return };
        if let Some(t) = s.typar_decls() {
            self.typars(&t);
        }
        self.maybe_type(s.ty());
        for c in s.constraints() {
            self.constraint(&c);
        }
    }
    fn val_sig(&mut self, s: &ValSig, attrs: &Attrs, into: &E) -> Option<V> {
        self.maybe_val_sig(Some(s.clone()));
        self.maybe_expr(s.literal_value());
        let private = self.private_here(&into.private, is_private(s.access()));
        let (name, range, active) = match (s.active_pat_name(), s.ident()) {
            (Some(a), _) => {
                let (n, r, p) = self.active_name(&a, None)?;
                (n, r, Some(p))
            }
            (None, Some(t)) => (self.sym(&t), t.fcs_range(), None),
            (None, None) => return None,
        };
        let literal = match &attrs.unknown {
            Some(m) => Verdict::Unknown(m.clone()),
            None => Verdict::Certain(attrs.flags.literal),
        };
        Some(Rc::new(Val { name, site: Some(self.site(range)), lib: None, literal, active, private, local: false }))
    }

    // ---- the syntax of types ----------------------------------------------------------

    fn maybe_type(&mut self, t: Option<Type>) {
        if let Some(t) = t {
            self.typ(&t);
        }
    }
    fn type_path(&mut self, segs: Vec<(Sym, TextRange)>, arity: u32) -> Look<Option<E>> {
        if segs.is_empty() {
            return Lookup::Found(None);
        }
        let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
        let a = Reader::new(&self.env).type_name(&path, arity);
        let of = match &a {
            Lookup::Found(Answer { item: Item::Type(t), .. }) => Lookup::Found(Some(t.clone())),
            Lookup::Found(_) | Lookup::ProvedAbsent => Lookup::ProvedAbsent,
            Lookup::Unknown(m) => Lookup::Unknown(m.clone()),
        };
        self.note(Pos::Type, segs, Outcome::Path(a));
        of
    }
    /// Read every name in a type, and give the type that it names, if it
    /// names one (`None` for a function, a tuple and so on).
    fn typ(&mut self, t: &Type) -> Look<Option<E>> {
        match t {
            Type::LongIdent(l) => match l.long_ident() {
                Some(li) => {
                    let segs = self.segs(&li);
                    self.type_path(segs, 0)
                }
                None => Lookup::Found(None),
            },
            Type::App(a) => {
                let args = a.type_args();
                let of = match a.type_name() {
                    Some(Type::LongIdent(l)) => match l.long_ident() {
                        Some(li) => {
                            let segs = self.segs(&li);
                            self.type_path(segs, args.len() as u32)
                        }
                        None => Lookup::Found(None),
                    },
                    Some(t) => self.typ(&t),
                    None => Lookup::Found(None),
                };
                for t in args {
                    self.typ(&t);
                }
                of
            }
            Type::LongIdentApp(a) => {
                self.maybe_type(a.root());
                for t in a.type_args() {
                    self.typ(&t);
                }
                Lookup::Unknown(Mark::new(Cause::Unmodelled, "a type nested in a type with arguments"))
            }
            Type::Paren(p) => match p.inner() {
                Some(t) => self.typ(&t),
                None => Lookup::Found(None),
            },
            Type::Fun(f) => {
                self.maybe_type(f.arg());
                self.maybe_type(f.ret());
                Lookup::Found(None)
            }
            Type::Tuple(t) => {
                for s in t.segments() {
                    if let TupleSegment::Type(t) = s {
                        self.typ(&t);
                    }
                }
                Lookup::Found(None)
            }
            Type::Array(a) => {
                self.maybe_type(a.element_type());
                Lookup::Found(None)
            }
            Type::Hash(h) => {
                self.maybe_type(h.inner());
                Lookup::Found(None)
            }
            Type::AnonRecd(r) => {
                for f in r.fields() {
                    self.maybe_type(f.ty());
                }
                Lookup::Found(None)
            }
            Type::WithNull(w) => match w.inner() {
                Some(t) => self.typ(&t),
                None => Lookup::Found(None),
            },
            Type::Constrained(c) => {
                let of = c.base().map_or(Lookup::Found(None), |t| self.typ(&t));
                self.maybe_type(c.subtype());
                for c in c.constraints().iter().flat_map(|c| c.constraints().collect::<Vec<_>>()) {
                    self.constraint(&c);
                }
                of
            }
            Type::Intersection(i) => {
                for t in i.types() {
                    self.typ(&t);
                }
                Lookup::Found(None)
            }
            Type::MeasurePower(p) => {
                self.maybe_type(p.base());
                Lookup::Found(None)
            }
            Type::StaticConstExpr(e) => {
                self.maybe_expr(e.expr());
                Lookup::Found(None)
            }
            Type::StaticConstNamed(n) => {
                self.maybe_type(n.value());
                Lookup::Found(None)
            }
            Type::SignatureParameter(p) => {
                self.attributes(p.attributes());
                self.maybe_type(p.value_type());
                Lookup::Found(None)
            }
            Type::Anon(_) | Type::Var(_) | Type::StaticConst(_) | Type::StaticConstNull(_) => Lookup::Found(None),
        }
    }
    fn typars(&mut self, t: &TyparDecls) {
        for t in t.typars() {
            self.attributes(t.attributes());
            for t in t.intersection_constraints() {
                self.typ(&t);
            }
        }
        for c in t.constraint_clause().iter().flat_map(|c| c.constraints().collect::<Vec<_>>()) {
            self.constraint(&c);
        }
    }
    fn constraint(&mut self, c: &TyparConstraint) {
        self.maybe_type(c.ty());
        self.maybe_type(c.self_constraint());
        for t in c.support_types().chain(c.type_args()) {
            self.typ(&t);
        }
        self.maybe_val_sig(c.member_sig().and_then(|s| s.val_sig()));
    }
    fn measure(&mut self, m: Option<Measure>) {
        match m {
            Some(Measure::Seq(s)) => s.measures().for_each(|m| self.measure(Some(m))),
            Some(Measure::Named(n)) => {
                if let Some(p) = n.path() {
                    let segs = self.segs(&p);
                    self.type_path(segs, 0);
                }
            }
            Some(Measure::Product(p)) => {
                self.measure(p.lhs());
                self.measure(p.rhs());
            }
            Some(Measure::Divide(d)) => {
                self.measure(d.numerator());
                self.measure(d.denominator());
            }
            Some(Measure::Power(p)) => self.measure(p.base()),
            Some(Measure::Paren(p)) => self.measure(p.inner()),
            Some(Measure::One(_) | Measure::Anon(_) | Measure::Var(_)) | None => {}
        }
    }

    // ---- patterns -----------------------------------------------------------------------

    fn active_name(&self, a: &ActivePatName, params: Option<usize>) -> Option<(Sym, TextRange, ActivePattern)> {
        let range = a.name_range()?;
        let mut cases: Vec<SyntaxToken> = a.case_tokens().collect();
        let total = cases.last().is_none_or(|t| t.text() != "_");
        if !total {
            cases.pop();
        }
        let names: Vec<Sym> = cases.iter().map(|t| self.sym(t)).collect();
        let texts: Vec<Rc<str>> = names.iter().map(|n| self.ctx().syms.text(*n)).collect();
        let logical = format!("|{}|{}", texts.join("|"), if total { "" } else { "_|" });
        Some((self.ctx().syms.intern(&logical), range, ActivePattern { cases: names, total, params }))
    }
    fn bind(&mut self, bound: Vec<Bound>) {
        for b in bound {
            match b.unsure {
                None => {
                    let v = self.val(b.name, b.range, b.active);
                    self.env.add_val(&v);
                }
                Some(m) => self.env.add_unknown(&[Table::Unqualified], b.name, m),
            }
        }
    }
    /// `PushCurriedPatternsToExpr`, SyntaxTreeOps.fs:436: every parameter that
    /// is a plain name is bound first; the others are matched, in order, inside
    /// all of the lambdas.
    fn parameters(&mut self, pats: Vec<Pat>) {
        let mut flat = Vec::new();
        for p in pats {
            let mut inner = p.clone();
            while let Pat::Paren(q) = &inner {
                let Some(q) = q.inner() else { break };
                inner = q;
            }
            match inner {
                Pat::Tuple(t) if !t.is_struct() => flat.extend(t.elements()),
                _ => flat.push(p),
            }
        }
        let mut later = Vec::new();
        for p in flat {
            let mut core = p.clone();
            let mut types = Vec::new();
            loop {
                core = match &core {
                    Pat::Paren(q) => match q.inner() {
                        Some(q) => q,
                        None => break,
                    },
                    Pat::Typed(t) => match t.pat() {
                        Some(q) => {
                            types.push(t.ty());
                            q
                        }
                        None => break,
                    },
                    Pat::Attrib(a) => match a.pat() {
                        Some(q) => {
                            self.attributes(a.attributes());
                            q
                        }
                        None => break,
                    },
                    _ => break,
                };
            }
            let simple = match &core {
                Pat::Named(n) => n.active_pat_name().is_none(),
                Pat::OptionalVal(_) | Pat::Wildcard(_) => true,
                _ => false,
            };
            types.into_iter().for_each(|t| self.maybe_type(t));
            if simple {
                let bound = self.pattern(&core);
                self.bind(bound);
                continue;
            }
            // SimplePatOfPat, 330: a lone name that is no pattern, or `p as x`,
            // names the parameter too.
            let named = match &core {
                Pat::LongIdent(l) if l.args().next().is_none() && l.name_pat_pairs().is_none() && l.active_pat_name().is_none() => {
                    let segs = l.head().map(|h| self.segs(&h)).unwrap_or_default();
                    match segs.as_slice() {
                        [one] if matches!(Reader::new(&self.env).pattern(&[one.0]), Lookup::Found(Answer { item: Item::New, .. })) => Some(*one),
                        _ => None,
                    }
                }
                Pat::As(a) => match a.rhs() {
                    Some(Pat::Named(n)) => n.ident().map(|t| (self.sym(&t), t.fcs_range())),
                    _ => None,
                },
                _ => None,
            };
            if let Some((n, r)) = named {
                let v = self.val(n, r, None);
                self.env.add_val(&v);
            }
            later.push(core);
        }
        for p in later {
            let bound = self.pattern(&p);
            self.bind(bound);
        }
    }
    /// Read a pattern's names where it stands, and give those that it binds.
    fn pattern(&mut self, p: &Pat) -> Vec<Bound> {
        let mut out = Vec::new();
        self.pat(p, &mut out);
        out
    }
    fn found(&self, out: &mut Vec<Bound>, name: Sym, range: TextRange, private: bool) {
        out.push(Bound { name, range, unsure: self.unsure.clone(), active: None, private });
    }
    fn pats(&mut self, l: impl Iterator<Item = Pat>, out: &mut Vec<Bound>) {
        for p in l {
            self.pat(&p, out);
        }
    }
    fn pat(&mut self, p: &Pat, out: &mut Vec<Bound>) {
        match p {
            Pat::Named(n) => {
                if let Some((name, range, p)) = n.active_pat_name().and_then(|a| self.active_name(&a, None)) {
                    out.push(Bound { name, range, unsure: self.unsure.clone(), active: Some(p), private: false });
                } else if let Some(t) = n.ident() {
                    self.found(out, self.sym(&t), t.fcs_range(), pat_private(p));
                }
            }
            Pat::OptionalVal(n) => {
                if let Some(t) = n.ident() {
                    self.found(out, self.sym(&t), t.fcs_range(), pat_private(p));
                }
            }
            Pat::Wildcard(_) | Pat::Const(_) | Pat::Null(_) => {}
            Pat::MeasureLit(m) => self.measure(m.measure()),
            Pat::Paren(p) => self.pats(p.inner().into_iter(), out),
            Pat::Typed(t) => {
                self.pats(t.pat().into_iter(), out);
                self.maybe_type(t.ty());
            }
            Pat::Attrib(a) => {
                self.attributes(a.attributes());
                self.pats(a.pat().into_iter(), out);
            }
            Pat::Tuple(t) => self.pats(t.elements(), out),
            Pat::ArrayOrList(l) => self.pats(l.elements(), out),
            Pat::As(a) => self.pats(a.lhs().into_iter().chain(a.rhs()), out),
            Pat::ListCons(c) => self.pats(c.lhs().into_iter().chain(c.rhs()), out),
            Pat::Ands(a) => self.pats(a.operands(), out),
            Pat::Or(o) => {
                self.pats(o.lhs().into_iter(), out);
                let mut right = Vec::new();
                self.pats(o.rhs().into_iter(), &mut right);
                // One name for both sides, declared by the first.
                right.retain(|r| self.ctx().f("or-pattern: the second side binds") || !out.iter().any(|l| l.name == r.name));
                out.extend(right);
            }
            Pat::IsInst(i) => self.maybe_type(i.ty()),
            Pat::Quote(q) => self.maybe_expr(q.inner()),
            Pat::Record(r) => {
                for f in r.fields() {
                    if let Some(n) = f.name() {
                        self.label(&n);
                    }
                    self.pats(f.pat().into_iter(), out);
                }
            }
            Pat::LongIdent(l) => self.long_pat(l, out),
        }
    }
    /// `TcPatLongIdent`, CheckPatterns.fs.
    fn long_pat(&mut self, l: &LongIdentPat, out: &mut Vec<Bound>) {
        let mut args: Vec<Pat> = l.args().collect();
        let named = l.name_pat_pairs();
        if let Some(n) = &named {
            args.extend(n.pairs().filter_map(|p| p.pat()));
        }
        let bare = args.is_empty() && named.is_none();
        if let Some((name, range, p)) = l.active_pat_name().and_then(|a| self.active_name(&a, None)) {
            out.push(Bound { name, range, unsure: self.unsure.clone(), active: Some(p), private: false });
            return self.pats(args.into_iter(), out);
        }
        let Some(head) = l.head() else {
            return self.pats(args.into_iter(), out);
        };
        let segs = self.segs(&head);
        if segs.is_empty() {
            return self.pats(args.into_iter(), out);
        }
        let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
        let a = Reader::new(&self.env).pattern(&path);
        let (first, whole) = (segs[0], cover(&segs));
        // TcPatLongIdentNewDef, CheckPatterns.fs:636: `nameof X` is a constant.
        if let ([arg], Lookup::Found(Answer { item: Item::New, .. })) = (args.as_slice(), &a)
            && named.is_none()
            && self.is_nameof_at(first.0)
        {
            let of = Reader::new(&self.env).expr(&path, None);
            self.note(Pos::Expr, segs, Outcome::Path(of));
            let mut arg = arg.clone();
            while let Pat::Paren(p) = &arg {
                let Some(i) = p.inner() else { return };
                arg = i;
            }
            let segs = match &arg {
                Pat::LongIdent(l) => l.head().map(|h| self.segs(&h)),
                Pat::Named(n) => n.ident().map(|t| vec![(self.sym(&t), t.fcs_range())]),
                _ => None,
            };
            if let Some(segs) = segs.filter(|s| !s.is_empty()) {
                self.name_of_path(segs, None);
            }
            return;
        }
        self.note(Pos::Pattern, segs, Outcome::Path(a.clone()));
        match a {
            Lookup::Found(Answer { item: Item::New, .. }) if bare => self.found(out, first.0, whole, l.syntax().children_with_tokens().filter_map(|c| c.into_token()).any(|t| t.text() == "private")),
            Lookup::Found(Answer { item: Item::Active(v, _), .. }) => self.active_arguments(&v, args, out),
            Lookup::Unknown(m) => {
                // Whatever it is, its arguments may bind or be read.
                let old = self.unsure.replace(m);
                if bare && path.len() == 1 {
                    self.found(out, first.0, whole, l.syntax().children_with_tokens().filter_map(|c| c.into_token()).any(|t| t.text() == "private"));
                }
                self.pats(args.into_iter(), out);
                self.unsure = old;
            }
            _ => self.pats(args.into_iter(), out),
        }
    }
    /// `TcPatLongIdentActivePatternCase`: the arguments before the last are
    /// parameters, and so expressions; for a partial one, so is the last where
    /// the definition takes as many.
    fn active_arguments(&mut self, v: &V, args: Vec<Pat>, out: &mut Vec<Bound>) {
        let a = v.active.as_ref().expect("a case of it was found");
        if args.is_empty() || a.cases.len() != 1 {
            return self.pats(args.into_iter(), out);
        }
        let k = args.len();
        let params = if a.total {
            k - 1
        } else {
            match a.params {
                Some(p) if k <= p => k,
                Some(p) => p,
                // With one argument, whether it's a parameter isn't known.
                None => {
                    let m = Mark::new(Cause::PatternArgument, &*self.ctx().syms.text(v.name));
                    let old = self.unsure.replace(m);
                    self.pats(args.into_iter(), out);
                    self.unsure = old;
                    return;
                }
            }
        };
        if self.ctx().f("active pattern: no argument is a parameter") {
            return self.pats(args.into_iter(), out);
        }
        for p in &args[..params] {
            self.pat_as_expr(p);
        }
        self.pats(args.into_iter().skip(params), out);
    }
    /// `ConvSynPatToSynExpr`.
    fn pat_as_expr(&mut self, p: &Pat) {
        match p {
            Pat::Named(n) => {
                if let Some(t) = n.ident() {
                    self.path_expr(vec![(self.sym(&t), t.fcs_range())], None);
                }
            }
            Pat::LongIdent(l) => {
                if let Some(h) = l.head().filter(|_| l.active_pat_name().is_none()) {
                    let segs = self.segs(&h);
                    self.path_expr(segs, None);
                }
                for a in l.args() {
                    self.pat_as_expr(&a);
                }
            }
            Pat::Paren(p) => p.inner().iter().for_each(|p| self.pat_as_expr(p)),
            Pat::Tuple(t) => t.elements().for_each(|p| self.pat_as_expr(&p)),
            Pat::ArrayOrList(t) => t.elements().for_each(|p| self.pat_as_expr(&p)),
            Pat::Typed(t) => {
                t.pat().iter().for_each(|p| self.pat_as_expr(p));
                self.maybe_type(t.ty());
            }
            Pat::Quote(q) => self.maybe_expr(q.inner()),
            _ => {}
        }
    }

    // ---- bindings ------------------------------------------------------------------------

    fn add(&mut self, v: Result<V, (Sym, Mark)>) {
        match v {
            Ok(v) => self.env.add_val(&v),
            Err((n, m)) => self.env.add_unknown(&[Table::Unqualified], n, m),
        }
    }
    /// Whether a pattern is one name, and that name new.
    fn is_new(&self, l: &LongIdentPat) -> bool {
        let ids: Vec<Sym> = l.head().into_iter().flat_map(|h| h.idents().map(|t| self.sym(&t)).collect::<Vec<_>>()).collect();
        l.args().next().is_none() && ids.len() == 1 && matches!(Reader::new(&self.env).pattern(&ids), Lookup::Found(Answer { item: Item::New, .. }))
    }
    /// The value that a binding whose head is one name declares. `module`: the
    /// containers outside which it can't be seen, for one of a module.
    fn head_val(&mut self, b: &Binding, literal: bool, module: Option<&Private>) -> Option<V> {
        let mut pat = b.pat()?;
        loop {
            pat = match &pat {
                Pat::Typed(t) => t.pat()?,
                // `let (x) = ...` is `let x = ...`.
                Pat::Paren(p) if matches!(p.inner(), Some(Pat::Named(_))) || matches!(p.inner(), Some(Pat::LongIdent(l)) if self.is_new(&l)) || matches!(p.inner(), Some(Pat::Typed(t)) if matches!(t.pat(), Some(Pat::Named(_)))) => p.inner()?,
                _ => break,
            };
        }
        let private = match module {
            Some(p) => {
                // The keyword is the binding's, or stands before its name.
                let here = is_private(b.access()) || pat_private(&pat);
                self.private_here(p, here)
            }
            None => self.ctx().public(),
        };
        let count = |args: usize| {
            // A body that is itself a function takes more than are written.
            // F# counts by type (CheckExpressions.fs:5410): the count of
            // those written is right where the body is plainly no function.
            args.checked_sub(1).filter(|_| b.expr().is_some_and(|e| no_function(&e)))
        };
        let (name, range, active) = match &pat {
            Pat::Named(n) => match (n.active_pat_name(), n.ident()) {
                (Some(a), _) => {
                    let (n, r, p) = self.active_name(&a, None)?;
                    (n, r, Some(p))
                }
                (None, Some(t)) => (self.sym(&t), t.fcs_range(), None),
                (None, None) => return None,
            },
            Pat::LongIdent(l) => match l.active_pat_name() {
                Some(a) => {
                    let (n, r, p) = self.active_name(&a, count(l.args().count()))?;
                    (n, r, Some(p))
                }
                None => {
                    let ids: Vec<SyntaxToken> = l.head()?.idents().collect();
                    let [t] = ids.as_slice() else { return None };
                    (self.sym(t), t.fcs_range(), None)
                }
            },
            _ => return None,
        };
        Some(Rc::new(Val {
            name,
            site: Some(self.site(range)),
            lib: None,
            literal: Verdict::Certain(literal),
            active,
            private,
            local: module.is_none(),
        }))
    }
    /// What a binding reads: its parameters, annotation and body.
    fn binding_body(&mut self, b: &Binding) {
        let scope = self.env.scope();
        let mut pat = b.pat();
        loop {
            pat = match &pat {
                Some(Pat::Typed(t)) => {
                    self.maybe_type(t.ty());
                    t.pat()
                }
                Some(Pat::Paren(p)) => p.inner(),
                _ => break,
            };
        }
        if let Some(a) = pat.as_ref().and_then(|p| if let Pat::Named(n) = p { n.active_pat_name() } else { None }) {
            for t in a.case_tokens().filter(|t| t.text() != "_") {
                self.env.add_active_result(self.ctx().syms.intern(&id_text(&t)));
            }
        }
        if let Some(Pat::LongIdent(l)) = &pat {
            if let Some(a) = l.active_pat_name() {
                for t in a.case_tokens().filter(|t| t.text() != "_") {
                    self.env.add_active_result(self.ctx().syms.intern(&id_text(&t)));
                }
            }
            if let Some(t) = l.typar_decls() {
                self.typars(&t);
            }
            self.parameters(l.args().collect());
        }
        self.maybe_type(b.return_type());
        self.maybe_expr(b.expr());
        self.env.leave(scope);
    }
    /// Check the bindings of one `let`, and give what they declare; `Err` for
    /// a name that may or may not be declared.
    fn let_bindings(&mut self, bindings: Vec<Binding>, is_rec: bool, module: Option<&Private>, lead: Attrs) -> Vec<Result<V, (Sym, Mark)>> {
        let mut out: Vec<Result<V, (Sym, Mark)>> = Vec::new();
        let mut heads = Vec::new();
        for (i, b) in bindings.iter().enumerate() {
            let mut attrs = self.attributes(b.attributes());
            if i == 0 {
                attrs.flags.literal |= lead.flags.literal;
                attrs.unknown = attrs.unknown.or(lead.unknown.clone());
            }
            let v = self.head_val(b, attrs.flags.literal, module).map(|v| match &attrs.unknown {
                Some(m) => Rc::new(Val {
                    name: v.name,
                    site: v.site,
                    lib: None,
                    literal: Verdict::Unknown(m.clone()),
                    active: v.active.clone(),
                    private: v.private.clone(),
                    local: v.local,
                }),
                None => v,
            });
            heads.push(v);
        }
        let scope = self.env.scope();
        if is_rec != self.ctx().f("let: `rec` is taken the other way") {
            for v in heads.iter().rev().flatten() {
                self.env.add_val(v);
            }
        }
        for (b, head) in bindings.iter().zip(&heads) {
            match head {
                Some(v) => {
                    self.binding_body(b);
                    out.push(Ok(v.clone()));
                }
                None => {
                    let outer = is_private(b.access());
                    self.maybe_type(b.return_type());
                    let bound = b.pat().map(|p| self.pattern(&p)).unwrap_or_default();
                    self.maybe_expr(b.expr());
                    for x in bound {
                        out.push(match x.unsure {
                            Some(m) => Err((x.name, m)),
                            None => Ok(Rc::new(Val {
                                name: x.name,
                                site: Some(self.site(x.range)),
                                lib: None,
                                literal: Verdict::Certain(false),
                                active: None,
                                private: module.map(|p| self.private_here(p, outer || x.private)).unwrap_or(self.ctx().public()),
                                local: module.is_none(),
                            })),
                        });
                    }
                }
            }
        }
        self.env.leave(scope);
        out
    }

    // ---- expressions ----------------------------------------------------------------------

    fn maybe_expr(&mut self, e: Option<Expr>) {
        if let Some(e) = e {
            self.expr(&e);
        }
    }
    /// Read a path in an expression; what it applies, if it's applied.
    fn path_expr(&mut self, segs: Vec<(Sym, TextRange)>, targs: Option<u32>) -> Callee {
        if segs.is_empty() || &*self.ctx().syms.text(segs[0].0) == "base" {
            return Callee::Method;
        }
        let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
        let a = if path.len() == 1 && self.computation > 0 && !self.ctx().f("computation: no custom operations") && self.custom_operations.contains(&path[0]) {
            Lookup::Unknown(Mark::new(Cause::Inference, "a custom operation, or the name"))
        } else if self.query.iter().any(|q| q.contains(&path[0])) {
            Lookup::Unknown(Mark::new(Cause::Inference, "a variable of a query, or the name"))
        } else {
            Reader::new(&self.env).expr(&path, targs)
        };
        let callee = match &a {
            Lookup::Found(Answer { item: Item::Val(_) | Item::ActiveResult, used, .. }) if *used == path.len() => Callee::Function,
            _ => Callee::Method,
        };
        self.note(Pos::Expr, segs, Outcome::Path(a));
        callee
    }
    /// What `join y in ys on ...` and `... into g` bind
    /// (CheckComputationExpressions.fs:686), and the words themselves.
    fn query_names(&self, c: &SyntaxNode) -> HashSet<Sym> {
        let mut out = HashSet::default();
        for j in c.descendants().filter_map(JoinInExpr::cast) {
            let words = j.lhs().map(|l| l.syntax().descendants_with_tokens().filter_map(|t| t.into_token()).collect::<Vec<_>>()).unwrap_or_default();
            out.extend(words.iter().filter(|t| t.text().starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '`')).skip(1).map(|t| self.sym(t)));
            out.insert(self.ctx().syms.intern("on"));
        }
        let words: Vec<SyntaxToken> = c.descendants_with_tokens().filter_map(|t| t.into_token()).filter(|t| !t.text().trim().is_empty()).collect();
        for w in words.windows(2) {
            if w[0].text() == "into" {
                out.insert(self.sym(&w[0]));
                out.insert(self.sym(&w[1]));
            }
        }
        out
    }
    fn label(&mut self, li: &LongIdent) {
        let segs = self.segs(li);
        let Some(last) = segs.last().copied() else { return };
        let ctx = self.ctx();
        let r = Reader::new(&self.env);
        let a = if segs.len() == 1 {
            match r.label(last.0) {
                Lookup::Found(_) => Lookup::Unknown(Mark::new(Cause::Inference, "a label of one record")),
                Lookup::ProvedAbsent => Lookup::Unknown(Mark::new(Cause::Inference, "a label of no record")),
                Lookup::Unknown(m) => Lookup::Unknown(m),
            }
        } else {
            let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
            r.label_path(&path)
        };
        self.note(Pos::Label, segs, Outcome::Path(a));
    }
    /// The arguments of a call. In a method's, `x = e` names a parameter.
    fn arguments(&mut self, a: &Expr, callee: Callee) {
        if callee == Callee::Function {
            return self.expr(a);
        }
        let one = |w: &mut Self, e: &Expr| {
            // `x = e` is `(x =) e`.
            if let Expr::App(app) = e
                && !app.is_infix()
                && let Some(Expr::App(eq)) = app.func()
                && eq.is_infix()
                && is_equals(eq.func())
                && let Some(Expr::Ident(_) | Expr::LongIdent(_)) = eq.arg()
                && !matches!(eq.arg(), Some(Expr::LongIdent(l)) if l.long_ident().is_some_and(|l| l.idents().count() > 1))
            {
                if !w.ctx().f("named argument: read as a value") {
                    return w.maybe_expr(app.arg());
                }
            }
            w.expr(e);
        };
        match a {
            Expr::Paren(p) => match p.inner() {
                Some(Expr::Tuple(t)) if !t.is_struct() => t.elements().for_each(|e| one(self, &e)),
                Some(e) => one(self, &e),
                None => {}
            },
            e => self.expr(e),
        }
    }
    /// The names that patterns bind in the computation expressions around.
    fn bound_in_computation(&self, c: &SyntaxNode) -> HashSet<Sym> {
        let mut out = HashSet::default();
        for p in c.descendants().filter_map(Pat::cast) {
            match p {
                Pat::Named(n) => out.extend(n.ident().map(|t| self.sym(&t))),
                Pat::LongIdent(l) if l.args().next().is_none() => out.extend(l.head().and_then(|h| h.idents().last()).map(|t| self.sym(&t))),
                _ => {}
            }
        }
        out
    }
    fn app(&mut self, e: &AppExpr) -> Callee {
        // CheckComputationExpressions.fs:2545: the argument of a custom
        // operation that is no projection doesn't see the variables, and
        // which are projections the builder's method says.
        if self.computation > 0 && !e.is_infix() {
            let mut head = Expr::App(e.clone());
            while let Expr::App(a) = &head {
                let Some(f) = a.func() else { break };
                head = f;
            }
            if let Expr::Ident(i) = &head
                && let Some(t) = i.ident()
                && self.custom_operations.contains(&self.sym(&t))
                && let Some(names) = self.variables.last().cloned()
            {
                let (n, was) = (self.query.len(), self.variables.len());
                self.query.push(names);
                self.variables.push(HashSet::default());
                let callee = self.app_plain(e);
                self.query.truncate(n);
                self.variables.truncate(was);
                return callee;
            }
        }
        self.app_plain(e)
    }
    fn app_plain(&mut self, e: &AppExpr) -> Callee {
        let func = e.func();
        if let Some(Expr::Ident(_) | Expr::LongIdent(_)) = &func
            && !self.ctx().f("nameof: its argument is an expression")
            && self.is_nameof(func.as_ref())
        {
            self.maybe_expr(func);
            if let Some(a) = e.arg() {
                self.name_of(&a);
            }
            return Callee::Function;
        }
        let callee = match &func {
            Some(f) => self.spine(f),
            None => Callee::Method,
        };
        if let Some(a) = e.arg() {
            self.arguments(&a, if e.is_infix() { Callee::Function } else { callee });
        }
        if e.is_infix() { Callee::Function } else { callee }
    }
    fn spine(&mut self, f: &Expr) -> Callee {
        match f {
            Expr::App(a) => self.app(a),
            Expr::Ident(i) => match i.ident() {
                Some(t) => self.path_expr(vec![(self.sym(&t), t.fcs_range())], None),
                None => Callee::Method,
            },
            Expr::LongIdent(l) => match l.long_ident() {
                Some(li) if li.active_pat_names().next().is_none() => {
                    let segs = self.segs(&li);
                    self.path_expr(segs, None)
                }
                _ => Callee::Function,
            },
            Expr::TypeApp(t) => {
                let args = t.type_args();
                let n = Some(args.len() as u32);
                let callee = match t.expr() {
                    Some(Expr::Ident(i)) => match i.ident() {
                        Some(t) => self.path_expr(vec![(self.sym(&t), t.fcs_range())], n),
                        None => Callee::Method,
                    },
                    Some(Expr::LongIdent(l)) => match l.long_ident() {
                        Some(li) if li.active_pat_names().next().is_none() => {
                            let segs = self.segs(&li);
                            self.path_expr(segs, n)
                        }
                        _ => Callee::Function,
                    },
                    Some(e) => self.spine(&e),
                    None => Callee::Method,
                };
                for t in args {
                    self.typ(&t);
                }
                callee
            }
            Expr::DotGet(_) => {
                self.expr(f);
                Callee::Method
            }
            f => {
                self.expr(f);
                Callee::Function
            }
        }
    }
    fn is_nameof(&self, f: Option<&Expr>) -> bool {
        let name = match f {
            Some(Expr::Ident(i)) => i.ident(),
            Some(Expr::LongIdent(l)) => l.long_ident().and_then(|l| l.idents().next()),
            _ => None,
        };
        name.is_some_and(|t| t.text() == "nameof" && self.is_nameof_at(self.sym(&t)))
    }
    fn is_nameof_at(&self, n: Sym) -> bool {
        &*self.ctx().syms.text(n) == "nameof" && matches!(self.env.scan(Table::Unqualified, n).next(), Lookup::Found(Entry::Val(v)) if v.lib.is_some())
    }
    /// `TcNameOfExpr`, CheckExpressions.fs:8877: as an expression (but not a
    /// type's constructor), then as a type, then as a module.
    fn name_of(&mut self, e: &Expr) {
        let mut e = e.clone();
        while let Expr::Paren(p) = &e {
            let Some(i) = p.inner() else { return };
            e = i;
        }
        let (li, targs) = match &e {
            Expr::Ident(i) => (i.ident().map(|t| vec![(self.sym(&t), t.fcs_range())]), None),
            Expr::LongIdent(l) => (l.long_ident().map(|l| self.segs(&l)), None),
            Expr::TypeApp(t) => match t.expr() {
                Some(Expr::Ident(i)) => (i.ident().map(|t| vec![(self.sym(&t), t.fcs_range())]), Some(t.type_args().len())),
                Some(Expr::LongIdent(l)) => (l.long_ident().map(|l| self.segs(&l)), Some(t.type_args().len())),
                _ => (None, None),
            },
            _ => (None, None),
        };
        let Some(segs) = li.filter(|s| !s.is_empty()) else { return self.expr(&e) };
        self.name_of_path(segs, targs);
    }
    fn name_of_path(&mut self, segs: Vec<(Sym, TextRange)>, targs: Option<usize>) {
        let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
        let r = Reader::new(&self.env);
        let a = r.expr(&path, targs.map(|n| n as u32));
        let is_type = matches!(&a, Lookup::Found(Answer { item: Item::Ctor(_) | Item::Type(_), .. }) | Lookup::ProvedAbsent);
        if !is_type {
            return self.note(Pos::Expr, segs, Outcome::Path(a));
        }
        let t = r.type_name(&path, targs.unwrap_or(0) as u32);
        if !matches!(t, Lookup::ProvedAbsent) {
            return self.note(Pos::Type, segs, Outcome::Path(t));
        }
        let (found, more) = r.modules_at(&path);
        self.note(Pos::ModuleAbbrev, segs, Outcome::Modules(found, more));
    }

    fn clause(&mut self, c: &MatchClause) {
        let scope = self.env.scope();
        let bound = c.pat().map(|p| self.pattern(&p)).unwrap_or_default();
        self.bind(bound);
        self.maybe_expr(c.guard());
        self.maybe_expr(c.result());
        self.env.leave(scope);
    }
    fn record(&mut self, items: impl Iterator<Item = RecordExprItem>, anonymous: bool, copy: bool) {
        for i in items {
            match i {
                RecordExprItem::Field(f) => {
                    if let Some(n) = f.field_name()
                        && !anonymous
                    {
                        // `{ r with A.B = 1 }` may be a field of a field, and
                        // the type of `r` says (ResolveNestedField, 4311).
                        if copy && n.idents().count() > 1 {
                            let segs = self.segs(&n);
                            self.note(Pos::Label, segs, Outcome::Path(Lookup::Unknown(Mark::new(Cause::Inference, "a field of a field"))));
                        } else {
                            self.label(&n);
                        }
                    }
                    self.maybe_expr(f.value());
                }
                RecordExprItem::Spread(s) => self.maybe_expr(s.expr()),
            }
        }
    }
    /// `_.M(arg)`: the names are members of the argument's type.
    fn dot_lambda(&mut self, e: &Expr) {
        match e {
            Expr::App(a) => {
                a.func().iter().for_each(|f| self.dot_lambda(f));
                a.arg().iter().for_each(|a| self.arguments(a, Callee::Method));
            }
            Expr::DotGet(d) => d.expr().iter().for_each(|e| self.dot_lambda(e)),
            Expr::DotIndexedGet(d) => {
                d.object().iter().for_each(|e| self.dot_lambda(e));
                self.maybe_expr(d.index());
            }
            Expr::TypeApp(t) => {
                t.expr().iter().for_each(|e| self.dot_lambda(e));
                for t in t.type_args() {
                    self.typ(&t);
                }
            }
            _ => {}
        }
    }

    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Const(_) | Expr::Null(_) | Expr::Typar(_) => {}
            Expr::MeasureLit(m) => self.measure(m.measure()),
            Expr::Ident(_) | Expr::LongIdent(_) | Expr::TypeApp(_) | Expr::App(_) => {
                self.spine(e);
            }
            Expr::Paren(p) => self.maybe_expr(p.inner()),
            Expr::Tuple(t) => t.elements().for_each(|e| self.expr(&e)),
            Expr::DotGet(d) => {
                if let Some(Expr::TypeApp(t)) = d.expr() {
                    let args = t.type_args();
                    let segs = match t.expr() {
                        Some(Expr::Ident(i)) => i.ident().map(|t| vec![(self.sym(&t), t.fcs_range())]),
                        Some(Expr::LongIdent(l)) => l.long_ident().filter(|li| li.active_pat_names().next().is_none()).map(|li| self.segs(&li)),
                        _ => None,
                    };
                    if let Some(segs) = segs.filter(|s| !s.is_empty()) {
                        let path: Vec<Sym> = segs.iter().map(|s| s.0).collect();
                        let a = Reader::type_ref(&self.env, &path, args.len() as u32);
                        self.note(Pos::Expr, segs, Outcome::Path(a));
                        for t in args {
                            self.typ(&t);
                        }
                        return;
                    }
                }
                self.maybe_expr(d.expr());
            }
            Expr::Dynamic(d) => {
                self.maybe_expr(d.lhs());
                if let Some(a @ Expr::Paren(_)) = d.arg() {
                    self.expr(&a);
                }
            }
            Expr::DotLambda(d) => d.expr().iter().for_each(|e| self.dot_lambda(e)),
            Expr::DotIndexedGet(d) => {
                self.maybe_expr(d.object());
                self.maybe_expr(d.index());
            }
            Expr::IndexRange(r) => {
                self.maybe_expr(r.lower());
                self.maybe_expr(r.upper());
            }
            Expr::IndexFromEnd(r) => self.maybe_expr(r.expr()),
            Expr::AddressOf(a) => self.maybe_expr(a.expr()),
            Expr::New(n) => {
                self.maybe_type(n.target_type());
                n.arg().iter().for_each(|a| self.arguments(a, Callee::Method));
            }
            Expr::ObjExpr(o) => {
                self.maybe_type(o.obj_type());
                o.arg().iter().for_each(|a| self.arguments(a, Callee::Method));
                for m in o.members().chain(o.extra_impls()) {
                    self.member(&m);
                }
                for b in o.bindings() {
                    self.binding_body(&b);
                }
            }
            Expr::InferredUpcast(x) => self.maybe_expr(x.expr()),
            Expr::InferredDowncast(x) => self.maybe_expr(x.expr()),
            Expr::Lazy(x) => self.maybe_expr(x.expr()),
            Expr::Assert(x) => self.maybe_expr(x.expr()),
            Expr::Fixed(x) => self.maybe_expr(x.expr()),
            Expr::Assign(a) => {
                self.maybe_expr(a.target());
                self.maybe_expr(a.value());
            }
            Expr::Typed(t) => {
                self.maybe_expr(t.expr());
                self.maybe_type(t.ty());
            }
            Expr::TypeTest(t) => {
                self.maybe_expr(t.expr());
                self.maybe_type(t.ty());
            }
            Expr::Upcast(t) => {
                self.maybe_expr(t.expr());
                self.maybe_type(t.ty());
            }
            Expr::Downcast(t) => {
                self.maybe_expr(t.expr());
                self.maybe_type(t.ty());
            }
            Expr::Cons(c) => {
                self.maybe_expr(c.lhs());
                self.maybe_expr(c.rhs());
            }
            Expr::JoinIn(c) => {
                self.maybe_expr(c.lhs());
                self.maybe_expr(c.rhs());
            }
            Expr::IfThenElse(i) => {
                self.maybe_expr(i.condition());
                self.maybe_expr(i.then_branch());
                self.maybe_expr(i.else_branch());
            }
            Expr::Sequential(s) => s.statements().for_each(|e| self.expr(&e)),
            Expr::InterpString(s) => {
                for p in s.parts() {
                    if let InterpStringPart::Fill { expr, .. } = p {
                        self.expr(&expr);
                    }
                }
            }
            Expr::Fun(f) => {
                let scope = self.env.scope();
                self.parameters(f.args().collect());
                self.maybe_expr(f.body());
                self.env.leave(scope);
            }
            Expr::Quote(q) => self.maybe_expr(q.inner()),
            Expr::InlineIl(i) => {
                i.args().for_each(|e| self.expr(&e));
                for t in i.types() {
                    self.typ(&t);
                }
            }
            Expr::DotMissing(d) => self.maybe_expr(d.receiver()),
            Expr::LibraryOnlyFieldGet(d) => self.maybe_expr(d.object()),
            Expr::StaticOptimization(s) => self.maybe_expr(s.main_expr()),
            Expr::TraitCall(t) => {
                for t in t.support_types() {
                    self.typ(&t);
                }
                self.maybe_val_sig(t.member_sig().and_then(|s| s.val_sig()));
                self.maybe_expr(t.arg());
            }
            Expr::Computation(c) => {
                self.computation += 1;
                let names = self.query_names(c.syntax());
                self.query.push(names);
                self.variables.push(self.bound_in_computation(c.syntax()));
                self.maybe_expr(c.inner());
                self.variables.pop();
                self.query.pop();
                self.computation -= 1;
            }
            Expr::Record(r) => {
                if let Some(i) = r.inherit() {
                    self.maybe_type(i.base_type());
                    i.args().iter().for_each(|a| self.arguments(a, Callee::Method));
                }
                self.maybe_expr(r.copy_source());
                self.record(r.items(), false, r.copy_source().is_some());
            }
            Expr::AnonRecd(r) => {
                self.maybe_expr(r.copy_source());
                self.record(r.items(), true, false);
            }
            Expr::ArrayOrList(l) => self.maybe_expr(l.inner()),
            Expr::Yield(y) => self.maybe_expr(y.inner()),
            Expr::DoBang(d) => self.maybe_expr(d.inner()),
            Expr::Do(d) => self.maybe_expr(d.inner()),
            Expr::LetOrUse(l) if l.is_bang() => {
                let mut bound = Vec::new();
                for b in l.bindings() {
                    self.maybe_expr(b.expr());
                    self.maybe_type(b.return_type());
                    if let Some(p) = b.pat() {
                        bound.extend(self.pattern(&p));
                    }
                }
                let scope = self.env.scope();
                self.bind(bound);
                self.maybe_expr(l.body());
                self.env.leave(scope);
            }
            Expr::LetOrUse(l) => {
                let vals = self.let_bindings(l.bindings().collect(), l.is_rec(), None, Attrs { flags: Flags::default(), unknown: None });
                let scope = self.env.scope();
                for v in vals {
                    self.add(v);
                }
                self.maybe_expr(l.body());
                self.env.leave(scope);
            }
            Expr::MatchLambda(m) => m.clauses().for_each(|c| self.clause(&c)),
            Expr::Match(m) => {
                self.maybe_expr(m.scrutinee());
                m.clauses().for_each(|c| self.clause(&c));
            }
            Expr::MatchBang(m) => {
                self.maybe_expr(m.scrutinee());
                m.clauses().for_each(|c| self.clause(&c));
            }
            Expr::While(w) => {
                self.maybe_expr(w.cond());
                self.maybe_expr(w.body());
            }
            Expr::WhileBang(w) => {
                self.maybe_expr(w.cond());
                self.maybe_expr(w.body());
            }
            Expr::ForEach(f) => {
                self.maybe_expr(f.enum_expr());
                let scope = self.env.scope();
                let bound = f.pat().map(|p| self.pattern(&p)).unwrap_or_default();
                self.bind(bound);
                self.maybe_expr(f.body());
                self.env.leave(scope);
            }
            Expr::For(f) => {
                self.maybe_expr(f.from_expr());
                self.maybe_expr(f.to_expr());
                let scope = self.env.scope();
                if let Some(t) = f.ident() {
                    self.local(&t);
                }
                self.maybe_expr(f.body());
                self.env.leave(scope);
            }
            Expr::Try(t) => {
                self.maybe_expr(t.try_expr());
                t.with_clauses().for_each(|c| self.clause(&c));
                self.maybe_expr(t.finally_expr());
            }
        }
    }
}

/// Whether it's checked among what instances see: a secondary constructor
/// isn't (CheckDeclarations.fs:1485).
fn instance_member(m: &MemberDefn) -> bool {
    match m {
        MemberDefn::Member(m) => !m.is_static() && m.binding().and_then(|b| b.pat()).is_none_or(|p| !matches!(&p, Pat::LongIdent(l) if l.head().and_then(|h| h.idents().last()).is_some_and(|t| t.text() == "new"))),
        MemberDefn::GetSetMember(m) => !m.is_static(),
        MemberDefn::AutoProperty(p) => !p.is_static(),
        _ => true,
    }
}
/// Whether `private` is written on it; a property's two accessors must both
/// have it (AccessibilityLogic.fs:413).
fn member_private(m: &MemberDefn) -> bool {
    match m {
        MemberDefn::Member(m) => m.binding().is_some_and(|b| is_private(b.access()) || b.pat().is_some_and(|p| pat_private(&p))),
        MemberDefn::GetSetMember(m) => {
            let l: Vec<_> = [m.getter(), m.setter()].into_iter().flatten().collect();
            is_private(m.access()) || !l.is_empty() && l.iter().all(|a| is_private(a.access()))
        }
        MemberDefn::AutoProperty(p) => is_private(p.access()),
        MemberDefn::ValField(f) => is_private(f.access()),
        MemberDefn::AbstractSlot(s) => s.val_sig().is_some_and(|s| is_private(s.access())),
        MemberDefn::MemberSig(s) => is_private(s.access()) || s.val_sig().is_some_and(|s| is_private(s.access())),
        MemberDefn::LetBindings(_) | MemberDefn::Do(_) | MemberDefn::Inherit(_) | MemberDefn::Interface(_) => false,
    }
}
/// Whether an expression is plainly no function: the value of one of its ends
/// is an option, a constant or a comparison, and all of them have one type.
fn no_function(e: &Expr) -> bool {
    let of = |e: Option<Expr>| e.is_some_and(|e| no_function(&e));
    match e {
        Expr::Const(_) | Expr::Tuple(_) | Expr::InterpString(_) | Expr::Record(_) | Expr::AnonRecd(_) | Expr::ArrayOrList(_) => true,
        Expr::Paren(p) => of(p.inner()),
        Expr::IfThenElse(i) => i.else_branch().is_none() || of(i.then_branch()) || of(i.else_branch()),
        Expr::Match(m) => m.clauses().any(|c| of(c.result())),
        Expr::Sequential(s) => of(s.statements().last()),
        Expr::LetOrUse(l) => of(l.body()),
        Expr::Try(t) => of(t.try_expr()) || t.with_clauses().any(|c| of(c.result())),
        Expr::Ident(i) => i.ident().is_some_and(|t| matches!(t.text(), "None" | "ValueNone")),
        Expr::App(a) => match a.func() {
            // `Some x`; `a < b` is `((<) a) b`.
            Some(Expr::Ident(i)) => i.ident().is_some_and(|t| matches!(t.text(), "Some" | "ValueSome" | "not")),
            Some(Expr::App(f)) if f.is_infix() => match f.func() {
                Some(Expr::Ident(i)) => i.ident().is_some_and(|t| matches!(t.text(), "=" | "<>" | "<" | ">" | "<=" | ">=" | "&&" | "||")),
                Some(Expr::LongIdent(l)) => l.long_ident().and_then(|l| l.idents().next()).is_some_and(|t| matches!(t.text(), "=" | "<>" | "<" | ">" | "<=" | ">=" | "&&" | "||")),
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}
/// The name of a member, for an operation that is called by it.
pub fn member_text(m: &MemberDefn) -> Option<String> {
    let t = match m {
        MemberDefn::Member(m) => match m.binding()?.pat()? {
            Pat::Named(p) => p.ident()?,
            Pat::LongIdent(p) => p.head()?.idents().last()?,
            _ => return None,
        },
        MemberDefn::AbstractSlot(s) => s.val_sig()?.ident()?,
        MemberDefn::MemberSig(s) => s.val_sig()?.ident()?,
        _ => return None,
    };
    Some(id_text(&t).into_owned())
}
fn is_equals(e: Option<Expr>) -> bool {
    match e {
        Some(Expr::Ident(i)) => i.ident().is_some_and(|t| t.text() == "="),
        Some(Expr::LongIdent(l)) => l.long_ident().and_then(|l| l.idents().next()).is_some_and(|t| t.text() == "="),
        _ => false,
    }
}
fn nested(m: &NestedModuleDecl) -> Vec<Decl> {
    let sig = m.syntax().ancestors().any(|a| SigFile::cast(a).is_some());
    if sig { m.sig_decls().map(Decl::Sig).collect() } else { m.decls().map(Decl::Impl).collect() }
}
fn span(n: &SyntaxNode) -> (u32, u32) {
    let r = n.text_range();
    (r.start().into(), r.end().into())
}
fn pat_private(p: &Pat) -> bool {
    // In `(private a, b)` it stands before the pattern, beside it.
    let before = p.syntax().prev_sibling_or_token().and_then(|c| c.into_token()).is_some_and(|t| t.text() == "private");
    before || p.syntax().children_with_tokens().filter_map(|c| c.into_token()).any(|t| t.text() == "private")
}
