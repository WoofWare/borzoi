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

use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::hash::Hash;
use std::marker::PhantomData;

use crate::names::{
    EntityName, EntityPath, ExceptionName, Ident, InfixOperator, LongIdent, Operator,
    PrefixOperator, TyparName, UnionCaseName, ValueName, VarName,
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
    Namespaces(Sections<V>),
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

/// A file's `namespace` sections. F#'s checker gives each section's entities
/// (its types, exceptions and modules) to the namespace it names, and refuses
/// a file whose sections give one namespace two entities of one name, or an
/// entity and a namespace of one name, so [`Sections::new`] refuses them.
///
/// A section `namespace A.B` puts a namespace `B` in a namespace `A` at the
/// file's root, whether or not it declares anything. F# folds each named
/// section into what the file has declared so far, comparing the entities
/// of a namespace by the names it keys them by: a type's with its number of
/// type parameters, an exception's own, and a module's as its own section
/// suffixes it (`XModule` beside a type `X` of that section with no type
/// parameters, or marked `CompilationRepresentation(ModuleSuffix)`). Two
/// namespaces of one name are one namespace; any other two entities of one
/// name clash (FS0247 to FS0250, FS3889). What `CompiledName` gives a type,
/// and an exception's `XException`, are not compared.
///
/// A `namespace global` section is not folded in. F# checks its
/// declarations, as it checks one list's ([`ModuleDecls`]), against what the
/// sections before it put at the file's root (FS0037): the entities of the
/// global sections before it, and the first namespace each named section
/// before it names. That check reads the names a list's does, compiled ones
/// too. But the types of one section do not suffix a module of another.
///
/// Where an entity's name depends on what an attribute names, it counts as
/// named every way it may be, as in a list, and the refusal says so
/// ([`DeclRefusal::SectionsMayClash`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sections<V: Version>(Vec1<Namespace<V>>);

impl<V: Version> Sections<V> {
    /// `sections` as one file's, in order, or why F#'s checker refuses them
    /// as one.
    pub fn new(sections: Vec1<Namespace<V>>) -> Result<Self, DeclRefusal> {
        let mut file = FileScope::new();
        let no_names = HashSet::new();
        for section in sections.as_slice() {
            let decls = section.body.decls();
            let mut entities = Vec::new();
            for d in decls {
                entities.extend(d.claims()?.1);
            }
            let own_types: HashSet<String> = decls
                .iter()
                .flat_map(ModuleDecl::plain_type_names)
                .collect();
            let type_names = TypeNames {
                claimed: &own_types,
                added: &no_names,
            };
            file.add(&section.name, &entities, type_names)?;
        }
        Ok(Sections(sections))
    }

    /// One section alone, which clashes with none.
    pub fn one(section: Namespace<V>) -> Self {
        Sections(Vec1::new(section, Vec::new()))
    }

    pub fn as_slice(&self) -> &[Namespace<V>] {
        self.0.as_slice()
    }

    pub fn into_vec(self) -> Vec<Namespace<V>> {
        self.0.into_vec()
    }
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
    pub args: ConstructorArgs<V>,
}

/// What a type's constructor is given, by an attribute or by `new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstructorArgs<V: Version> {
    /// `[<A(e)>]`, `new T (e)`: one argument, passed whole, so a tuple is one
    /// argument, and so is `()`, `new T (())`.
    Value(Expr<V>),
    /// `[<A(a, b, X = c)>]`, `new T (a, b, X = c)`: an argument list, whose
    /// named arguments may be the type's properties to set. The empty one is
    /// `new T ()`, and an attribute written without arguments, as F# reads
    /// `[<A>]` and `[<A()>]` alike.
    List(Args<V>),
}

/// A parenthesised argument list, `(a, b, x = c)`, as F#'s checker reads one:
/// each comma-separated element is an argument, and an element `x = c` or `?x =
/// c` whose left side is a bare name is the argument named `x`. One positional
/// argument is no list (it is [`Expr::App`]'s argument), and F# requires the
/// named arguments to come last, so the cases are a list of no arguments, one of
/// at least two positional ones, and positional arguments followed by named
/// ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args<V: Version> {
    /// `()`. A method with no parameters takes this and not the value `()`,
    /// `f (())` (FS0501), and one with overloads may take each by another. A
    /// function takes `()` as either.
    Empty,
    /// `(a, b, …)`
    Positional(Vec2<Expr<V>>),
    /// `(a, …, x = c, …)`
    Named {
        positional: Vec<Expr<V>>,
        named: NamedArgs<V>,
    },
}

/// The named arguments of an argument list, `x = c, y = d`, each of a name of
/// its own: F# refuses a method, a constructor or an attribute given one name
/// twice (FS0364). A function, or a union case with no field of the name, takes
/// `x = c, x = d` as two comparisons. The tree does not know what takes a list,
/// so it holds none for those either: a comparison is a positional argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedArgs<V: Version>(Vec1<NamedArg<V>>);

impl<V: Version> NamedArgs<V> {
    /// `args`, or `args` back if two are of one name.
    pub fn new(args: Vec1<NamedArg<V>>) -> Result<Self, Vec1<NamedArg<V>>> {
        if first_duplicate(args.as_slice().iter().map(|arg| &arg.name)).is_some() {
            return Err(args);
        }
        Ok(NamedArgs(args))
    }

    /// The one argument `name = value`.
    pub fn one(name: Ident, value: Expr<V>) -> Self {
        let arg = NamedArg {
            name,
            as_option: false,
            value,
        };
        NamedArgs(Vec1::new(arg, Vec::new()))
    }

    pub fn as_slice(&self) -> &[NamedArg<V>] {
        self.0.as_slice()
    }
}

/// `x = e` or `?x = e` in an argument list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedArg<V: Version> {
    pub name: Ident,
    /// `?x = e`: an optional parameter is given as the option `e`, which may be
    /// `None`, rather than as a value. F# accepts one in no attribute, whose
    /// arguments are constants.
    pub as_option: bool,
    pub value: Expr<V>,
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
    /// `type T with …`
    Extension(TypeExtension<V>),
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
/// claim one name (FS0037), so [`ModuleDecls::new`] and [`ModuleDecls::push`]
/// refuse them.
///
/// Values claim names among values. A value claims its own name (an
/// operator's is its compiled name, `op_Addition` for `+`); one bound without
/// parameters claims its property getter's, `get_x`, and a mutable one its
/// setter's, `set_x`; and `CompiledName` gives it another. Two values clash
/// when one claims the other's name. Entities claim names among entities: a
/// type its name and number of type parameters, an exception its name and
/// `XException`, and a module its name, or `XModule` when the list defines a
/// type `X` with no type parameters or the module is marked
/// `CompilationRepresentation(ModuleSuffix)`. Two modules clash by name too.
/// A module abbreviation and a union case claim nothing.
///
/// A `let _` binds nothing, but F# gives a recursive one a value, which it
/// names itself: one in a `let rec` group, or anywhere in a recursive module
/// or namespace, a module nested in one included. `CompiledName` renames
/// that value, which then clashes with a value of that name in its list. A
/// list cannot see whether a module or namespace around it is recursive, so
/// a `_` binding counts as a value wherever it stands, claiming no name of
/// its own and each name an attribute may give it
/// ([`DeclRefusal::WildcardMayClaimValue`]). That refuses a `let _` that is
/// not recursive, whose attribute names nothing (#1658).
///
/// Where what a declaration claims depends on what the tree cannot see, it
/// counts as claiming every name it may, and the refusal says so
/// ([`DeclRefusal::MayDuplicateValue`], [`DeclRefusal::MayDuplicateEntity`]):
/// the string an attribute is passed where `CompiledName` takes its name,
/// which may be `CompiledName`'s, and an operator's compiled name when the
/// string starts `op_`; a module's suffix, when an attribute passed anything
/// but a constant where `CompilationRepresentation` takes its flags may be
/// that; a value's getter and setter, which F# omits if it infers the value
/// generic or a function, and which take no name another value may if F#
/// quotes the value's display name, by its own keyword list and identifier
/// rules (`not`, `type`); and a single name in a pattern, which F# reads as a union case, exception or
/// literal, binding nothing, when one of that name is in scope. F#'s checker
/// makes every other refusal in every list that is not recursive. It reads a
/// recursive list more loosely in places (a `module rec` takes a module and
/// an exception of one name, a recursive group checks neither an exception's
/// compiled name nor a module's suffixed one, and before F# 8.0 takes two
/// modules of one name), and the tree refuses those lists too.
///
/// Two declarations the tree refuses wherever they are, so that the names
/// after them need not be: a value or type marked by an attribute passed an
/// argument that is not a constant where `CompiledName` takes its name,
/// which may be it naming anything ([`DeclRefusal::UnreadableName`]); and a
/// value whose name F# may read as an operator's, so that the tree cannot
/// say how F# spells its display name, from which F# derives its getter's
/// ([`DeclRefusal::UnmodelledName`]). A name F# certainly quotes, as
/// ``` ``a b`` ```, claims only itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleDecls<V: Version> {
    decls: Vec<ModuleDecl<V>>,
    claims: Box<Claims>,
}

impl<V: Version> Default for ModuleDecls<V> {
    fn default() -> Self {
        ModuleDecls {
            decls: Vec::new(),
            claims: Box::default(),
        }
    }
}

impl<V: Version> ModuleDecls<V> {
    /// `decls` as one list, or why F#'s checker refuses them as one. F#
    /// reads the list's type names before checking it, so a type suffixes a
    /// module of its name before it as well as after.
    pub fn new(decls: Vec<ModuleDecl<V>>) -> Result<Self, DeclRefusal> {
        let mut list = ModuleDecls::default();
        list.claims.type_names = decls
            .iter()
            .flat_map(ModuleDecl::plain_type_names)
            .collect();
        for d in decls {
            list.push(d).map_err(|(why, _)| why)?;
        }
        Ok(list)
    }

