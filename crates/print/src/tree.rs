//! The owned syntax tree a program builds and [`crate::print_impl_file`]
//! writes.
//!
//! It models what source *means* to F#'s parser, not how it was laid out:
//! there are no parentheses, no comments and no layout, and two spellings with
//! one parse share one value. Where F#'s grammar has a constraint the parser
//! enforces, the types enforce it too, so every value prints as source F#
//! parses back to that value.
//!
//! The types that can hold a version-gated construct take the F# version the
//! tree targets as a parameter ([`crate::version`]), so a tree holds only what
//! its version has.

use std::collections::HashSet;
use std::fmt::Debug;
use std::hash::Hash;
use std::marker::PhantomData;

use crate::names::{
    EntityName, EntityPath, ExceptionName, Ident, InfixOperator, LongIdent, Operator, TyparName,
    UnionCaseName, ValueName, VarName,
};
use crate::vec::{Vec1, Vec2};
use crate::version::{Available, Gate, LanguageFeature, Unavailable, Version};

/// An implementation file (`.fs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImplFile<V: Version> {
    /// A file with no `module` or `namespace` header.
    AnonModule(ModuleDecls<V>),
    /// `module A.B` followed by its declarations.
    NamedModule(NamedModule<V>),
    /// One or more `namespace` sections.
    Namespaces(Vec1<Namespace<V>>),
}

/// A file-level `module A.B`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedModule<V: Version> {
    pub attributes: Vec<Attribute<V>>,
    pub access: Option<Access>,
    pub name: EntityPath,
    pub body: ModuleBody<V>,
}

/// A `namespace` section. A namespace holds no value: F#'s checker refuses a
/// `let` or an expression directly in one (FS0201), but `()` and `do ()`, so
/// [`Namespace::new`] refuses them ([`ModuleDecl::is_namespace_value`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Namespace<V: Version> {
    name: NamespaceName,
    body: ModuleBody<V>,
}

impl<V: Version> Namespace<V> {
    /// The section, or why F#'s checker refuses it.
    pub fn new(name: NamespaceName, body: ModuleBody<V>) -> Result<Self, DeclRefusal> {
        if body.decls().iter().any(ModuleDecl::is_namespace_value) {
            return Err(DeclRefusal::ValueInNamespace);
        }
        Ok(Namespace { name, body })
    }

    pub fn name(&self) -> &NamespaceName {
        &self.name
    }

    pub fn body(&self) -> &ModuleBody<V> {
        &self.body
    }
}

/// What a `namespace` section names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamespaceName {
    /// `namespace global`
    Global,
    /// `namespace A.B`
    Named(EntityPath),
}

/// An accessibility modifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Access {
    Public,
    Internal,
    Private,
}

/// An attribute, `[<Name(args)>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute<V: Version> {
    pub name: LongIdent,
    pub args: AttributeArgs<V>,
}

/// What an attribute is applied to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeArgs<V: Version> {
    /// `[<A(e)>]`: one argument, passed whole, so a tuple is one argument.
    /// [`Const::Unit`] is an attribute written without one, which is how F#
    /// reads `[<A>]` and `[<A()>]` alike.
    Value(Expr<V>),
    /// `[<A(a, b, X = c)>]`: an argument list.
    List(Args<V>),
}

/// A parenthesised argument list, `(a, b, x = c)`, as F#'s checker reads one:
/// each comma-separated element is an argument, and an element `x = c` whose
/// left side is a bare name is the argument named `x`. One positional argument
/// is no list (it is [`Expr::App`]'s argument), and F# requires the named
/// arguments to come last, so the two cases are a list of at least two
/// positional arguments, and positional arguments followed by named ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args<V: Version> {
    /// `(a, b, …)`
    Positional(Vec2<Expr<V>>),
    /// `(a, …, x = c, …)`
    Named {
        positional: Vec<Expr<V>>,
        named: Vec1<(Ident, Expr<V>)>,
    },
}

/// A declaration in a module or namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleDecl<V: Version> {
    /// `let …` or `let rec … and …`.
    Let(ModuleBindings<V>),
    /// An expression evaluated for its effect.
    Expr(Expr<V>),
    /// `open A.B`
    Open(LongIdent),
    /// `module M = …`
    NestedModule(NestedModule<V>),
    /// `module M = A.B`
    ModuleAbbrev { name: Ident, target: LongIdent },
    /// `type A = … and B = …`
    Types(Vec1<TypeDefn<V>>),
    /// `exception E of …`
    Exception(ExceptionDefn),
}

impl<V: Version> ModuleDecl<V> {
    /// Whether F#'s checker refuses the declaration directly in a namespace
    /// (FS0201): a `let`, or an expression other than `()` and `do ()`,
    /// which the printer writes bare for a namespace to take.
    pub fn is_namespace_value(&self) -> bool {
        match self {
            ModuleDecl::Let(_) => true,
            ModuleDecl::Expr(Expr::Const(Const::Unit)) => false,
            ModuleDecl::Expr(Expr::Do(e)) => !matches!(**e, Expr::Const(Const::Unit)),
            ModuleDecl::Expr(_) => true,
            _ => false,
        }
    }
}

/// A nested `module M =` and its declarations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NestedModule<V: Version> {
    pub attributes: Vec<Attribute<V>>,
    pub access: Option<Access>,
    pub name: EntityName,
    pub body: ModuleBody<V>,
}

/// A module's or namespace's declarations, and whether they are one
/// recursive group (`module rec`, `namespace rec`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleBody<V: Version> {
    NonRec(ModuleDecls<V>),
    Rec(RecDecls<V>),
}

impl<V: Version> ModuleBody<V> {
    pub fn is_rec(&self) -> bool {
        matches!(self, ModuleBody::Rec(_))
    }

    pub fn decls(&self) -> &[ModuleDecl<V>] {
        match self {
            ModuleBody::NonRec(decls) => decls.decls(),
            ModuleBody::Rec(group) => group.decls(),
        }
    }
}

/// One list of declarations: an anonymous module's, or a module's or
/// namespace's body. F#'s checker refuses two declarations in one list that
/// declare one name (FS0037), so [`ModuleDecls::new`] and
/// [`ModuleDecls::push`] refuse them. Values clash with values, by the name
/// F# compiles them to; types and exceptions with each other, by name and
/// number of type parameters (an exception has none); modules with modules
/// and with exceptions. A module abbreviation declares nothing that clashes,
/// a union case clashes with nothing, and a type and a module of one name
/// are taken, as F# names the module `XModule`.
///
/// Four refusals are wider than F#'s, and so lose programs but admit none it
/// refuses: a module and an exception of one name, which a `module rec`
/// takes; two modules of one name in a recursive group, which the compilers
/// before F# 8.0 take; an operator beside a value whose name starts `op_`, which clash
/// only when that is the operator's compiled name; and a single name in a
/// pattern, which counts as a value though F# reads it as a union case or
/// exception, binding nothing, when one of that name is in scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleDecls<V: Version>(Vec<ModuleDecl<V>>);

impl<V: Version> Default for ModuleDecls<V> {
    fn default() -> Self {
        ModuleDecls(Vec::new())
    }
}

