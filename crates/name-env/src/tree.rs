//! What each file and each library declares, as trees, with marks where
//! something may be declared that is not known. F#'s `Entity` and
//! `ModuleOrNamespaceType`. Line numbers are of dotnet/fsharp at 142fe4e
//! (the revision `flake.nix` pins).
//!
//! The one way to read a container is through the methods at the foot of this
//! file, and each returns a [`Lookup`]: there is no accessor that gives an
//! `Option` or a list, so a mark cannot be passed without being seen.

use borzoi_assembly::{SpikeFact, AbbreviationTarget, Access, Augmentation, EntityKind, Member, UnionCases};
use borzoi_sema::{AssemblyEnv, EntityHandle, MemberIndex, StaticLookup, UnionCaseIndex};
use borzoi_verdict::{Lookup, Verdict};
use borzoi_sema::hash::{HashMap, HashSet};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Sym(pub u32);

#[derive(Default)]
pub struct Syms {
    ids: RefCell<HashMap<Rc<str>, Sym>>,
    texts: RefCell<Vec<Rc<str>>>,
}
impl Syms {
    pub fn intern(&self, s: &str) -> Sym {
        if let Some(&id) = self.ids.borrow().get(s) {
            return id;
        }
        let text: Rc<str> = s.into();
        let mut texts = self.texts.borrow_mut();
        let id = Sym(texts.len() as u32);
        texts.push(text.clone());
        self.ids.borrow_mut().insert(text, id);
        id
    }
    pub fn text(&self, s: Sym) -> Rc<str> {
        self.texts.borrow()[s.0 as usize].clone()
    }
}

/// Why something may be there that is not known.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Cause {
    /// A reference could not be read.
    UnreadReference,
    /// A reference carries a type provider.
    TypeProvider,
    /// The reader dropped a type of this namespace.
    DroppedType,
    /// An F# library's signature data could not be (wholly) read.
    UnreadSignature,
    /// The reader knows a union, but not its cases.
    UnknownCases,
    /// The reader dropped a member of this module, or cannot say what it is.
    UnknownMember,
    /// An abbreviation whose target cannot be followed.
    Abbreviation,
    /// A library's type may be hidden by its signature.
    HiddenRepresentation,
    /// A friend's internal declarations.
    Friend,
    /// A type's base cannot be followed.
    UnknownBase,
    /// An extension member of the name is in scope.
    Extension,
    /// An argument of a pattern may be a parameter, or a new name.
    PatternArgument,
    /// Which overload, record or custom operation: type inference decides.
    Inference,
    /// The syntax is damaged, or a form that the spike doesn't model.
    Unmodelled,
}
#[derive(Clone, Debug)]
pub struct Mark {
    pub cause: Cause,
    pub detail: Rc<str>,
}
impl Mark {
    pub fn new(cause: Cause, detail: impl Into<Rc<str>>) -> Mark {
        Mark { cause, detail: detail.into() }
    }
}
pub type Look<T> = Lookup<T, Mark>;
/// The value found, or `None` where it's proved absent; leaves the function
/// with the mark otherwise. The `?` of [`Look`].
#[macro_export]
macro_rules! known {
    ($e:expr) => {
        match $e {
            borzoi_verdict::Lookup::Found(v) => Some(v),
            borzoi_verdict::Lookup::ProvedAbsent => None,
            borzoi_verdict::Lookup::Unknown(m) => return borzoi_verdict::Lookup::Unknown(m),
        }
    };
}
/// The same for a [`Verdict`].
#[macro_export]
macro_rules! certain {
    ($e:expr) => {
        match $e {
            borzoi_verdict::Verdict::Certain(v) => v,
            borzoi_verdict::Verdict::Unknown(m) => return borzoi_verdict::Lookup::Unknown(m),
        }
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Ns,
    Module,
    Class,
    Struct,
    Interface,
    Enum,
    Delegate,
    Union { is_struct: bool },
    Record { is_struct: bool },
    Abbrev,
    Measure,
    /// A signature's `type X`, or a type whose representation is inline IL.
    Opaque,
    Exn,
}
impl Kind {
    pub fn container(self) -> bool {
        matches!(self, Kind::Ns | Kind::Module)
    }
}

/// Where a declaration stands in the project: file, and its name's range.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Site {
    pub file: u32,
    pub start: u32,
    pub end: u32,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    Here(Site),
    Lib(EntityHandle),
    /// A type of FSharp.Core that our reader doesn't have ([`CORE`]).
    Core(&'static str),
    /// A type that a library's signature lists and our reader doesn't give, by
    /// its place in [`Ctx::missing`].
    Missing(u32),
}

/// The types of `Microsoft.FSharp.Core` that the reader doesn't give: those of
/// inline IL, and the numbers with a unit of measure (prim-types.fsi). Their
/// number of type parameters is beside them.
const CORE: &[(&str, u32)] = &[
    ("byref", 1), ("byref", 2), ("nativeptr", 1), ("voidptr", 0), ("ilsigptr", 1),
    ("float", 1), ("float32", 1), ("decimal", 1), ("int", 1), ("sbyte", 1), ("int16", 1), ("int64", 1),
    ("nativeint", 1), ("uint", 1), ("byte", 1), ("uint16", 1), ("uint64", 1), ("unativeint", 1),
];

/// The containers outside which a declaration can't be seen, innermost last
/// (F#'s `Accessibility`: every one of them must enclose the reader).
pub type Private = Rc<[Rc<[Sym]>]>;

pub type E = Rc<Ent>;
pub type V = Rc<Val>;

#[derive(Clone, Debug)]
pub enum Abbrev {
    /// Not one, or not settled yet.
    Not,
    To {
        e: E,
        /// Written with type arguments, or stands for something that is: no
        /// nested type is found through it (3864).
        args: bool,
    },
    /// A function, tuple, variable, array or the like: no class or struct.
    Shape,
    /// A struct tuple or a struct anonymous record.
    StructShape,
    Unknown(Mark),
}
#[derive(Clone, Debug)]
pub struct Case {
    pub name: Sym,
    pub site: Option<Site>,
    pub lib: Option<UnionCaseIndex>,
}
/// A member of a type of the project, by its name.
#[derive(Clone, Debug)]
pub struct Mem {
    pub name: Sym,
    pub site: Site,
    pub is_static: bool,
    pub is_field: bool,
    /// `member private`: seen from inside its type only
    /// (`MakeInnerEnvForTyconRef`, CheckExpressions.fs:524).
    pub private: Private,
}

pub struct Ent {
    pub name: Sym,
    /// The number of type parameters in its logical name (``List`1``).
    pub key_arity: Cell<u32>,
    pub typars: u32,
    pub kind: Cell<Kind>,
    pub auto: Cell<bool>,
    pub rqa: Cell<bool>,
    /// An attribute of it cannot be placed, so `auto` and `rqa` aren't known.
    pub attrs: RefCell<Option<Mark>>,
    pub private: Private,
    /// Who sees a union's cases (`TypeReprAccessibility`).
    pub repr_private: Private,
    pub origin: Origin,
    /// The whole declaration, for a type of the project.
    pub span: (u32, u32),
    pub ctor: Cell<bool>,
    pub abbrev: RefCell<Abbrev>,
    pub base: RefCell<Look<E>>,
    /// It implements an interface, or is one that inherits another.
    pub interfaces: Cell<bool>,
    /// `[<Struct>]`, for `type W = X` that turns out to be a union.
    pub struct_attribute: Cell<bool>,
    body: RefCell<Body>,
    loaded: Cell<bool>,
}
impl std::fmt::Debug for Ent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} {:?} {:?}", self.kind.get(), self.name, self.origin)
    }
}

/// How many arguments of an active pattern are parameters.
#[derive(Clone, Debug)]
pub struct ActivePattern {
    pub cases: Vec<Sym>,
    pub total: bool,
    /// The arguments its definition writes before the one it matches.
    pub params: Option<usize>,
}
#[derive(Debug)]
pub struct Val {
    pub name: Sym,
    pub site: Option<Site>,
    pub lib: Option<(EntityHandle, MemberIndex)>,
    pub literal: Verdict<bool, Mark>,
    pub active: Option<ActivePattern>,
    pub private: Private,
    pub local: bool,
}

/// One type's effect on the tables for one name, in the order F# makes them
/// (`AddPartsOfTyconRefToNameEnv`, 1546): its name, then its cases, then the
/// statics of an `[<AutoOpen>]` type.
#[derive(Clone, Debug)]
enum Tier {
    Name(E),
    Case(E),
    Static(E),
    Label(E),
}
/// What one container holds under one name, each list in declaration order.
#[derive(Default, Clone, Debug)]
struct Slot {
    vals: Vec<V>,
    active: Vec<V>,
    /// Both of these, as declared: a literal and an active pattern's case of
    /// one name take the pattern table in that order.
    both: Vec<V>,
    tier: Vec<Tier>,
    sub: Option<C>,
    /// The static extension members of the name, with the type of each.
    extensions: Vec<(E, Mem)>,
}
/// What a mark in a container may stand for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hides {
    /// Types and modules, with their cases.
    Types,
    /// Values.
    Vals,
    /// The cases of a union that can be seen.
    Cases,
    /// The cases of a union that can't be: it adds none to any table, but the
    /// search of a module for a case stops at it all the same (78).
    PrivateCases,
    Extension,
    Anything,
}
#[derive(Default)]
struct Body {
    slots: HashMap<Sym, Slot>,
    autos: Vec<E>,
    /// What is declared in a container of the project, in order.
    all: Vec<E>,
    cases: Vec<Case>,
    members: Vec<Mem>,
    marks: Vec<(Hides, Option<Sym>, Mark)>,
}

/// One namespace of the references: each library's part of it.
pub struct NsNode {
    pub path: Vec<Sym>,
    /// For each name, what each library (by its place in the order of import)
    /// holds under it, oldest first.
    slots: RefCell<HashMap<Sym, Vec<(u16, Slot)>>>,
    children: RefCell<HashMap<Sym, Rc<NsNode>>>,
    autos: RefCell<Vec<(u16, E)>>,
    ccus: RefCell<Vec<u16>>,
    marks: RefCell<Vec<(Hides, Mark)>>,
}
impl std::fmt::Debug for NsNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ns {:?}", self.path)
    }
}