    /// Adds `decl` to the end of the list, or hands it back with why F#'s
    /// checker refuses the list it would make, leaving the list as it was.
    pub fn push(&mut self, decl: ModuleDecl<V>) -> Result<(), (DeclRefusal, Box<ModuleDecl<V>>)> {
        let admitted = decl
            .claims()
            .and_then(|(values, entities)| self.claims.admit(&values, &entities));
        match admitted {
            Ok(()) => {
                self.decls.push(decl);
                Ok(())
            }
            Err(why) => Err((why, Box::new(decl))),
        }
    }

    pub fn decls(&self) -> &[ModuleDecl<V>] {
        &self.decls
    }

    pub fn into_decls(self) -> Vec<ModuleDecl<V>> {
        self.decls
    }
}

/// How sure the tree is that F#'s checker reads a declaration as claiming a
/// name. `May` sorts first, so the weaker of two is their `min`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sure {
    May,
    Certain,
}

/// One value a declaration binds: its own name, how surely it binds one,
/// and the names it claims beside its own, each with how surely. A `_`
/// binding's value has no name of its own that another value can take.
#[derive(Debug, Clone)]
struct ValueClaims {
    name: Option<ValueName>,
    binds: Sure,
    derived: Vec<(String, Sure)>,
}

/// One entity a declaration defines.
#[derive(Debug, Clone)]
enum EntityClaims {
    /// A type: its name (`X`, or ``X`2`` with two type parameters), whether
    /// it has no type parameters, and the names its attributes may give it.
    Type {
        logical: String,
        plain: bool,
        renamed: Vec<String>,
    },
    /// An exception, which claims its name and `XException`.
    Exception(String),
    /// A module, and whether an attribute may suffix its name.
    Module { name: String, maybe_suffixed: bool },
}

/// The names a list's declarations claim, indexed so that a declaration is
/// checked against them in time proportional to its own claims.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Claims {
    /// Each value's own name, but an operator's, with how surely it binds.
    /// None starts `op_` ([`spelling`]).
    idents: HashMap<String, Sure>,
    operators: HashMap<Operator, Sure>,
    /// Whether a name some value claims beside its own starts `op_`, which
    /// may be an operator's compiled name.
    op_prefixed: bool,
    /// The names values claim beside their own, each with how surely.
    derived: HashMap<String, Sure>,
    /// The names types and exceptions claim, each with how surely.
    entity_names: HashMap<String, Sure>,
    /// Each module's name, and whether an attribute may suffix it.
    modules: HashMap<String, bool>,
    /// The names of the types with no type parameters, which suffix a
    /// module's.
    type_names: HashSet<String>,
}

/// Raises `map[key]` to `sure`.
fn raise<K: Eq + Hash>(map: &mut HashMap<K, Sure>, key: K, sure: Sure) {
    let slot = map.entry(key).or_insert(sure);
    *slot = (*slot).max(sure);
}

/// The names of a list's types with no type parameters, which suffix a
/// module's: the ones already claimed, and those a declaration adds.
#[derive(Clone, Copy)]
struct TypeNames<'a> {
    claimed: &'a HashSet<String>,
    added: &'a HashSet<String>,
}

impl TypeNames<'_> {
    fn contains(&self, name: &str) -> bool {
        self.claimed.contains(name) || self.added.contains(name)
    }
}

/// The names module `name` claims, given the list's type names.
fn module_names(
    name: &str,
    maybe_suffixed: bool,
    type_names: TypeNames<'_>,
) -> Vec<(String, Sure)> {
    let suffixed = format!("{name}Module");
    if type_names.contains(name) {
        vec![(suffixed, Sure::Certain)]
    } else if maybe_suffixed {
        vec![(name.to_owned(), Sure::May), (suffixed, Sure::May)]
    } else {
        vec![(name.to_owned(), Sure::Certain)]
    }
}

impl Claims {
    /// How surely `v` clashes with a value already claimed.
    fn value_clash(&self, v: &ValueClaims) -> Option<Sure> {
        let mut out = None;
        let mut hit = |s: Option<Sure>| out = out.max(s);
        match &v.name {
            Some(ValueName::Ident(i)) => {
                hit(self.idents.get(i.as_str()).copied());
                hit(self.derived.get(i.as_str()).copied());
            }
            Some(ValueName::Operator(o)) => {
                hit(self.operators.get(o).copied());
                if self.op_prefixed {
                    hit(Some(Sure::May));
                }
            }
            None => {}
        }
        for (n, sure) in &v.derived {
            hit(self.idents.get(n).map(|s| (*s).min(*sure)));
            if n.starts_with("op_") && !self.operators.is_empty() {
                hit(Some(Sure::May));
            }
        }
        out.map(|s| s.min(v.binds))
    }

    fn add_value(&mut self, v: &ValueClaims) {
        match &v.name {
            Some(ValueName::Ident(i)) => raise(&mut self.idents, i.as_str().to_owned(), v.binds),
            Some(ValueName::Operator(o)) => raise(&mut self.operators, o.clone(), v.binds),
            None => {}
        }
        for (n, sure) in &v.derived {
            raise(&mut self.derived, n.clone(), (*sure).min(v.binds));
            self.op_prefixed |= n.starts_with("op_");
        }
    }

    /// How surely a module other than one named `except` claims `name`,
    /// given type names `type_names`.
    fn module_claiming(
        &self,
        name: &str,
        except: Option<&str>,
        type_names: TypeNames<'_>,
    ) -> Option<Sure> {
        let mut out = None;
        let owners = [Some(name), name.strip_suffix("Module")];
        for owner in owners.into_iter().flatten().filter(|o| Some(*o) != except) {
            if let Some(&maybe_suffixed) = self.modules.get(owner) {
                let claimed = module_names(owner, maybe_suffixed, type_names)
                    .into_iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, s)| s);
                out = out.max(claimed);
            }
        }
        out
    }

    /// How surely an entity claiming `name` (surely `sure`) clashes with an
    /// entity already claimed, but a module named `except`.
    fn entity_clash(
        &self,
        name: &str,
        sure: Sure,
        except: Option<&str>,
        type_names: TypeNames<'_>,
    ) -> Option<Sure> {
        let claimed = self.entity_names.get(name).copied();
        claimed
            .max(self.module_claiming(name, except, type_names))
            .map(|s| s.min(sure))
    }

    /// The names F# keys `e` by among the entities of its module or
    /// namespace, each with how surely, given type names `type_names`: a
    /// type's and an exception's own, and a module's as suffixed.
    fn logical_names_of(e: &EntityClaims, type_names: TypeNames<'_>) -> Vec<(String, Sure)> {
        match e {
            EntityClaims::Type { logical, .. } => vec![(logical.clone(), Sure::Certain)],
            EntityClaims::Exception(name) => vec![(name.clone(), Sure::Certain)],
            EntityClaims::Module {
                name,
                maybe_suffixed,
            } => module_names(name, *maybe_suffixed, type_names),
        }
    }

    /// The names `e` claims, each with how surely, given type names
    /// `type_names`: the ones F# keys it by ([`Claims::logical_names_of`]),
    /// and the ones it compiles a type or an exception to.
    fn entity_names_of(e: &EntityClaims, type_names: TypeNames<'_>) -> Vec<(String, Sure)> {
        let mut names = Claims::logical_names_of(e, type_names);
        match e {
            EntityClaims::Type { renamed, .. } => {
                names.extend(renamed.iter().map(|n| (n.clone(), Sure::May)));
            }
            EntityClaims::Exception(name) => {
                names.push((format!("{name}Exception"), Sure::Certain));
            }
            EntityClaims::Module { .. } => {}
        }
        names
    }

    fn add_entity(&mut self, e: &EntityClaims) {
        match e {
            EntityClaims::Type {
                logical,
                plain,
                renamed,
            } => {
                raise(&mut self.entity_names, logical.clone(), Sure::Certain);
                for n in renamed {
                    raise(&mut self.entity_names, n.clone(), Sure::May);
                }
                if *plain {
                    self.type_names.insert(logical.clone());
                }
            }
            // An exception checks its compiled name against the entities
            // before it, but F# keys it by its name alone for the ones after.
            EntityClaims::Exception(name) => {
                raise(&mut self.entity_names, name.clone(), Sure::Certain);
            }
            EntityClaims::Module {
                name,
                maybe_suffixed,
            } => {
                self.modules.insert(name.clone(), *maybe_suffixed);
            }
        }
    }

    /// Adds one declaration's claims, or says why F#'s checker refuses them
    /// beside the ones already claimed, adding none.
    fn admit(
        &mut self,
        values: &[ValueClaims],
        entities: &[EntityClaims],
    ) -> Result<(), DeclRefusal> {
        let mut worst: Option<(Sure, DeclRefusal)> = None;
        let mut note = |sure: Option<Sure>, why: &dyn Fn(Sure) -> DeclRefusal| {
            if let Some(s) = sure
                && worst.as_ref().is_none_or(|(w, _)| s > *w)
            {
                worst = Some((s, why(s)));
            }
        };
        // The declaration's own claims, checked against each other as they
        // are added to a scratch index of their own.
        let mut own = Claims::default();
        for v in values {
            let sure = self.value_clash(v).max(own.value_clash(v));
            note(sure, &|s| match (&v.name, s) {
                (Some(name), Sure::Certain) => DeclRefusal::DuplicateValue(name.clone()),
                (Some(name), Sure::May) => DeclRefusal::MayDuplicateValue(name.clone()),
                (None, _) => DeclRefusal::WildcardMayClaimValue,
            });
            own.add_value(v);
        }
        let added: HashSet<String> = entities
            .iter()
            .filter_map(|e| match e {
                EntityClaims::Type {
                    logical,
                    plain: true,
                    ..
                } if !self.type_names.contains(logical) => Some(logical.clone()),
                _ => None,
            })
            .collect();
        let type_names = TypeNames {
            claimed: &self.type_names,
            added: &added,
        };
        let entity = |name: &str| {
            let name = name.to_owned();
            move |s: Sure| match s {
                Sure::Certain => DeclRefusal::DuplicateEntity(name.clone()),
                Sure::May => DeclRefusal::MayDuplicateEntity(name.clone()),
            }
        };
        for e in entities {
            if let EntityClaims::Module { name, .. } = e
                && (self.modules.contains_key(name) || own.modules.contains_key(name))
            {
                note(Some(Sure::Certain), &entity(name));
            }
            for (name, sure) in Claims::entity_names_of(e, type_names) {
                let clash = self
                    .entity_clash(&name, sure, None, type_names)
                    .max(own.entity_clash(&name, sure, None, type_names));
                note(clash, &entity(&name));
            }
            own.add_entity(e);
        }
        // A type with no type parameters suffixes an earlier module of its
        // name, which then claims `XModule`.
        for name in &added {
            if self.modules.contains_key(name) {
                let suffixed = format!("{name}Module");
                let clash = self
                    .entity_clash(&suffixed, Sure::Certain, Some(name), type_names)
                    .max(own.entity_clash(&suffixed, Sure::Certain, None, type_names));
                note(clash, &entity(&format!("{name}Module")));
            }
        }
        if let Some((_, why)) = worst {
            return Err(why);
        }
        values.iter().for_each(|v| self.add_value(v));
        entities.iter().for_each(|e| self.add_entity(e));
        Ok(())
    }
}