impl<V: Version> ModuleDecls<V> {
    /// `decls` as one list, or why F#'s checker refuses them as one.
    pub fn new(decls: Vec<ModuleDecl<V>>) -> Result<Self, DeclRefusal> {
        let mut list = ModuleDecls::default();
        for d in decls {
            list.push(d).map_err(|(why, _)| why)?;
        }
        Ok(list)
    }

    /// Adds `decl` to the end of the list, or hands it back with why F#'s
    /// checker refuses it there.
    pub fn push(&mut self, decl: ModuleDecl<V>) -> Result<(), (DeclRefusal, Box<ModuleDecl<V>>)> {
        let earlier: Vec<Declared> = self.0.iter().flat_map(ModuleDecl::declared).collect();
        let mut new: Vec<Declared> = Vec::new();
        for d in decl.declared() {
            if let Some(clash) = earlier.iter().chain(&new).find_map(|e| e.clash(&d)) {
                return Err((clash, Box::new(decl)));
            }
            new.push(d);
        }
        self.0.push(decl);
        Ok(())
    }

    pub fn decls(&self) -> &[ModuleDecl<V>] {
        &self.0
    }

    pub fn into_decls(self) -> Vec<ModuleDecl<V>> {
        self.0
    }
}

/// A name a declaration declares, in the space F#'s checker keys it in.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Declared {
    Value(ValueName),
    Type { name: String, arity: usize },
    Exception(String),
    Module(String),
}

impl Declared {
    /// Why F#'s checker refuses `self` and `other` in one list, if it does.
    fn clash(&self, other: &Declared) -> Option<DeclRefusal> {
        use Declared::{Exception, Module, Type, Value};
        let entity = |name: &str| Some(DeclRefusal::DuplicateEntity(name.to_owned()));
        match (self, other) {
            (Value(a), Value(b)) => {
                values_clash(a, b).then(|| DeclRefusal::DuplicateValue(b.clone()))
            }
            (Type { name: a, arity: m }, Type { name: b, arity: n }) if a == b && m == n => {
                entity(b)
            }
            (Type { name: a, arity: 0 }, Exception(b))
            | (Exception(a), Type { name: b, arity: 0 })
                if a == b =>
            {
                entity(b)
            }
            (Exception(a), Exception(b)) | (Module(a), Module(b)) if a == b => entity(b),
            (Module(a), Exception(b)) | (Exception(a), Module(b)) if a == b => entity(b),
            (Value(_), _) | (_, Value(_)) => None,
            (Type { .. } | Exception(_) | Module(_), Type { .. } | Exception(_) | Module(_)) => {
                None
            }
        }
    }
}

/// Whether F# may compile two values' names to one: the same name, or an
/// operator beside an identifier starting `op_`, which is how F# spells an
/// operator's compiled name (`op_Addition` for `+`).
fn values_clash(a: &ValueName, b: &ValueName) -> bool {
    match (a, b) {
        (ValueName::Ident(x), ValueName::Ident(y)) => x == y,
        (ValueName::Operator(x), ValueName::Operator(y)) => x == y,
        (ValueName::Ident(i), ValueName::Operator(_))
        | (ValueName::Operator(_), ValueName::Ident(i)) => i.as_str().starts_with("op_"),
    }
}

impl<V: Version> ModuleDecl<V> {
    /// The names the declaration declares, each once.
    fn declared(&self) -> Vec<Declared> {
        let mut out: Vec<Declared> = Vec::new();
        match self {
            ModuleDecl::Let(group) => {
                for b in group.bindings().as_slice() {
                    b.head.bound(&mut out);
                }
            }
            ModuleDecl::Types(defs) => out.extend(defs.as_slice().iter().map(|t| Declared::Type {
                name: t.name.as_str().to_owned(),
                arity: t.typars.len(),
            })),
            ModuleDecl::Exception(e) => out.push(Declared::Exception(e.name().as_str().to_owned())),
            ModuleDecl::NestedModule(m) => out.push(Declared::Module(m.name.as_str().to_owned())),
            ModuleDecl::Expr(_) | ModuleDecl::Open(_) | ModuleDecl::ModuleAbbrev { .. } => {}
        }
        out
    }
}

impl<V: Version> BindingHead<V> {
    /// Adds the values the head binds to `out`. A single name in a pattern
    /// counts as one, though it may match a union case instead.
    fn bound(&self, out: &mut Vec<Declared>) {
        match self {
            BindingHead::Name { name, .. } | BindingHead::Function { name, .. } => {
                out.push(Declared::Value(name.clone()));
            }
            BindingHead::Pattern(p) => {
                let mut names: Vec<Ident> = Vec::new();
                p.names(&mut names);
                let mut seen = HashSet::new();
                out.extend(
                    names
                        .into_iter()
                        .filter(|n| seen.insert(n.clone()))
                        .map(|n| Declared::Value(ValueName::Ident(n))),
                );
            }
        }
    }
}

/// The declarations of a recursive module or namespace. Every module of a
/// recursive group, its nested modules' included, must open first (FS3200),
/// then abbreviate modules (FS3201), then declare the rest; and each of its
/// `let`s is recursive, so none may bind a mutable (FS0874) or a pattern
/// other than `_` (FS3521). [`RecDecls::new`] refuses declarations that break
/// a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecDecls<V: Version>(ModuleDecls<V>);

impl<V: Version> RecDecls<V> {
    /// `decls` as a recursive group, or `decls` back if F# refuses them as
    /// one.
    pub fn new(decls: ModuleDecls<V>) -> Result<Self, ModuleDecls<V>> {
        if rec_group_admits(decls.decls()) {
            Ok(RecDecls(decls))
        } else {
            Err(decls)
        }
    }

    pub fn decls(&self) -> &[ModuleDecl<V>] {
        self.0.decls()
    }

    pub fn into_decls(self) -> ModuleDecls<V> {
        self.0
    }
}

/// Whether one module's `decls`, and every module nested in it, keep a
/// recursive group's rules.
fn rec_group_admits<V: Version>(decls: &[ModuleDecl<V>]) -> bool {
    // 0: opens, 1: module abbreviations, 2: the rest.
    let rank = |d: &ModuleDecl<V>| match d {
        ModuleDecl::Open(_) => 0,
        ModuleDecl::ModuleAbbrev { .. } => 1,
        _ => 2,
    };
    let ordered = decls.windows(2).all(|w| rank(&w[0]) <= rank(&w[1]));
    ordered
        && decls.iter().all(|d| match d {
            ModuleDecl::Let(group) => group.bindings().as_slice().iter().all(|b| match &b.head {
                BindingHead::Name { is_mutable, .. } => !is_mutable,
                BindingHead::Function { .. } => true,
                BindingHead::Pattern(p) => matches!(p, Pat::Wildcard),
            }),
            ModuleDecl::NestedModule(m) => match &m.body {
                ModuleBody::NonRec(inner) => rec_group_admits(inner.decls()),
                ModuleBody::Rec(_) => true,
            },
            _ => true,
        })
}