/// A module or namespace that can be opened, or stand in a path. A namespace
/// of the references stands for several of F#'s, one for each library.
#[derive(Clone, Debug)]
pub enum C {
    Ent(E),
    Lib { ns: Rc<NsNode>, lo: u16, hi: u16 },
}
impl C {
    pub fn same(&self, o: &C) -> bool {
        match (self, o) {
            (C::Ent(a), C::Ent(b)) => Rc::ptr_eq(a, b),
            (C::Lib { ns: a, .. }, C::Lib { ns: b, .. }) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
    pub fn is_module(&self) -> bool {
        matches!(self, C::Ent(e) if e.kind.get() == Kind::Module)
    }
}

/// One entry of one table, for one name.
#[derive(Clone, Debug)]
pub enum Entry {
    Val(V),
    Case(E, Sym),
    Exn(E),
    Active(V, Sym),
    /// The static of an opened type.
    Static(E, Sym),
    /// A type in the constructor slot (1569).
    Ctor(E),
    /// A type that may be in the slot, or may leave it as it was.
    MaybeCtor(Mark),
    Mod(C),
    Type(E),
    Label(E),
    /// A static extension member of the type.
    Extension(E, Mem),
    /// The static extension members that opening the type brought in.
    StaticExtension(E, Vec<Mem>),
    /// A case of the active pattern whose body this is.
    ActiveResult,
    Unknown(Mark),
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Table {
    Unqualified,
    Pattern,
    Modules,
    Types,
    RootModules,
    RootTypes,
    Labels,
    /// `eIndexedExtensionMembers`, the static ones, by the member's name.
    Extensions,
}

#[derive(Clone)]
pub struct LibInput {
    pub name: String,
    pub path: std::path::PathBuf,
    pub auto_opens: Vec<String>,
    /// The signature can't be trusted to list all that it declares.
    pub unread: bool,
    pub friend: bool,
    pub provider: bool,
    /// The logical names of [`CORE`] that this FSharp.Core has.
    pub core: Vec<String>,
    /// What an F# library's signature says that the projection doesn't, by
    /// path, arity and whether it's a module. Empty for the reader as it is.
    pub facts: HashMap<(Vec<String>, usize, bool), SpikeFact>,
    /// Those of them that the reader has no entity for, in order.
    pub missing: Vec<SpikeFact>,
    /// Every namespace of its signature, whatever is in it.
    pub namespaces: Vec<Vec<String>>,
    /// The names of its static extension members.
    pub extension_names: Vec<(String, Option<String>)>,
}

/// The name of a fault put in on purpose, to see a comparison fail; empty for
/// none. Each is a call of [`Ctx::f`], and `main.rs` finds them by reading the
/// source.
pub type Fault = &'static str;

pub struct Ctx<'a> {
    pub asm: &'a AssemblyEnv,
    pub syms: Syms,
    pub root: Rc<NsNode>,
    pub libs: Vec<LibInput>,
    pub fault: Fault,
    by_handle: RefCell<HashMap<EntityHandle, E>>,
    public: Private,
    hidden: Private,
    pub bodies_loaded: Cell<usize>,
    dropped: HashSet<Vec<String>>,
    /// Of each library, what only its signature has.
    pub missing: Vec<(u16, SpikeFact)>,
    /// The names of all static extension members, the project's as they come.
    pub extension_names: RefCell<HashSet<Sym>>,
    /// The types that the libraries' static extension members of a name
    /// extend, by name; `None` for one that isn't known.
    receivers: HashMap<Sym, Vec<Option<String>>>,
}

fn core_name(name: &str, typars: u32) -> String {
    if typars == 0 { name.to_owned() } else { format!("{name}`{typars}") }
}
/// Which of [`CORE`] an FSharp.Core has: its signature data names each. One
/// whose data is compressed names none in clear, and is new enough for all.
pub fn core_types(mut clear: impl FnMut(&str) -> bool) -> Vec<String> {
    let all: Vec<String> = CORE.iter().map(|(n, a)| core_name(n, *a)).collect();
    if clear("float`1") { all.into_iter().filter(|n| clear(n)).collect() } else { all }
}
/// Whether F# writes the name in double backticks (`tcref.DisplayName`), which
/// is then its key in the constructor slot (1569), where no use finds it.
fn is_quoted(name: &str) -> bool {
    const WORDS: &str = " abstract and as assert base begin class const default delegate do done downcast downto elif else end exception extern false finally for fun function global if in inherit inline interface internal lazy let match member mod module mutable namespace new not null of open or override private public rec return sig static struct then to true try type upcast use val void when while with yield ";
    let plain = name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '\'');
    !plain || WORDS.contains(&format!(" {name} "))
}

fn node(path: Vec<Sym>) -> Rc<NsNode> {
    Rc::new(NsNode {
        path,
        slots: RefCell::default(),
        children: RefCell::default(),
        autos: RefCell::default(),
        ccus: RefCell::default(),
        marks: RefCell::default(),
    })
}

impl<'a> Ctx<'a> {
    /// The trees of the references, `libs` in F#'s order of import; `ccu_of`
    /// gives the place in it of the library that a path names.
    pub fn new(asm: &'a AssemblyEnv, libs: Vec<LibInput>, fault: Fault) -> Ctx<'a> {
        let syms = Syms::default();
        let none: Private = Rc::from([]);
        let unseen: Private = Rc::from([Rc::from([syms.intern("<another assembly>")])]);
        let place: HashMap<&std::path::Path, u16> =
            libs.iter().enumerate().map(|(i, l)| (l.path.as_path(), i as u16)).collect();
        let mut tops: Vec<(u16, EntityHandle)> = Vec::new();
        for &h in asm.top_level_handles() {
            // A reference that F# doesn't import (a duplicate) has no place.
            if let Some(&ccu) = asm.assembly_path(h).and_then(|p| place.get(p)) {
                tops.push((ccu, h));
            }
        }
        tops.sort_by_key(|t| t.0);
        let dropped = asm.spike_dropped_namespaces();
        let mut ctx = Ctx {
            asm,
            syms,
            root: node(Vec::new()),
            libs: Vec::new(),
            fault,
            by_handle: RefCell::new(HashMap::default()),
            public: none,
            hidden: unseen,
            bodies_loaded: Cell::new(0),
            dropped: dropped.into_iter().collect(),
            missing: libs.iter().enumerate().flat_map(|(i, l)| l.missing.iter().map(move |f| (i as u16, f.clone()))).collect(),
            extension_names: RefCell::default(),
            receivers: HashMap::default(),
        };
        ctx.libs = libs;
        for (n, of) in ctx.libs.iter().flat_map(|l| &l.extension_names) {
            let n = ctx.syms.intern(n);
            ctx.extension_names.borrow_mut().insert(n);
            ctx.receivers.entry(n).or_default().push(of.clone());
        }

        let mut last: Option<(&[String], Rc<NsNode>)> = None;
        for (ccu, h) in tops {
            let e = asm.entity(h);
            // What the compiler writes into an F# library beside its own
            // types isn't in the signature data, which is all that F# reads.
            if e.access != Access::Public && e.definition_range.is_none() && ctx.is_fsharp(h) {
                continue;
            }
            let ns = match &last {
                Some((path, ns)) if *path == e.namespace.as_slice() => ns.clone(),
                _ => {
                    let ns = ctx.namespace(&e.namespace);
                    last = Some((&e.namespace, ns.clone()));
                    ns
                }
            };
            let ent = ctx.lib_entity(h, ccu);
            ctx.link(&ns, ccu);
            if ent.auto.get() && ent.kind.get() == Kind::Module {
                ns.autos.borrow_mut().push((ccu, ent.clone()));
            }
            if let Some((h, m)) = ctx.unknown_cases(&ent) {
                ns.marks.borrow_mut().push((h, m));
            }
            let mut slots = ns.slots.borrow_mut();
            ctx.enter(&ent, &mut |name| slot_of(slots.entry(name).or_default(), ccu) as *mut Slot);
        }
        ctx.add_core();
        for (ccu, l) in ctx.libs.iter().enumerate() {
            for path in &l.namespaces {
                let ns = ctx.namespace(path);
                ctx.link(&ns, ccu as u16);
            }
        }
        for (i, (ccu, f)) in ctx.missing.iter().enumerate().rev() {
            if f.path.len() != f.namespaces + 1 {
                continue;
            }
            let ns = ctx.namespace(&f.path[..f.namespaces]);
            ctx.link(&ns, *ccu);
            let e = ctx.missing_entity(i as u32);
            let mut slots = ns.slots.borrow_mut();
            let l = slots.entry(e.name).or_default();
            let at = l.partition_point(|(c, _)| c < ccu);
            if l.get(at).is_none_or(|(c, _)| c != ccu) {
                l.insert(at, (*ccu, Slot::default()));
            }
            if e.kind.get() == Kind::Module {
                l[at].1.sub.get_or_insert(C::Ent(e));
            } else {
                // They stand before `type float = System.Double` and the like.
                l[at].1.tier.insert(0, Tier::Name(e));
            }
        }
        ctx.mark_libs();
        ctx
    }

    /// Whether this is the fault that is put in.
    pub fn f(&self, id: &str) -> bool {
        !self.fault.is_empty() && self.fault == id
    }
    fn add_core(&self) {
        if self.f("tree: no intrinsic types of FSharp.Core") {
            return;
        }
        // A signature that was read lists them itself.
        let Some(ccu) = self.libs.iter().position(|l| l.name == "FSharp.Core" && l.facts.is_empty()) else { return };
        let ccu = ccu as u16;
        let ns = self.namespace(&["Microsoft", "FSharp", "Core"].map(String::from));
        let mut slots = ns.slots.borrow_mut();
        for &(name, typars) in CORE {
            if !self.libs[ccu as usize].core.contains(&core_name(name, typars)) {
                continue;
            }
            let n = self.syms.intern(name);
            let l = slots.entry(n).or_default();
            let at = l.partition_point(|(c, _)| *c < ccu);
            if l.get(at).is_none_or(|(c, _)| *c != ccu) {
                l.insert(at, (ccu, Slot::default()));
            }
            let there = l[at].1.tier.iter().any(|t| matches!(t, Tier::Name(e) if e.key_arity.get() == typars));
            if there {
                continue;
            }
            let site = Site { file: 0, start: 0, end: 0 };
            let mut e = Rc::into_inner(self.new_ent(n, Kind::Opaque, typars, self.public(), self.public(), site, (0, 0))).expect("just made");
            e.origin = Origin::Core(name);
            // They stand before `type float = System.Double` and the like.
            l[at].1.tier.insert(0, Tier::Name(Rc::new(e)));
        }
    }

    /// The entity for a type or module that only the signature has: its name and
    /// what it is, and a mark for the rest.
    fn missing_entity(&self, i: u32) -> E {
        let (ccu, f) = &self.missing[i as usize];
        let kind = if f.is_module {
            Kind::Module
        } else if f.abbreviation {
            Kind::Abbrev
        } else {
            Kind::Opaque
        };
        let private = if f.public || self.libs[*ccu as usize].friend { self.public() } else { self.hidden.clone() };
        let name = f.path.last().expect("a name");
        let site = Site { file: 0, start: 0, end: 0 };
        let mut e = Rc::into_inner(self.new_ent(self.syms.intern(name), kind, f.arity as u32, private.clone(), private, site, (0, 0))).expect("just made");
        e.origin = Origin::Missing(i);
        e.rqa.set(f.require_qualified_access);
        if f.abbreviation {
            *e.abbrev.borrow_mut() = Abbrev::Unknown(Mark::new(Cause::Abbreviation, name.as_str()));
        }
        if f.is_module {
            e.body.borrow_mut().marks.push((Hides::Anything, None, Mark::new(Cause::UnknownMember, name.as_str())));
        }
        Rc::new(e)
    }

    /// A library has the namespace, and so each that holds it, whatever is in
    /// it (`ImportILAssembly`).
    fn link(&self, ns: &Rc<NsNode>, ccu: u16) {
        let mut at = self.root.clone();
        for part in &ns.path {
            let next = at.children.borrow()[part].clone();
            push_ccu(&next, ccu);
            let mut slots = at.slots.borrow_mut();
            let slot = slot_of(slots.entry(*part).or_default(), ccu);
            if slot.sub.is_none() {
                slot.sub = Some(C::Lib { ns: next.clone(), lo: ccu, hi: ccu });
            }
            drop(slots);
            at = next;
        }
    }
    fn namespace(&self, path: &[String]) -> Rc<NsNode> {
        let mut at = self.root.clone();
        for part in path {
            let sym = self.syms.intern(part);
            let next = at.children.borrow().get(&sym).cloned();
            let next = next.unwrap_or_else(|| {
                let mut p = at.path.clone();
                p.push(sym);
                let n = node(p);
                at.children.borrow_mut().insert(sym, n.clone());
                n
            });
            at = next;
        }
        at
    }

    /// Put the marks of the libraries where what they stand for would be.
    fn mark_libs(&self) {
        let mut all: Vec<Mark> = Vec::new();
        if self.asm.identities_incomplete() {
            all.push(Mark::new(Cause::UnreadReference, "a reference"));
        }
        for l in &self.libs {
            if l.provider {
                all.push(Mark::new(Cause::TypeProvider, l.name.as_str()));
            }
        }
        let everywhere = |ns: &Rc<NsNode>| {
            for m in &all {
                ns.marks.borrow_mut().push((Hides::Anything, m.clone()));
            }
        };
        let mut todo = vec![self.root.clone()];
        while let Some(ns) = todo.pop() {
            everywhere(&ns);
            for &ccu in ns.ccus.borrow().iter() {
                let l = &self.libs[ccu as usize];
                if l.unread {
                    let m = Mark::new(Cause::UnreadSignature, l.name.as_str());
                    ns.marks.borrow_mut().push((Hides::Anything, m));
                }
            }
            todo.extend(ns.children.borrow().values().cloned());
        }
        for path in &self.dropped {
            let ns = self.namespace(path);
            let m = Mark::new(Cause::DroppedType, path.join("."));
            ns.marks.borrow_mut().push((Hides::Types, m));
        }
    }

    pub fn entity_of(&self, h: EntityHandle) -> Option<E> {
        if let Some(e) = self.by_handle.borrow().get(&h) {
            return Some(e.clone());
        }
        let path = self.asm.assembly_path(h)?;
        let ccu = self.libs.iter().position(|l| l.path == path)?;
        Some(self.lib_entity(h, ccu as u16))
    }

    fn lib_entity(&self, h: EntityHandle, ccu: u16) -> E {
        if let Some(e) = self.by_handle.borrow().get(&h) {
            return e.clone();
        }
        let e = self.asm.entity(h);
        let name = self.syms.intern(e.source_name.as_deref().unwrap_or(&e.name));
        let kind = match e.kind {
            EntityKind::Class => Kind::Class,
            EntityKind::Struct => Kind::Struct,
            EntityKind::Interface => Kind::Interface,
            EntityKind::Enum => Kind::Enum,
            EntityKind::Delegate => Kind::Delegate,
            EntityKind::Module => Kind::Module,
            EntityKind::Union => Kind::Union { is_struct: e.is_struct },
            EntityKind::Record => Kind::Record { is_struct: e.is_struct },
            EntityKind::Abbreviation => Kind::Abbrev,
            EntityKind::Exception => Kind::Exn,
            EntityKind::Measure => Kind::Measure,
        };
        let fact = self.fact(h, ccu);
        let kind = match (&fact, kind) {
            // Hidden by the signature: no class, no cases and no labels.
            (Some(f), Kind::Class | Kind::Struct | Kind::Union { .. } | Kind::Record { .. }) if f.hidden => Kind::Opaque,
            (_, k) => k,
        };
        let typars = e.generic_parameters.len() as u32;
        // ``Dictionary`2+Enumerator`` has two type parameters and none in its name.
        let key_arity = match e.metadata_arity_suffix() {
            Some(n) => n as u32,
            None if e.metadata_name.is_some() && self.asm.assembly_path(h).is_some() && !self.is_fsharp(h) => 0,
            None => typars,
        };
        let seen = e.access == Access::Public
            || e.access == Access::Internal && self.libs[ccu as usize].friend;
        let is_static = kind == Kind::Class && e.is_sealed && {
            // C#'s static class: abstract and sealed, so with no constructor.
            !e.members.iter().any(|m| matches!(m, Member::Method(m) if m.is_constructor))
        };
        let ent = Rc::new(Ent {
            name,
            key_arity: Cell::new(key_arity),
            typars,
            kind: Cell::new(kind),
            auto: Cell::new(fact.as_ref().map_or(e.is_auto_open, |f| f.auto_open)),
            rqa: Cell::new(fact.as_ref().map_or(e.is_require_qualified_access, |f| f.require_qualified_access)),
            attrs: RefCell::new(None),
            private: if seen { self.public.clone() } else { self.hidden.clone() },
            repr_private: if seen { self.public.clone() } else { self.hidden.clone() },
            origin: Origin::Lib(h),
            span: (0, 0),
            ctor: Cell::new(!is_static),
            abbrev: RefCell::new(Abbrev::Not),
            base: RefCell::new(Lookup::ProvedAbsent),
            interfaces: Cell::new(true),
            struct_attribute: Cell::new(false),
            body: RefCell::default(),
            loaded: Cell::new(false),
        });
        if let Some(f) = &fact {
            if matches!(kind, Kind::Union { .. }) {
                let mut b = ent.body.borrow_mut();
                for (name, _) in &f.cases {
                    b.cases.push(Case { name: self.syms.intern(name), site: None, lib: self.asm.union_case_index(h, name) });
                }
            }
            self.by_handle.borrow_mut().insert(h, ent.clone());
            return ent;
        }
        // A union has a case, so "known, and none" is the reader's way of
        // giving a private union: it leaves out what isn't public.
        if let UnionCases::Known(cases) = &e.union_cases
            && matches!(kind, Kind::Union { .. })
            && !cases.is_empty()
        {
            let mut b = ent.body.borrow_mut();
            for (i, c) in cases.iter().enumerate() {
                let name = self.syms.intern(&c.name);
                let lib = self.asm.union_case_index(h, &c.name);
                debug_assert!(lib.is_none_or(|l| l.index() == i));
                b.cases.push(Case { name, site: None, lib });
            }
        } else if matches!(kind, Kind::Union { .. }) {
            let m = Mark::new(Cause::UnknownCases, e.name.as_str());
            ent.body.borrow_mut().marks.push((Hides::Cases, None, m));
        }
        self.by_handle.borrow_mut().insert(h, ent.clone());
        ent
    }

    fn fact(&self, h: EntityHandle, ccu: u16) -> Option<SpikeFact> {
        let facts = &self.libs[ccu as usize].facts;
        if facts.is_empty() {
            return None;
        }
        let chain = self.asm.enclosing_chain_from_root(h)?;
        let mut path = self.asm.entity(chain[0]).namespace.clone();
        path.extend(chain.iter().map(|h| self.asm.entity(*h).name.clone()));
        let e = self.asm.entity(h);
        facts.get(&(path, e.generic_parameters.len(), e.kind == EntityKind::Module)).cloned()
    }
    /// The mark that a union without known cases puts on what holds it.
    fn unknown_cases(&self, e: &E) -> Option<(Hides, Mark)> {
        if e.auto.get() && e.kind.get() == Kind::Abbrev {
            // AddPartsOfTyconRefToNameEnv, 1546, opens what it stands for.
            return Some((Hides::Anything, Mark::new(Cause::Unmodelled, "an [<AutoOpen>] abbreviation")));
        }
        let b = e.body.borrow();
        let (_, _, m) = b.marks.iter().find(|(h, _, _)| *h == Hides::Cases)?;
        let seen = e.private.is_empty();
        Some((if seen { Hides::Cases } else { Hides::PrivateCases }, m.clone()))
    }
    fn has_facts(&self, h: EntityHandle) -> bool {
        let path = self.asm.assembly_path(h);
        self.libs.iter().any(|l| Some(l.path.as_path()) == path && !l.facts.is_empty())
    }
    fn is_fsharp(&self, h: EntityHandle) -> bool {
        self.asm.has_authoritative_fsharp_signature(h)
    }

    /// Enter a type or module in the slots of what holds it.
    fn enter(&self, e: &E, slot: &mut dyn FnMut(Sym) -> *mut Slot) {
        // Safety: each pointer is used before the next one is asked for.
        let mut put = |n: Sym, f: &mut dyn FnMut(&mut Slot)| f(unsafe { &mut *slot(n) });
        if e.kind.get().container() {
            put(e.name, &mut |s| {
                if s.sub.is_none() {
                    s.sub = Some(C::Ent(e.clone()));
                }
            });
            return;
        }
        put(e.name, &mut |s| s.tier.push(Tier::Name(e.clone())));
        let body = e.body.borrow();
        for c in body.cases.iter().filter(|_| !self.f("container: no cases")) {
            put(c.name, &mut |s| s.tier.push(Tier::Case(e.clone())));
        }
        if let Kind::Record { .. } = e.kind.get() {
            for m in body.members.iter().filter(|m| m.is_field && !m.is_static) {
                put(m.name, &mut |s| s.tier.push(Tier::Label(e.clone())));
            }
            if let Origin::Lib(h) = e.origin {
                for m in &self.asm.entity(h).members {
                    if let Member::Field(p) = m
                        && !p.is_static
                    {
                        put(self.syms.intern(&p.name), &mut |s| s.tier.push(Tier::Label(e.clone())));
                    }
                }
            }
        }
        // CanAutoOpenTyconRef, 1540.
        if e.auto.get() && (e.typars == 0 || self.f("container: a generic [<AutoOpen>] type's statics")) && !self.f("container: no statics of [<AutoOpen>] types") {
            match e.origin {
                Origin::Here(_) => {
                    for m in body.members.iter().filter(|m| m.is_static) {
                        put(m.name, &mut |s| s.tier.push(Tier::Static(e.clone())));
                    }
                }
                Origin::Lib(h) if self.is_fsharp(h) => {
                    for (n, _) in self.asm.open_static_entries(h) {
                        put(self.syms.intern(n), &mut |s| s.tier.push(Tier::Static(e.clone())));
                    }
                }
                Origin::Lib(_) | Origin::Core(_) | Origin::Missing(_) => {}
            }
        }
    }

    /// Read what a library's module or type holds, the first time it's asked.
    fn load(&self, e: &E) {
        if e.loaded.replace(true) {
            return;
        }
        let Origin::Lib(h) = e.origin else { return };
        self.bodies_loaded.set(self.bodies_loaded.get() + 1);
        let path = self.asm.assembly_path(h).expect("a library's entity has a path");
        let ccu = self.libs.iter().position(|l| l.path == path).expect("placed") as u16;
        let ent = self.asm.entity(h);
        for &child in self.asm.children(h) {
            let c = self.lib_entity(child, ccu);
            let unknown = self.unknown_cases(&c);
            let mut b = e.body.borrow_mut();
            b.marks.extend(unknown.map(|(h, m)| (h, None, m)));
            if c.auto.get() && c.kind.get() == Kind::Module {
                b.autos.push(c.clone());
            }
            let slots = &mut b.slots;
            self.enter(&c, &mut |n| slots.entry(n).or_default() as *mut Slot);
        }
        let chain = self.asm.enclosing_chain_from_root(h).unwrap_or_default();
        let is_here = |f: &SpikeFact| {
            f.path.len() == f.namespaces + chain.len() + 1
                && f.path[..f.namespaces] == self.asm.entity(chain[0]).namespace[..]
                && f.path[f.namespaces..].iter().zip(&chain).all(|(n, h)| *n == self.asm.entity(*h).name)
        };
        for (i, (c, f)) in self.missing.iter().enumerate().rev() {
            if *c != ccu || !is_here(f) {
                continue;
            }
            let x = self.missing_entity(i as u32);
            let mut b = e.body.borrow_mut();
            let slot = b.slots.entry(x.name).or_default();
            if f.is_module {
                slot.sub.get_or_insert(C::Ent(x));
            } else {
                slot.tier.insert(0, Tier::Name(x));
            }
        }
        let fact = self.fact(h, ccu);
        let mut b = e.body.borrow_mut();
        if self.libs[ccu as usize].unread {
            let m = Mark::new(Cause::UnreadSignature, self.libs[ccu as usize].name.as_str());
            b.marks.push((Hides::Anything, None, m));
        }
        for s in &ent.skipped_members {
            let m = Mark::new(Cause::UnknownMember, format!("{}.{}", ent.name, s.name));
            b.marks.push((Hides::Vals, Some(self.syms.intern(&s.name)), m));
        }
        if e.kind.get() != Kind::Module {
            return;
        }
        for n in ent.static_extension_member_names.iter().chain(fact.iter().flat_map(|f| f.static_extensions.iter().map(|(n, _)| n))) {
            // The reader has its name, and not the type that it extends.
            let m = Mark::new(Cause::Extension, format!("{}.{n}", ent.name));
            b.marks.push((Hides::Extension, Some(self.syms.intern(n)), m));
        }
        for idx in self.asm.member_indices(h) {
            let (name, access, literal) = match self.asm.member_at(h, idx) {
                Member::Method(m) => match m.augmentation {
                    Augmentation::No => (m.source_name.as_deref().unwrap_or(&m.name), m.access, false),
                    Augmentation::Certain { .. } => continue,
                    Augmentation::Possible => {
                        let m = (Hides::Vals, Some(self.syms.intern(&m.name)), Mark::new(Cause::UnknownMember, m.name.as_str()));
                        b.marks.push(m);
                        continue;
                    }
                },
                Member::Property(p) => (p.name.as_str(), p.access, false),
                Member::Field(f) => (f.name.as_str(), f.access, f.is_literal),
                Member::Event(_) => continue,
            };
            // F# reads what can't be seen all the same, and then complains (3641).
            let seen = access == Access::Public || access == Access::Internal && self.libs[ccu as usize].friend;
            let active = active_pattern(name).map(|(cases, total)| ActivePattern {
                cases: cases.iter().map(|c| self.syms.intern(c)).collect(),
                total,
                params: fact.iter().flat_map(|f| &f.active_patterns).find(|(n, _)| n == name).map(|(_, k)| *k),
            });
            let v = Rc::new(Val {
                name: self.syms.intern(name),
                site: None,
                lib: Some((h, idx)),
                literal: Verdict::Certain(literal),
                active,
                private: if seen { self.public.clone() } else { self.hidden.clone() },
                local: false,
            });
            enter_val(&mut b, &v);
        }
    }

    // ---- building the project's trees -------------------------------------

    pub fn push_val(&self, into: &E, v: &V) {
        enter_val(&mut into.body.borrow_mut(), v);
    }
    /// Declare `e` in `into`. A type goes in with its cases and labels, so
    /// they must be settled.
    pub fn push_ent(&self, into: &E, e: &E) {
        let mut b = into.body.borrow_mut();
        b.all.push(e.clone());
        if e.auto.get() && e.kind.get() == Kind::Abbrev {
            b.marks.extend(self.unknown_cases(e).map(|(h, m)| (h, None, m)));
        }
        if e.auto.get() && e.kind.get() == Kind::Module {
            b.autos.push(e.clone());
        }
        let slots = &mut b.slots;
        self.enter(e, &mut |n| slots.entry(n).or_default() as *mut Slot);
    }
    /// `type W = X` turned out to declare a case, once `into` held `W`.
    pub fn late_case(&self, into: &E, e: &E, case: Sym) {
        let mut b = into.body.borrow_mut();
        let b = &mut *b;
        let tier = &mut b.slots.entry(case).or_default().tier;
        tier.push(Tier::Case(e.clone()));
        // It stands where its type does.
        tier.sort_by_key(|t| {
            let (Tier::Name(e) | Tier::Case(e) | Tier::Static(e) | Tier::Label(e)) = t;
            b.all.iter().position(|x| Rc::ptr_eq(x, e))
        });
    }
    pub fn declares(&self, into: &E, e: &E) -> bool {
        into.body.borrow().all.iter().any(|x| Rc::ptr_eq(x, e))
    }
    /// `CombineCcuContentFragments`: a file's namespaces of one path are one.
    pub fn merge(&self, into: &E, from: &E) {
        let (all, marks) = {
            let b = from.body.borrow();
            (b.all.clone(), b.marks.clone())
        };
        into.body.borrow_mut().marks.extend(marks);
        for x in all {
            if self.f("merge: a file's namespaces of one path stay apart") {
                self.push_ent(into, &x);
                continue;
            }
            let same = {
                let b = into.body.borrow();
                b.all.iter().find(|y| x.kind.get() == Kind::Ns && y.kind.get() == Kind::Ns && y.name == x.name).cloned()
            };
            match same {
                Some(y) => self.merge(&y, &x),
                None if x.kind.get() == Kind::Ns => {
                    // A copy: the fragment itself is still in the environment.
                    let Origin::Here(site) = x.origin else { unreachable!("a file's namespace") };
                    let y = self.new_ent(x.name, Kind::Ns, 0, self.public(), self.public(), site, x.span);
                    self.push_ent(into, &y);
                    self.merge(&y, &x);
                }
                None => self.push_ent(into, &x),
            }
        }
    }
    pub fn mark(&self, on: &E, hides: Hides, name: Option<Sym>, m: Mark) {
        on.body.borrow_mut().marks.push((hides, name, m));
    }
    pub fn unmark(&self, on: &E, detail: &str) {
        on.body.borrow_mut().marks.retain(|(_, _, m)| &*m.detail != detail);
    }
    pub fn push_case(&self, e: &E, c: Case) {
        e.body.borrow_mut().cases.push(c);
    }
    pub fn push_member(&self, e: &E, m: Mem) {
        e.body.borrow_mut().members.push(m);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_ent(&self, name: Sym, kind: Kind, typars: u32, private: Private, repr: Private, site: Site, span: (u32, u32)) -> E {
        Rc::new(Ent {
            name,
            key_arity: Cell::new(typars),
            typars,
            kind: Cell::new(kind),
            auto: Cell::new(false),
            rqa: Cell::new(false),
            attrs: RefCell::new(None),
            private,
            repr_private: repr,
            origin: Origin::Here(site),
            span,
            ctor: Cell::new(false),
            abbrev: RefCell::new(Abbrev::Not),
            base: RefCell::new(Lookup::ProvedAbsent),
            interfaces: Cell::new(false),
            struct_attribute: Cell::new(false),
            body: RefCell::default(),
            loaded: Cell::new(true),
        })
    }
    pub fn push_extension(&self, into: &E, of: &E, m: Mem) {
        self.extension_names.borrow_mut().insert(m.name);
        into.body.borrow_mut().slots.entry(m.name).or_default().extensions.push((of.clone(), m));
    }
    pub fn public(&self) -> Private {
        self.public.clone()
    }

    // ---- reading ------------------------------------------------------------

    /// The first mark on `c` that may hide something of the name `n` and of
    /// one of the kinds in `what`.
    fn hidden(&self, c: &C, n: Sym, what: &[Hides]) -> Option<Mark> {
        if self.f("mark: passed") {
            return None;
        }
        let is = |h: Hides| h == Hides::Anything && what != [Hides::Extension] || what.contains(&h);
        match c {
            C::Ent(e) => {
                self.load(e);
                let b = e.body.borrow();
                b.marks.iter().find(|(h, name, _)| is(*h) && name.is_none_or(|x| x == n)).map(|(_, _, m)| m.clone())
            }
            C::Lib { ns, .. } => ns.marks.borrow().iter().find(|(h, _)| is(*h)).map(|(_, m)| m.clone()),
        }
    }
    fn slot(&self, c: &C, n: Sym) -> Slot {
        match c {
            C::Ent(e) => {
                self.load(e);
                e.body.borrow().slots.get(&n).cloned().unwrap_or_default()
            }
            C::Lib { ns, lo, hi } => {
                debug_assert_eq!(lo, hi, "one library's part of a namespace is read at a time");
                let slots = ns.slots.borrow();
                let of = slots.get(&n).and_then(|l| l.iter().find(|(c, _)| c == lo));
                of.map(|(_, s)| s.clone()).unwrap_or_default()
            }
        }
    }
    fn absent<T>(&self, c: &C, n: Sym, what: &[Hides]) -> Look<T> {
        match self.hidden(c, n, what) {
            Some(m) => Lookup::Unknown(m),
            None => Lookup::ProvedAbsent,
        }
    }

    /// The parts of `c`, newest first, that hold something under `n`: `c`
    /// itself, or a namespace's libraries.
    pub fn parts(&self, c: &C, n: Sym) -> Verdict<Vec<C>, Mark> {
        match c {
            C::Ent(_) => Verdict::Certain(vec![c.clone()]),
            C::Lib { ns, lo, hi } => {
                if let Some(m) = self.hidden(c, n, &[Hides::Types]) {
                    return Verdict::Unknown(m);
                }
                let slots = ns.slots.borrow();
                let parts = slots.get(&n).into_iter().flatten().rev();
                let parts = parts.filter(|(c, _)| lo <= c && c <= hi);
                if self.f("parts: the newest library's only") {
                    return Verdict::Certain(parts.take(1).map(|(c, _)| C::Lib { ns: ns.clone(), lo: *c, hi: *c }).collect());
                }
                if self.f("parts: oldest library first") {
                    let mut l: Vec<C> = parts.map(|(c, _)| C::Lib { ns: ns.clone(), lo: *c, hi: *c }).collect();
                    l.reverse();
                    return Verdict::Certain(l);
                }
                Verdict::Certain(parts.map(|(c, _)| C::Lib { ns: ns.clone(), lo: *c, hi: *c }).collect())
            }
        }
    }
    /// `AllValsByLogicalName`, TypedTree.fs:2272: the first of a name.
    pub fn val_in(&self, c: &C, n: Sym) -> Look<V> {
        if self.f("val_in: finds none") {
            return Lookup::ProvedAbsent;
        }
        let vals = self.slot(c, n).vals;
        match if self.f("val_in: the last of a name") { vals.last() } else { vals.first() } {
            Some(v) => Lookup::Found(v.clone()),
            None => self.absent(c, n, &[Hides::Vals]),
        }
    }
    /// `ActivePatternElemsOfModuleOrNamespace`, 135: the last with the case.
    pub fn active_in(&self, c: &C, n: Sym) -> Look<V> {
        if self.f("active_in: finds none") {
            return Lookup::ProvedAbsent;
        }
        let l = self.slot(c, n).active;
        match (if self.f("active_in: the first") { l.first() } else { l.last() }, self.hidden(c, n, &[Hides::Vals])) {
            (_, Some(m)) => Lookup::Unknown(m),
            (Some(v), None) => Lookup::Found(v.clone()),
            (None, None) => Lookup::ProvedAbsent,
        }
    }
    /// `ExceptionDefinitionsByDemangledName`: the first of a name.
    pub fn exn_in(&self, c: &C, n: Sym) -> Look<E> {
        if self.f("exn_in: finds none") {
            return Lookup::ProvedAbsent;
        }
        for t in self.slot(c, n).tier {
            if let Tier::Name(e) = t
                && e.kind.get() == Kind::Exn
            {
                return Lookup::Found(e);
            }
        }
        self.absent(c, n, &[Hides::Types])
    }
    /// `TryFindTypeWithUnionCase`, 78: the first union with the case. One whose
    /// cases aren't known may come before it.
    pub fn case_in(&self, c: &C, n: Sym) -> Look<E> {
        if let Some(m) = self.hidden(c, n, &[Hides::Types, Hides::Cases, Hides::PrivateCases]) {
            return Lookup::Unknown(m);
        }
        if self.f("case_in: finds none") {
            return Lookup::ProvedAbsent;
        }
        let mut tier = self.slot(c, n).tier;
        if self.f("case_in: the last union with the case") {
            tier.reverse();
        }
        for t in tier {
            if let Tier::Case(e) = t {
                return Lookup::Found(e);
            }
        }
        Lookup::ProvedAbsent
    }
    /// `TryFindTypeWithRecdField`, 82: the first record with the label, whoever
    /// may see it and whatever its attributes.
    pub fn record_in(&self, c: &C, n: Sym) -> Look<E> {
        if let Some(m) = self.hidden(c, n, &[Hides::Types]) {
            return Lookup::Unknown(m);
        }
        for t in self.slot(c, n).tier {
            if let Tier::Label(e) = t {
                return Lookup::Found(e);
            }
        }
        Lookup::ProvedAbsent
    }
    /// `TypesByAccessNames`: every type of the name, newest first.
    pub fn types_in(&self, c: &C, n: Sym) -> Verdict<Vec<E>, Mark> {
        if let Some(m) = self.hidden(c, n, &[Hides::Types]) {
            return Verdict::Unknown(m);
        }
        let mut tier = self.slot(c, n).tier;
        if self.f("types_in: finds none") {
            tier.clear();
        }
        if self.f("types_in: oldest first") {
            tier.reverse();
        }
        Verdict::Certain(tier.iter().rev().filter_map(|t| if let Tier::Name(e) = t { Some(e.clone()) } else { None }).collect())
    }
    /// `LookupTypeNameInEntityHaveArity`, 1209: the first of the mangled name,
    /// then the first of the bare one.
    pub fn type_in(&self, c: &C, n: Sym, arity: u32) -> Look<E> {
        let mut all = certain!(self.types_in(c, n));
        all.reverse();
        let of = |a: u32| all.iter().find(|t| t.key_arity.get() == a);
        if self.f("type_in: exact arity only") {
            return of(arity).map_or(Lookup::ProvedAbsent, |t| Lookup::Found(t.clone()));
        }
        if self.f("type_in: any of the name") {
            return all.first().map_or(Lookup::ProvedAbsent, |t| Lookup::Found(t.clone()));
        }
        match of(arity).or_else(|| of(0)) {
            Some(t) => Lookup::Found(t.clone()),
            None => Lookup::ProvedAbsent,
        }
    }
    /// `ModulesAndNamespacesByDemangledName`: the first of a name.
    pub fn sub_in(&self, c: &C, n: Sym) -> Look<C> {
        if self.f("sub_in: finds none") {
            return Lookup::ProvedAbsent;
        }
        match self.slot(c, n).sub {
            Some(s) => Lookup::Found(s),
            None => self.absent(c, n, &[Hides::Types]),
        }
    }

    /// What opening `c` puts in `table` for `n`, newest first
    /// (`AddModuleOrNamespaceContentsToNameEnv`, 1674, read backwards).
    pub fn contents(&self, c: &C, table: Table, n: Sym, sees: &dyn Fn(&Private) -> bool, out: &mut Vec<Entry>) {
        let what: &[Hides] = match table {
            Table::Unqualified | Table::Pattern => &[Hides::Vals, Hides::Types, Hides::Cases],
            Table::Extensions => {
                // Apart, since a reader may pass the second and not the first.
                out.extend(self.hidden(c, n, &[Hides::Anything]).map(Entry::Unknown));
                &[Hides::Extension]
            }
            _ => &[Hides::Types],
        };
        if let Some(m) = self.hidden(c, n, what) {
            // Where in the container it would stand isn't known.
            out.push(Entry::Unknown(m));
        }
        match c {
            C::Ent(e) => {
                let mut autos = e.body.borrow().autos.clone();
                if self.f("contents: [<AutoOpen>] modules in reverse") {
                    autos.reverse();
                }
                let after = self.f("contents: [<AutoOpen>] modules before the rest");
                if after {
                    self.own(&self.slot(c, n), table, n, sees, out);
                }
                for a in autos.iter().rev() {
                    self.auto(a, table, n, sees, out);
                }
                if after {
                    return;
                }
                self.own(&self.slot(c, n), table, n, sees, out);
            }
            C::Lib { ns, lo, hi } => {
                let autos = ns.autos.borrow();
                let mut autos = autos.iter().rev().filter(|(c, _)| lo <= c && c <= hi).peekable();
                let slots = ns.slots.borrow();
                let own = slots.get(&n).into_iter().flatten().rev().filter(|(c, _)| lo <= c && c <= hi);
                for (ccu, slot) in own {
                    while let Some((_, a)) = autos.next_if(|(c, _)| c >= ccu) {
                        self.auto(a, table, n, sees, out);
                    }
                    self.own(slot, table, n, sees, out);
                }
                for (_, a) in autos {
                    self.auto(a, table, n, sees, out);
                }
            }
        }
    }
    /// An `[<AutoOpen>]` module that what holds it opens (1666).
    pub fn auto(&self, a: &E, table: Table, n: Sym, sees: &dyn Fn(&Private) -> bool, out: &mut Vec<Entry>) {
        if (sees(&a.private) || self.f("contents: opens a private [<AutoOpen>] module")) && !self.f("contents: no [<AutoOpen>] modules") {
            self.contents(&C::Ent(a.clone()), table, n, sees, out);
        }
    }
    fn own(&self, s: &Slot, table: Table, n: Sym, sees: &dyn Fn(&Private) -> bool, out: &mut Vec<Entry>) {
        let all = |_: &Private| true;
        let sees: &dyn Fn(&Private) -> bool = if self.f("contents: private things too") { &all } else { sees };
        let without = match table {
            Table::Modules | Table::RootModules => self.f("contents: no modules"),
            Table::Types | Table::RootTypes => self.f("contents: no types"),
            Table::Labels => self.f("contents: no labels"),
            Table::Extensions => self.f("contents: no extension members"),
            Table::Pattern => self.f("contents: nothing for patterns"),
            Table::Unqualified => false,
        };
        if without {
            return;
        }
        match table {
            Table::Modules | Table::RootModules => {
                if let Some(c) = &s.sub
                    && !matches!(c, C::Ent(e) if !sees(&e.private))
                {
                    out.push(Entry::Mod(c.clone()));
                }
            }
            Table::Types | Table::RootTypes => {
                for t in s.tier.iter().rev() {
                    if let Tier::Name(e) = t
                        && sees(&e.private)
                    {
                        out.push(Entry::Type(e.clone()));
                    }
                }
            }
            Table::Extensions => {
                for (e, m) in s.extensions.iter().rev() {
                    out.push(Entry::Extension(e.clone(), m.clone()));
                }
            }
            Table::Labels => {
                for t in s.tier.iter().rev() {
                    if let Tier::Label(e) = t
                        && sees(&e.private)
                        && !e.rqa.get()
                    {
                        out.push(Entry::Label(e.clone()));
                    }
                }
            }
            Table::Unqualified => {
                let at = out.len();
                for v in s.vals.iter().rev().filter(|v| sees(&v.private) && !self.f("contents: no values")) {
                    out.push(Entry::Val(v.clone()));
                }
                let vals = out.split_off(at);
                let mut tier = Vec::new();
                for t in s.tier.iter().rev() {
                    self.unqualified(t, n, sees, &mut tier);
                }
                for t in s.tier.iter().rev() {
                    if let Tier::Name(e) = t
                        && e.kind.get() == Kind::Exn
                        && sees(&e.private)
                    {
                        if self.f("contents: no exceptions") {
                            continue;
                        }
                        if self.f("contents: exceptions before types") {
                            tier.insert(0, Entry::Exn(e.clone()));
                            continue;
                        }
                        tier.push(Entry::Exn(e.clone()));
                    }
                }
                if self.f("container: values before types") {
                    out.extend(tier);
                    out.extend(vals);
                } else {
                    out.extend(vals);
                    out.extend(tier);
                }
            }
            Table::Pattern => {
                if self.f("contents: a pattern's cases before its values") {
                    for t in s.tier.iter().rev() {
                        self.pattern(t, n, sees, out);
                    }
                }
                self.pattern_vals(&s.both, n, sees, out);
                for t in s.tier.iter().rev() {
                    self.pattern(t, n, sees, out);
                }
                for t in s.tier.iter().rev() {
                    if let Tier::Name(e) = t
                        && e.kind.get() == Kind::Exn
                        && sees(&e.private)
                    {
                        out.push(Entry::Exn(e.clone()));
                    }
                }
            }
        }
    }
    fn pattern_vals(&self, both: &[V], n: Sym, sees: &dyn Fn(&Private) -> bool, out: &mut Vec<Entry>) {
        for v in both.iter().rev().filter(|v| sees(&v.private)) {
            if v.name != n {
                if self.f("contents: no active patterns") {
                    continue;
                }
                out.push(Entry::Active(v.clone(), n));
                continue;
            }
            match &v.literal {
                Verdict::Certain(true) if self.f("contents: no literals") => {}
                Verdict::Certain(true) => out.push(Entry::Val(v.clone())),
                Verdict::Certain(false) => {}
                Verdict::Unknown(m) => out.push(Entry::Unknown(m.clone())),
            }
        }
    }
    fn unqualified(&self, t: &Tier, n: Sym, sees: &dyn Fn(&Private) -> bool, out: &mut Vec<Entry>) {
        match t {
            Tier::Name(e) if sees(&e.private) => out.extend(self.ctor_entry(e)),
            Tier::Case(e) if sees(&e.private) && (!e.rqa.get() || self.f("contents: cases under [<RequireQualifiedAccess>]")) => out.push(Entry::Case(e.clone(), n)),
            Tier::Static(e) if sees(&e.private) && self.sees_static(e, n, sees) => out.push(Entry::Static(e.clone(), n)),
            _ => {}
        }
    }
    fn pattern(&self, t: &Tier, n: Sym, sees: &dyn Fn(&Private) -> bool, out: &mut Vec<Entry>) {
        if let Tier::Case(e) = t
            && sees(&e.private)
            && !e.rqa.get()
        {
            out.push(Entry::Case(e.clone(), n));
        }
    }
    /// What adding the type `e` alone puts in each table (`AddTyconRefsToNameEnv`,
    /// 1589), oldest first. `own`: inside its own members, where
    /// `[<RequireQualifiedAccess>]` doesn't count (1496).
    pub fn type_entries(&self, e: &E, own: bool, bare: bool, sees: &dyn Fn(&Private) -> bool) -> Vec<(Table, Sym, Entry)> {
        let mut out = Vec::new();
        if bare {
            // While a group's representations are checked, none of its types
            // has one yet: only their names are there.
            return vec![(Table::Types, e.name, Entry::Type(e.clone()))];
        }
        out.extend(self.ctor_entry(e).map(|x| (Table::Unqualified, e.name, x)));
        let b = e.body.borrow();
        if (own && !self.f("add_type: [<RequireQualifiedAccess>] counts inside the type")) || !e.rqa.get() {
            for c in b.cases.iter().filter(|_| !self.f("add_type: no cases")) {
                out.push((Table::Unqualified, c.name, Entry::Case(e.clone(), c.name)));
                out.push((Table::Pattern, c.name, Entry::Case(e.clone(), c.name)));
            }
            for n in self.labels_of(e).into_iter().filter(|_| !self.f("add_type: no labels")) {
                out.push((Table::Labels, n, Entry::Label(e.clone())));
            }
        }
        if e.auto.get() && e.typars == 0 && !matches!(e.origin, Origin::Lib(h) if !self.is_fsharp(h)) {
            for n in self.statics_of(e, sees).into_iter().filter(|_| !self.f("add_type: no statics of an [<AutoOpen>] type")) {
                out.push((Table::Unqualified, n, Entry::Static(e.clone(), n)));
            }
        }
        if !self.f("add_type: not its name") {
            out.push((Table::Types, e.name, Entry::Type(e.clone())));
        }
        if e.kind.get() == Kind::Exn && !self.f("add_type: no exception") {
            out.push((Table::Unqualified, e.name, Entry::Exn(e.clone())));
            out.push((Table::Pattern, e.name, Entry::Exn(e.clone())));
        }
        out
    }

    fn ctor_entry(&self, e: &E) -> Option<Entry> {
        if self.f("ctor slot: takes no type") {
            return None;
        }
        if self.f("ctor slot: takes every type") {
            return Some(Entry::Ctor(e.clone()));
        }
        // GetDisplayName, TypedTree.fs:798: only a generic type's is quoted.
        if e.typars > 0 && is_quoted(&self.syms.text(e.name)) && !self.f("ctor slot: takes a quoted name") {
            return None;
        }
        match self.constructible(e) {
            Verdict::Certain(true) => Some(Entry::Ctor(e.clone())),
            Verdict::Certain(false) => None,
            Verdict::Unknown(m) => Some(Entry::MaybeCtor(m)),
        }
    }

    /// What an abbreviation stands for, at the end of the chain.
    pub fn strip(&self, e: &E) -> Verdict<Option<E>, Mark> {
        let mut at = e.clone();
        for _ in 0..20 {
            if at.kind.get() != Kind::Abbrev {
                return Verdict::Certain(Some(at));
            }
            if matches!(*at.abbrev.borrow(), Abbrev::Not)
                && let Origin::Lib(h) = at.origin
            {
                let to = self.abbreviation(h);
                *at.abbrev.borrow_mut() = to;
            }
            let next = match &*at.abbrev.borrow() {
                Abbrev::To { e, .. } => e.clone(),
                Abbrev::Shape | Abbrev::StructShape => return Verdict::Certain(None),
                Abbrev::Unknown(m) => return Verdict::Unknown(m.clone()),
                Abbrev::Not => {
                    return Verdict::Unknown(Mark::new(Cause::Abbreviation, "not settled yet"));
                }
            };
            at = next;
        }
        Verdict::Unknown(Mark::new(Cause::Abbreviation, "a cycle"))
    }
    /// `ResolveNestedTypeThroughAbbreviation`, 3864: the type itself unless it
    /// abbreviates one without type arguments.
    pub fn through(&self, e: &E) -> Verdict<E, Mark> {
        if e.typars != 0 || self.f("through: no abbreviation is followed") {
            return Verdict::Certain(e.clone());
        }
        self.strip(e).map(|to| {
            let mut at = e.clone();
            loop {
                let next = match &*at.abbrev.borrow() {
                    Abbrev::To { args: true, .. } => return e.clone(),
                    Abbrev::To { e, .. } => e.clone(),
                    _ => return to.unwrap_or(e.clone()),
                };
                at = next;
            }
        })
    }
    fn abbreviation(&self, h: EntityHandle) -> Abbrev {
        let e = self.asm.entity(h);
        let unknown = || Abbrev::Unknown(Mark::new(Cause::Abbreviation, e.name.as_str()));
        if let Some(AbbreviationTarget::Tuple { struct_kind: true, .. }) = &e.abbreviation_target {
            return Abbrev::StructShape;
        }
        if self.asm.abbreviation_target_is_structural(h) {
            return Abbrev::Shape;
        }
        if let Some(AbbreviationTarget::Named { path, .. }) = &e.abbreviation_target
            && path.last().is_some_and(|l| {
                let core = |(n, a): &(&str, u32)| *l == core_name(n, *a);
                borzoi_sema::fsharp_core_intrinsic_tycons().contains(l) || path.starts_with(&["Microsoft", "FSharp", "Core"].map(String::from)) && CORE.iter().any(core)
            })
        {
            return Abbrev::Shape;
        }
        let args = matches!(&e.abbreviation_target, Some(AbbreviationTarget::Named { args, .. }) if !args.is_empty());
        match self.asm.resolve_abbreviation_tycon(h).and_then(|t| self.entity_of(t)) {
            Some(e) => Abbrev::To { e, args },
            None => unknown(),
        }
    }
    /// `mayHaveConstruction`, 1559: a class, a struct or a delegate. A unit of
    /// measure is a class to it.
    pub fn constructible(&self, e: &E) -> Verdict<bool, Mark> {
        self.strip(e).and_then(|t| {
            let Some(t) = t else { return Verdict::Certain(self.is_struct_shape(e)) };
            Verdict::Certain(match t.kind.get() {
                Kind::Class => {
                    if let Origin::Lib(h) = t.origin
                        && self.is_fsharp(h)
                        && !self.has_facts(h)
                        && !self.asm.entity(h).members.iter().any(|m| matches!(m, Member::Method(m) if m.is_constructor && m.access == Access::Public))
                    {
                        // A signature may have hidden what it is (`type Async`),
                        // and then it's no class; the reader doesn't say.
                        return Verdict::Unknown(Mark::new(Cause::HiddenRepresentation, &*self.syms.text(t.name)));
                    }
                    true
                }
                Kind::Struct | Kind::Enum | Kind::Delegate | Kind::Measure => true,
                Kind::Union { is_struct } | Kind::Record { is_struct } => is_struct,
                _ => false,
            })
        })
    }
    /// An abbreviation of a struct tuple: `isStructTy` is true of one.
    fn is_struct_shape(&self, e: &E) -> bool {
        let mut at = e.clone();
        loop {
            let next = match &*at.abbrev.borrow() {
                Abbrev::To { e, .. } => e.clone(),
                Abbrev::StructShape => return true,
                _ => return false,
            };
            at = next;
        }
    }
    /// Whether `ResolveObjectConstructorPrim` (2939) succeeds.
    pub fn has_ctor(&self, e: &E) -> Verdict<bool, Mark> {
        if self.f("has_ctor: always") {
            return Verdict::Certain(true);
        }
        if self.is_struct_shape(e) {
            return Verdict::Unknown(Mark::new(Cause::Unmodelled, "the constructor of a struct tuple"));
        }
        self.strip(e).map(|t| {
            t.is_some_and(|t| match t.kind.get() {
                Kind::Struct | Kind::Enum | Kind::Delegate | Kind::Interface => true,
                Kind::Class => t.ctor.get(),
                _ => false,
            })
        })
    }

    pub fn case_of(&self, e: &E, n: Sym) -> Look<Case> {
        if self.f("case_of: finds none") {
            return Lookup::ProvedAbsent;
        }
        self.case_there(e, n)
    }
    /// The same with no fault, for the grader.
    pub fn case_there(&self, e: &E, n: Sym) -> Look<Case> {
        let b = e.body.borrow();
        if let Some(c) = b.cases.iter().find(|c| c.name == n) {
            return Lookup::Found(c.clone());
        }
        match b.marks.iter().find(|(h, _, _)| *h == Hides::Cases) {
            Some((_, _, m)) => Lookup::Unknown(m.clone()),
            None => Lookup::ProvedAbsent,
        }
    }
    /// The members `n` of a type or of its bases. An empty list isn't a
    /// possible answer.
    pub fn member_of(&self, e: &E, n: Sym, sees: &dyn Fn(&Private) -> bool) -> Look<Found> {
        if self.f("member_of: finds none") {
            return Lookup::ProvedAbsent;
        }
        self.member_there(e, n, sees)
    }
    /// The same with no fault, for the grader.
    pub fn member_there(&self, e: &E, n: Sym, sees: &dyn Fn(&Private) -> bool) -> Look<Found> {
        match e.origin {
            Origin::Here(_) => {
                let sites: Vec<Mem> = {
                    let b = e.body.borrow();
                    b.members.iter().filter(|m| m.name == n && (m.is_field || sees(&m.private) || self.f("member_of: private members too"))).cloned().collect()
                };
                if !sites.is_empty() {
                    // A field ends the search; a method joins those of the
                    // name in the bases (InfoReader.fs:467), and inference
                    // picks one of them all.
                    if !sites.iter().any(|m| m.is_field) {
                        for b in certain!(self.hierarchy(e)).iter().skip(1) {
                            let more = match b.origin {
                                Origin::Here(_) => b.body.borrow().members.iter().any(|m| m.name == n && !m.is_field),
                                Origin::Lib(h) => self.asm.member(h, &self.syms.text(n)).is_some(),
                                _ => false,
                            };
                            if more {
                                return Lookup::Unknown(Mark::new(Cause::Inference, "a method, or a base's of its name"));
                            }
                        }
                    }
                    return Lookup::Found(Found::Here(e.clone(), sites));
                }
                let text = self.syms.text(n);
                if let Some(of) = ["get_", "set_", "add_", "remove_"].iter().find_map(|p| text.strip_prefix(p))
                    && !matches!(e.kind.get(), Kind::Abbrev | Kind::Measure)
                    && (of.starts_with("Is") || e.body.borrow().members.iter().any(|m| *self.syms.text(m.name) == *of))
                {
                    return Lookup::Unknown(Mark::new(Cause::Unmodelled, "an accessor by its compiled name"));
                }
                if self.f("member_of: not in bases") {
                    return Lookup::ProvedAbsent;
                }
                let base = e.base.borrow().clone();
                if let (Lookup::ProvedAbsent, Kind::Union { .. }) = (&base, e.kind.get())
                    && let Some(case) = self.syms.text(n).strip_prefix("Is")
                    && e.body.borrow().cases.iter().any(|c| *self.syms.text(c.name) == *case)
                {
                    return Lookup::Unknown(Mark::new(Cause::Unmodelled, "a property that a union is given for a case"));
                }
                let base = if let Lookup::ProvedAbsent = base { self.framework_base(e.kind.get()) } else { base };
                match known!(base) {
                    Some(b) => match certain!(self.strip(&b)) {
                        Some(b) => self.member_there(&b, n, sees),
                        None => Lookup::ProvedAbsent,
                    },
                    None => Lookup::ProvedAbsent,
                }
            }
            Origin::Core(_) | Origin::Missing(_) => Lookup::ProvedAbsent,
            Origin::Lib(h) => {
                let name = self.syms.text(n);
                if ["get_", "set_", "add_", "remove_"].iter().any(|p| name.starts_with(p)) {
                    return Lookup::Unknown(Mark::new(Cause::Unmodelled, "an accessor by its compiled name"));
                }
                match self.asm.static_lookup(h, &name) {
                    StaticLookup::Resolved(i) => Lookup::Found(Found::Lib(h, Some(i))),
                    StaticLookup::Uncertain => {
                        // Several, or a base that can't be followed: the
                        // reader gives one answer for both.
                        let own = |m: &Member| match m {
                            Member::Method(m) => m.source_name.as_deref().unwrap_or(&m.name) == &*name,
                            Member::Property(p) => p.name == *name,
                            Member::Field(f) => f.name == *name,
                            Member::Event(e) => e.name == *name,
                        };
                        if self.asm.entity(h).members.iter().any(own) {
                            Lookup::Found(Found::Lib(h, None))
                        } else {
                            Lookup::Unknown(Mark::new(Cause::UnknownBase, format!("{}.{name}", self.asm.entity_full_name(h))))
                        }
                    }
                    StaticLookup::Absent => match self.asm.member(h, &name) {
                        Some(_) => Lookup::Found(Found::Lib(h, None)),
                        None => Lookup::ProvedAbsent,
                    },
                }
            }
        }
    }
    /// The type and the classes that it derives from, nearest first
    /// (`GetPrimaryTypeHierarchy`).
    pub fn hierarchy(&self, t: &E) -> Verdict<Vec<E>, Mark> {
        let mut out = vec![t.clone()];
        if self.f("hierarchy: the type alone") {
            return Verdict::Certain(out);
        }
        loop {
            let at = out.last().expect("not empty").clone();
            let base = match at.origin {
                Origin::Here(_) => {
                    let base = at.base.borrow().clone();
                    if let Lookup::ProvedAbsent = base { self.framework_base(at.kind.get()) } else { base }
                }
                Origin::Lib(h) => match &self.asm.entity(h).base_type {
                    None => Lookup::ProvedAbsent,
                    Some(borzoi_assembly::TypeRef::Named { namespace, name, segment_arities, .. }) if !name.contains('/') => {
                        match self.asm.lookup_type(namespace, name, segment_arities.iter().sum()).and_then(|h| self.entity_of(h)) {
                            Some(e) => Lookup::Found(e),
                            None => Lookup::Unknown(Mark::new(Cause::UnknownBase, name.as_str())),
                        }
                    }
                    // `System.Object`, which has no nested type.
                    Some(borzoi_assembly::TypeRef::Primitive(_)) => Lookup::ProvedAbsent,
                    Some(_) => Lookup::Unknown(Mark::new(Cause::UnknownBase, &*self.syms.text(at.name))),
                },
                Origin::Core(_) | Origin::Missing(_) => Lookup::ProvedAbsent,
            };
            match base {
                Lookup::ProvedAbsent => return Verdict::Certain(out),
                Lookup::Unknown(m) => return Verdict::Unknown(m),
                Lookup::Found(b) => match self.strip(&b) {
                    Verdict::Certain(Some(b)) if !out.iter().any(|x| Rc::ptr_eq(x, &b)) => out.push(b),
                    Verdict::Certain(_) => return Verdict::Certain(out),
                    Verdict::Unknown(m) => return Verdict::Unknown(m),
                },
            }
        }
    }
    /// Whether a library's static extension member `n` may be one of `t`'s, by
    /// the name of the type that it extends (`ApparentEnclosingEntity`).
    /// (A mark of another cause still counts.)
    pub fn library_may_extend(&self, t: &E, n: Sym) -> bool {
        let Some(l) = self.receivers.get(&n) else {
            // Named by a reader that doesn't say what it extends.
            return self.libs.iter().any(|l| l.facts.is_empty());
        };
        let mut names = Vec::new();
        let whole = self.names_above(t, &mut names);
        !whole || l.iter().any(|of| of.as_ref().is_none_or(|of| names.contains(of)))
    }
    /// The names of a type and of all that it derives from, and whether that's
    /// all of them.
    fn names_above(&self, t: &E, out: &mut Vec<String>) -> bool {
        out.push(self.syms.text(t.name).to_string());
        match t.origin {
            Origin::Here(_) => {
                let base = t.base.borrow().clone();
                let base = if let Lookup::ProvedAbsent = base { self.framework_base(t.kind.get()) } else { base };
                let above = match base {
                    Lookup::Found(b) => matches!(self.strip(&b), Verdict::Certain(Some(b)) if self.names_above(&b, out)),
                    Lookup::ProvedAbsent => true,
                    Lookup::Unknown(_) => false,
                };
                above && !t.interfaces.get()
            }
            Origin::Lib(h) => {
                let mut todo = vec![h];
                let mut seen = HashSet::default();
                while let Some(h) = todo.pop() {
                    if !seen.insert(h) {
                        continue;
                    }
                    let e = self.asm.entity(h);
                    out.push(e.name.clone());
                    for b in e.base_type.iter().chain(&e.interfaces) {
                        match b {
                            borzoi_assembly::TypeRef::Primitive(_) => out.push("Object".into()),
                            borzoi_assembly::TypeRef::Named { namespace, name, segment_arities, .. } if !name.contains('/') => {
                                out.push(name.clone());
                                match self.asm.lookup_type(namespace, name, segment_arities.iter().sum()) {
                                    Some(b) => todo.push(b),
                                    None => return false,
                                }
                            }
                            _ => return false,
                        }
                    }
                }
                true
            }
            Origin::Core(_) | Origin::Missing(_) => false,
        }
    }
    /// Whether `of` may be among the types that `t` derives from, itself
    /// aside: the members that extend those count for `t` too (739).
    pub fn may_derive(&self, t: &E, of: &E) -> bool {
        if !matches!(of.kind.get(), Kind::Class | Kind::Interface | Kind::Opaque) {
            return false;
        }
        let mut at = t.clone();
        loop {
            if matches!(at.origin, Origin::Lib(_)) {
                // No library derives from a type of the project.
                return !matches!(of.origin, Origin::Here(_));
            }
            if of.kind.get() == Kind::Interface && at.interfaces.get() {
                return true;
            }
            let base = at.base.borrow().clone();
            let base = if let Lookup::ProvedAbsent = base { self.framework_base(at.kind.get()) } else { base };
            let next = match base {
                Lookup::Found(b) => match self.strip(&b) {
                    Verdict::Certain(Some(b)) => b,
                    _ => return true,
                },
                Lookup::ProvedAbsent => return false,
                Lookup::Unknown(_) => return true,
            };
            if Rc::ptr_eq(&next, of) {
                return true;
            }
            at = next;
        }
    }
    /// The class that a type of the project derives from where it names none.
    fn framework_base(&self, k: Kind) -> Look<E> {
        let name = match k {
            Kind::Ns | Kind::Module | Kind::Abbrev | Kind::Measure => return Lookup::ProvedAbsent,
            Kind::Struct | Kind::Union { is_struct: true } | Kind::Record { is_struct: true } => "ValueType",
            Kind::Enum => "Enum",
            Kind::Delegate => "MulticastDelegate",
            Kind::Exn => "Exception",
            Kind::Class | Kind::Interface | Kind::Union { .. } | Kind::Record { .. } | Kind::Opaque => "Object",
        };
        match self.asm.lookup_type(&["System".to_owned()], name, 0).and_then(|h| self.entity_of(h)) {
            Some(e) => Lookup::Found(e),
            None => Lookup::Unknown(Mark::new(Cause::UnknownBase, name)),
        }
    }
    /// Whether one of a type's statics of the name can be seen.
    fn sees_static(&self, e: &E, n: Sym, sees: &dyn Fn(&Private) -> bool) -> bool {
        !matches!(e.origin, Origin::Here(_)) || e.body.borrow().members.iter().any(|m| m.is_static && m.name == n && sees(&m.private))
    }
    /// The names that `open type` brings in from the type's own statics.
    pub fn statics_of(&self, e: &E, sees: &dyn Fn(&Private) -> bool) -> Vec<Sym> {
        match e.origin {
            Origin::Here(_) => e.body.borrow().members.iter().filter(|m| {
                // Fields come whoever may see them (InfoReader.fs:414).
                m.is_static && (m.is_field || sees(&m.private))
            }).map(|m| m.name).collect(),
            Origin::Lib(h) => self.asm.open_static_entries(h).into_iter().map(|(n, _)| self.syms.intern(n)).collect(),
            Origin::Core(_) | Origin::Missing(_) => Vec::new(),
        }
    }
    pub fn labels_of(&self, e: &E) -> Vec<Sym> {
        if !matches!(e.kind.get(), Kind::Record { .. }) {
            return Vec::new();
        }
        match e.origin {
            Origin::Here(_) => e.body.borrow().members.iter().filter(|m| m.is_field && !m.is_static).map(|m| m.name).collect(),
            Origin::Lib(h) => {
                let fields = self.asm.entity(h).members.iter().filter_map(|m| if let Member::Field(f) = m { Some(f) } else { None });
                fields.filter(|f| !f.is_static).map(|f| self.syms.intern(&f.name)).collect()
            }
            Origin::Core(_) | Origin::Missing(_) => Vec::new(),
        }
    }
    pub fn cases_of(&self, e: &E) -> Verdict<Vec<Sym>, Mark> {
        let b = e.body.borrow();
        match b.marks.iter().find(|(h, _, _)| *h == Hides::Cases) {
            Some((_, _, m)) => Verdict::Unknown(m.clone()),
            None => Verdict::Certain(b.cases.iter().map(|c| c.name).collect()),
        }
    }
    /// The library's module or namespace at a path of logical names, for
    /// `[<assembly: AutoOpen("...")>]` (`ApplyAssemblyLevelAutoOpenAttributeToTcEnv`,
    /// CheckDeclarations.fs:6047).
    pub fn at_logical_path(&self, ccu: u16, path: &str) -> Option<C> {
        let mut at = C::Lib { ns: self.root.clone(), lo: ccu, hi: ccu };
        for part in path.split('.') {
            // A module beside a type of its name is `NameModule` (2727).
            let name = self.syms.intern(part);
            let direct = self.slot(&at, name);
            let mangled = |c: &C| match c {
                C::Ent(e) => match e.origin {
                    Origin::Lib(h) => self.asm.entity(h).name != part,
                    Origin::Here(_) | Origin::Core(_) | Origin::Missing(_) => false,
                },
                C::Lib { .. } => false,
            };
            at = match direct.sub {
                Some(c) if !mangled(&c) => c,
                _ => {
                    let bare = part.strip_suffix("Module")?;
                    self.slot(&at, self.syms.intern(bare)).sub?
                }
            };
            if let C::Lib { ns, .. } = &at {
                at = C::Lib { ns: ns.clone(), lo: ccu, hi: ccu };
            }
        }
        Some(at)
    }
    /// Every name that `c` holds something under, its `[<AutoOpen>]` modules'
    /// included: what a comparison of whole tables goes through.
    pub fn names_in(&self, c: &C, out: &mut HashSet<Sym>) {
        match c {
            C::Ent(e) => {
                self.load(e);
                let autos = e.body.borrow().autos.clone();
                out.extend(e.body.borrow().slots.keys());
                for a in autos {
                    self.names_in(&C::Ent(a), out);
                }
            }
            C::Lib { ns, lo, hi } => {
                for (n, l) in ns.slots.borrow().iter() {
                    if l.iter().any(|(c, _)| lo <= c && c <= hi) {
                        out.insert(*n);
                    }
                }
                for (c, a) in ns.autos.borrow().iter() {
                    if lo <= c && c <= hi {
                        self.names_in(&C::Ent(a.clone()), out);
                    }
                }
            }
        }
    }
    pub fn libraries_in(&self, ns: &Rc<NsNode>, lo: u16, hi: u16) -> Vec<u16> {
        ns.ccus.borrow().iter().copied().filter(|c| lo <= *c && *c <= hi).collect()
    }
    pub fn root_slots(&self, ccu: u16) -> Vec<(Sym, Option<C>, Vec<E>)> {
        let mut out = Vec::new();
        for (n, l) in self.root.slots.borrow().iter() {
            for (c, s) in l {
                if *c == ccu {
                    let types = s.tier.iter().filter_map(|t| if let Tier::Name(e) = t { Some(e.clone()) } else { None });
                    out.push((*n, s.sub.clone(), types.collect()));
                }
            }
        }
        out.sort_by_key(|x| x.0);
        out
    }
    pub fn root_autos(&self, ccu: u16) -> Vec<E> {
        self.root.autos.borrow().iter().filter(|(c, _)| *c == ccu).map(|(_, e)| e.clone()).collect()
    }
    pub fn root_marks(&self) -> Vec<Mark> {
        self.root.marks.borrow().iter().map(|(_, m)| m.clone()).collect()
    }
    /// The modules and namespaces, and the types, of a file's root.
    pub fn ents_of_root(&self, root: &E) -> (Vec<E>, Vec<E>) {
        root.body.borrow().all.iter().cloned().partition(|e| e.kind.get().container())
    }
}

/// A type's members of one name.
#[derive(Clone, Debug)]
pub enum Found {
    Here(E, Vec<Mem>),
    /// `None`: several, or one that the reader can't pick out.
    Lib(EntityHandle, Option<MemberIndex>),
}

fn push_ccu(ns: &NsNode, ccu: u16) {
    let mut c = ns.ccus.borrow_mut();
    if let Err(at) = c.binary_search(&ccu) {
        c.insert(at, ccu);
    }
}
fn slot_of(l: &mut Vec<(u16, Slot)>, ccu: u16) -> &mut Slot {
    let at = l.partition_point(|(c, _)| *c < ccu);
    if l.get(at).is_none_or(|(c, _)| *c != ccu) {
        l.insert(at, (ccu, Slot::default()));
    }
    &mut l[at].1
}
fn enter_val(b: &mut Body, v: &V) {
    let s = b.slots.entry(v.name).or_default();
    s.vals.push(v.clone());
    s.both.push(v.clone());
    if let Some(a) = &v.active {
        for &c in &a.cases {
            let s = b.slots.entry(c).or_default();
            s.active.push(v.clone());
            s.both.push(v.clone());
        }
    }
}
/// The cases of an active pattern's name, and whether it's total.
pub fn active_pattern(name: &str) -> Option<(Vec<&str>, bool)> {
    let inner = name.strip_prefix('|')?.strip_suffix('|')?;
    if inner.is_empty() || !name.contains(|c: char| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let mut parts: Vec<&str> = inner.split('|').collect();
    let partial = parts.last() == Some(&"_");
    if partial {
        parts.pop();
    }
    Some((parts, !partial))
}
pub fn table_name(t: Table) -> &'static str {
    match t {
        Table::Unqualified => "Unqualified",
        Table::Pattern => "Pattern",
        Table::Modules => "Modules",
        Table::Types => "Types",
        Table::RootModules => "RootModules",
        Table::RootTypes => "RootTypes",
        Table::Labels => "Labels",
        Table::Extensions => "Extensions",
    }
}