/// What a file's sections so far put in one namespace.
#[derive(Debug, Default)]
struct NamespaceScope {
    /// The names F# keys the namespace's entities by
    /// ([`Claims::logical_names_of`]), each with how surely.
    entities: HashMap<String, Sure>,
    /// The namespaces in it, each by its place in [`FileScope::namespaces`].
    namespaces: HashMap<String, usize>,
}

/// What a file's sections so far declare ([`Sections`]).
#[derive(Debug)]
struct FileScope {
    /// Every namespace the sections name, the file's root first. A
    /// namespace names the ones in it by their places here, not by holding
    /// them, so that neither walking a path nor letting the scope go takes
    /// stack for the path's depth.
    namespaces: Vec<NamespaceScope>,
    /// The names attributes may give the types of the `namespace global`
    /// sections, which the check of a later one reads. As in a list
    /// ([`Claims::add_entity`]), an exception's `XException` is not kept
    /// for the entities after it.
    renamed: HashSet<String>,
}

/// The surest clash found so far: how sure, and the name clashed over.
type Clash = Option<(Sure, String)>;

/// Keeps a clash over `name`, `sure` sure, if it is surer than `worst`.
fn note_clash(worst: &mut Clash, sure: Option<Sure>, name: &str) {
    if let Some(s) = sure
        && worst.as_ref().is_none_or(|(w, _)| s > *w)
    {
        *worst = Some((s, name.to_owned()));
    }
}

impl FileScope {
    /// The place of the file's root in [`FileScope::namespaces`].
    const ROOT: usize = 0;

    /// A file of no section.
    fn new() -> Self {
        FileScope {
            namespaces: vec![NamespaceScope::default()],
            renamed: HashSet::new(),
        }
    }

    /// Adds a section named `name` that declares `entities`, whose modules
    /// the types named `type_names` suffix, or says why F#'s checker refuses
    /// it after the sections added so far. A section refused leaves the
    /// scope unfit for another.
    fn add(
        &mut self,
        name: &NamespaceName,
        entities: &[EntityClaims],
        type_names: TypeNames<'_>,
    ) -> Result<(), DeclRefusal> {
        let mut worst: Clash = None;
        let logical = |e: &EntityClaims| Claims::logical_names_of(e, type_names);
        let scope = match name {
            NamespaceName::Global => {
                let root = &self.namespaces[Self::ROOT];
                for e in entities {
                    // Unlike the fold of a named section, this reads the
                    // names an entity compiles to as well. F# also refuses
                    // a module named, as written, as a module or namespace
                    // before it, which the names here already refuse: a
                    // module claims its name as written unless a type of
                    // its section takes that name.
                    for (name, sure) in Claims::entity_names_of(e, type_names) {
                        let entity = root.entities.get(&name).copied();
                        let renamed = self.renamed.contains(&name).then_some(Sure::May);
                        let namespace = root.namespaces.contains_key(&name);
                        let taken = entity.max(renamed).max(namespace.then_some(Sure::Certain));
                        note_clash(&mut worst, taken.map(|t| t.min(sure)), &name);
                    }
                }
                for e in entities {
                    if let EntityClaims::Type { renamed, .. } = e {
                        self.renamed.extend(renamed.iter().cloned());
                    }
                }
                Self::ROOT
            }
            NamespaceName::Named(path) => {
                let mut at = Self::ROOT;
                for segment in path.segments() {
                    let segment = segment.as_str();
                    let scope = &self.namespaces[at];
                    note_clash(&mut worst, scope.entities.get(segment).copied(), segment);
                    at = match scope.namespaces.get(segment) {
                        Some(&inner) => inner,
                        None => {
                            let inner = self.namespaces.len();
                            self.namespaces.push(NamespaceScope::default());
                            self.namespaces[at]
                                .namespaces
                                .insert(segment.to_owned(), inner);
                            inner
                        }
                    };
                }
                // The fold reads the names F# keys an entity by alone.
                let scope = &self.namespaces[at];
                for e in entities {
                    for (name, sure) in logical(e) {
                        let entity = scope.entities.get(&name).copied();
                        let namespace = scope.namespaces.contains_key(&name);
                        let taken = entity.max(namespace.then_some(Sure::Certain));
                        note_clash(&mut worst, taken.map(|t| t.min(sure)), &name);
                    }
                }
                at
            }
        };
        // A section's entities are compared with those of the sections
        // before it, not with each other: its own list has checked them.
        for e in entities {
            for (name, sure) in logical(e) {
                raise(&mut self.namespaces[scope].entities, name, sure);
            }
        }
        match worst {
            None => Ok(()),
            Some((Sure::Certain, name)) => Err(DeclRefusal::SectionsClash(name)),
            Some((Sure::May, name)) => Err(DeclRefusal::SectionsMayClash(name)),
        }
    }
}

/// The arguments an attribute is passed that may be `CompiledName`'s name or
/// `CompilationRepresentation`'s flags. Each of the two takes one argument,
/// by position or by name (`compiledName`, `flags`, which F# matches
/// exactly), and its one property is
/// read-only, so an attribute passed two by position, or one by position
/// and others by name, is neither, and of one passed arguments by name only
/// the one of those names may be.
fn renaming_args<V: Version>(a: &Attribute<V>) -> Vec<&Expr<V>> {
    let renaming = |name: &Ident| ["compiledName", "flags"].contains(&name.as_str());
    match &a.args {
        ConstructorArgs::Value(e) => vec![e],
        ConstructorArgs::List(Args::Empty | Args::Positional(_)) => Vec::new(),
        ConstructorArgs::List(Args::Named { positional, named }) if positional.is_empty() => named
            .as_slice()
            .iter()
            .filter(|arg| renaming(&arg.name))
            .map(|arg| &arg.value)
            .collect(),
        ConstructorArgs::List(Args::Named { .. }) => Vec::new(),
    }
}

/// Whether F# may read one of `attributes` as `CompiledName` naming what
/// they mark: by [`attribute_names`]'s reading, one is passed a string, or an
/// argument the tree cannot read, where `CompiledName` takes its name or
/// `CompilationRepresentation` its flags ([`renaming_args`]). The tree cannot
/// resolve an attribute's name (an abbreviation may name `CompiledName`
/// anything), so it reads every attribute so. That reading takes for
/// `CompiledName` some attributes no name makes it: one passed a string by
/// the name `flags`, or other arguments by name beside `compiledName`
/// (#1553).
fn may_be_compiled_name<V: Version>(attributes: &[Attribute<V>]) -> bool {
    attribute_names(attributes).map_or(true, |names| !names.is_empty())
}

/// The names attributes may give what they mark, each a string one is
/// passed where `CompiledName` takes its name, or the first attribute passed
/// an argument there that is not a constant, which the tree cannot read.
fn attribute_names<V: Version>(attributes: &[Attribute<V>]) -> Result<Vec<String>, DeclRefusal> {
    let mut out = Vec::new();
    for a in attributes {
        for arg in renaming_args(a) {
            match arg {
                Expr::Const(Const::String(s)) => out.push(s.clone()),
                Expr::Const(_) => {}
                _ => {
                    let name: Vec<&str> = a.name.segments().iter().map(Ident::as_str).collect();
                    return Err(DeclRefusal::UnreadableName(name.join(".")));
                }
            }
        }
    }
    Ok(out)
}

/// How F#'s checker spells a value's display name, from which it derives
/// its getter's and setter's (`get_` and `set_` before it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// Quoted in double backticks, so that neither it nor a name derived
    /// from it is the own name of a value the tree admits, which holds no
    /// backtick.
    Quoted,
    /// As the name itself or quoted, as F#'s own keyword list and identifier
    /// rules decide, which are not the printer's: F# quotes some names the
    /// printer writes plainly.
    PlainOrQuoted,
}

/// How F# spells `name`, or why the tree cannot say. A name it certainly
/// quotes holds an ASCII character no identifier does (any but a letter, a
/// digit, `_` and `'`). A name starting `op_` F# decodes as an operator's,
/// and one parenthesised after an optional `get_` or `set_` it may read as
/// an operator's or active pattern's display name (`(+)`, `(|A|_|)`) or a
/// getter's or setter's from one, so the tree cannot say what they claim.
/// Any other it spells as itself or quoted.
fn spelling(name: &Ident) -> Result<Spelling, DeclRefusal> {
    let s = name.as_str();
    let quoted = |c: char| c.is_ascii() && !(c.is_ascii_alphanumeric() || c == '_' || c == '\'');
    let display = s
        .strip_prefix("get_")
        .or_else(|| s.strip_prefix("set_"))
        .unwrap_or(s);
    let parenthesised = display.starts_with('(') && display.ends_with(')');
    if s.starts_with("op_") || parenthesised {
        Err(DeclRefusal::UnmodelledName(name.clone()))
    } else if s.chars().any(quoted) {
        Ok(Spelling::Quoted)
    } else {
        Ok(Spelling::PlainOrQuoted)
    }
}