/// One `let` group. A non-recursive group has one binding: F# rejects
/// `let a = 1 and b = 2` at module level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LetBindings<V: Version> {
    /// `let …`
    NonRec(Box<Binding<V>>),
    /// `let rec … and …`
    Rec(Vec1<Binding<V>>),
}

impl<V: Version> LetBindings<V> {
    pub fn as_slice(&self) -> &[Binding<V>] {
        match self {
            LetBindings::NonRec(b) => std::slice::from_ref(b),
            LetBindings::Rec(bs) => bs.as_slice(),
        }
    }

    /// Whether F# admits the group wherever a `let` group goes: an inline
    /// binding must be a function (FS0832, and FS0829 for a mutable one),
    /// and a recursive group must bind neither a mutable (FS0874) nor a
    /// pattern other than `_`, which is printed parenthesised (FS3521), nor
    /// one name twice (FS0037).
    fn admitted_anywhere(&self) -> bool {
        let is_rec = matches!(self, LetBindings::Rec(_));
        let mut bound = Vec::new();
        for b in self.as_slice() {
            b.head.bound(&mut bound);
        }
        let distinct = bound
            .iter()
            .enumerate()
            .all(|(i, d)| bound[..i].iter().all(|e| e.clash(d).is_none()));
        distinct
            && self.as_slice().iter().all(|b| match &b.head {
                BindingHead::Name { is_mutable, .. } => !b.is_inline && !(*is_mutable && is_rec),
                BindingHead::Function { .. } => true,
                BindingHead::Pattern(p) => !b.is_inline && !(is_rec && !matches!(p, Pat::Wildcard)),
            })
    }
}

/// A `let` group in a module. F# refuses an inline binding that is not a
/// function (FS0832, and FS0829 for a mutable one), and a recursive group
/// binding a mutable (FS0874) or a pattern (FS3521), so
/// [`ModuleBindings::new`] refuses a group with any of them. A recursive
/// module refuses a mutable binding too, which [`RecDecls`] holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleBindings<V: Version>(LetBindings<V>);

impl<V: Version> ModuleBindings<V> {
    /// `bindings` as a module's group, or `bindings` back if F# refuses it
    /// there.
    pub fn new(bindings: LetBindings<V>) -> Result<Self, Box<LetBindings<V>>> {
        if bindings.admitted_anywhere() {
            Ok(ModuleBindings(bindings))
        } else {
            Err(Box::new(bindings))
        }
    }

    pub fn bindings(&self) -> &LetBindings<V> {
        &self.0
    }

    pub fn into_bindings(self) -> LetBindings<V> {
        self.0
    }
}

/// A `let` group in an expression or a computation expression's body. F#
/// refuses there what it refuses in a module ([`ModuleBindings`]), and also
/// an access modifier (FS0646) and attributes (FS0824), so
/// [`LocalBindings::new`] refuses a group with any of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBindings<V: Version>(LetBindings<V>);

impl<V: Version> LocalBindings<V> {
    /// `bindings` as a local group, or `bindings` back if F# refuses it in an
    /// expression.
    pub fn new(bindings: LetBindings<V>) -> Result<Self, Box<LetBindings<V>>> {
        let local = |b: &Binding<V>| {
            let access = match &b.head {
                BindingHead::Name { access, .. } | BindingHead::Function { access, .. } => *access,
                BindingHead::Pattern(_) => None,
            };
            b.attributes.is_empty() && access.is_none()
        };
        if bindings.admitted_anywhere() && bindings.as_slice().iter().all(local) {
            Ok(LocalBindings(bindings))
        } else {
            Err(Box::new(bindings))
        }
    }

    pub fn bindings(&self) -> &LetBindings<V> {
        &self.0
    }

    pub fn into_bindings(self) -> LetBindings<V> {
        self.0
    }
}

/// One binding of a `let` group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding<V: Version> {
    pub attributes: Vec<Attribute<V>>,
    pub is_inline: bool,
    pub head: BindingHead<V>,
    pub body: Expr<V>,
}

/// What a binding binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingHead<V: Version> {
    /// `let [mutable] [access] x = …`
    Name {
        is_mutable: bool,
        access: Option<Access>,
        name: ValueName,
    },
    /// `let [access] f p1 p2 = …`
    Function {
        access: Option<Access>,
        name: ValueName,
        params: Vec1<Pat<V>>,
    },
    /// `let (p) = …`: a pattern, printed parenthesised so that `Some x`
    /// destructures rather than defining a function called `Some`. `_` is
    /// printed bare, as F# refuses a parenthesised head in a recursive group
    /// (FS3521) but not `let rec _ = …`.
    Pattern(Pat<V>),
}

/// A type definition, one of a `type … and …` group. F#'s checker refuses a
/// type parameter declared twice (FS0037), an abbreviation that does not use
/// every one it declares (FS0035), a record field or union case declared
/// twice (FS0037), a `_` in a type (FS0715), a type parameter it does not
/// declare (FS0039), and from F# 9 a union case named as a case's tester
/// property (FS0023) or two cases with one tester (FS0438), so
/// [`TypeDefn::new`] refuses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDefn<V: Version> {
    attributes: Vec<Attribute<V>>,
    access: Option<Access>,
    name: EntityName,
    typars: Vec<TyparName>,
    repr: TypeRepr,
}

/// Why F#'s checker refuses a declaration a constructor was handed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclRefusal {
    /// A type parameter is declared twice.
    DuplicateTypar(TyparName),
    /// An abbreviation does not use this type parameter.
    UnusedTypar(TyparName),
    /// A record field, or a union case's or exception's field, is named
    /// twice.
    DuplicateField(Ident),
    /// A union case is declared twice.
    DuplicateCase(Ident),
    /// A union case is named `Tags`, the name of the type F# generates for
    /// the cases' tags (FS1219).
    CaseNamedTags,
    /// A declaration's type holds `_` (FS0715).
    AnonymousType,
    /// A namespace holds a `let` or an expression (FS0201).
    ValueInNamespace,
    /// A type uses a type parameter its definition does not declare (FS0039);
    /// an exception declares none.
    UndeclaredTypar(TyparName),
    /// Two union cases have the same F# 9 tester property (FS0438), as `[]`
    /// and `Empty` both have `IsEmpty`.
    DuplicateTester(String),
    /// A union case is named as F# 9 names another case's tester property,
    /// `IsA` for `A` (FS0023).
    CaseNamedAsTester(Ident),
    /// A field is named what F# names one of the case's unnamed fields:
    /// `Item`, `Item1`, … in a union case, `Data0`, … in an exception
    /// (FS3176).
    FieldNamedAsGenerated(Ident),
    /// Two values of one list may compile to this name (FS0037)
    /// ([`ModuleDecls`]).
    DuplicateValue(ValueName),
    /// Two types or exceptions, two modules, or a module and an exception, of
    /// one list are named this (FS0037) ([`ModuleDecls`]).
    DuplicateEntity(String),
}

impl<V: Version> TypeDefn<V> {
    /// The definition, or why F#'s checker refuses it.
    pub fn new(
        attributes: Vec<Attribute<V>>,
        access: Option<Access>,
        name: EntityName,
        typars: Vec<TyparName>,
        repr: TypeRepr,
    ) -> Result<Self, DeclRefusal> {
        if let Some(t) = first_duplicate(typars.iter()) {
            return Err(DeclRefusal::DuplicateTypar(t.clone()));
        }
        if let Some(t) = repr.typars().into_iter().find(|t| !typars.contains(t)) {
            return Err(DeclRefusal::UndeclaredTypar(t));
        }
        match &repr {
            TypeRepr::Abbrev(ty) => {
                if ty.has_anon() {
                    return Err(DeclRefusal::AnonymousType);
                }
                let mut used = Vec::new();
                ty.typars(&mut used);
                if let Some(t) = typars.iter().find(|t| !used.contains(t)) {
                    return Err(DeclRefusal::UnusedTypar(t.clone()));
                }
            }
            TypeRepr::Record(fields) => {
                if fields.as_slice().iter().any(|f| f.ty.has_anon()) {
                    return Err(DeclRefusal::AnonymousType);
                }
                if let Some(f) = first_duplicate(fields.as_slice().iter().map(|f| &f.name)) {
                    return Err(DeclRefusal::DuplicateField(f.clone()));
                }
            }
            TypeRepr::Union(cases) => {
                let cases = cases.as_slice();
                if let Some(c) = first_duplicate(cases.iter().map(|c| c.name.ident())) {
                    return Err(DeclRefusal::DuplicateCase(c.clone()));
                }
                // From F# 9 each case has a tester property, `IsA` for `A`.
                // Testers must differ from each other (FS0438: `[]`'s and
                // `Empty`'s are both `IsEmpty`) and from every case (FS0023).
                if V::LANGUAGE.supports(LanguageFeature::UnionIsPropertiesVisible) {
                    let mut testers: HashSet<String> = HashSet::new();
                    for c in cases {
                        let t = c.name.tester();
                        if !testers.insert(t.clone()) {
                            return Err(DeclRefusal::DuplicateTester(t));
                        }
                    }
                    if let Some(c) = cases.iter().find(|c| testers.contains(c.name.as_str())) {
                        return Err(DeclRefusal::CaseNamedAsTester(c.name.ident().clone()));
                    }
                }
            }
        }
        Ok(TypeDefn {
            attributes,
            access,
            name,
            typars,
            repr,
        })
    }

    pub fn attributes(&self) -> &[Attribute<V>] {
        &self.attributes
    }

    pub fn access(&self) -> Option<Access> {
        self.access
    }

    pub fn name(&self) -> &EntityName {
        &self.name
    }

    pub fn typars(&self) -> &[TyparName] {
        &self.typars
    }

    pub fn repr(&self) -> &TypeRepr {
        &self.repr
    }
}

/// The first item of `items` equal to an earlier one.
fn first_duplicate<'a, T: Eq + Hash + 'a>(items: impl Iterator<Item = &'a T>) -> Option<&'a T> {
    let mut seen: HashSet<&T> = HashSet::new();
    items.into_iter().find(|item| !seen.insert(item))
}

/// What a type definition defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRepr {
    /// `type T = int list`
    Abbrev(Type),
    /// `type T = { A : int }`
    Record(Vec1<RecordField>),
    /// `type T = | A of int | B`
    Union(Vec1<UnionCase>),
}

impl TypeRepr {
    /// The type variables the representation's types use.
    fn typars(&self) -> Vec<TyparName> {
        let mut used = Vec::new();
        match self {
            TypeRepr::Abbrev(ty) => ty.typars(&mut used),
            TypeRepr::Record(fields) => fields
                .as_slice()
                .iter()
                .for_each(|f| f.ty.typars(&mut used)),
            TypeRepr::Union(cases) => cases
                .as_slice()
                .iter()
                .flat_map(|c| &c.fields)
                .for_each(|f| f.ty.typars(&mut used)),
        }
        used
    }
}

/// A record type's field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordField {
    pub is_mutable: bool,
    pub name: Ident,
    pub ty: Type,
}

/// A union case. F#'s checker refuses one named `Tags` (FS1219), a field
/// named twice (FS3176), and a field named as F# names an unnamed one
/// (FS3176), so [`UnionCase::new`] refuses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionCase {
    name: UnionCaseName,
    fields: Vec<UnionField>,
}

impl UnionCase {
    /// The case, or why F#'s checker refuses it.
    pub fn new(name: UnionCaseName, fields: Vec<UnionField>) -> Result<Self, DeclRefusal> {
        if name.as_str() == "Tags" {
            return Err(DeclRefusal::CaseNamedTags);
        }
        // An unnamed field is `Item` in a case of one field, else `Item1`, ….
        let n = fields.len();
        check_fields(&fields, |i| {
            if n == 1 {
                "Item".to_owned()
            } else {
                format!("Item{}", i + 1)
            }
        })?;
        Ok(UnionCase { name, fields })
    }

    pub fn name(&self) -> &UnionCaseName {
        &self.name
    }

    pub fn fields(&self) -> &[UnionField] {
        &self.fields
    }
}

/// An exception's declaration, `exception E of …`. F#'s checker refuses a
/// type parameter, which an exception cannot declare (FS0039), a field named
/// twice (FS3176), and a field named as F# names an unnamed one (FS3176), so
/// [`ExceptionDefn::new`] refuses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceptionDefn {
    name: ExceptionName,
    fields: Vec<UnionField>,
}

impl ExceptionDefn {
    /// The exception, or why F#'s checker refuses it.
    pub fn new(name: ExceptionName, fields: Vec<UnionField>) -> Result<Self, DeclRefusal> {
        // An exception declares no type parameters.
        let mut used = Vec::new();
        fields.iter().for_each(|f| f.ty.typars(&mut used));
        if let Some(t) = used.into_iter().next() {
            return Err(DeclRefusal::UndeclaredTypar(t));
        }
        // An unnamed field is `Data0`, `Data1`, ….
        check_fields(&fields, |i| format!("Data{i}"))?;
        Ok(ExceptionDefn { name, fields })
    }

    pub fn name(&self) -> &ExceptionName {
        &self.name
    }

    pub fn fields(&self) -> &[UnionField] {
        &self.fields
    }
}

/// Whether F# admits `fields`' names, where `generated(i)` names the `i`th
/// field if it is unnamed: no name twice, and none an unnamed field's.
fn check_fields(
    fields: &[UnionField],
    generated: impl Fn(usize) -> String,
) -> Result<(), DeclRefusal> {
    if fields.iter().any(|f| f.ty.has_anon()) {
        return Err(DeclRefusal::AnonymousType);
    }
    if let Some(f) = first_duplicate(fields.iter().filter_map(|f| f.name.as_ref())) {
        return Err(DeclRefusal::DuplicateField(f.clone()));
    }
    let unnamed: HashSet<String> = fields
        .iter()
        .enumerate()
        .filter(|(_, f)| f.name.is_none())
        .map(|(i, _)| generated(i))
        .collect();
    match fields
        .iter()
        .filter_map(|f| f.name.as_ref())
        .find(|n| unnamed.contains(n.as_str()))
    {
        Some(n) => Err(DeclRefusal::FieldNamedAsGenerated(n.clone())),
        None => Ok(()),
    }
}