/// How F# spells `name`, an operator's as an operator's, or why the tree
/// cannot say.
fn value_spelling(name: &ValueName) -> Result<Option<Spelling>, DeclRefusal> {
    match name {
        ValueName::Ident(i) => spelling(i).map(Some),
        ValueName::Operator(_) => Ok(None),
    }
}

impl<V: Version> ModuleDecl<V> {
    /// The names of the types with no type parameters the declaration
    /// defines.
    fn plain_type_names(&self) -> Vec<String> {
        match self {
            ModuleDecl::Types(defs) => defs
                .as_slice()
                .iter()
                .filter(|t| t.typars.is_empty())
                .map(|t| t.name.as_str().to_owned())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The values the declaration binds and the entities it defines, or why
    /// the tree cannot say what they claim.
    fn claims(&self) -> Result<(Vec<ValueClaims>, Vec<EntityClaims>), DeclRefusal> {
        let mut values = Vec::new();
        let mut entities = Vec::new();
        match self {
            ModuleDecl::Let(group) => {
                for b in group.bindings().as_slice() {
                    b.claims(&mut values)?;
                }
            }
            ModuleDecl::Types(defs) => {
                for t in defs.as_slice() {
                    let name = t.name.as_str();
                    entities.push(EntityClaims::Type {
                        logical: match t.typars.len() {
                            0 => name.to_owned(),
                            n => format!("{name}`{n}"),
                        },
                        plain: t.typars.is_empty(),
                        renamed: attribute_names(&t.attributes)?,
                    });
                }
            }
            ModuleDecl::Exception(e) => {
                entities.push(EntityClaims::Exception(e.name().as_str().to_owned()))
            }
            ModuleDecl::NestedModule(m) => entities.push(EntityClaims::Module {
                name: m.name.as_str().to_owned(),
                maybe_suffixed: m.attributes.iter().any(|a| {
                    renaming_args(a)
                        .into_iter()
                        .any(|e| !matches!(e, Expr::Const(_)))
                }),
            }),
            ModuleDecl::Expr(_)
            | ModuleDecl::Open(_)
            | ModuleDecl::ModuleAbbrev { .. }
            | ModuleDecl::Extension(_) => {}
        }
        Ok((values, entities))
    }
}

impl<V: Version> Binding<V> {
    /// Adds the values the binding binds to `out`, or says why the tree
    /// cannot say what they claim.
    fn claims(&self, out: &mut Vec<ValueClaims>) -> Result<(), DeclRefusal> {
        let attributes = attribute_names(&self.attributes)?;
        let renamed = || attributes.iter().map(|n| (n.clone(), Sure::May));
        match &self.head {
            BindingHead::Name {
                is_mutable, name, ..
            } => {
                let mut derived: Vec<(String, Sure)> = renamed().collect();
                // F# may compile the value as a property, whose accessors'
                // names it derives from a display name the tree cannot
                // spell for certain.
                if let (ValueName::Ident(i), Some(Spelling::PlainOrQuoted)) =
                    (name, value_spelling(name)?)
                {
                    derived.push((format!("get_{}", i.as_str()), Sure::May));
                    if *is_mutable {
                        derived.push((format!("set_{}", i.as_str()), Sure::May));
                    }
                }
                out.push(ValueClaims {
                    name: Some(name.clone()),
                    binds: Sure::Certain,
                    derived,
                });
            }
            BindingHead::Function { name, .. } => {
                value_spelling(name)?;
                out.push(ValueClaims {
                    name: Some(name.clone()),
                    binds: Sure::Certain,
                    derived: renamed().collect(),
                });
            }
            BindingHead::Pattern(p) => {
                // F# gives a recursive `_` binding a value, which an
                // attribute may rename; the binding cannot see whether a
                // module around it makes it recursive.
                if matches!(p.pat(), Pat::Wildcard) && !attributes.is_empty() {
                    out.push(ValueClaims {
                        name: None,
                        binds: Sure::May,
                        derived: renamed().collect(),
                    });
                }
                let mut names: Vec<Ident> = Vec::new();
                p.pat().names(&mut names);
                let mut seen = HashSet::new();
                for n in names.into_iter().filter(|n| seen.insert(n.clone())) {
                    let getter = match spelling(&n)? {
                        Spelling::PlainOrQuoted => Some((format!("get_{}", n.as_str()), Sure::May)),
                        Spelling::Quoted => None,
                    };
                    out.push(ValueClaims {
                        name: Some(ValueName::Ident(n)),
                        binds: Sure::May,
                        derived: getter.into_iter().chain(renamed()).collect(),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Whether F# may read two of a recursive group's values `names` as one
/// name: one name twice, or an operator beside an identifier starting `op_`,
/// which may be its compiled name.
fn names_one_twice<'a>(names: impl IntoIterator<Item = &'a ValueName>) -> bool {
    let mut seen = HashSet::new();
    let (mut operator, mut op_prefixed) = (false, false);
    for name in names {
        if !seen.insert(name) {
            return true;
        }
        match name {
            ValueName::Operator(_) => operator = true,
            ValueName::Ident(i) => op_prefixed |= i.as_str().starts_with("op_"),
        }
        if operator && op_prefixed {
            return true;
        }
    }
    false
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
                BindingHead::Pattern(p) => matches!(p.pat(), Pat::Wildcard),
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
        let names = self.as_slice().iter().filter_map(|b| match &b.head {
            BindingHead::Name { name, .. } | BindingHead::Function { name, .. } => Some(name),
            BindingHead::Pattern(_) => None,
        });
        !names_one_twice(names)
            && self.as_slice().iter().all(|b| match &b.head {
                BindingHead::Name { is_mutable, .. } => !b.is_inline && !(*is_mutable && is_rec),
                BindingHead::Function { .. } => true,
                BindingHead::Pattern(p) => {
                    !b.is_inline && !(is_rec && !matches!(p.pat(), Pat::Wildcard))
                }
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

/// One binding of a `let` group. F#'s checker refuses `CompiledName` on a
/// binding that binds several values, which it would give one compiled name
/// (FS0755), so [`Binding::new`] refuses a pattern that may bind two names or
/// more (`may_bind_several`) marked by an attribute that may be
/// `CompiledName` (`may_be_compiled_name`). The tree cannot resolve either
/// name, so the refusal is sound, not exact: it refuses an attribute that is
/// not `CompiledName`, passed a string or an argument the tree cannot read
/// where `may_be_compiled_name` looks for one, and a pattern whose
/// capitalised name resolves to a union case or a literal, binding nothing
/// (#1553). It refuses at every version, as the checker's rule reads none,
/// though the compilers that take a version below 8.0 predate the rule
/// (#1554).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding<V: Version> {
    attributes: Vec<Attribute<V>>,
    is_inline: bool,
    head: BindingHead<V>,
    body: Expr<V>,
}

impl<V: Version> Binding<V> {
    /// The binding, or why not and its parts back if F#'s checker refuses
    /// it.
    #[allow(clippy::type_complexity)]
    pub fn new(
        attributes: Vec<Attribute<V>>,
        is_inline: bool,
        head: BindingHead<V>,
        body: Expr<V>,
    ) -> Result<
        Self,
        (
            DeclRefusal,
            Box<(Vec<Attribute<V>>, bool, BindingHead<V>, Expr<V>)>,
        ),
    > {
        if let BindingHead::Pattern(p) = &head
            && may_bind_several(p.pat())
            && may_be_compiled_name(&attributes)
        {
            return Err((
                DeclRefusal::RenamesSeveralValues,
                Box::new((attributes, is_inline, head, body)),
            ));
        }
        Ok(Binding {
            attributes,
            is_inline,
            head,
            body,
        })
    }

    pub fn attributes(&self) -> &[Attribute<V>] {
        &self.attributes
    }

    pub fn is_inline(&self) -> bool {
        self.is_inline
    }

    pub fn head(&self) -> &BindingHead<V> {
        &self.head
    }

    pub fn body(&self) -> &Expr<V> {
        &self.body
    }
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
        params: Params<V>,
    },
    /// `let (p) = …`: a pattern, printed parenthesised so that `Some x`
    /// destructures rather than defining a function called `Some`. `_` is
    /// printed bare, as F# refuses a parenthesised head in a recursive group
    /// (FS3521) but not `let rec _ = …`.
    Pattern(LinearPat<V>),
}

/// A type definition, one of a `type … and …` group. F#'s checker refuses a
/// type parameter declared twice (FS0037), an abbreviation that does not use
/// every one it declares (FS0035), a record field or union case declared
/// twice (FS0037), a `_` in a type (FS0715), a type parameter it does not
/// declare (FS0039), an interface implemented twice (FS0888) or before F# 5 at
/// two types (FS3350), and from F# 9 a union case named as a case's tester
/// property (FS0023) or two cases with one tester (FS0438), so
/// [`TypeDefn::new`] refuses them. Two interfaces are one to it if they are
/// written alike: F# reports two that only it can tell are one, `I` and `M.I`,
/// or may be, `G<int>` and `G<'t>`. It does not check a name a member takes:
/// F# reports one it refuses, and overloads a method by types the tree does
/// not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDefn<V: Version> {
    attributes: Vec<Attribute<V>>,
    access: Option<Access>,
    name: EntityName,
    typars: Vec<TyparName>,
    repr: TypeRepr<V>,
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
    /// A type implements an interface twice (FS0888).
    DuplicateInterface(NamedType),
    /// A type implements this generic interface at two types, which F# takes
    /// from 5.0 (FS3350).
    InterfaceAtTwoTypes(LongIdent),
    /// Two parameters of an abstract slot have this name (FS3550).
    DuplicateParameter(Ident),
    /// This parameter is optional, in an abstract slot that takes its arguments
    /// in two groups or more (FS0440).
    OptionalInCurried(Ident),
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
    /// This value claims a name that a value before it in the list, or
    /// beside it in its declaration, claims too, which F#'s checker refuses
    /// (FS0037) ([`ModuleDecls`]). The name it shares may be one it derives,
    /// such as its getter's.
    DuplicateValue(ValueName),
    /// This value may claim a name that a value before it in the list, or
    /// beside it in its declaration, claims too: what one claims depends on
    /// what the tree cannot see, such as what an attribute names or whether a
    /// pattern's name binds ([`ModuleDecls`]).
    MayDuplicateValue(ValueName),
    /// A `_` binding is marked by an attribute that may be `CompiledName`
    /// naming a value before it in the list, or beside it in its
    /// declaration. F# gives a recursive `_` binding a value, which the
    /// attribute renames, and refuses two values of one name (FS0037); the
    /// tree cannot see whether the binding is recursive, nor what the
    /// attribute is ([`ModuleDecls`]).
    WildcardMayClaimValue,
    /// Two entities of one list (types, exceptions or modules) claim this
    /// name, which F#'s checker refuses (FS0037) ([`ModuleDecls`]).
    DuplicateEntity(String),
    /// Two entities of one list may claim this name: what one claims depends
    /// on what an attribute names ([`ModuleDecls`]).
    MayDuplicateEntity(String),
    /// A value or type is marked by this attribute, passed an argument the
    /// tree cannot read where `CompiledName` takes its name, so that it may
    /// be `CompiledName` naming anything ([`ModuleDecls`]).
    UnreadableName(String),
    /// A value is given this name, whose display name F#'s checker compares,
    /// and derives a getter's from, but which the tree cannot say how F#
    /// spells: one starting `op_`, which F# decodes as an operator's, and
    /// one that may be an operator's display name or a getter's from it,
    /// parenthesised ([`ModuleDecls`]).
    UnmodelledName(Ident),
    /// A pattern binding that may bind several values is marked by an
    /// attribute that may be `CompiledName`, which can name only one
    /// (FS0755) ([`Binding::new`]).
    RenamesSeveralValues,
    /// Two of a file's `namespace` sections give one namespace two entities
    /// of this name, or an entity and a namespace of it, which F#'s checker
    /// refuses (FS0247 to FS0250 and FS3889, or FS0037 at the file's root)
    /// ([`Sections`]).
    SectionsClash(String),
    /// Two of a file's `namespace` sections may give one namespace two
    /// entities of this name, or an entity and a namespace of it: what an
    /// entity is named depends on what an attribute names ([`Sections`]).
    SectionsMayClash(String),
}

impl<V: Version> TypeDefn<V> {
    /// The definition, or why F#'s checker refuses it.
    pub fn new(
        attributes: Vec<Attribute<V>>,
        access: Option<Access>,
        name: EntityName,
        typars: Vec<TyparName>,
        repr: TypeRepr<V>,
    ) -> Result<Self, DeclRefusal> {
        if let Some(t) = first_duplicate(typars.iter()) {
            return Err(DeclRefusal::DuplicateTypar(t.clone()));
        }
        if let Some(t) = repr.typars().into_iter().find(|t| !typars.contains(t)) {
            return Err(DeclRefusal::UndeclaredTypar(t));
        }
        if repr.interfaces().flat_map(|i| &i.args).any(Type::has_anon) {
            return Err(DeclRefusal::AnonymousType);
        }
        if let Some(i) = first_duplicate(repr.interfaces()) {
            return Err(DeclRefusal::DuplicateInterface(i.clone()));
        }
        if !V::LANGUAGE.supports(LanguageFeature::InterfacesWithMultipleGenericInstantiation) {
            // Two of one name and as many arguments differ in the arguments.
            let mut generic = HashSet::new();
            for NamedType { name, args } in repr.interfaces() {
                if !generic.insert((name, args.len())) {
                    return Err(DeclRefusal::InterfaceAtTwoTypes(name.clone()));
                }
            }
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
            TypeRepr::Record { fields, .. } => {
                if fields.as_slice().iter().any(|f| f.ty.has_anon()) {
                    return Err(DeclRefusal::AnonymousType);
                }
                if let Some(f) = first_duplicate(fields.as_slice().iter().map(|f| &f.name)) {
                    return Err(DeclRefusal::DuplicateField(f.clone()));
                }
            }
            TypeRepr::Union { cases, .. } => {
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
            TypeRepr::Slots(_) => {}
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

    pub fn repr(&self) -> &TypeRepr<V> {
        &self.repr
    }
}

/// The first item of `items` equal to an earlier one.
fn first_duplicate<'a, T: Eq + Hash + 'a>(items: impl Iterator<Item = &'a T>) -> Option<&'a T> {
    let mut seen: HashSet<&T> = HashSet::new();
    items.into_iter().find(|item| !seen.insert(item))
}

/// What a type definition defines, with its members if F# takes any: an
/// abbreviation has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRepr<V: Version> {
    /// `type T = int list`
    Abbrev(Type),
    /// `type T = { A : int }`
    Record {
        fields: Vec1<RecordField<V>>,
        members: Vec<TypeMember<V>>,
    },
    /// `type T = | A of int | B`
    Union {
        cases: Vec1<UnionCase>,
        members: Vec<TypeMember<V>>,
    },
    /// A type of abstract slots alone. F# makes it an interface, or a class if
    /// it is marked `AbstractClass`.
    Slots(Vec1<AbstractSlot<V>>),
}

impl<V: Version> TypeRepr<V> {
    /// What the definition holds after its fields or cases, in order.
    pub fn members(&self) -> &[TypeMember<V>] {
        match self {
            TypeRepr::Abbrev(_) | TypeRepr::Slots(_) => &[],
            TypeRepr::Record { members, .. } | TypeRepr::Union { members, .. } => members,
        }
    }

    /// The interfaces the definition implements, in order.
    fn interfaces(&self) -> impl Iterator<Item = &NamedType> {
        self.members().iter().filter_map(|m| match m {
            TypeMember::Interface(i) => Some(&i.interface),
            TypeMember::Member(_) => None,
        })
    }

    /// The type variables the definition must declare: those the fields',
    /// cases', abbreviated or implemented types use. F# makes one that only a
    /// member or a method's slot uses its own, and reports one a property's
    /// slot uses.
    fn typars(&self) -> Vec<TyparName> {
        let mut used = Vec::new();
        match self {
            TypeRepr::Abbrev(ty) => ty.typars(&mut used),
            TypeRepr::Record { fields, .. } => fields
                .as_slice()
                .iter()
                .for_each(|f| f.ty.typars(&mut used)),
            TypeRepr::Union { cases, .. } => cases
                .as_slice()
                .iter()
                .flat_map(|c| &c.fields)
                .for_each(|f| f.ty.typars(&mut used)),
            TypeRepr::Slots(_) => {}
        }
        self.interfaces()
            .flat_map(|i| &i.args)
            .for_each(|arg| arg.typars(&mut used));
        used
    }
}

/// What a record or a union holds after its fields or cases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeMember<V: Version> {
    /// A member of the type's own.
    Member(Member<V>),
    /// `interface I with …`
    Interface(InterfaceImpl<V>),
}

/// An interface and the members that implement it, of a type, `interface I<int>
/// with <members>`, or an object expression, `{ new I<int> with <members> }`.
///
/// A member of one is reached through the interface alone. The tree knows
/// nothing of the interface's slots, so it checks no member against them, nor
/// that every slot has one: F# reports each that does not fit (FS0366, FS0856,
/// FS0859 and others).
///
/// The members are an instance's: F# 7's static slots, which a static one
/// implements, are not in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceImpl<V: Version> {
    pub interface: NamedType,
    /// With none, `interface I` or `{ new I }`, for an interface that needs
    /// nothing implemented. The tree does not hold `interface I with` and no
    /// members, which F# checks against the slots of `I` where it skips
    /// `interface I`; in an object expression F# refuses that `with` (FS0010).
    pub members: Vec<InstanceMember<V>>,
}

/// A type that is a name, applied to arguments or not, `I` or `G<int>`. An
/// implementation is of one, as F# takes no other type there (FS0887).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NamedType {
    pub name: LongIdent,
    pub args: Vec<Type>,
}

/// `type A.T<'a, 'b> with <members>`: members added to a type defined before.
///
/// F# makes them the type's own where it is defined in the same file and the
/// same namespace or module, and otherwise compiles them to functions of the
/// module the extension is in. The tree does not say which, as the text does
/// not, and checks nothing of the type: F# reports one it does not find, one
/// with another number of parameters (FS0957), one it does not extend, such as
/// an abbreviation (FS0964), and one defined elsewhere than the namespace the
/// extension stands directly in (FS0644). A parameter named twice F# refuses
/// whatever the type is (FS0037), so [`TypeExtension::new`] does. It takes no
/// attributes (FS3246).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeExtension<V: Version> {
    name: LongIdent,
    typars: Vec<TyparName>,
    members: Vec1<Member<V>>,
}

impl<V: Version> TypeExtension<V> {
    /// The extension of the type `name` that calls its parameters `typars`, in
    /// order, or why F#'s checker refuses it.
    pub fn new(
        name: LongIdent,
        typars: Vec<TyparName>,
        members: Vec1<Member<V>>,
    ) -> Result<Self, DeclRefusal> {
        if let Some(t) = first_duplicate(typars.iter()) {
            return Err(DeclRefusal::DuplicateTypar(t.clone()));
        }
        Ok(TypeExtension {
            name,
            typars,
            members,
        })
    }

    pub fn name(&self) -> &LongIdent {
        &self.name
    }

    /// The names the members use for the type's parameters, in order.
    pub fn typars(&self) -> &[TyparName] {
        &self.typars
    }

    pub fn members(&self) -> &[Member<V>] {
        self.members.as_slice()
    }
}

/// An abstract slot, `abstract M : x : a * ?y : b -> t`.
///
/// `ty` is what the slot gives, a function only if it is one the slot gives:
/// `a -> (b -> t)` takes one argument, and `a -> b -> t` two in turn.
///
/// The tree checks neither the name, which F# reports if it refuses it beside
/// another slot's, nor the types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbstractSlot<V: Version> {
    pub attributes: Vec<Attribute<V>>,
    pub name: Ident,
    pub params: SlotParams<V>,
    pub ty: Type,
}

/// A slot's parameters: curried groups, each a list of them. With none the slot
/// is a property, and with any a method; one group of `unit` alone is no
/// argument.
///
/// How they are grouped is part of what a slot compiles to, and [`Type`] does
/// not say it: `a * b -> t` takes two arguments and `(a * b) -> t` one.
///
/// F# refuses a name two of them have (FS3550), and an optional one in a slot of
/// two groups or more (FS0440).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotParams<V: Version>(Vec<Vec1<SlotParam<V>>>);

impl<V: Version> SlotParams<V> {
    /// `groups`, or why F#'s checker refuses them.
    pub fn new(groups: Vec<Vec1<SlotParam<V>>>) -> Result<Self, DeclRefusal> {
        let labels = || {
            let params = groups.iter().flat_map(|group| group.as_slice());
            params.filter_map(|param| param.label.as_ref())
        };
        if let Some(name) = first_duplicate(labels().map(|label| &label.name)) {
            return Err(DeclRefusal::DuplicateParameter(name.clone()));
        }
        if let (2.., Some(label)) = (groups.len(), labels().find(|label| label.is_optional)) {
            return Err(DeclRefusal::OptionalInCurried(label.name.clone()));
        }
        Ok(SlotParams(groups))
    }

    /// No parameters: a property's.
    pub fn none() -> Self {
        SlotParams(Vec::new())
    }

    pub fn groups(&self) -> &[Vec1<SlotParam<V>>] {
        &self.0
    }
}

/// A parameter of an abstract slot, `int` or `[<A>] ?x : int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotParam<V: Version> {
    pub label: Option<ParamLabel<V>>,
    pub ty: Type,
}

/// What a slot calls a parameter, `[<A>] ?x`. Only one with a name has
/// attributes, as F# refuses them of one without (FS0640), or is optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamLabel<V: Version> {
    /// The tree does not check them: F# reports each it refuses on a parameter.
    pub attributes: Vec<Attribute<V>>,
    /// Whether a call may leave it out, `?x`. The parameter's type is that of the
    /// value it is given, which F# makes an option of.
    pub is_optional: bool,
    pub name: Ident,
}

/// A member of a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Member<V: Version> {
    /// `static member M … = e`
    Static(MemberDefn<V>),
    /// `member this.M … = e`
    Instance(InstanceMember<V>),
}

impl<V: Version> Member<V> {
    /// What it defines, but for its self identifier.
    pub fn defn(&self) -> &MemberDefn<V> {
        match self {
            Member::Static(member) => member,
            Member::Instance(of) => &of.member,
        }
    }
}

/// `member this.M … = e`: a member and what it calls the value it is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceMember<V: Version> {
    pub self_id: SelfId<V>,
    pub member: MemberDefn<V>,
}

/// What an instance member calls the value it is a member of.
///
/// The tree does not check it against the member's parameters. F# reports an
/// argument of the same name (FS0038), and a pattern that binds the name inside
/// an argument, `member this.M ((this, x)) = …`, shadows the instance in the
/// body, as a `let` there would.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfId<V: Version> {
    /// `this`, or any other name.
    Name(Ident),
    /// `_`, which names nothing (F# 4.7).
    Underscore(V::SingleUnderscorePattern),
}

/// `M (a, b) (c) : t = e`: a member but for what makes it static or an
/// instance's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberDefn<V: Version> {
    pub attributes: Vec<Attribute<V>>,
    pub name: Ident,
    pub params: MemberParams<V>,
    /// The type written on the member. It is not [`Expr::Typed`] of the
    /// body: the members of a type are checked together, and a use of this
    /// one before F# has checked its body is checked against this type.
    pub return_type: Option<Type>,
    pub body: Expr<V>,
}