/// One field of a union case, `int` or `x : int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionField {
    pub name: Option<Ident>,
    pub ty: Type,
}

/// A literal constant.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Const {
    /// `()`
    Unit,
    Bool(bool),
    /// `1y`
    SByte(i8),
    /// `1uy`
    Byte(u8),
    /// `1s`
    Int16(i16),
    /// `1us`
    UInt16(u16),
    /// `1`
    Int32(i32),
    /// `1u`
    UInt32(u32),
    /// `1L`
    Int64(i64),
    /// `1UL`
    UInt64(u64),
    /// `1n`
    NativeInt(i64),
    /// `1un`
    UNativeInt(u64),
    /// `1.0f`
    Single(Float32),
    /// `1.0`
    Double(Float64),
    /// A UTF-16 code unit, as F#'s `char` is; a lone surrogate is a value.
    Char(u16),
    String(String),
}

/// An IEEE 754 single, compared by its bits, so every value (`-0.0`, each NaN)
/// is distinct and has a literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Float32(pub u32);

impl Float32 {
    pub fn new(value: f32) -> Self {
        Float32(value.to_bits())
    }

    pub fn value(self) -> f32 {
        f32::from_bits(self.0)
    }
}

/// An IEEE 754 double, compared by its bits, so every value (`-0.0`, each NaN)
/// is distinct and has a literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Float64(pub u64);

impl Float64 {
    pub fn new(value: f64) -> Self {
        Float64(value.to_bits())
    }

    pub fn value(self) -> f64 {
        f64::from_bits(self.0)
    }
}