/// A member's parameters: curried groups, each a list of arguments. With none
/// the member is a property, and with any a method.
///
/// How the arguments are grouped is part of what a member compiles to, so
/// `M (a, b)`, `M ((a, b))` and `M (a) (b)` are three values here, where a
/// function's parameters ([`Params`]) are only patterns.
///
/// They share one set of names, as a function's do ([`Params`]), and the tree
/// refuses the same ones: a group is read as the tuple of its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberParams<V: Version>(Vec<ParamGroup<V>>);

/// One group of a member's parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamGroup<V: Version> {
    /// `()`. Alone it is no argument, and among others an argument of type
    /// `unit`.
    Unit,
    /// `(a, b)`. An argument `()` is one of type `unit`, `(())`, and a tuple
    /// alone is one argument, `((a, b))`.
    Args(Vec1<Pat<V>>),
}

impl<V: Version> ParamGroup<V> {
    /// The group's arguments.
    pub fn args(&self) -> &[Pat<V>] {
        match self {
            ParamGroup::Unit => &[],
            ParamGroup::Args(args) => args.as_slice(),
        }
    }
}

impl<V: Version> MemberParams<V> {
    /// `groups`, or why not and `groups` back if FCS might refuse them
    /// (`params_refusal`).
    pub fn new(groups: Vec<ParamGroup<V>>) -> Result<Self, (PatRefusal, Vec<ParamGroup<V>>)> {
        let args: Vec<&[Pat<V>]> = groups.iter().map(ParamGroup::args).collect();
        match params_refusal(&args) {
            Ok(()) => Ok(MemberParams(groups)),
            Err(why) => Err((why, groups)),
        }
    }