/// An expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr<V: Version> {
    Const(Const),
    /// `null`
    Null,
    /// A name or dotted path, `x` or `A.B.c`.
    Name(LongIdent),
    /// An operator as a value, `( + )`.
    OpValue(Operator),
    /// `f x`: `func` applied to one argument, passed whole, so `f (a, b)`
    /// with a tuple argument is printed `f ((a, b))`. A [`Const::Unit`]
    /// argument is printed `f ()`, which calls a method with no arguments
    /// rather than with `()`.
    App {
        func: Box<Expr<V>>,
        arg: Box<Expr<V>>,
    },
    /// `f (a, b, x = c)`: `func` applied to an argument list, as a method is
    /// called.
    MethodApp {
        func: Box<Expr<V>>,
        args: Args<V>,
    },
    /// `a op b`
    Infix {
        op: InfixOperator,
        lhs: Box<Expr<V>>,
        rhs: Box<Expr<V>>,
    },
    /// `a, b`
    Tuple(Vec2<Expr<V>>),
    /// `[]`, or `[ body ]`.
    List(Option<Box<ListBody<V>>>),
    /// `[||]`, or `[| body |]`, as [`Expr::List`].
    Array(Option<Box<ListBody<V>>>),
    /// `{ A = a }` or `{ r with A = a }`
    Record {
        copy: Option<Box<Expr<V>>>,
        fields: Vec1<(LongIdent, Expr<V>)>,
    },
    /// `(e).f`: a field of an expression's value. `A.B.c` is a [`Expr::Name`].
    FieldGet {
        expr: Box<Expr<V>>,
        field: Ident,
    },
    /// `a.b <- v`
    Set {
        target: LongIdent,
        value: Box<Expr<V>>,
    },
    /// `fun p1 p2 -> e`
    Lambda {
        params: Vec1<Pat<V>>,
        body: Box<Expr<V>>,
    },
    /// `function | p -> e …`
    Function(Vec1<MatchClause<V>>),
    /// `match e with | p -> e …`
    Match {
        scrutinee: Box<Expr<V>>,
        clauses: Vec1<MatchClause<V>>,
    },
    /// `if c then a [else b]`
    IfThenElse {
        cond: Box<Expr<V>>,
        then_branch: Box<Expr<V>>,
        else_branch: Option<Box<Expr<V>>>,
    },
    /// `let … in e`
    LetIn {
        bindings: LocalBindings<V>,
        body: Box<Expr<V>>,
    },
    /// `a; b`
    Sequential(Box<Expr<V>>, Box<Expr<V>>),
    /// `e : t`
    Typed {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// `e :? t`
    TypeTest {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// `e :> t`
    Upcast {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// `e :?> t`
    Downcast {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// `h :: t`
    Cons {
        head: Box<Expr<V>>,
        tail: Box<Expr<V>>,
    },
    /// `try e with | p -> e …`
    TryWith {
        body: Box<Expr<V>>,
        clauses: Vec1<MatchClause<V>>,
    },
    /// `try e finally f`
    TryFinally {
        body: Box<Expr<V>>,
        finally: Box<Expr<V>>,
    },
    /// `while c do e done`
    While {
        cond: Box<Expr<V>>,
        body: Box<Expr<V>>,
    },
    /// `for i = a to b do e done`
    For {
        var: Ident,
        from: Box<Expr<V>>,
        direction: ForDirection,
        to: Box<Expr<V>>,
        body: Box<Expr<V>>,
    },
    /// `for p in e do e done`
    ForEach {
        pat: Pat<V>,
        source: Box<ForSource<V>>,
        body: Box<Expr<V>>,
    },
    /// `lazy e`
    Lazy(Box<Expr<V>>),
    /// `assert e`
    Assert(Box<Expr<V>>),
    /// `do e`
    Do(Box<Expr<V>>),
    /// `_.A.B`: a function reading a member path of its argument.
    DotLambda {
        gate: V::AccessorFunctionShorthand,
        path: LongIdent,
    },
    /// `builder { body }`, a computation expression.
    Computation {
        builder: Box<Expr<V>>,
        body: Box<Comp<V, InBuilder>>,
    },
}

/// Where a computation expression's body sits, as a type: in a builder's
/// braces ([`InBuilder`]) or in a list's or array's brackets
/// ([`InCollection`]). F#'s checker translates the two by different rules: a
/// list's body is a sequence expression, which has no `let!` or `return`
/// and, before F# 8, no `try … with`. Each such statement carries a field of
/// the context's gate type, as a version-gated construct carries its
/// version's ([`crate::version`]), so a list cannot hold one.
///
/// `seq { … }` is a sequence expression too, but only because `seq` names
/// FSharp.Core's function, which the tree cannot see: a
/// [`Expr::Computation`] is checked as a builder's, so its builder must not
/// be `seq`.
pub trait Context:
    sealed::Sealed + Debug + Clone + Copy + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// What only a builder translates: `let!`, `use!`, `do!`, `match!`,
    /// `while!`, `return` and `return!`.
    type Bang: Gate;

    /// `try … with` as a statement.
    type TryWith<V: Version>: Gate;

    /// An expression statement printed in parentheses
    /// ([`needs_parentheses`]): a builder's checker refuses it ("this
    /// construct is ambiguous"), and a list's does in a comprehension before
    /// implicit yields.
    type ParenExpr<V: Version>: Gate;

    /// Whether the body is in braces, where F# reads a first statement
    /// `a = b` as a record's field.
    const BRACED: bool;
}

mod sealed {
    pub trait Sealed {}
}

/// A builder's body, `builder { … }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InBuilder {}

/// A list's or array's body, `[ … ]` or `[| … |]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InCollection {}

impl sealed::Sealed for InBuilder {}
impl Context for InBuilder {
    type Bang = Available;
    type TryWith<V: Version> = Available;
    type ParenExpr<V: Version> = Unavailable;
    const BRACED: bool = true;
}

impl sealed::Sealed for InCollection {}
impl Context for InCollection {
    type Bang = Unavailable;
    type TryWith<V: Version> = V::TryWithInSeqExpression;
    type ParenExpr<V: Version> = V::ImplicitYield;
    const BRACED: bool = false;
}

/// A list's or array's contents. F# reads a body as a literal's elements
/// exactly when each statement is an expression other than a bare `do` (its
/// `SimpleSemicolonSequence`), and as a comprehension otherwise; the two can
/// mean different things (`[(do ())]` is `[()]`, `[do ()]` is `[]`), so
/// they are different values here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListBody<V: Version> {
    /// `[a; b]`: a literal's elements, each printed in parentheses.
    Elements(Vec1<Expr<V>>),
    /// `[a .. b]`. F# has a range only as a whole list body and as a
    /// `for … in` loop's source; it is not an expression or a statement.
    Range(Range<V>),
    /// A comprehension.
    Comp(ListComp<V>),
}

/// A comprehension: a list's statements, which F# must not read as a
/// literal's elements ([`ListComp::new`]). Before implicit yields (F# 4.7)
/// F#'s checker reads an `if` that yields nothing among expression
/// statements as a literal's element too, and refuses it (FS0035), so such a
/// body has no spelling there; in parentheses the `if` is an element of
/// [`ListBody::Elements`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListComp<V: Version>(Comp<V, InCollection>);

impl<V: Version> ListComp<V> {
    /// `comp` as a comprehension, or `comp` back if F# at `V` would read it
    /// as a literal's elements.
    pub fn new(comp: Comp<V, InCollection>) -> Result<Self, Box<Comp<V, InCollection>>> {
        if is_literal_shaped(&comp) {
            return Err(Box::new(comp));
        }
        Ok(ListComp(comp))
    }

    /// `comp` as a comprehension, unchecked, so an oracle can print a body
    /// [`ListComp::new`] refuses and show that F# refuses it too.
    #[cfg(feature = "test-support")]
    pub fn unchecked(comp: Comp<V, InCollection>) -> Self {
        ListComp(comp)
    }

    pub fn comp(&self) -> &Comp<V, InCollection> {
        &self.0
    }

    pub fn into_comp(self) -> Comp<V, InCollection> {
        self.0
    }
}

/// Whether F# at `V` reads `comp`, printed, as a literal's elements: no
/// binding, and every statement an expression other than a bare `do` or,
/// before implicit yields, an `if` that yields nothing (FCS's
/// `IsSimpleSemicolonSequenceElement`).
fn is_literal_shaped<V: Version>(comp: &Comp<V, InCollection>) -> bool {
    let deprecated_if = V::ImplicitYield::WITNESS.is_none();
    let simple = |s: &Stmt<V, InCollection>| match s {
        Stmt::Expr(e) => !matches!(e.expr(), Expr::Do(_)),
        Stmt::IfThenElse { .. } => deprecated_if && yield_free_stmt(s),
        _ => false,
    };
    comp.init
        .iter()
        .all(|item| matches!(item, CompItem::Stmt(s) if simple(s)))
        && simple(&comp.last)
}

/// Whether `comp` has no `yield`, as F# before implicit yields reckoned it
/// (its `YieldFree`, the only version that asks), which counts `yield!` and a
/// bare `do` as yielding.
fn yield_free<V: Version, K: Context>(comp: &Comp<V, K>) -> bool {
    comp.init.iter().all(|item| match item {
        CompItem::Stmt(s) => yield_free_stmt(s),
        _ => true,
    }) && yield_free_stmt(&comp.last)
}

fn yield_free_stmt<V: Version, K: Context>(s: &Stmt<V, K>) -> bool {
    let clauses = |cs: &Vec1<CompClause<V, K>>| cs.as_slice().iter().all(|c| yield_free(&c.body));
    match s {
        Stmt::Yield(_) | Stmt::YieldFrom(_) => false,
        Stmt::Expr(e) => !matches!(e.expr(), Expr::Do(_)),
        Stmt::DoBang { .. } | Stmt::Return { .. } | Stmt::ReturnFrom { .. } => true,
        Stmt::IfThenElse {
            then_branch,
            else_branch,
            ..
        } => yield_free(then_branch) && else_branch.as_deref().is_none_or(yield_free),
        Stmt::Match { clauses: cs, .. } | Stmt::MatchBang { clauses: cs, .. } => clauses(cs),
        Stmt::While { body, .. }
        | Stmt::WhileBang { body, .. }
        | Stmt::For { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::TryFinally { body, .. } => yield_free(body),
        Stmt::TryWith {
            body, clauses: cs, ..
        } => yield_free(body) && clauses(cs),
    }
}

/// A computation expression's body: statements and bindings one after
/// another, ending in a statement. Each binding scopes over everything after
/// it, which is how F# nests a block's bindings; the tree keeps the block
/// flat, so a long body (a list literal's elements) is a vector, not a chain.
///
/// Its statements are not expressions. F#'s checker translates a body by its
/// shape, and refuses a control construct in parentheses ("this construct is
/// ambiguous"), so the printer writes statements bare, one per line, and keeps
/// only their operands in parentheses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comp<V: Version, K: Context> {
    /// What comes before the last statement.
    pub init: Vec<CompItem<V, K>>,
    pub last: Stmt<V, K>,
}

impl<V: Version, K: Context> Comp<V, K> {
    /// A body of one statement.
    pub fn stmt(last: Stmt<V, K>) -> Self {
        Comp {
            init: Vec::new(),
            last,
        }
    }
}

/// A statement or binding of a [`Comp`] before its last statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompItem<V: Version, K: Context> {
    Stmt(Stmt<V, K>),
    /// `let …`
    Let(LocalBindings<V>),
    /// `use x = e`
    Use(UseBinding<V>),
    /// `let! p = e`, and any `and! q = f`.
    LetBang(LetBang<V, K>),
    /// `use! x = e`
    UseBang(UseBang<V, K>),
}

/// `use x = e` or `use _ = e`. In a computation expression F# takes the
/// discard at every version; F# 6 added it to `use … in` expressions, which
/// the tree does not have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseBinding<V: Version> {
    pub name: UseName<Available>,
    pub value: Expr<V>,
}

/// What a `use` or `use!` binds: a name, or nothing, where the version has
/// the discard (`gate`). F# takes no other pattern there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UseName<G: Gate> {
    Named(ValueName),
    Discard(G),
}

/// `let! p = e`, and any `and! q = f`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetBang<V: Version, K: Context> {
    pub gate: K::Bang,
    pub pat: Pat<V>,
    pub value: Expr<V>,
    pub ands: Vec<AndBang<V>>,
}

/// `use! x = e` or `use! _ = e`. F# takes no `and!` after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseBang<V: Version, K: Context> {
    pub gate: K::Bang,
    pub name: UseName<V::UseBangBindingValueDiscard>,
    pub value: Expr<V>,
}

/// `and! p = e`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndBang<V: Version> {
    pub gate: V::AndBang,
    pub pat: Pat<V>,
    pub value: Expr<V>,
}

/// An expression statement's expression. One that bare F# would not read as
/// an expression statement ([`needs_parentheses`]) is printed in
/// parentheses, which only some contexts and versions accept
/// ([`Context::ParenExpr`]); [`StmtExpr::new`] refuses it elsewhere. An
/// `if`, `match`, `let`, `try`, loop or sequence written as the statement
/// instead (an `if` statement of expression statements) means the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StmtExpr<V: Version, K: Context> {
    expr: Expr<V>,
    context: PhantomData<K>,
}

impl<V: Version, K: Context> StmtExpr<V, K> {
    /// `expr` as a statement, or `expr` back if it needs parentheses and `K`
    /// at `V` refuses them.
    pub fn new(expr: Expr<V>) -> Result<Self, Expr<V>> {
        if needs_parentheses::<V, K>(&expr) && K::ParenExpr::<V>::WITNESS.is_none() {
            return Err(expr);
        }
        Ok(StmtExpr {
            expr,
            context: PhantomData,
        })
    }

    pub fn expr(&self) -> &Expr<V> {
        &self.expr
    }

    pub fn into_expr(self) -> Expr<V> {
        self.expr
    }
}

/// Whether `e`, as an expression statement in a body of context `K`, needs
/// parentheses. Bare, F# would read an `if`, `match`, `let`, `try`, loop or
/// sequence as a statement of its own, refuse a type annotation `e : t` and
/// `( * )` (a parenthesised wildcard to F#), and, first in a builder's
/// braces, read `a = b` as a record's field (a builder takes no such
/// statement anywhere).
pub fn needs_parentheses<V: Version, K: Context>(e: &Expr<V>) -> bool {
    match e {
        Expr::IfThenElse { .. }
        | Expr::Match { .. }
        | Expr::LetIn { .. }
        | Expr::Sequential(..)
        | Expr::TryWith { .. }
        | Expr::TryFinally { .. }
        | Expr::While { .. }
        | Expr::For { .. }
        | Expr::ForEach { .. }
        | Expr::Typed { .. } => true,
        Expr::Infix { op, .. } => K::BRACED && op.operator().as_str() == "=",
        // Printed `( * )`, which F# reads as a parenthesised wildcard.
        Expr::OpValue(op) => op.as_str() == "*",
        Expr::Const(_)
        | Expr::Null
        | Expr::Name(_)
        | Expr::App { .. }
        | Expr::MethodApp { .. }
        | Expr::Tuple(_)
        | Expr::List(_)
        | Expr::Array(_)
        | Expr::Record { .. }
        | Expr::FieldGet { .. }
        | Expr::Set { .. }
        | Expr::Lambda { .. }
        | Expr::Function(_)
        | Expr::TypeTest { .. }
        | Expr::Upcast { .. }
        | Expr::Downcast { .. }
        | Expr::Cons { .. }
        | Expr::Lazy(_)
        | Expr::Assert(_)
        | Expr::Do(_)
        | Expr::DotLambda { .. }
        | Expr::Computation { .. } => false,
    }
}

/// A statement of a computation expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt<V: Version, K: Context> {
    /// An expression: a value the builder combines, or an implicit yield.
    Expr(StmtExpr<V, K>),
    /// `do! e`
    DoBang { gate: K::Bang, expr: Expr<V> },
    /// `return e`
    Return { gate: K::Bang, expr: Expr<V> },
    /// `return! e`
    ReturnFrom { gate: K::Bang, expr: Expr<V> },
    /// `yield e`
    Yield(Expr<V>),
    /// `yield! e`
    YieldFrom(Expr<V>),
    /// `if c then a [else b]`
    IfThenElse {
        cond: Expr<V>,
        then_branch: Box<Comp<V, K>>,
        else_branch: Option<Box<Comp<V, K>>>,
    },
    /// `match e with | p -> c …`
    Match {
        scrutinee: Expr<V>,
        clauses: Vec1<CompClause<V, K>>,
    },
    /// `match! e with | p -> c …`
    MatchBang {
        gate: K::Bang,
        scrutinee: Expr<V>,
        clauses: Vec1<CompClause<V, K>>,
    },
    /// `while c do b done`
    While {
        cond: Expr<V>,
        body: Box<Comp<V, K>>,
    },
    /// `while! c do b done`
    WhileBang {
        gate: V::WhileBang,
        bang: K::Bang,
        cond: Expr<V>,
        body: Box<Comp<V, K>>,
    },
    /// `for i = a to b do c done`
    For {
        var: Ident,
        from: Expr<V>,
        direction: ForDirection,
        to: Expr<V>,
        body: Box<Comp<V, K>>,
    },
    /// `for p in e do c done`
    ForEach {
        pat: Pat<V>,
        source: ForSource<V>,
        body: Box<Comp<V, K>>,
    },
    /// `try c with | p -> c …`
    TryWith {
        gate: K::TryWith<V>,
        body: Box<Comp<V, K>>,
        clauses: Vec1<CompClause<V, K>>,
    },
    /// `try c finally e`
    TryFinally {
        body: Box<Comp<V, K>>,
        finally: Expr<V>,
    },
}

/// What a `for … in` loop runs over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForSource<V: Version> {
    Expr(Expr<V>),
    Range(Range<V>),
}

/// `from .. to`, or `from .. step .. to`: a whole list body
/// ([`ListBody::Range`]) or a `for … in` loop's source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range<V: Version> {
    pub from: Expr<V>,
    pub step: Option<Expr<V>>,
    pub to: Expr<V>,
}

/// `| pat [when guard] -> body` in a computation expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompClause<V: Version, K: Context> {
    pub pat: Pat<V>,
    pub guard: Option<Expr<V>>,
    pub body: Comp<V, K>,
}

/// Which way a `for … to/downto` loop counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForDirection {
    To,
    Downto,
}

/// `| pat [when guard] -> result`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchClause<V: Version> {
    pub pat: Pat<V>,
    pub guard: Option<Expr<V>>,
    pub result: Expr<V>,
}

/// A pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pat<V: Version> {
    /// `_`
    Wildcard,
    /// A name or dotted path, `x`, `None` or `A.B`. Whether it binds a variable
    /// or matches a union case is name resolution's business, not the
    /// parser's.
    Name(LongIdent),
    /// `A.B p1 p2`
    Ctor {
        name: LongIdent,
        args: Vec1<Pat<V>>,
    },
    Const(Const),
    /// `null`
    Null,
    /// `a, b`
    Tuple(Vec2<Pat<V>>),
    /// `[a; b]`
    List(Vec<Pat<V>>),
    /// `[|a; b|]`
    Array(Vec<Pat<V>>),
    /// `h :: t`
    Cons {
        head: Box<Pat<V>>,
        tail: Box<Pat<V>>,
    },
    /// `p : t`
    Typed {
        pat: Box<Pat<V>>,
        ty: Type,
    },
    /// `p as q`. With `p` a type test, `:? t as x`, F# binds `x` at `t`, so
    /// the type test is printed bare.
    As {
        pat: Box<Pat<V>>,
        alias: AsAlias<V>,
    },
    /// `p | q`
    Or(Box<Pat<V>>, Box<Pat<V>>),
    /// `p & q`
    Ands(Vec2<Pat<V>>),
    /// `{ A = p }`
    Record(Vec1<(LongIdent, Pat<V>)>),
    /// `:? t`
    IsInst(Type),
}