    /// No parameters: a property's.
    pub fn none() -> Self {
        MemberParams(Vec::new())
    }

    pub fn groups(&self) -> &[ParamGroup<V>] {
        &self.0
    }

    pub fn into_groups(self) -> Vec<ParamGroup<V>> {
        self.0
    }
}

/// A record type's field, `[<A>] mutable X : t`.
///
/// The tree does not check its attributes: F# reports each it refuses on a
/// field, and one names nothing the definition makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordField<V: Version> {
    pub attributes: Vec<Attribute<V>>,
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

/// What takes type arguments: F# reads `<` as opening them only straight after
/// a name, and `(f)<int>` as a comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeAppHead<V: Version> {
    /// `f` or `A.B.f`.
    Name(LongIdent),
    /// `(e).M`, as [`Expr::FieldGet`].
    Member { expr: Box<Expr<V>>, name: Ident },
}

impl<V: Version> Expr<V> {
    /// Whether `self` starts with a [`Expr::TypeApp`], as `C<int>` and
    /// `C<int>.A.B` do. F# reads a member of one in parentheses as a member of
    /// a value, and `C<int>` or `C<int>.A` may be a type.
    pub fn starts_with_type_app(&self) -> bool {
        let mut e = self;
        while let Expr::FieldGet { expr, .. } = e {
            e = expr;
        }
        matches!(e, Expr::TypeApp { .. })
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
    /// with a tuple argument is printed `f ((a, b))`, and `f ()` with a
    /// [`Const::Unit`] one `f (())`. The call of a method with no arguments,
    /// `f ()`, is an [`Expr::MethodApp`].
    App {
        func: Box<Expr<V>>,
        arg: Box<Expr<V>>,
    },
    /// `f (a, b, x = c)`, `f ()`: `func` applied to an argument list, as a
    /// method is called.
    MethodApp {
        func: Box<Expr<V>>,
        args: Args<V>,
    },
    /// `new T<int> (a, b)`: an object of the type `T`. A constructor is called
    /// without the `new` too, as [`Expr::App`] and [`Expr::MethodApp`] of the
    /// type's name, of which F# warns where the type is disposable (FS0760).
    New {
        ty: NamedType,
        args: Box<ConstructorArgs<V>>,
    },
    /// `-x`: an operator applied before its operand. It applies
    /// [`PrefixOperator::applies`], `~-` for `-`, so it is not
    /// `App { func: OpValue(-), arg }`, which subtracts from `arg`. The
    /// literal `-1` is a [`Const`] of its own, not `-` applied to `1`: the two
    /// differ where `~-` is defined anew.
    Prefix {
        op: PrefixOperator,
        arg: Box<Expr<V>>,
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
    /// `(e).[(i)]`: one index into a value, passed whole, so a tuple is one
    /// index that is a pair, as [`Expr::App`]'s argument is.
    Index {
        expr: Box<Expr<V>>,
        index: Box<Expr<V>>,
    },
    /// `(e).[(a) .. (b)]`: a slice of a value, from its start or to its end
    /// where a bound is left out, and all of it, `(e).[*]`, where both are. A
    /// range is no expression, so a slice is no [`Expr::Index`].
    Slice {
        expr: Box<Expr<V>>,
        from: Option<Box<Expr<V>>>,
        to: Option<Box<Expr<V>>>,
    },
    /// `{ new I with <members> }`: a value of the interface `I`. As it is no
    /// type of the program's, the interface may be at a `_` or at a type
    /// variable nothing declares.
    Object(Box<InterfaceImpl<V>>),
    /// `f<int>`, `(e).M<int>`: a name given its type arguments. What it names
    /// may be a type, as in `C<int> ()` and `C<int>.S`.
    TypeApp {
        head: TypeAppHead<V>,
        args: Vec1<Type>,
    },
    /// `a.b <- v`
    Set {
        target: LongIdent,
        value: Box<Expr<V>>,
    },
    /// `fun p1 p2 -> e`
    Lambda {
        params: Params<V>,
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
        pat: LinearPat<V>,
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

/// `let! p = e`, and any `and! q = f`. Their patterns share one set of
/// names, so F#'s checker refuses one name bound twice among them (FS0038),
/// and an or-pattern among them whose sides bind different names (FS0018).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetBang<V: Version, K: Context> {
    gate: K::Bang,
    pat: Pat<V>,
    value: Expr<V>,
    ands: Vec<AndBang<V>>,
}

impl<V: Version, K: Context> LetBang<V, K> {
    /// `let! pat = value` and `ands`, or why not and them back if F#'s
    /// checker refuses their patterns.
    #[allow(clippy::type_complexity)]
    pub fn new(
        gate: K::Bang,
        pat: Pat<V>,
        value: Expr<V>,
        ands: Vec<AndBang<V>>,
    ) -> Result<Self, (PatRefusal, Box<(Pat<V>, Expr<V>, Vec<AndBang<V>>)>)> {
        match Bound::refusal(bound_apart(
            std::iter::once(&pat).chain(ands.iter().map(|a| &a.pat)),
            Counted::Bound,
        )) {
            Ok(()) => Ok(LetBang {
                gate,
                pat,
                value,
                ands,
            }),
            Err(why) => Err((why, Box::new((pat, value, ands)))),
        }
    }

    pub fn gate(&self) -> K::Bang {
        self.gate
    }

    pub fn pat(&self) -> &Pat<V> {
        &self.pat
    }

    pub fn value(&self) -> &Expr<V> {
        &self.value
    }

    pub fn ands(&self) -> &[AndBang<V>] {
        &self.ands
    }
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
        // `-(x)` at the start of a line is a statement of its own, not the
        // right operand of a `-` continuing the statement before it.
        Expr::Prefix { .. }
        | Expr::Const(_)
        | Expr::Null
        | Expr::Name(_)
        | Expr::App { .. }
        | Expr::MethodApp { .. }
        | Expr::Tuple(_)
        | Expr::List(_)
        | Expr::Array(_)
        | Expr::Record { .. }
        | Expr::FieldGet { .. }
        | Expr::Index { .. }
        | Expr::Slice { .. }
        | Expr::New { .. }
        | Expr::Object(_)
        | Expr::TypeApp { .. }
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
        pat: LinearPat<V>,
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
    pub pat: LinearPat<V>,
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
    pub pat: LinearPat<V>,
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
    /// `A.B e1 e2 p`: a union case, an exception or an active pattern
    /// applied to its arguments, an active pattern's before its last
    /// (`exprs`) apart from the last.
    Ctor {
        name: LongIdent,
        exprs: Vec<ExprArg<V>>,
        last: Box<Pat<V>>,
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
    ///
    /// The walk keeps its own stack of what is left to read, as
    /// [`bound_apart`] does, so the stack it needs does not grow with the
    /// pattern's depth.
    fn names(&self, out: &mut Vec<Ident>) {
        /// What is left to read, the next on top.
        enum Left<'a, V: Version> {
            Pat(&'a Pat<V>),
            Alias(&'a VarName),
        }
        let mut left = vec![Left::Pat(self)];
        while let Some(next) = left.pop() {
            let pat = match next {
                Left::Pat(pat) => pat,
                Left::Alias(alias) => {
                    out.push(alias.ident().clone());
                    continue;
                }
            };
            match pat {
                Pat::Name(path) => {
                    if let [only] = path.segments() {
                        out.push(only.clone());
                    }
                }
                Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
                Pat::Ctor { exprs, last, .. } => {
                    left.push(Left::Pat(last));
                    left.extend(exprs.iter().rev().map(|e| Left::Pat(e.pat())));
                }
                Pat::Tuple(ps) | Pat::Ands(ps) => {
                    left.extend(ps.as_slice().iter().rev().map(Left::Pat));
                }
                Pat::List(ps) | Pat::Array(ps) => left.extend(ps.iter().rev().map(Left::Pat)),
                Pat::Cons { head, tail } => left.extend([Left::Pat(tail), Left::Pat(head)]),
                Pat::Typed { pat, .. } => left.push(Left::Pat(pat)),
                Pat::As { pat, alias } => {
                    left.push(match alias {
                        AsAlias::Var(v) => Left::Alias(v),
                        AsAlias::Pat(a) => Left::Pat(a.pat()),
                    });
                    left.push(Left::Pat(pat));
                }
                Pat::Or(l, r) => left.extend([Left::Pat(r), Left::Pat(l)]),
                Pat::Record(fields) => {
                    left.extend(fields.as_slice().iter().rev().map(|(_, p)| Left::Pat(p)));
                }
            }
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
            Pat::Ctor { exprs, last, .. } => exprs.iter().any(|e| one(e.pat())) || one(last),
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

/// An argument a constructor pattern takes before its last, `e` in `A e p`:
/// an active pattern's, which F# reads as an expression written in a
/// pattern's syntax. [`ExprArg::new`] refuses a pattern F# does not read as
/// one (FS0723), and reads no scope to do so: of everything the name of a
/// constructor pattern of two arguments or more is known to resolve to, F#
/// accepts only an active pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprArg<V: Version>(Pat<V>);

impl<V: Version> ExprArg<V> {
    /// `pat` as an argument before the last, or `pat` back if F# does not
    /// read it as an expression.
    pub fn new(pat: Pat<V>) -> Result<Self, Box<Pat<V>>> {
        if reads_as_expression(&pat) {
            Ok(ExprArg(pat))
        } else {
            Err(Box::new(pat))
        }
    }

    /// The argument, in the pattern's syntax it is written in.
    pub fn pat(&self) -> &Pat<V> {
        &self.0
    }
}

/// Whether F# reads `pat` as an expression where an active pattern takes
/// one. FCS parses the argument as a pattern and converts it
/// (`ConvSynPatToSynExpr`): a name, a constant and `null` are each an
/// expression; a tuple, a list, an array and a type annotation are one of
/// their parts, each converted; a constructor applied to arguments is an
/// application of them all, the last included; and every other pattern is
/// refused.
fn reads_as_expression<V: Version>(pat: &Pat<V>) -> bool {
    match pat {
        Pat::Name(_) | Pat::Const(_) | Pat::Null => true,
        Pat::Tuple(ps) => ps.as_slice().iter().all(reads_as_expression),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().all(reads_as_expression),
        Pat::Typed { pat, .. } => reads_as_expression(pat),
        // The arguments before the last are read so already.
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

/// Why the tree refuses the patterns of a site, which F#'s checker refuses.
/// A site that has both is refused as [`PatRefusal::BoundTwice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PatRefusal {
    /// A name bound twice (FS0038).
    BoundTwice,
    /// An or-pattern whose two sides bind different names (FS0018).
    SidesBindDifferently,
}

/// The names a pattern binds, and whether an or-pattern in it has sides
/// binding different names ([`bound`]).
struct Bound {
    names: HashSet<Ident>,
    sides_differ: bool,
}

impl Bound {
    fn of(names: HashSet<Ident>) -> Self {
        Bound {
            names,
            sides_differ: false,
        }
    }

    /// The site's refusal for the names its patterns bind, if any.
    fn refusal(bound: Result<Bound, Ident>) -> Result<(), PatRefusal> {
        match bound {
            Err(_) => Err(PatRefusal::BoundTwice),
            Ok(b) if b.sides_differ => Err(PatRefusal::SidesBindDifferently),
            Ok(_) => Ok(()),
        }
    }
}

/// Which single names of a pattern [`bound`] counts. A single name binds a
/// variable unless name resolution finds a union case, an exception, an
/// active pattern's case or a literal of that name, and FCS's parser asks
/// name resolution only of a name starting with an upper-case letter.
#[derive(Clone, Copy)]
enum Counted {
    /// The names that bind whatever is in scope: those not starting with a
    /// capital every Unicode version agrees on
    /// ([`crate::names::leads_stably_uppercase`]). Whether an upper-case one
    /// binds is name resolution's business, as whether a name is bound at
    /// all is.
    Bound,
    /// The names that may bind: every one, as an upper-case one binds unless
    /// it resolves.
    MayBeBound,
}

/// The names `pat` binds as `counted` reads them, or the first it binds
/// twice, and whether an or-pattern in it has sides binding different names.
/// Of the names that bind whatever is in scope ([`Counted::Bound`]), F#'s
/// checker refuses one bound twice (FS0038) and two sides binding different
/// ones (FS0018). Of a constructor's arguments only the last may bind: before
/// it are an active pattern's arguments, expressions.
///
/// FCS keeps one set of names for a whole pattern, and an or-pattern's two
/// sides each start from the set before it. So the parts of a pattern bind
/// disjoint sets ([`bound_apart`]), and an or-pattern binds the union of its
/// sides' sets, each side's checked against the parts around the or-pattern
/// as the union is. FCS reports FS0018 when the two sides leave different
/// sets (`TcPatOr`); where no name is bound twice, neither side binds a name
/// the set before held, so that is when the sides' own sets differ.
///
/// Counting [`Counted::Bound`]'s names for FS0018 refuses what F# refuses
/// whatever is in scope: a side's counted name binds in every scope, so sides
/// counting different names differ in every scope (`(x | X)` binds `x` on the
/// left and, on the right, `X` or nothing). Sides counting the same names
/// leave the rest to name resolution: `(X | _)` differs only if nothing
/// resolves `X`.
/// A name with an uncertain or caseless initial is counted, which refuses
/// `(Ā | _)` though `Ā` may be a literal F# reads as upper-case (#1457), and
/// an active pattern's last argument is read as a pattern, which refuses
/// `(Ap x | _)` though `Ap` may take `x` as an expression (#1449).
fn bound<V: Version>(pat: &Pat<V>, counted: Counted) -> Result<Bound, Ident> {
    bound_apart([pat], counted)
}

/// A step of [`bound_apart`]'s walk.
enum BoundStep<'a, V: Version> {
    /// Push what this pattern binds.
    Bound(&'a Pat<V>),
    /// Replace the two sets on top with their union, which must be disjoint.
    Apart,
    /// Replace the two sets on top with their union, noting whether they
    /// differ: an or-pattern's sides, the left beneath the right.
    Either,
}

/// Queues, to run in order, each of `pats` and its set's joining the one
/// beneath it.
fn queue_apart<'a, V: Version + 'a>(
    steps: &mut Vec<BoundStep<'a, V>>,
    pats: impl IntoIterator<Item = &'a Pat<V>, IntoIter: DoubleEndedIterator>,
) {
    for pat in pats.into_iter().rev() {
        steps.extend([BoundStep::Apart, BoundStep::Bound(pat)]);
    }
}

/// The names `pats` bind as `counted` reads them, sharing one set, or the
/// first any binds twice.
///
/// The walk keeps its own stack of steps and of the sets they have made, so
/// the stack it needs does not grow with a pattern's depth: a holder that
/// runs it takes a pattern too deep for the printer's recursion, in a debug
/// build and an optimised one (`tests/all/stack_bound.rs`).
fn bound_apart<'a, V: Version + 'a>(
    pats: impl IntoIterator<Item = &'a Pat<V>, IntoIter: DoubleEndedIterator>,
    counted: Counted,
) -> Result<Bound, Ident> {
    let none = || Bound::of(HashSet::new());
    let mut sets = vec![none()];
    let mut steps = Vec::new();
    queue_apart(&mut steps, pats);
    while let Some(step) = steps.pop() {
        let pat = match step {
            BoundStep::Bound(pat) => pat,
            BoundStep::Apart | BoundStep::Either => {
                let (Some(b), Some(a)) = (sets.pop(), sets.pop()) else {
                    unreachable!("a joining step follows the two sets it joins")
                };
                sets.push(if matches!(step, BoundStep::Apart) {
                    disjoint_union(a, b)?
                } else {
                    let sides_differ = a.sides_differ || b.sides_differ || a.names != b.names;
                    let (mut big, small) = if a.names.len() >= b.names.len() {
                        (a.names, b.names)
                    } else {
                        (b.names, a.names)
                    };
                    big.extend(small);
                    Bound {
                        names: big,
                        sides_differ,
                    }
                });
                continue;
            }
        };
        // Each arm leaves one more set on `sets` once the steps it queues
        // have run.
        match pat {
            Pat::Name(path) => sets.push(Bound::of(match path.segments() {
                [only] => match counted {
                    Counted::Bound if crate::names::leads_stably_uppercase(only.as_str()) => {
                        HashSet::new()
                    }
                    Counted::Bound | Counted::MayBeBound => HashSet::from([only.clone()]),
                },
                _ => HashSet::new(),
            })),
            Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => sets.push(none()),
            // A union case or an exception takes one argument, and an active
            // pattern's arguments before its last are expressions, which bind
            // nothing.
            Pat::Ctor { last, .. } => steps.push(BoundStep::Bound(last)),
            Pat::Typed { pat, .. } => steps.push(BoundStep::Bound(pat)),
            Pat::Tuple(ps) | Pat::Ands(ps) => {
                sets.push(none());
                queue_apart(&mut steps, ps.as_slice());
            }
            Pat::List(ps) | Pat::Array(ps) => {
                sets.push(none());
                queue_apart(&mut steps, ps);
            }
            Pat::Cons { head, tail } => {
                sets.push(none());
                queue_apart(&mut steps, [&**head, &**tail]);
            }
            Pat::Record(fields) => {
                sets.push(none());
                queue_apart(&mut steps, fields.as_slice().iter().map(|(_, p)| p));
            }
            Pat::As { pat, alias } => {
                steps.push(BoundStep::Apart);
                steps.push(BoundStep::Bound(pat));
                match alias {
                    AsAlias::Var(v) => sets.push(Bound::of(HashSet::from([v.ident().clone()]))),
                    AsAlias::Pat(a) => steps.push(BoundStep::Bound(a.pat())),
                }
            }
            Pat::Or(l, r) => {
                steps.extend([BoundStep::Either, BoundStep::Bound(r), BoundStep::Bound(l)]);
            }
        }
    }
    let [bound] = <[_; 1]>::try_from(sets)
        .unwrap_or_else(|sets| unreachable!("{} sets are left of the walk", sets.len()));
    Ok(bound)
}

/// Whether `pat` may bind several values, whatever is in scope: two or more
/// of the names that may bind ([`Counted::MayBeBound`]); or one of them
/// twice, which is a capitalised name bound twice (FS0038) unless it
/// resolves, and then the pattern's other names may be several, which the
/// count stopped short of.
fn may_bind_several<V: Version>(pat: &Pat<V>) -> bool {
    bound(pat, Counted::MayBeBound).map_or(true, |b| b.names.len() >= 2)
}

/// `a` and `b` together, or a name both hold. The smaller goes into the
/// larger, so a name moves into a larger set each time it moves, and a
/// pattern of `n` names is checked in `O(n log n)`.
fn disjoint_union(a: Bound, b: Bound) -> Result<Bound, Ident> {
    let sides_differ = a.sides_differ || b.sides_differ;
    let (mut big, small) = if a.names.len() >= b.names.len() {
        (a.names, b.names)
    } else {
        (b.names, a.names)
    };
    for name in small {
        if big.contains(&name) {
            return Err(name);
        }
        big.insert(name);
    }
    Ok(Bound {
        names: big,
        sides_differ,
    })
}

/// A pattern that binds no name twice (FS0038) and holds no or-pattern whose
/// sides bind different names (FS0018), both of which F#'s checker refuses:
/// a clause's, a `for`'s or a pattern `let`'s. Only a name F# reads as a
/// variable whatever is in scope counts: one that does not start with a
/// capital ([`crate::names::leads_stably_uppercase`]; `Counted` says why).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinearPat<V: Version>(Pat<V>);

impl<V: Version> LinearPat<V> {
    /// `pat`, or why not and `pat` back if F#'s checker refuses it.
    pub fn new(pat: Pat<V>) -> Result<Self, (PatRefusal, Box<Pat<V>>)> {
        match Bound::refusal(bound(&pat, Counted::Bound)) {
            Ok(()) => Ok(LinearPat(pat)),
            Err(why) => Err((why, Box::new(pat))),
        }
    }

    pub fn pat(&self) -> &Pat<V> {
        &self.0
    }

    pub fn into_pat(self) -> Pat<V> {
        self.0
    }
}

/// Why FCS's checker may refuse the parameters `groups` of a function, a
/// lambda or a member, if it may. A member's group of several arguments is one
/// parameter, their tuple; every other group is one pattern, or none for `()`.
/// FCS refuses a name bound twice among them (FS0038), or an or-pattern whose
/// sides bind different names (FS0018). FCS's `TcSimplePats` binds the
/// parameters' names into one set, as [`bound`] counts them, and reserves
/// two more kinds of name:
///
/// - after the first parameter, every name its pattern spells where a
///   variable could be (`collectBoundIdTextsFromPat`), so that a later
///   parameter cannot bind one. The tree reserves every single name the first
///   parameter spells ([`Pat::names`]), which holds every name it binds and is
///   more than FCS reserves: FCS reserves none beneath a type annotation, and
///   none that leads with a capital, which FCS's parser reads as a
///   constructor's, but [`Counted::Bound`] counts no such name, so reserving
///   it refuses nothing.
/// - a name of its own making for a parameter that is not a variable, `_arg`
///   and a number, and `unitVar` and a number for `()`. Which number cannot
///   be read off the parameters alone, so the tree refuses a parameter
///   spelling either anywhere.
///
/// FCS also checks a parameter, or a tuple parameter's element, that is not a
/// variable later, in a match with a set of names of its own, so it accepts
/// `fun x (Some x) -> e` and `fun ((x | x), x) -> e`, which the tree refuses
/// (#1445). Every or-pattern in a parameter is in such a match, where FCS
/// reports FS0018 as [`bound`] says; so where the tree finds no name bound
/// twice, it refuses as FCS does.
fn params_refusal<V: Version>(groups: &[&[Pat<V>]]) -> Result<(), PatRefusal> {
    let mut spelled = Vec::new();
    for p in groups.iter().copied().flatten() {
        p.names(&mut spelled);
    }
    if spelled.iter().any(|n| is_generated_param_name(n.as_str())) {
        return Err(PatRefusal::BoundTwice);
    }
    let Some((first, rest)) = groups.split_first() else {
        return Ok(());
    };
    let mut spelled = Vec::new();
    first.iter().for_each(|p| p.names(&mut spelled));
    let first = bound_apart(*first, Counted::Bound).map_err(|_| PatRefusal::BoundTwice)?;
    let reserved = Bound {
        names: spelled.into_iter().collect(),
        sides_differ: first.sides_differ,
    };
    Bound::refusal(rest.iter().try_fold(reserved, |names, group| {
        disjoint_union(names, bound_apart(*group, Counted::Bound)?)
    }))
}

/// Whether `name` is spelled as one FCS gives a parameter it names itself:
/// `_arg` or `unitVar` and a number.
fn is_generated_param_name(name: &str) -> bool {
    ["_arg", "unitVar"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// A function's or a lambda's parameters, which share one set of names, so
/// that F#'s checker refuses one name bound twice among them (FS0038); it
/// refuses an or-pattern among them whose sides bind different names too
/// (FS0018).
///
/// The tree's verdict is sound, not exact: it refuses whatever FCS refuses,
/// and refuses some parameters FCS accepts (`params_refusal` says which;
/// #1445).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params<V: Version>(Vec1<Pat<V>>);

impl<V: Version> Params<V> {
    /// `pats`, or why not and `pats` back if FCS might refuse them
    /// (`params_refusal`).
    pub fn new(pats: Vec1<Pat<V>>) -> Result<Self, (PatRefusal, Vec1<Pat<V>>)> {
        let each: Vec<&[Pat<V>]> = pats.as_slice().iter().map(std::slice::from_ref).collect();
        match params_refusal(&each) {
            Ok(()) => Ok(Params(pats)),
            Err(why) => Err((why, pats)),
        }
    }

    pub fn pats(&self) -> &Vec1<Pat<V>> {
        &self.0
    }

    pub fn into_pats(self) -> Vec1<Pat<V>> {
        self.0
    }
}

/// A type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