impl<V: Version> Pat<V> {
    /// Adds every single name in `self` to `out`: each binds a variable unless
    /// it resolves to a union case, an active pattern or a literal, which
    /// only name resolution can tell.
    fn names(&self, out: &mut Vec<Ident>) {
        match self {
            Pat::Name(path) => {
                if let [only] = path.segments() {
                    out.push(only.clone());
                }
            }
            Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
            Pat::Ctor { args, .. } => args.as_slice().iter().for_each(|p| p.names(out)),
            Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().for_each(|p| p.names(out)),
            Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|p| p.names(out)),
            Pat::Cons { head, tail } => {
                head.names(out);
                tail.names(out);
            }
            Pat::Typed { pat, .. } => pat.names(out),
            Pat::As { pat, alias } => {
                pat.names(out);
                match alias {
                    AsAlias::Var(v) => out.push(v.ident().clone()),
                    AsAlias::Pat(a) => a.pat().names(out),
                }
            }
            Pat::Or(l, r) => {
                l.names(out);
                r.names(out);
            }
            Pat::Record(fields) => fields.as_slice().iter().for_each(|(_, p)| p.names(out)),
        }
    }

    /// Whether a single name in `self` is spelled as an active pattern's, or
    /// starts with a letter whose case Unicode versions disagree on, which
    /// FCS and our parser may read differently (#1053).
    fn holds_unsure_name(&self) -> bool {
        let one = |p: &Pat<V>| p.holds_unsure_name();
        match self {
            Pat::Name(path) => match path.segments() {
                [only] => {
                    let text = only.as_str();
                    crate::names::is_active_pattern_spelling(text)
                        || !(text.starts_with(|c: char| c.is_ascii())
                            || VarName::new(only.clone()).is_ok()
                            || crate::names::leads_stably_uppercase(text))
                }
                _ => false,
            },
            Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => false,
            Pat::Ctor { args, .. } => args.as_slice().iter().any(one),
            Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().any(one),
            Pat::List(ps) | Pat::Array(ps) => ps.iter().any(one),
            Pat::Cons { head, tail } => one(head) || one(tail),
            Pat::Typed { pat, .. } => one(pat),
            Pat::As { pat, alias } => {
                one(pat)
                    || match alias {
                        AsAlias::Var(_) => false,
                        AsAlias::Pat(a) => one(a.pat()),
                    }
            }
            Pat::Or(l, r) => one(l) || one(r),
            Pat::Record(fs) => fs.as_slice().iter().any(|(_, p)| one(p)),
        }
    }
}

/// What follows `as` in a pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsAlias<V: Version> {
    /// `p as x`: a variable, the only alias before F# 6.
    Var(VarName),
    /// `p as (q)`: any other pattern (F# 6).
    Pat(AliasPat<V>),
}

/// A pattern after `as` other than a variable. F# reads `p as (x)` as
/// `p as x`, so [`AliasPat::new`] refuses a single name unless it starts
/// with a capital every Unicode version agrees on: a variable is
/// [`AsAlias::Var`]'s, and on an uncertain initial FCS and our parser may
/// read the name differently. It refuses a name spelled as an active
/// pattern's too (FS1209).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasPat<V: Version> {
    gate: V::NonVariablePatternsToRightOfAsPatterns,
    pat: Box<Pat<V>>,
}

impl<V: Version> AliasPat<V> {
    /// `pat` as an alias, or `pat` back if it is a variable.
    pub fn new(
        gate: V::NonVariablePatternsToRightOfAsPatterns,
        pat: Pat<V>,
    ) -> Result<Self, Box<Pat<V>>> {
        // A single name is a variable, `AsAlias::Var`'s, unless it starts with
        // a capital F# and our parser both read as one; anywhere in the
        // alias, a name spelled as an active pattern's would define one,
        // which FCS refuses of a value that is no function (FS1209), and one
        // on an uncertain initial FCS and our parser may read differently.
        let bare_var = match &pat {
            Pat::Name(path) => match path.segments() {
                [only] => !crate::names::leads_stably_uppercase(only.as_str()),
                _ => false,
            },
            _ => false,
        };
        let refused = bare_var || pat.holds_unsure_name();
        if refused {
            Err(Box::new(pat))
        } else {
            Ok(AliasPat {
                gate,
                pat: Box::new(pat),
            })
        }
    }

    pub fn gate(&self) -> V::NonVariablePatternsToRightOfAsPatterns {
        self.gate
    }

    pub fn pat(&self) -> &Pat<V> {
        &self.pat
    }
}

/// A type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    /// A named type, `int` or `System.String`.
    Name(LongIdent),
    /// A generic type applied to arguments, `Map<int, string>`.
    App { head: LongIdent, args: Vec1<Type> },
    /// A type variable, `'a`.
    Var(TyparName),
    /// `a -> b`
    Fun { arg: Box<Type>, ret: Box<Type> },
    /// `a * b`
    Tuple(Vec2<Type>),
    /// `t[]`, `t[,]`, …
    Array { rank: ArrayRank, elem: Box<Type> },
    /// `_`
    Anon,
}

impl Type {
    /// Whether `self` holds `_` anywhere.
    fn has_anon(&self) -> bool {
        match self {
            Type::Anon => true,
            Type::Name(_) | Type::Var(_) => false,
            Type::App { args, .. } => args.as_slice().iter().any(Type::has_anon),
            Type::Fun { arg, ret } => arg.has_anon() || ret.has_anon(),
            Type::Tuple(ts) => ts.as_slice().iter().any(Type::has_anon),
            Type::Array { elem, .. } => elem.has_anon(),
        }
    }

    /// Push the type variables `self` uses onto `out`.
    fn typars(&self, out: &mut Vec<TyparName>) {
        match self {
            Type::Name(_) | Type::Anon => {}
            Type::Var(t) => out.push(t.clone()),
            Type::App { args, .. } => args.as_slice().iter().for_each(|a| a.typars(out)),
            Type::Fun { arg, ret } => {
                arg.typars(out);
                ret.typars(out);
            }
            Type::Tuple(ts) => ts.as_slice().iter().for_each(|t| t.typars(out)),
            Type::Array { elem, .. } => elem.typars(out),
        }
    }
}

/// An array type's rank: 1 for `t[]`, 2 for `t[,]`, up to 32, .NET's limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayRank(u8);

impl ArrayRank {
    /// `rank`, or `None` outside 1–32.
    pub fn new(rank: u8) -> Option<Self> {
        (1..=32).contains(&rank).then_some(ArrayRank(rank))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}
